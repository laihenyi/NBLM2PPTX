//! NB3（Nano Banana 3）圖層模式：把 [`n2p_svgscene::Scene`] 組成可編輯的投影片。
//!
//! 流程（設計文件 §6）：放置圖片 → 品質檢查 → 原圖像素合成（由上而下）→ 依圖層順序輸出。
//! 品質檢查或組裝失敗時退回本機流程，並在 [`PageReport::source`] 記下原因。

pub(crate) mod composite;
pub(crate) mod quality;
pub(crate) mod raster;
pub(crate) mod text;

use std::collections::{HashMap, HashSet};
use std::fmt;

use image::RgbaImage;
use n2p_core::{BBox, RgbImage};
use n2p_image::Mask;
use n2p_image::composite::DEFAULT_FEATHER_PX;
use n2p_ooxml::{
    Anchor, AutoFit, Deck, EffectSpec, Fill, GeomCmd, Geometry, GradStop, GroupMember, GroupShape,
    LineSpec, Picture, Rect, RichItem, RichParagraph, SlideSize, TextBox, TextRun, VectorShape,
    Wrap, emu_from_pt,
};
use n2p_svgscene::{Clip, Effect, Geom, Item, Paint, PathCmd, Scene, Shape};

use crate::{
    BackgroundResolution, BuildOptions, CustomInpaintHook, EraseRegion, Error, PageInput,
    PageReport, PageSource, Result, TextEnv, TextMode, build_page, build_text_box_and_erase,
    elements, fonts, resize_to,
};
use composite::{LayerCompositor, MISALIGN_DIFF};
use quality::QualityFail;
use raster::PageMap;
use text::{AnchoredText, TextSource, rotated_bounds};

/// 形狀名稱裡圖層 id 的最大字元數。
const MAX_ID_CHARS: usize = 40;

/// 場景座標（viewBox 單位）→ 投影片 pt。x、y 各自縮放。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SlideMap {
    pub sx: f64,
    pub sy: f64,
    ox: f64,
    oy: f64,
}

impl SlideMap {
    pub fn new(view_box: (f64, f64, f64, f64), slide_w_pt: f64, slide_h_pt: f64) -> Self {
        let (ox, oy, vw, vh) = view_box;
        Self {
            sx: slide_w_pt / vw.max(f64::EPSILON),
            sy: slide_h_pt / vh.max(f64::EPSILON),
            ox,
            oy,
        }
    }

    pub fn pt(&self, x: f64, y: f64) -> (f64, f64) {
        ((x - self.ox) * self.sx, (y - self.oy) * self.sy)
    }

    fn mean_scale(&self) -> f64 {
        (self.sx + self.sy) / 2.0
    }
}

/// 圖層 id 只留 `[A-Za-z0-9_-]`（其他字元換成 `_`），最多 [`MAX_ID_CHARS`] 字。
pub(crate) fn sanitize_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(MAX_ID_CHARS)
        .collect()
}

/// 形狀名稱 `NB3_<layer-id>_<kind>_<n>`。
pub(crate) fn item_name(layer_id: &str, kind: &str, n: usize) -> String {
    format!("NB3_{}_{kind}_{n}", sanitize_id(layer_id))
}

/// 退回本機流程的原因。
#[derive(Debug)]
pub(crate) enum Nb3Fallback {
    Quality(QualityFail),
    Build(String),
}

impl fmt::Display for Nb3Fallback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Quality(q) => write!(f, "{q}"),
            Self::Build(msg) => write!(f, "build: {msg}"),
        }
    }
}

/// 一頁要輸出的內容（尚未寫入簡報）。
struct ScenePlan {
    /// 合成後的背景，與原圖同尺寸。
    background: RgbImage,
    /// 整張投影片（pt），背景圖片的位置。
    slide_rect: Rect,
    layers: Vec<PlannedLayer>,
    /// 只有 Vision 看到的文字（放在最上層）。
    vision_texts: Vec<TextBox>,
    skipped_text: usize,
}

struct PlannedLayer {
    id: String,
    items: Vec<PlannedItem>,
}

enum PlannedItem {
    Picture {
        name: String,
        png: Vec<u8>,
        rect: Rect,
    },
    Vector(VectorShape),
    Text(TextBox),
}

impl PlannedItem {
    fn rect(&self) -> Rect {
        match self {
            Self::Picture { rect, .. } => *rect,
            Self::Vector(v) => v.rect,
            Self::Text(t) => t.rect,
        }
    }
}

/// 一張裁到 alpha 外框（外加羽化寬度）的物件圖片，左上角在頁面 `(x0, y0)`。
struct PlacedRaster {
    x0: u32,
    y0: u32,
    img: RgbaImage,
}

/// 用 NB3 場景組一頁；品質檢查或組裝失敗時改用本機流程。
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_scene_page(
    deck: &mut Deck,
    index: usize,
    input: &PageInput<'_>,
    scene: &Scene,
    slide_size: &SlideSize,
    options: &BuildOptions,
    east_asian_font: Option<&str>,
    latin_font: &str,
    mut custom_inpaint: Option<CustomInpaintHook<'_, '_>>,
) -> Result<PageReport> {
    let layout = input.layout;
    if layout.size_pt.0 <= 0.0 || layout.size_pt.1 <= 0.0 {
        return Err(Error::BadPageSize(format!("{:?}", layout.size_pt)));
    }
    let (slide_cx, slide_cy) = slide_size.emu();
    let slide_width_pt = slide_cx as f64 / 12_700.0;
    let slide_height_pt = slide_cy as f64 / 12_700.0;
    let env = TextEnv {
        scale: slide_width_pt / layout.size_pt.0,
        layout_width_pt: layout.size_pt.0,
        slide_width_pt,
        slide_height_pt,
        latin_font,
        east_asian_font,
        text_autofit: options.text_autofit,
        text_mode: options.text_mode,
    };
    match plan_scene_page(input, scene, &env, options, custom_inpaint.as_deref_mut()) {
        Ok(plan) => emit_scene_page(deck, index, input, plan, options),
        Err(fallback) => {
            let mut report = build_page(
                deck,
                index,
                input,
                slide_size,
                options,
                east_asian_font,
                latin_font,
                custom_inpaint,
            )?;
            report.source = PageSource::Nb3Fallback(fallback.to_string());
            Ok(report)
        }
    }
}

/// 只含指定幾行的 Vision 區塊（外框取這幾行的聯集）；行都沒有外框時回傳 `None`。
fn sub_block(block: &n2p_layout::Block, lines: &[usize]) -> Option<n2p_layout::Block> {
    let picked: Vec<n2p_layout::Line> = lines
        .iter()
        .filter_map(|&i| block.lines.get(i).cloned())
        .collect();
    let bbox = picked.iter().filter_map(|l| l.bbox).reduce(|a, b| {
        BBox::new(
            a.left.min(b.left),
            a.top.min(b.top),
            a.right.max(b.right),
            a.bottom.max(b.bottom),
        )
    })?;
    let mut sub = block.clone();
    sub.bbox = bbox;
    sub.text = picked
        .iter()
        .map(|l| l.text())
        .collect::<Vec<_>>()
        .join("\n");
    sub.lines = picked;
    Some(sub)
}

/// 計算一頁的所有輸出（不寫入簡報）。品質檢查不過時回傳 [`Nb3Fallback`]。
fn plan_scene_page(
    input: &PageInput<'_>,
    scene: &Scene,
    env: &TextEnv<'_>,
    options: &BuildOptions,
    custom_inpaint: Option<CustomInpaintHook<'_, '_>>,
) -> std::result::Result<ScenePlan, Nb3Fallback> {
    if !quality::background_ok(scene) {
        return Err(Nb3Fallback::Quality(QualityFail::NoBackground));
    }
    let layout = input.layout;
    let image = input.image;
    let (w, h) = (image.width, image.height);
    let image_scale = w as f64 / layout.size_pt.0;
    let pmap = PageMap::new(scene.view_box, w, h);
    let smap = SlideMap::new(scene.view_box, env.slide_width_pt, env.slide_height_pt);
    let px_per_pt = (
        w as f64 / env.slide_width_pt.max(f64::EPSILON),
        h as f64 / env.slide_height_pt.max(f64::EPSILON),
    );
    let build_err = |what: &str, e: &dyn fmt::Display| Nb3Fallback::Build(format!("{what}：{e}"));
    // 物件圖片的像素密度比照背景：PageSize 時每個版面 pt 一個像素。
    let object_scale = match options.background_resolution {
        BackgroundResolution::FullImage => 1.0,
        BackgroundResolution::PageSize => (layout.size_pt.0 / w as f64).min(1.0),
    };

    // ── 1. 文字：SVG 文字配對 Vision；只有 Vision 看到的照本機方式補上 ──────
    // 去字一律走本機流程（筆畫遮罩 + LaMa）；Vision 沒涵蓋的 SVG 文字範圍另外擦。
    let mut svg_texts: HashMap<(usize, usize), AnchoredText> = HashMap::new();
    let mut vision_texts = Vec::new();
    let mut erase_regions: Vec<EraseRegion> = Vec::new();
    let mut extra_erase = Mask::new(w, h);
    // 擦字範圍的歸屬：像素外框與它的文字所在圖層（只記 SVG 文字；Vision 補上的字放最上層）。
    let mut erase_owners: Vec<(BBox, usize)> = Vec::new();
    let mut vision_px_boxes: Vec<BBox> = Vec::new();
    let mut vision_only_blocks: HashSet<usize> = HashSet::new();
    let mut skipped_text = 0usize;
    for anchored in text::anchor_texts(scene, layout, smap.sx, smap.sy, env.scale) {
        if anchored.source == TextSource::VisionOnly {
            let whole = &layout.blocks[anchored.item_index];
            // 只補區塊中幾行時，區塊仍留在下方的擦字迴圈（已配對的行也要擦）。
            let part = anchored
                .block_lines
                .as_deref()
                .and_then(|lines| sub_block(whole, lines));
            if part.is_none() {
                vision_only_blocks.insert(anchored.item_index);
            }
            let block = part.as_ref().unwrap_or(whole);
            match build_text_box_and_erase(image, block, image_scale, env) {
                Some((mut text_box, erases)) => {
                    text_box.name = format!("NB3_vision_text_{}", vision_texts.len() + 1);
                    vision_texts.push(text_box);
                    vision_px_boxes.push(block.bbox.scale(image_scale).clamp(w as i64, h as i64));
                    erase_regions.extend(erases);
                }
                None => skipped_text += 1,
            }
        } else {
            for &(r, rot) in &anchored.erase_areas {
                mark_rotated_rect(&mut extra_erase, r, rot, px_per_pt);
                let b = px_box(text::rotated_bounds(r, rot), px_per_pt, ERASE_OWNER_PAD_PX);
                erase_owners.push((b, anchored.layer_index));
            }
            svg_texts.insert((anchored.layer_index, anchored.item_index), anchored);
        }
    }
    // SVG 文字底下的 Vision 區塊（已配對或被吸收）：照本機流程擦字。
    // 被判成裝飾而不擦的區塊仍要擦掉，因為 SVG 在那裡放了文字框。
    for (bi, block) in text::counted_blocks(layout) {
        if vision_only_blocks.contains(&bi) {
            continue;
        }
        let b_px = block.bbox.scale(image_scale).clamp(w as i64, h as i64);
        let owner = svg_texts
            .values()
            .filter(|t| {
                boxes_overlap(
                    &px_box(text::rotated_bounds(t.rect, t.rot_deg), px_per_pt, 0),
                    &b_px,
                )
            })
            .map(|t| t.layer_index)
            .min();
        if let Some(owner) = owner {
            erase_owners.push((grow_box(b_px, ERASE_OWNER_PAD_PX), owner));
        }
        match build_text_box_and_erase(image, block, image_scale, env) {
            Some((_, erases)) => erase_regions.extend(erases),
            None => {
                let b = block.bbox.scale(image_scale).clamp(w as i64, h as i64);
                mark_rect(
                    &mut extra_erase,
                    b.left as f64,
                    b.top as f64,
                    b.right as f64,
                    b.bottom as f64,
                );
            }
        }
    }

    // ── 2. 物件圖片：放到頁面像素，裁到 alpha 外框 ─────────────────────────
    let mut placed: HashMap<(usize, usize), PlacedRaster> = HashMap::new();
    let mut object_alpha: Vec<(String, Mask)> = Vec::new();
    for (li, layer) in scene.layers.iter().enumerate() {
        let mut layer_alpha: Option<Mask> = None;
        for (ii, item) in layer.items.iter().enumerate() {
            let Item::Raster(r) = item else { continue };
            if (li, ii) == (0, 0) {
                continue;
            }
            let full = raster::place_raster(r, &pmap, w, h)
                .map_err(|e| build_err(&format!("圖層 {}", layer.id), &e))?;
            let Some(p) = crop_to_alpha(&full, DEFAULT_FEATHER_PX) else {
                continue;
            };
            let m = layer_alpha.get_or_insert_with(|| Mask::new(w, h));
            for (x, y, px) in p.img.enumerate_pixels() {
                if px[3] > 0 {
                    m.set(p.x0 + x, p.y0 + y, true);
                }
            }
            placed.insert((li, ii), p);
        }
        if let Some(m) = layer_alpha {
            object_alpha.push((layer.id.clone(), m));
        }
    }

    // ── 3. 品質檢查 ──────────────────────────────────────────────────────
    if std::env::var_os("N2P_NB3_DEBUG").is_some() {
        debug_report(layout, image_scale, (w, h), &object_alpha, &vision_px_boxes);
    }
    quality::check_scene(scene, layout, &object_alpha, &vision_px_boxes)
        .map_err(Nb3Fallback::Quality)?;
    drop(object_alpha);

    // ── 4. 去字後的原圖；原圖像素合成，由上而下 ──────────────────────────────
    let (erased, erase_changed) = erase_text(
        image,
        layout.size_pt.0,
        &erase_regions,
        &extra_erase,
        options,
        custom_inpaint,
    );
    let font_files = fonts::installed_files();
    let mut compositor = LayerCompositor::new(&erased).with_alignment_check(MISALIGN_DIFF);
    let mut planned: HashMap<(usize, usize), PlannedItem> = HashMap::new();
    let order: Vec<(usize, usize)> = scene
        .layers
        .iter()
        .enumerate()
        .flat_map(|(li, l)| (0..l.items.len()).map(move |ii| (li, ii)))
        .filter(|&key| key != (0, 0))
        .collect();
    for &(li, ii) in order.iter().rev() {
        match &scene.layers[li].items[ii] {
            Item::Raster(_) => {
                let Some(p) = placed.remove(&(li, ii)) else {
                    continue;
                };
                let nb3_only = erased_under_object(image, &erase_changed, &erase_owners, li, &p);
                let out = compositor.object_at(&p.img, p.x0, p.y0, nb3_only.as_ref());
                let (ow, oh) = out.dimensions();
                let png = if object_scale < 1.0 {
                    let tw = ((ow as f64 * object_scale).round() as u32).max(1);
                    let th = ((oh as f64 * object_scale).round() as u32).max(1);
                    encode_png(&resize_premultiplied(&out, tw, th))
                } else {
                    encode_png(&out)
                }
                .map_err(|e| build_err("PNG", &e))?;
                let rect = Rect::ltrb(
                    p.x0 as f64 / px_per_pt.0,
                    p.y0 as f64 / px_per_pt.1,
                    (p.x0 + ow) as f64 / px_per_pt.0,
                    (p.y0 + oh) as f64 / px_per_pt.1,
                );
                planned.insert(
                    (li, ii),
                    PlannedItem::Picture {
                        name: String::new(),
                        png,
                        rect,
                    },
                );
            }
            Item::Shape(shape) => {
                let Some(vector) = vector_from_shape(shape, "", &smap) else {
                    continue;
                };
                compositor.occlude(&shape_coverage(shape, &pmap, w, h));
                planned.insert((li, ii), PlannedItem::Vector(vector));
            }
            Item::Text(_) => {
                if let Some(anchored) = svg_texts.get(&(li, ii)) {
                    planned.insert(
                        (li, ii),
                        PlannedItem::Text(text_box_from(anchored, env, &font_files)),
                    );
                }
            }
        }
    }
    let Item::Raster(bg) = &scene.layers[0].items[0] else {
        return Err(Nb3Fallback::Quality(QualityFail::NoBackground));
    };
    let bg_full = raster::place_raster(bg, &pmap, w, h).map_err(|e| build_err("背景", &e))?;
    let bg_rgba = compositor.background(&bg_full);
    let mut background = RgbImage::new(w, h);
    for (x, y, p) in bg_rgba.enumerate_pixels() {
        background.set_pixel(x, y, [p[0], p[1], p[2]]);
    }

    // ── 5. 依圖層順序命名 ─────────────────────────────────────────────────
    let mut layers = Vec::with_capacity(scene.layers.len());
    for (li, layer) in scene.layers.iter().enumerate() {
        let mut counts = [0usize; 3];
        let mut items = Vec::new();
        for ii in 0..layer.items.len() {
            let Some(mut item) = planned.remove(&(li, ii)) else {
                continue;
            };
            let (slot, kind) = match &item {
                PlannedItem::Picture { .. } => (0, "pic"),
                PlannedItem::Vector(_) => (1, "shape"),
                PlannedItem::Text(_) => (2, "text"),
            };
            counts[slot] += 1;
            let name = item_name(&layer.id, kind, counts[slot]);
            match &mut item {
                PlannedItem::Picture { name: n, .. } => *n = name,
                PlannedItem::Vector(v) => v.name = name,
                PlannedItem::Text(t) => t.name = name,
            }
            items.push(item);
        }
        if !items.is_empty() {
            layers.push(PlannedLayer {
                id: layer.id.clone(),
                items,
            });
        }
    }

    Ok(ScenePlan {
        background,
        slide_rect: Rect::ltrb(0.0, 0.0, env.slide_width_pt, env.slide_height_pt),
        layers,
        vision_texts,
        skipped_text,
    })
}

/// SVG 幾何外擴的擦除量（像素）：SVG 字框是估算的，多留一點吃掉反鋸齒邊。
const EXTRA_ERASE_GROW_PX: u32 = 3;

/// 擦字歸屬外框的外擴量（像素）：涵蓋筆畫遮罩的受限膨脹（至多 16+2）與整塊擦除的 2 像素外框。
const ERASE_OWNER_PAD_PX: i64 = 20;

/// 投影片 pt 的矩形換成頁面像素外框，再外擴 `pad`。
fn px_box(r: Rect, px_per_pt: (f64, f64), pad: i64) -> BBox {
    BBox::new(
        (r.left_pt * px_per_pt.0).floor() as i64 - pad,
        (r.top_pt * px_per_pt.1).floor() as i64 - pad,
        (r.right_pt * px_per_pt.0).ceil() as i64 + pad,
        (r.bottom_pt * px_per_pt.1).ceil() as i64 + pad,
    )
}

fn grow_box(b: BBox, pad: i64) -> BBox {
    BBox::new(b.left - pad, b.top - pad, b.right + pad, b.bottom + pad)
}

fn boxes_overlap(a: &BBox, b: &BBox) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

/// 圖層 `layer_index` 之下的文字，其擦字範圍落在物件 `p` 內的像素（與 `p.img` 同尺寸）；沒有則 `None`。
/// 物件在文字之上時，原圖那裡看到的是物件本身，去字只會把物件擦糊，所以改取 NB3
///（設計文件 §6.5，停止點 C 核准）。物件在文字之下（卡片上的標題）不受影響。
///
/// 只保留與去字前原圖對得上的連通塊（同物件的對齊檢查）：NB3 若把物件放在原圖沒有它的位置，
/// 那裡原圖看到的是文字，改取 NB3 會讓物件蓋住文字。
fn erased_under_object(
    original: &RgbImage,
    changed: &Mask,
    owners: &[(BBox, usize)],
    layer_index: usize,
    p: &PlacedRaster,
) -> Option<Mask> {
    let (lw, lh) = p.img.dimensions();
    let (px0, py0) = (p.x0 as i64, p.y0 as i64);
    let mut out: Option<Mask> = None;
    for (b, _) in owners.iter().filter(|(_, owner)| *owner < layer_index) {
        let x0 = b.left.max(px0);
        let y0 = b.top.max(py0);
        let x1 = b.right.min(px0 + lw as i64).min(changed.width as i64);
        let y1 = b.bottom.min(py0 + lh as i64).min(changed.height as i64);
        for y in y0..y1 {
            for x in x0..x1 {
                if changed.get(x as u32, y as u32) {
                    out.get_or_insert_with(|| Mask::new(lw, lh)).set(
                        (x - px0) as u32,
                        (y - py0) as u32,
                        true,
                    );
                }
            }
        }
    }
    let mut out = out?;
    let mut nb3 = RgbImage::new(lw, lh);
    for (x, y, q) in p.img.enumerate_pixels() {
        nb3.set_pixel(x, y, [q[0], q[1], q[2]]);
    }
    let before_erase = original.crop(BBox::new(px0, py0, px0 + lw as i64, py0 + lh as i64));
    composite::drop_misaligned(&mut out, &nb3, &before_erase, MISALIGN_DIFF);
    (!out.is_empty()).then_some(out)
}

/// 去字：本機流程在原圖上修補（設計文件 §6.5 依停止點 B 決定修改：文字區不取 NB3 像素）。
/// 文字模式不是擦除、或關閉背景擦除時原圖不動。回傳去字後的圖與擦過的像素。
fn erase_text(
    image: &RgbImage,
    layout_width_pt: f64,
    erase_regions: &[EraseRegion],
    extra: &Mask,
    options: &BuildOptions,
    custom_inpaint: Option<CustomInpaintHook<'_, '_>>,
) -> (RgbImage, Mask) {
    let mut erased = image.clone();
    if !(options.erase_background_regions && options.text_mode == TextMode::Erase) {
        return (erased, Mask::new(image.width, image.height));
    }
    let mut guard = crate::lama_guard(options);
    let mut changed = crate::erase_text_regions(
        &mut erased,
        layout_width_pt,
        image.width,
        options,
        erase_regions,
        custom_inpaint,
        guard.as_mut().and_then(|g| g.as_mut()),
    );
    if !extra.is_empty() {
        let mut mask = extra.clone();
        mask.dilate(EXTRA_ERASE_GROW_PX);
        let lama_ok = guard
            .as_mut()
            .and_then(|g| g.as_mut())
            .is_some_and(|engine| engine.inpaint_mask(&mut erased, &mask).is_ok());
        if !lama_ok {
            n2p_image::inpaint_mask_in_place(
                &mut erased,
                &mask,
                n2p_image::InpaintMethod::BackgroundSmooth,
            );
        }
        or_mask(&mut changed, &mask);
    }
    (erased, changed)
}

/// 診斷輸出（`N2P_NB3_DEBUG`）：未配對的 Vision 框，以及設計文件 §6.8 字面版
/// （所有 Vision 框都檢查是否被烤進物件）的結果，供與收窄版比較。
fn debug_report(
    layout: &n2p_layout::LayoutPage,
    image_scale: f64,
    (w, h): (u32, u32),
    object_alpha: &[(String, Mask)],
    vision_only: &[BBox],
) {
    eprintln!("[nb3] 未配對 Vision 框 {} 個", vision_only.len());
    for b in vision_only {
        let text = layout
            .blocks
            .iter()
            .find(|blk| blk.bbox.scale(image_scale).clamp(w as i64, h as i64) == *b)
            .map(|blk| blk.text.replace('\n', " "))
            .unwrap_or_default();
        eprintln!("[nb3]   {b:?} {text}");
    }
    let all: Vec<BBox> = text::counted_blocks(layout)
        .iter()
        .map(|(_, blk)| blk.bbox.scale(image_scale).clamp(w as i64, h as i64))
        .collect();
    let literal = object_alpha
        .iter()
        .find_map(|(id, m)| quality::baked_overlap(m, &all).map(|o| (id, o)));
    match literal {
        Some((id, o)) => eprintln!("[nb3] §6.8 字面版：退回（{id} 蓋住 {:.0}%）", o * 100.0),
        None => eprintln!("[nb3] §6.8 字面版：通過"),
    }
}

/// 把規劃好的內容寫入第 `index` 頁。
fn emit_scene_page(
    deck: &mut Deck,
    index: usize,
    input: &PageInput<'_>,
    plan: ScenePlan,
    options: &BuildOptions,
) -> Result<PageReport> {
    let mut report = PageReport {
        skipped_text: plan.skipped_text,
        source: PageSource::Nb3,
        ..Default::default()
    };

    // 背景：置底圖片（規格 §6.4）。解析度與 JPEG 條件比照本機流程；文字已在規劃時擦掉。
    let (bg_bytes, bg_ext) = encode_background(&plan.background, input.layout.size_pt, options)?;
    deck.insert_picture_at_bottom(index, bg_bytes, bg_ext, plan.slide_rect, "NB3_background")
        .map_err(Error::Ooxml)?;

    for layer in plan.layers {
        if layer.items.len() >= 2 {
            let rect = layer
                .items
                .iter()
                .map(PlannedItem::rect)
                .reduce(union_rect)
                .expect("至少兩個項目");
            let mut members = Vec::with_capacity(layer.items.len());
            for item in layer.items {
                members.push(match item {
                    PlannedItem::Picture { name, png, rect } => {
                        let rid = deck.add_image(index, png, "png").map_err(Error::Ooxml)?;
                        report.pictures += 1;
                        GroupMember::Picture(Picture::new(name, rid, rect))
                    }
                    PlannedItem::Vector(v) => GroupMember::Vector(v),
                    PlannedItem::Text(t) => {
                        report.text_boxes += 1;
                        GroupMember::TextBox(t)
                    }
                });
            }
            let group =
                GroupShape::new(format!("NB3_{}", sanitize_id(&layer.id)), rect).members(members);
            deck.push_group(index, &group).map_err(Error::Ooxml)?;
        } else {
            for item in layer.items {
                match item {
                    PlannedItem::Picture { name, png, rect } => {
                        deck.push_picture(index, png, "png", rect, &name)
                            .map_err(Error::Ooxml)?;
                        report.pictures += 1;
                    }
                    PlannedItem::Vector(v) => {
                        deck.push_vector_shape(index, &v).map_err(Error::Ooxml)?;
                    }
                    PlannedItem::Text(t) => {
                        deck.push_text_box(index, &t).map_err(Error::Ooxml)?;
                        report.text_boxes += 1;
                    }
                }
            }
        }
    }
    for text_box in &plan.vision_texts {
        deck.push_text_box(index, text_box).map_err(Error::Ooxml)?;
        report.text_boxes += 1;
    }
    Ok(report)
}

/// 背景編碼：解析度與 JPEG 條件與本機流程相同（不載入 LaMa）。
fn encode_background(
    image: &RgbImage,
    layout_size_pt: (f64, f64),
    options: &BuildOptions,
) -> Result<(Vec<u8>, &'static str)> {
    let image = match options.background_resolution {
        BackgroundResolution::FullImage => image.clone(),
        BackgroundResolution::PageSize => resize_to(
            image,
            layout_size_pt.0.round().max(1.0) as u32,
            layout_size_pt.1.round().max(1.0) as u32,
        )?,
    };
    let allow_smart_jpeg = options.background_resolution == BackgroundResolution::FullImage
        && options.smart_jpeg_background;
    elements::encode_background_image(&image, allow_smart_jpeg)
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    Rect::ltrb(
        a.left_pt.min(b.left_pt),
        a.top_pt.min(b.top_pt),
        a.right_pt.max(b.right_pt),
        a.bottom_pt.max(b.bottom_pt),
    )
}

fn or_mask(dst: &mut Mask, src: &Mask) {
    let Some(b) = src.bbox() else { return };
    let b = b.clamp(dst.width as i64, dst.height as i64);
    for y in b.top.max(0)..b.bottom.max(0) {
        for x in b.left.max(0)..b.right.max(0) {
            if src.get(x as u32, y as u32) {
                dst.set(x as u32, y as u32, true);
            }
        }
    }
}

/// 把繞中心旋轉 `rot_deg` 的矩形（投影片 pt）畫進像素遮罩。
fn mark_rotated_rect(mask: &mut Mask, r: Rect, rot_deg: f64, px_per_pt: (f64, f64)) {
    let b = rotated_bounds(r, rot_deg);
    let (cx, cy) = (
        (r.left_pt + r.right_pt) / 2.0,
        (r.top_pt + r.bottom_pt) / 2.0,
    );
    let (hw, hh) = (r.width_pt() / 2.0, r.height_pt() / 2.0);
    let (sin, cos) = rot_deg.to_radians().sin_cos();
    let x0 = (b.left_pt * px_per_pt.0).floor().max(0.0) as u32;
    let y0 = (b.top_pt * px_per_pt.1).floor().max(0.0) as u32;
    let x1 = ((b.right_pt * px_per_pt.0).ceil().max(0.0) as u32).min(mask.width);
    let y1 = ((b.bottom_pt * px_per_pt.1).ceil().max(0.0) as u32).min(mask.height);
    for y in y0..y1 {
        for x in x0..x1 {
            // 像素中心換回投影片座標，再反向旋轉到矩形本身的座標系。
            let (px, py) = (
                (x as f64 + 0.5) / px_per_pt.0 - cx,
                (y as f64 + 0.5) / px_per_pt.1 - cy,
            );
            let (u, v) = (px * cos + py * sin, -px * sin + py * cos);
            if u.abs() <= hw && v.abs() <= hh {
                mask.set(x, y, true);
            }
        }
    }
}

fn mark_rect(mask: &mut Mask, l: f64, t: f64, r: f64, b: f64) {
    let x0 = l.floor().max(0.0) as u32;
    let y0 = t.floor().max(0.0) as u32;
    let x1 = (r.ceil().max(0.0) as u32).min(mask.width);
    let y1 = (b.ceil().max(0.0) as u32).min(mask.height);
    for y in y0..y1 {
        for x in x0..x1 {
            mask.set(x, y, true);
        }
    }
}

/// 裁到 alpha > 0 的外框再外擴 `pad` 像素；全透明時回傳 `None`。
fn crop_to_alpha(full: &RgbaImage, pad: u32) -> Option<PlacedRaster> {
    let (w, h) = full.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for (x, y, p) in full.enumerate_pixels() {
        if p[3] > 0 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    if x0 >= x1 {
        return None;
    }
    let (x0, y0) = (x0.saturating_sub(pad), y0.saturating_sub(pad));
    let (x1, y1) = ((x1 + pad).min(w), (y1 + pad).min(h));
    let img = image::imageops::crop_imm(full, x0, y0, x1 - x0, y1 - y0).to_image();
    Some(PlacedRaster { x0, y0, img })
}

/// 以預乘 alpha 縮放，避免透明像素的顏色滲進邊緣。
fn resize_premultiplied(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let pre = RgbaImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        let a = p[3] as u32;
        let m = |c: u8| ((c as u32 * a + 127) / 255) as u8;
        image::Rgba([m(p[0]), m(p[1]), m(p[2]), p[3]])
    });
    let mut out = image::imageops::resize(&pre, w, h, image::imageops::FilterType::CatmullRom);
    for p in out.pixels_mut() {
        let a = p[3] as u32;
        // alpha 為 0 時顏色歸零。
        for c in 0..3 {
            p[c] = (p[c] as u32 * 255 + a / 2)
                .checked_div(a)
                .map_or(0, |v| v.min(255)) as u8;
        }
    }
    out
}

fn encode_png(img: &RgbaImage) -> std::result::Result<Vec<u8>, image::ImageError> {
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img.clone())
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
    Ok(png)
}

/// 形狀在頁面像素上的覆蓋範圍（填色區 ∪ 線條）。
fn shape_coverage(shape: &Shape, map: &PageMap, w: u32, h: u32) -> Mask {
    let has_fill = !matches!(shape.fill, Paint::None);
    let mut mask = match (&shape.geom, has_fill) {
        (Geom::Rect { rect, rx }, true) => raster::clip_mask(
            &Clip::Rect {
                rect: *rect,
                rx: *rx,
            },
            map,
            w,
            h,
        ),
        (Geom::Path(cmds), true) => raster::fill_path_mask(cmds, map, w, h),
        _ => Mask::new(w, h),
    };
    if let Some(stroke) = &shape.stroke {
        let width_px = stroke.width * (map.sx + map.sy) / 2.0;
        let outline = raster::stroke_mask(&geom_cmds(&shape.geom), width_px, map, w, h);
        or_mask(&mut mask, &outline);
    }
    mask
}

/// 幾何轉成路徑指令（場景座標）。圓角矩形的外框以直角近似。
fn geom_cmds(geom: &Geom) -> Vec<PathCmd> {
    match geom {
        Geom::Rect { rect, .. } => vec![
            PathCmd::MoveTo(rect.x, rect.y),
            PathCmd::LineTo(rect.right(), rect.y),
            PathCmd::LineTo(rect.right(), rect.bottom()),
            PathCmd::LineTo(rect.x, rect.bottom()),
            PathCmd::Close,
        ],
        Geom::Path(cmds) => cmds.clone(),
        Geom::Line { x1, y1, x2, y2 } => vec![PathCmd::MoveTo(*x1, *y1), PathCmd::LineTo(*x2, *y2)],
    }
}

/// 路徑所有點（含控制點）的外框，投影片 pt。
fn cmds_bounds_pt(cmds: &[PathCmd], map: &SlideMap) -> Option<Rect> {
    let mut pts = Vec::new();
    for c in cmds {
        match *c {
            PathCmd::MoveTo(x, y) | PathCmd::LineTo(x, y) => pts.push(map.pt(x, y)),
            PathCmd::CubicTo(x1, y1, x2, y2, x, y) => {
                pts.push(map.pt(x1, y1));
                pts.push(map.pt(x2, y2));
                pts.push(map.pt(x, y));
            }
            PathCmd::Close => {}
        }
    }
    let first = *pts.first()?;
    let (mut l, mut t, mut r, mut b) = (first.0, first.1, first.0, first.1);
    for (x, y) in pts {
        l = l.min(x);
        t = t.min(y);
        r = r.max(x);
        b = b.max(y);
    }
    Some(Rect::ltrb(l, t, r, b))
}

/// 場景形狀 → 原生向量形狀。外框退化（寬高皆 0）或沒有填色也沒有線條時回傳 `None`。
pub(crate) fn vector_from_shape(shape: &Shape, name: &str, map: &SlideMap) -> Option<VectorShape> {
    let fill_paint = match shape.geom {
        Geom::Line { .. } => &Paint::None,
        _ => &shape.fill,
    };
    if matches!(fill_paint, Paint::None) && shape.stroke.is_none() {
        return None;
    }
    let (rect, geom) = match &shape.geom {
        Geom::Rect { rect, rx } => {
            let (l, t) = map.pt(rect.x, rect.y);
            let (r, b) = map.pt(rect.right(), rect.bottom());
            let rect_pt = Rect::ltrb(l, t, r, b);
            let short = rect_pt.width_pt().min(rect_pt.height_pt());
            let geom = if *rx <= 0.0 || short <= 0.0 {
                Geometry::Preset {
                    prst: "rect".into(),
                    adj: None,
                }
            } else {
                let radius_pt = rx * map.mean_scale();
                let adj = (radius_pt / short * 100_000.0).round().min(50_000.0) as u32;
                Geometry::Preset {
                    prst: "roundRect".into(),
                    adj: Some(adj),
                }
            };
            (rect_pt, geom)
        }
        other => {
            let cmds = geom_cmds(other);
            let rect = cmds_bounds_pt(&cmds, map)?;
            let local = |x: f64, y: f64| {
                let (px, py) = map.pt(x, y);
                (
                    emu_from_pt(px - rect.left_pt),
                    emu_from_pt(py - rect.top_pt),
                )
            };
            let geom_cmds = cmds
                .iter()
                .map(|c| match *c {
                    PathCmd::MoveTo(x, y) => {
                        let (a, b) = local(x, y);
                        GeomCmd::MoveTo(a, b)
                    }
                    PathCmd::LineTo(x, y) => {
                        let (a, b) = local(x, y);
                        GeomCmd::LineTo(a, b)
                    }
                    PathCmd::CubicTo(x1, y1, x2, y2, x, y) => {
                        let (a, b) = local(x1, y1);
                        let (c2, d) = local(x2, y2);
                        let (e, f) = local(x, y);
                        GeomCmd::CubicTo(a, b, c2, d, e, f)
                    }
                    PathCmd::Close => GeomCmd::Close,
                })
                .collect();
            let geom = Geometry::Custom {
                w: emu_from_pt(rect.width_pt()).max(1),
                h: emu_from_pt(rect.height_pt()).max(1),
                cmds: geom_cmds,
            };
            (rect, geom)
        }
    };
    if rect.width_pt() <= 0.0 && rect.height_pt() <= 0.0 {
        return None;
    }
    Some(VectorShape {
        name: name.to_owned(),
        rect,
        geom,
        fill: fill_from(fill_paint, rect, map),
        line: shape.stroke.map(|s| LineSpec {
            rgb: s.rgb,
            alpha: s.alpha,
            width_pt: s.width * map.mean_scale(),
        }),
        effects: shape
            .effect
            .map(|e| effect_from(e, map))
            .into_iter()
            .collect(),
        rot_deg: 0.0,
    })
}

/// 場景效果 → DrawingML 效果（規則見計畫 Task 10）。
fn effect_from(effect: Effect, map: &SlideMap) -> EffectSpec {
    match effect {
        Effect::Shadow {
            dx,
            dy,
            blur,
            rgb,
            alpha,
        } => {
            let (x, y) = (dx * map.sx, dy * map.sy);
            EffectSpec::OuterShadow {
                dist_pt: x.hypot(y),
                dir_deg: y.atan2(x).to_degrees(),
                blur_pt: blur * 2.0 * map.mean_scale(),
                rgb,
                alpha,
            }
        }
        Effect::Glow { radius, rgb, alpha } => EffectSpec::Glow {
            radius_pt: radius * map.mean_scale(),
            rgb,
            alpha,
        },
    }
}

fn fill_from(paint: &Paint, rect: Rect, map: &SlideMap) -> Fill {
    let stops = |stops: &[n2p_svgscene::Stop]| {
        stops
            .iter()
            .map(|s| GradStop {
                pos: s.offset,
                rgb: s.rgb,
                alpha: s.alpha,
            })
            .collect::<Vec<_>>()
    };
    match paint {
        Paint::None => Fill::None,
        Paint::Solid { rgb, alpha } => Fill::Solid {
            rgb: *rgb,
            alpha: *alpha,
        },
        Paint::Linear {
            stops: s,
            x1,
            y1,
            x2,
            y2,
        } => {
            let angle = ((y2 - y1) * map.sy)
                .atan2((x2 - x1) * map.sx)
                .to_degrees()
                .rem_euclid(360.0);
            Fill::Linear {
                stops: stops(s),
                angle_deg: angle,
            }
        }
        Paint::Radial {
            stops: s, cx, cy, ..
        } => {
            let (px, py) = map.pt(*cx, *cy);
            let fx = (px - rect.left_pt) / rect.width_pt().max(f64::EPSILON);
            let fy = (py - rect.top_pt) / rect.height_pt().max(f64::EPSILON);
            Fill::Radial {
                stops: stops(s),
                center: (fx.clamp(0.0, 1.0), fy.clamp(0.0, 1.0)),
            }
        }
    }
}

/// SVG 文字（已用 Vision 校正位置與字級）→ 文字框，每行一個段落。
///
/// SVG 指定的字型有安裝才用（`font_files` 是 [`fonts::installed_files`] 的結果）；沒安裝的字型名稱
/// 會讓 PowerPoint 靜默落到主題字型，因此改用簡報挑好的字型。`a:ea` 優先用簡報挑好的東亞字型：
/// SVG 字型多半是網頁字型，不一定有中日韓字形。
fn text_box_from(anchored: &AnchoredText, env: &TextEnv<'_>, font_files: &[String]) -> TextBox {
    let svg_family = anchored
        .family
        .as_deref()
        .filter(|f| fonts::family_installed(font_files, f));
    let latin = svg_family.unwrap_or(env.latin_font);
    let mut text_box = TextBox::new(String::new(), anchored.lines.join("\n"), anchored.rect)
        .font(latin, anchored.font_size_pt)
        .color(anchored.rgb)
        .align(anchored.align)
        .bold(anchored.bold)
        .wrap(Wrap::None)
        .rich_paragraphs(
            anchored
                .lines
                .iter()
                .enumerate()
                .map(|(i, line)| {
                    let size = anchored
                        .line_sizes_pt
                        .get(i)
                        .copied()
                        .unwrap_or(anchored.font_size_pt);
                    RichParagraph {
                        items: vec![RichItem::Run(TextRun::new(line.clone()).font_size(size))],
                        ..Default::default()
                    }
                })
                .collect(),
        );
    text_box.anchor = Anchor::Top;
    text_box.rot_deg = anchored.rot_deg;
    text_box.letter_spacing_pt = anchored.letter_spacing_pt;
    if let Some(ea) = env.east_asian_font.or(svg_family) {
        text_box = text_box.east_asian_font(ea);
    }
    if env.text_autofit {
        text_box = text_box.autofit(AutoFit::Normal);
    }
    text_box
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BuildOptions, PageInput, PageSource, build_deck};
    use n2p_core::RgbImage;
    use n2p_layout::LayoutPage;
    use n2p_ooxml::xml::{Document, Node};
    use n2p_ooxml::{Fill, Geometry};
    use n2p_svgscene::{
        Geom, Item, Layer, Paint, Raster, RectF, Scene, Shape, TextAnchor, TextItem, TextLine,
        TextRunSpec,
    };

    fn png_b64(w: u32, h: u32, rgba: [u8; 4]) -> String {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba(rgba));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        n2p_core::b64::encode(&png)
    }

    fn rectf(x: f64, y: f64, w: f64, h: f64) -> RectF {
        RectF { x, y, w, h }
    }

    fn raster(rect: RectF, rgba: [u8; 4]) -> Item {
        Item::Raster(Raster {
            mime: "image/png".into(),
            data_b64: png_b64(4, 4, rgba),
            rect,
            clip: None,
            opacity: 1.0,
        })
    }

    fn rect_shape(rect: RectF, rx: f64) -> Shape {
        Shape {
            geom: Geom::Rect { rect, rx },
            fill: Paint::Solid {
                rgb: [0x30, 0x60, 0x90],
                alpha: 1.0,
            },
            stroke: None,
            opacity: 1.0,
            effect: None,
        }
    }

    fn text(t: &str, x: f64, y: f64) -> Item {
        Item::Text(TextItem {
            lines: vec![TextLine {
                x,
                y,
                runs: vec![TextRunSpec {
                    text: t.into(),
                    family: None,
                    weight: 400,
                    size: 32.0,
                    fill: [0, 0, 0],
                    letter_spacing: 0.0,
                }],
            }],
            anchor: TextAnchor::Start,
            on_path: None,
            rot_deg: 0.0,
        })
    }

    fn layer(id: &str, items: Vec<Item>) -> Layer {
        Layer {
            id: id.into(),
            items,
        }
    }

    fn bg_layer() -> Layer {
        layer(
            "bg",
            vec![raster(rectf(0.0, 0.0, 960.0, 540.0), [250, 250, 250, 255])],
        )
    }

    fn build(scene: &Scene) -> (n2p_ooxml::Deck, crate::BuildReport) {
        let layout = LayoutPage {
            size_pt: (960.0, 540.0),
            ..Default::default()
        };
        build_with(scene, &layout, 192, 108)
    }

    fn build_with(
        scene: &Scene,
        layout: &LayoutPage,
        w: u32,
        h: u32,
    ) -> (n2p_ooxml::Deck, crate::BuildReport) {
        let image = RgbImage::filled(w, h, [250, 250, 250]);
        let options = BuildOptions {
            extract_objects: true,
            ..Default::default()
        };
        build_deck(
            &[PageInput {
                layout,
                image: &image,
                scene: Some(scene),
            }],
            &options,
        )
        .unwrap()
    }

    /// 載入時把 `load {i}` 記進共用紀錄的場景來源。
    struct RecordingSource<'a> {
        index: usize,
        log: &'a std::sync::Mutex<Vec<String>>,
        scene: Scene,
    }

    impl crate::SceneSource for RecordingSource<'_> {
        fn load(&self) -> std::result::Result<Scene, String> {
            self.log
                .lock()
                .unwrap()
                .push(format!("load {}", self.index));
            Ok(self.scene.clone())
        }
    }

    /// 組到哪一頁才載入那一頁的場景：記憶體只留一頁。
    #[test]
    fn scenes_load_one_page_at_a_time() {
        let log = std::sync::Mutex::new(Vec::new());
        let scene = Scene {
            view_box: (0.0, 0.0, 960.0, 540.0),
            layers: vec![bg_layer()],
        };
        let sources: Vec<RecordingSource> = (0..3)
            .map(|index| RecordingSource {
                index,
                log: &log,
                scene: scene.clone(),
            })
            .collect();
        let layout = LayoutPage {
            size_pt: (960.0, 540.0),
            ..Default::default()
        };
        let image = RgbImage::filled(192, 108, [250, 250, 250]);
        let inputs: Vec<PageInput> = sources
            .iter()
            .map(|source| PageInput {
                layout: &layout,
                image: &image,
                scene: Some(source),
            })
            .collect();
        let options = BuildOptions {
            extract_objects: true,
            ..Default::default()
        };
        crate::build_deck_with_progress(&inputs, &options, &mut |i| {
            log.lock().unwrap().push(format!("progress {i}"));
            true
        })
        .unwrap();
        assert_eq!(
            *log.lock().unwrap(),
            [
                "progress 0",
                "load 0",
                "progress 1",
                "load 1",
                "progress 2",
                "load 2"
            ]
        );
    }

    struct GoneSource;

    impl crate::SceneSource for GoneSource {
        fn load(&self) -> std::result::Result<Scene, String> {
            Err("read: gone".into())
        }
    }

    #[test]
    fn failed_scene_load_falls_back_with_the_reason() {
        let layout = LayoutPage {
            size_pt: (960.0, 540.0),
            ..Default::default()
        };
        let image = RgbImage::filled(192, 108, [250, 250, 250]);
        let options = BuildOptions {
            extract_objects: true,
            ..Default::default()
        };
        let (_, report) = build_deck(
            &[PageInput {
                layout: &layout,
                image: &image,
                scene: Some(&GoneSource),
            }],
            &options,
        )
        .unwrap();
        assert_eq!(
            report.pages[0].source,
            PageSource::Nb3Fallback("read: gone".into())
        );
    }

    fn top_names(doc: &Document) -> Vec<String> {
        let tree = doc
            .root
            .path(&["p:sld", "p:cSld", "p:spTree"])
            .expect("spTree");
        tree.children
            .iter()
            .filter_map(|n| match n {
                Node::Element(e) if e.name != "p:nvGrpSpPr" && e.name != "p:grpSpPr" => e
                    .children
                    .iter()
                    .find_map(|c| match c {
                        Node::Element(nv) if nv.name.starts_with("p:nv") => nv.child_el("p:cNvPr"),
                        _ => None,
                    })
                    .and_then(|c| c.attrs.iter().find(|(k, _)| k == "name"))
                    .map(|(_, v)| v.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn scene_page_emits_background_object_shape_and_text_in_order() {
        let scene = Scene {
            view_box: (0.0, 0.0, 960.0, 540.0),
            layers: vec![
                bg_layer(),
                layer(
                    "obj",
                    vec![raster(rectf(100.0, 100.0, 200.0, 100.0), [200, 0, 0, 255])],
                ),
                layer(
                    "card",
                    vec![Item::Shape(rect_shape(
                        rectf(400.0, 100.0, 200.0, 100.0),
                        0.0,
                    ))],
                ),
                layer("title", vec![text("標題", 100.0, 400.0)]),
            ],
        };
        let (deck, report) = build(&scene);
        assert_eq!(report.pages[0].source, PageSource::Nb3);
        assert_eq!(report.pages[0].pictures, 1);
        assert_eq!(report.pages[0].text_boxes, 1);
        let doc = deck.slide(0).unwrap();
        assert!(
            doc.root.path(&["p:sld", "p:cSld", "p:bg"]).is_none(),
            "背景是置底圖片（規格 §6.4），不是投影片背景"
        );
        let kinds = n2p_ooxml::slide::shape_kinds(&doc).unwrap();
        assert_eq!(kinds, ["p:pic", "p:pic", "p:sp", "p:sp"]);
        assert_eq!(
            top_names(&doc),
            [
                "NB3_background",
                "NB3_obj_pic_1",
                "NB3_card_shape_1",
                "NB3_title_text_1"
            ]
        );
    }

    #[test]
    fn xy_scale_independently() {
        let map = SlideMap::new((0.0, 0.0, 1280.0, 720.0), 1376.0, 768.0);
        let (x, y) = map.pt(640.0, 360.0);
        assert!(
            (x - 688.0).abs() < 1e-9 && (y - 384.0).abs() < 1e-9,
            "({x},{y})"
        );
    }

    #[test]
    fn quality_failure_falls_back_to_local_build() {
        let scene = Scene {
            view_box: (0.0, 0.0, 960.0, 540.0),
            layers: vec![layer(
                "card",
                vec![Item::Shape(rect_shape(rectf(0.0, 0.0, 960.0, 540.0), 0.0))],
            )],
        };
        let (_, report) = build(&scene);
        match &report.pages[0].source {
            PageSource::Nb3Fallback(reason) => assert!(reason.contains("NoBackground"), "{reason}"),
            other => panic!("應退回本機：{other:?}"),
        }
    }

    #[test]
    fn non_ascii_layer_ids_are_sanitized() {
        assert_eq!(sanitize_id("層-1 a"), "_-1_a");
        assert_eq!(sanitize_id(&"x".repeat(60)).chars().count(), 40);
        assert_eq!(item_name("層-1 a", "pic", 1), "NB3__-1_a_pic_1");
    }

    #[test]
    fn round_rect_adj_is_clamped() {
        let map = SlideMap::new((0.0, 0.0, 960.0, 540.0), 960.0, 540.0);
        let big =
            vector_from_shape(&rect_shape(rectf(0.0, 0.0, 100.0, 50.0), 40.0), "n", &map).unwrap();
        assert_eq!(
            big.geom,
            Geometry::Preset {
                prst: "roundRect".into(),
                adj: Some(50000)
            }
        );
        let small =
            vector_from_shape(&rect_shape(rectf(0.0, 0.0, 100.0, 50.0), 10.0), "n", &map).unwrap();
        assert_eq!(
            small.geom,
            Geometry::Preset {
                prst: "roundRect".into(),
                adj: Some(20000)
            }
        );
    }

    #[test]
    fn line_shape_has_no_fill_and_custom_geometry() {
        let map = SlideMap::new((0.0, 0.0, 960.0, 540.0), 960.0, 540.0);
        let shape = Shape {
            geom: Geom::Line {
                x1: 10.0,
                y1: 10.0,
                x2: 110.0,
                y2: 10.0,
            },
            fill: Paint::None,
            stroke: Some(n2p_svgscene::Stroke {
                rgb: [1, 2, 3],
                alpha: 1.0,
                width: 2.0,
            }),
            opacity: 1.0,
            effect: None,
        };
        let v = vector_from_shape(&shape, "n", &map).unwrap();
        assert_eq!(v.fill, Fill::None);
        assert!(matches!(v.geom, Geometry::Custom { .. }));
        assert!(v.line.is_some());
    }

    #[test]
    fn gradient_angle_uses_scaled_axes() {
        // sx = 2、sy = 1：場景中的 45° 在投影片上變成 atan2(1, 2)。
        let map = SlideMap::new((0.0, 0.0, 100.0, 100.0), 200.0, 100.0);
        let mut shape = rect_shape(rectf(0.0, 0.0, 100.0, 100.0), 0.0);
        shape.fill = Paint::Linear {
            stops: vec![
                n2p_svgscene::Stop {
                    offset: 0.0,
                    rgb: [0, 0, 0],
                    alpha: 1.0,
                },
                n2p_svgscene::Stop {
                    offset: 1.0,
                    rgb: [255, 255, 255],
                    alpha: 1.0,
                },
            ],
            x1: 0.0,
            y1: 0.0,
            x2: 100.0,
            y2: 100.0,
        };
        let v = vector_from_shape(&shape, "n", &map).unwrap();
        let Fill::Linear { angle_deg, .. } = v.fill else {
            panic!("應為 Linear")
        };
        assert!(
            (angle_deg - 1.0f64.atan2(2.0).to_degrees()).abs() < 1e-9,
            "{angle_deg}"
        );
    }

    #[test]
    fn multi_item_layer_becomes_named_group() {
        let scene = Scene {
            view_box: (0.0, 0.0, 960.0, 540.0),
            layers: vec![
                bg_layer(),
                layer(
                    "grp",
                    vec![
                        raster(rectf(100.0, 100.0, 200.0, 100.0), [0, 200, 0, 255]),
                        Item::Shape(rect_shape(rectf(400.0, 100.0, 200.0, 100.0), 0.0)),
                    ],
                ),
            ],
        };
        let (deck, report) = build(&scene);
        assert_eq!(report.pages[0].source, PageSource::Nb3);
        let doc = deck.slide(0).unwrap();
        assert_eq!(
            n2p_ooxml::slide::shape_kinds(&doc).unwrap(),
            ["p:pic", "p:grpSp"]
        );
        assert_eq!(top_names(&doc), ["NB3_background", "NB3_grp"]);
    }
    const TITLE: &str = "這是一段很長的標題文字內容用來配對";

    /// SVG 只有標題；Vision 另外看到 (100,400)–(164,432) 的「附註」。
    fn vision_only_page(extra: Option<Layer>) -> (Scene, LayoutPage) {
        let mut layers = vec![bg_layer(), layer("title", vec![text(TITLE, 100.0, 100.0)])];
        layers.extend(extra);
        let scene = Scene {
            view_box: (0.0, 0.0, 960.0, 540.0),
            layers,
        };
        let layout = LayoutPage {
            size_pt: (960.0, 540.0),
            blocks: vec![
                crate::nb3::text::tests::block(TITLE, 100, 72, 644, 108),
                crate::nb3::text::tests::block("附註", 100, 400, 164, 432),
            ],
            ..Default::default()
        };
        (scene, layout)
    }

    #[test]
    fn vision_only_text_is_added_on_top() {
        let (scene, layout) = vision_only_page(None);
        let (deck, report) = build_with(&scene, &layout, 960, 540);
        assert_eq!(report.pages[0].source, PageSource::Nb3);
        assert_eq!(report.pages[0].text_boxes, 2);
        let doc = deck.slide(0).unwrap();
        let names = top_names(&doc);
        assert_eq!(
            names.last().map(String::as_str),
            Some("NB3_vision_text_1"),
            "{names:?}"
        );
    }

    #[test]
    fn vision_only_text_on_an_object_falls_back_as_baked() {
        let card = layer(
            "card",
            vec![raster(rectf(80.0, 380.0, 140.0, 80.0), [30, 60, 90, 255])],
        );
        let (scene, layout) = vision_only_page(Some(card));
        let (_, report) = build_with(&scene, &layout, 960, 540);
        match &report.pages[0].source {
            PageSource::Nb3Fallback(reason) => {
                assert!(reason.contains("TextBakedIntoObject"), "{reason}")
            }
            other => panic!("應退回本機：{other:?}"),
        }
    }
    #[test]
    fn shape_effects_convert_to_slide_units() {
        // sx = 2、sy = 1。
        let map = SlideMap::new((0.0, 0.0, 100.0, 100.0), 200.0, 100.0);
        let mut shape = rect_shape(rectf(0.0, 0.0, 10.0, 10.0), 0.0);
        shape.effect = Some(n2p_svgscene::Effect::Shadow {
            dx: 3.0,
            dy: 4.0,
            blur: 2.0,
            rgb: [1, 2, 3],
            alpha: 0.5,
        });
        let v = vector_from_shape(&shape, "n", &map).unwrap();
        let [
            n2p_ooxml::EffectSpec::OuterShadow {
                dist_pt,
                dir_deg,
                blur_pt,
                rgb,
                alpha,
            },
        ] = v.effects[..]
        else {
            panic!("{:?}", v.effects)
        };
        assert!((dist_pt - 6.0f64.hypot(4.0)).abs() < 1e-9, "{dist_pt}");
        assert!(
            (dir_deg - 4.0f64.atan2(6.0).to_degrees()).abs() < 1e-9,
            "{dir_deg}"
        );
        assert!(
            (blur_pt - 6.0).abs() < 1e-9,
            "blur × 2 × 平均縮放：{blur_pt}"
        );
        assert_eq!((rgb, alpha), ([1, 2, 3], 0.5));

        shape.effect = Some(n2p_svgscene::Effect::Glow {
            radius: 4.0,
            rgb: [9, 9, 9],
            alpha: 0.8,
        });
        let v = vector_from_shape(&shape, "n", &map).unwrap();
        assert_eq!(
            v.effects,
            [n2p_ooxml::EffectSpec::Glow {
                radius_pt: 6.0,
                rgb: [9, 9, 9],
                alpha: 0.8
            }]
        );
    }

    #[test]
    fn rotated_text_bounds_cover_the_turned_box() {
        let b = rotated_bounds(Rect::ltrb(0.0, 0.0, 100.0, 20.0), 90.0);
        assert!(
            (b.left_pt - 40.0).abs() < 1e-9 && (b.right_pt - 60.0).abs() < 1e-9,
            "{b:?}"
        );
        assert!(
            (b.top_pt + 40.0).abs() < 1e-9 && (b.bottom_pt - 60.0).abs() < 1e-9,
            "{b:?}"
        );
    }

    #[test]
    fn text_path_label_becomes_rotated_text_box() {
        use n2p_svgscene::PathCmd::{LineTo, MoveTo};
        let mut label = text("沿線", 0.0, 0.0);
        if let Item::Text(t) = &mut label {
            t.on_path = Some(vec![MoveTo(400.0, 100.0), LineTo(400.0, 400.0)]);
            t.anchor = TextAnchor::Middle;
        }
        let scene = Scene {
            view_box: (0.0, 0.0, 960.0, 540.0),
            layers: vec![bg_layer(), layer("label", vec![label])],
        };
        let (deck, report) = build(&scene);
        assert_eq!(report.pages[0].source, PageSource::Nb3);
        let xml =
            String::from_utf8(n2p_ooxml::xml::to_bytes(&deck.slide(0).unwrap()).unwrap()).unwrap();
        assert!(
            xml.contains(r#"<a:xfrm rot="5400000">"#),
            "垂直路徑 → 旋轉 90°"
        );
    }
    #[test]
    fn object_pictures_follow_page_size_resolution() {
        // 影像 1920 px、版面 960 pt：PageSize 時物件圖片縮成每 pt 一個像素。
        let scene = Scene {
            view_box: (0.0, 0.0, 960.0, 540.0),
            layers: vec![
                bg_layer(),
                layer(
                    "obj",
                    vec![raster(rectf(100.0, 100.0, 200.0, 100.0), [200, 0, 0, 255])],
                ),
            ],
        };
        let layout = LayoutPage {
            size_pt: (960.0, 540.0),
            ..Default::default()
        };
        let image = RgbImage::filled(1920, 1080, [250, 250, 250]);
        let input = PageInput {
            layout: &layout,
            image: &image,
            scene: Some(&scene),
        };
        let env = test_env();
        let size_of = |options: &BuildOptions| {
            let plan = plan_scene_page(&input, &scene, &env, options, None).unwrap();
            let PlannedItem::Picture { png, .. } = &plan.layers[0].items[0] else {
                panic!("應為圖片")
            };
            let img = image::load_from_memory(png).unwrap();
            (img.width(), img.height())
        };
        let full = size_of(&BuildOptions {
            background_resolution: crate::BackgroundResolution::FullImage,
            ..Default::default()
        });
        let page = size_of(&BuildOptions::default());
        assert_eq!(full, (408, 208), "alpha 外框 400×200 ＋ 4 px");
        assert_eq!(page, (204, 104));
    }
    fn test_env() -> TextEnv<'static> {
        TextEnv {
            scale: 1.0,
            layout_width_pt: 960.0,
            slide_width_pt: 960.0,
            slide_height_pt: 540.0,
            latin_font: "Calibri",
            east_asian_font: None,
            text_autofit: false,
            text_mode: crate::TextMode::Erase,
        }
    }

    #[test]
    fn faint_alpha_noise_does_not_inflate_objects_or_cover_background() {
        // NB3 圖層常帶 alpha≈2 的全畫面雜訊：物件外框不可因此變成整頁，
        // 整頁背景也不可因此改用 NB3 背景。
        let mut img = image::RgbaImage::from_pixel(96, 54, image::Rgba([10, 10, 10, 2]));
        for y in 20..30 {
            for x in 40..50 {
                img.put_pixel(x, y, image::Rgba([200, 0, 0, 255]));
            }
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let noisy = Item::Raster(Raster {
            mime: "image/png".into(),
            data_b64: n2p_core::b64::encode(&png),
            rect: rectf(0.0, 0.0, 960.0, 540.0),
            clip: None,
            opacity: 1.0,
        });
        let scene = Scene {
            view_box: (0.0, 0.0, 960.0, 540.0),
            layers: vec![bg_layer(), layer("obj", vec![noisy])],
        };
        let layout = LayoutPage {
            size_pt: (960.0, 540.0),
            ..Default::default()
        };
        // 原圖底色與 NB3 背景（250）不同，才看得出背景取自哪裡。
        let image = RgbImage::filled(960, 540, [200, 200, 200]);
        let input = PageInput {
            layout: &layout,
            image: &image,
            scene: Some(&scene),
        };
        let plan =
            plan_scene_page(&input, &scene, &test_env(), &BuildOptions::default(), None).unwrap();
        let PlannedItem::Picture { rect, .. } = &plan.layers[0].items[0] else {
            panic!("應為圖片")
        };
        assert!(
            rect.width_pt() < 200.0 && rect.height_pt() < 200.0,
            "{rect:?}"
        );
        assert_eq!(
            plan.background.pixel(5, 5),
            [200, 200, 200],
            "遠離物件處取原圖"
        );
    }
    #[test]
    fn text_box_writes_each_line_size() {
        let anchored = AnchoredText {
            layer_index: 1,
            item_index: 0,
            lines: vec!["大字".into(), "小字".into()],
            rect: Rect::ltrb(0.0, 0.0, 200.0, 80.0),
            font_size_pt: 40.0,
            line_sizes_pt: vec![40.0, 20.0],
            erase_areas: Vec::new(),
            rgb: [0, 0, 0],
            family: None,
            bold: false,
            align: n2p_ooxml::Align::Left,
            letter_spacing_pt: 0.0,
            rot_deg: 0.0,
            block_lines: None,
            source: TextSource::Matched,
        };
        let tb = text_box_from(&anchored, &test_env(), &[]);
        let xml = String::from_utf8(
            n2p_ooxml::xml::to_bytes(&Document {
                declaration: None,
                root: tb.build(2),
            })
            .unwrap(),
        )
        .unwrap();
        let sizes: Vec<&str> = xml
            .match_indices(r#"sz=""#)
            .map(|(i, _)| &xml[i + 4..i + 8])
            .collect();
        assert!(sizes.contains(&"4000") && sizes.contains(&"2000"), "{xml}");
    }
    /// 原圖底色 200，在 `(x0..x1, y0..y1)` 畫深色直條（模擬字形）。
    fn page_with_strokes(x0: u32, x1: u32, y0: u32, y1: u32) -> RgbImage {
        let mut img = RgbImage::filled(960, 540, [200, 200, 200]);
        for y in y0..y1 {
            for x in x0..x1 {
                if (x - x0) % 8 < 3 {
                    img.set_pixel(x, y, [30, 30, 30]);
                }
            }
        }
        img
    }

    fn near_grey(p: [u8; 3], v: u8) -> bool {
        p.iter().all(|&c| c.abs_diff(v) <= 20)
    }

    #[test]
    fn svg_text_is_erased_from_the_original_not_filled_with_nb3() {
        // NB3 背景是 250；文字區應由原圖（底色 200）修補，而不是換成 NB3 的顏色。
        let (scene, layout) = vision_only_page(None);
        let image = page_with_strokes(104, 640, 78, 102);
        let input = PageInput {
            layout: &layout,
            image: &image,
            scene: Some(&scene),
        };
        let plan =
            plan_scene_page(&input, &scene, &test_env(), &BuildOptions::default(), None).unwrap();
        for x in [105, 109, 300, 630] {
            let p = plan.background.pixel(x, 90);
            assert!(near_grey(p, 200), "({x},90) = {p:?}");
        }
    }

    #[test]
    fn svg_only_text_area_is_erased_by_svg_geometry() {
        let scene = Scene {
            view_box: (0.0, 0.0, 960.0, 540.0),
            layers: vec![bg_layer(), layer("t", vec![text("孤單的字", 300.0, 300.0)])],
        };
        let layout = LayoutPage {
            size_pt: (960.0, 540.0),
            ..Default::default()
        };
        let image = page_with_strokes(302, 426, 278, 300);
        let input = PageInput {
            layout: &layout,
            image: &image,
            scene: Some(&scene),
        };
        let plan =
            plan_scene_page(&input, &scene, &test_env(), &BuildOptions::default(), None).unwrap();
        for x in [303, 350, 424] {
            let p = plan.background.pixel(x, 290);
            assert!(near_grey(p, 200), "({x},290) = {p:?}");
        }
    }

    /// 標題文字（灰底深色筆畫）與一個物件；物件範圍內也有筆畫，代表擦字範圍伸進物件
    ///（例如人物的臉被旁邊文字的擦字範圍蓋到）。原圖物件色 (160,30,30)，NB3 物件色 (200,0,0)，
    /// 兩者差距小於對齊門檻。`object_in_band` 為 false 時，原圖文字帶上下 18 px 內看不到物件
    ///（灰底），代表 NB3 把物件放在原圖沒有它的位置。回傳物件圖片在頁面像素 (352..356, 90) 的顏色。
    fn object_pixels_where_erase_reaches(
        object_above_text: bool,
        object_in_band: bool,
    ) -> Vec<[u8; 4]> {
        let obj = layer(
            "obj",
            vec![raster(rectf(300.0, 0.0, 100.0, 240.0), [200, 0, 0, 255])],
        );
        let title = layer("title", vec![text(TITLE, 100.0, 100.0)]);
        let layers = if object_above_text {
            vec![bg_layer(), title, obj]
        } else {
            vec![bg_layer(), obj, title]
        };
        let scene = Scene {
            view_box: (0.0, 0.0, 960.0, 540.0),
            layers,
        };
        let layout = LayoutPage {
            size_pt: (960.0, 540.0),
            blocks: vec![crate::nb3::text::tests::block(TITLE, 100, 72, 644, 108)],
            ..Default::default()
        };
        let mut image = page_with_strokes(104, 640, 78, 102);
        for y in 0..240 {
            for x in 300..400 {
                let stroke = (78..102).contains(&y) && (x - 104) % 8 < 3;
                let near_band = (60..120).contains(&y);
                if !stroke && (object_in_band || !near_band) {
                    image.set_pixel(x, y, [160, 30, 30]);
                }
            }
        }
        let input = PageInput {
            layout: &layout,
            image: &image,
            scene: Some(&scene),
        };
        let plan =
            plan_scene_page(&input, &scene, &test_env(), &BuildOptions::default(), None).unwrap();
        let l = plan.layers.iter().find(|l| l.id == "obj").expect("obj");
        let PlannedItem::Picture { png, rect, .. } = &l.items[0] else {
            panic!("obj 應為圖片");
        };
        let img = image::load_from_memory(png).unwrap().to_rgba8();
        // 測試頁 960 px 對 960 pt：1 px = 1 pt。
        let (x0, y0) = (rect.left_pt.round() as u32, rect.top_pt.round() as u32);
        (352..357)
            .map(|x| img.get_pixel(x - x0, 90 - y0).0)
            .collect()
    }

    fn is_nb3_red(p: [u8; 4]) -> bool {
        p[0] >= 195 && p[1] <= 5 && p[2] <= 5
    }

    /// 物件在文字之上：擦字範圍落在物件上的像素取 NB3，不取被擦糊的原圖（停止點 C 核准）。
    #[test]
    fn object_above_text_takes_nb3_where_the_erase_reached_it() {
        let px = object_pixels_where_erase_reaches(true, true);
        assert!(px.iter().any(|&p| is_nb3_red(p)), "{px:?}");
    }

    /// 物件在文字之上，但原圖文字帶裡看不到它（NB3 放錯位置）：不改取 NB3，免得蓋住文字。
    #[test]
    fn misplaced_object_above_text_keeps_the_erased_original() {
        let px = object_pixels_where_erase_reaches(true, false);
        assert!(px.iter().all(|&p| !is_nb3_red(p)), "{px:?}");
    }

    /// 物件在文字之下（卡片上的標題）：維持去字後的原圖（停止點 B 決定），不換成 NB3。
    #[test]
    fn object_below_text_keeps_the_erased_original() {
        let px = object_pixels_where_erase_reaches(false, true);
        assert!(px.iter().all(|&p| !is_nb3_red(p)), "{px:?}");
    }

    #[test]
    fn partly_matched_block_adds_only_its_missing_line() {
        // Vision 把兩行併成一個區塊，SVG 只有第一行：補上的 Vision 文字框只放第二行，不重複第一行。
        let scene = Scene {
            view_box: (0.0, 0.0, 960.0, 540.0),
            layers: vec![
                bg_layer(),
                layer("t", vec![text("第一行是很長的標題文字", 100.0, 100.0)]),
            ],
        };
        // 文字涵蓋率 11/13，高於門檻。
        let layout = LayoutPage {
            size_pt: (960.0, 540.0),
            blocks: vec![crate::nb3::text::tests::multi_line_block(&[
                ("第一行是很長的標題文字", 100, 72, 452, 104),
                ("漏字", 100, 120, 164, 152),
            ])],
            ..Default::default()
        };
        let image = RgbImage::filled(960, 540, [200, 200, 200]);
        let input = PageInput {
            layout: &layout,
            image: &image,
            scene: Some(&scene),
        };
        let plan =
            plan_scene_page(&input, &scene, &test_env(), &BuildOptions::default(), None).unwrap();
        let texts: Vec<&str> = plan.vision_texts.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, vec!["漏字"]);
    }

    #[test]
    fn misaligned_object_takes_nb3_pixels() {
        // 原圖在物件位置是灰底：NB3 的紅色方塊沒有對上原圖，應保留 NB3 的紅色。
        let scene = Scene {
            view_box: (0.0, 0.0, 960.0, 540.0),
            layers: vec![
                bg_layer(),
                layer(
                    "obj",
                    vec![raster(rectf(100.0, 100.0, 200.0, 100.0), [200, 0, 0, 255])],
                ),
            ],
        };
        let layout = LayoutPage {
            size_pt: (960.0, 540.0),
            ..Default::default()
        };
        let image = RgbImage::filled(960, 540, [200, 200, 200]);
        let input = PageInput {
            layout: &layout,
            image: &image,
            scene: Some(&scene),
        };
        let plan =
            plan_scene_page(&input, &scene, &test_env(), &BuildOptions::default(), None).unwrap();
        let PlannedItem::Picture { png, .. } = &plan.layers[0].items[0] else {
            panic!("應為圖片")
        };
        let img = image::load_from_memory(png).unwrap().to_rgba8();
        let c = img.get_pixel(img.width() / 2, img.height() / 2).0;
        assert_eq!(c, [200, 0, 0, 255]);
    }
}
