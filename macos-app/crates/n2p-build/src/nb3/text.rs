//! SVG 文字與 Vision 觀測配對：內容與樣式取自 SVG，位置與字級取自 Vision（設計文件 §6.6）。

use n2p_layout::{Block, LayoutPage};
use n2p_ooxml::{Align, Rect};
use n2p_svgscene::{Item, PathCmd, Scene, TextAnchor, TextItem, TextLine};

use crate::fontsize;

/// 文字相似度門檻（`normalized_levenshtein`，正規化後）。
pub(crate) const MIN_SIMILARITY: f64 = 0.6;
/// 相似度 × 位置分數門檻。
pub(crate) const MIN_MATCH_SCORE: f64 = 0.4;
/// 位置分數的距離尺度（頁面對角線的比例）。
pub(crate) const PROXIMITY_SCALE: f64 = 0.1;
/// 本頁沒有任何配對時，SvgOnly 字級的倍率。
pub(crate) const DEFAULT_SIZE_RATIO: f64 = 1.15;
/// 基線到行框頂端、底端（em）。行框中心 = 基線 − 0.35 em。
const ASCENT_EM: f64 = 0.85;
const DESCENT_EM: f64 = 0.15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextSource {
    Matched,
    SvgOnly,
    VisionOnly,
}

/// 一個要輸出的文字框。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AnchoredText {
    /// 原 Scene 位置；VisionOnly 時 `layer_index` 為 `usize::MAX`、`item_index` 為 `layout.blocks` 的索引。
    pub layer_index: usize,
    pub item_index: usize,
    pub lines: Vec<String>,
    /// 投影片座標（pt）。
    pub rect: Rect,
    pub font_size_pt: f64,
    pub rgb: [u8; 3],
    pub family: Option<String>,
    pub bold: bool,
    pub align: Align,
    pub letter_spacing_pt: f64,
    pub rot_deg: f64,
    pub source: TextSource,
}

/// 比對用的正規化：去空白、全形 ASCII 轉半形、轉小寫。
pub(crate) fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// 參與配對與涵蓋率計算的 Vision 文字區塊（`layout.blocks` 索引 + 區塊）。
/// 裝飾判定需要影像，由組裝端處理；這裡只套用 `should_skip`。
pub(crate) fn counted_blocks(layout: &LayoutPage) -> Vec<(usize, &Block)> {
    layout
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| !crate::should_skip(b))
        .collect()
}

/// 區塊的完整文字（`block.text` 為空時串接各行）。
pub(crate) fn block_text(block: &Block) -> String {
    if block.text.trim().is_empty() {
        block
            .lines
            .iter()
            .map(|l| l.text())
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        block.text.clone()
    }
}

struct SvgLine {
    layer: usize,
    item: usize,
    norm: String,
    rect: Rect,
    size_pt: f64,
    /// 沿路徑文字（`textPath`）的旋轉角度；一般文字為 `None`。
    rot_deg: Option<f64>,
}

/// 沿路徑文字的 Vision 字級只在 SVG 估計值的這個倍數範圍內才採用
/// （弧形文字的 Vision 外框是整段弧的外接矩形，字級容易高估）。
const PATH_SIZE_TRUST: (f64, f64) = (0.5, 2.0);

struct VisionLine {
    block: usize,
    norm: String,
    rect: Rect,
}

fn center(r: &Rect) -> (f64, f64) {
    (
        (r.left_pt + r.right_pt) / 2.0,
        (r.top_pt + r.bottom_pt) / 2.0,
    )
}

fn union(a: Rect, b: &Rect) -> Rect {
    Rect::ltrb(
        a.left_pt.min(b.left_pt),
        a.top_pt.min(b.top_pt),
        a.right_pt.max(b.right_pt),
        a.bottom_pt.max(b.bottom_pt),
    )
}

fn line_text(line: &TextLine) -> String {
    line.runs
        .iter()
        .map(|r| r.text.as_str())
        .collect::<String>()
        .trim()
        .to_owned()
}

/// SVG 一行文字的外框（pt）。寬度以全形單位估算。
fn svg_line_rect(
    line: &TextLine,
    anchor: TextAnchor,
    scene: &Scene,
    sx: f64,
    sy: f64,
) -> Option<(Rect, f64)> {
    let first = line.runs.first()?;
    let size = first.size;
    let width: f64 = line
        .runs
        .iter()
        .map(|r| {
            fontsize::full_width_units(&r.text) * r.size
                + r.letter_spacing * r.text.chars().count() as f64
        })
        .sum();
    let x0 = match anchor {
        TextAnchor::Start => line.x,
        TextAnchor::Middle => line.x - width / 2.0,
        TextAnchor::End => line.x - width,
    };
    let (ox, oy, _, _) = scene.view_box;
    let rect = Rect::ltrb(
        (x0 - ox) * sx,
        (line.y - ASCENT_EM * size - oy) * sy,
        (x0 + width - ox) * sx,
        (line.y + DESCENT_EM * size - oy) * sy,
    );
    Some((rect, size * sy))
}

/// 路徑總長的中點與該處切線角（度，投影片 pt 座標）。
fn path_midpoint(cmds: &[PathCmd], scene: &Scene, sx: f64, sy: f64) -> Option<((f64, f64), f64)> {
    let (ox, oy, _, _) = scene.view_box;
    let pt = |x: f64, y: f64| ((x - ox) * sx, (y - oy) * sy);
    let mut segs: Vec<((f64, f64), (f64, f64))> = Vec::new();
    let (mut cur, mut start) = ((0.0, 0.0), (0.0, 0.0));
    for c in cmds {
        match *c {
            PathCmd::MoveTo(x, y) => {
                cur = pt(x, y);
                start = cur;
            }
            PathCmd::LineTo(x, y) => {
                let p = pt(x, y);
                segs.push((cur, p));
                cur = p;
            }
            PathCmd::CubicTo(x1, y1, x2, y2, x, y) => {
                let (p0, p1, p2, p3) = (cur, pt(x1, y1), pt(x2, y2), pt(x, y));
                let mut prev = p0;
                for i in 1..=32 {
                    let t = i as f64 / 32.0;
                    let u = 1.0 - t;
                    let (a, b, c2, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    let p = (
                        a * p0.0 + b * p1.0 + c2 * p2.0 + d * p3.0,
                        a * p0.1 + b * p1.1 + c2 * p2.1 + d * p3.1,
                    );
                    segs.push((prev, p));
                    prev = p;
                }
                cur = p3;
            }
            PathCmd::Close => {
                segs.push((cur, start));
                cur = start;
            }
        }
    }
    let len = |(a, b): &((f64, f64), (f64, f64))| (b.0 - a.0).hypot(b.1 - a.1);
    let total: f64 = segs.iter().map(len).sum();
    if total <= 0.0 {
        return None;
    }
    let mut remaining = total / 2.0;
    for seg in &segs {
        let l = len(seg);
        if l > 0.0 && remaining <= l {
            let (a, b) = *seg;
            let t = remaining / l;
            let mid = (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1));
            return Some((mid, (b.1 - a.1).atan2(b.0 - a.0).to_degrees()));
        }
        remaining -= l;
    }
    None
}

/// 沿路徑文字的文字框：未旋轉時的外框，中心在路徑中點；另回傳字級與旋轉角。
fn path_line_rect(
    line: &TextLine,
    cmds: &[PathCmd],
    scene: &Scene,
    sx: f64,
    sy: f64,
) -> Option<(Rect, f64, f64)> {
    let size = line.runs.first()?.size;
    let width: f64 = line
        .runs
        .iter()
        .map(|r| {
            fontsize::full_width_units(&r.text) * r.size
                + r.letter_spacing * r.text.chars().count() as f64
        })
        .sum();
    let ((cx, cy), rot) = path_midpoint(cmds, scene, sx, sy)?;
    let k = (sx + sy) / 2.0;
    let (hw, hh) = (width * k / 2.0, (ASCENT_EM + DESCENT_EM) * size * k / 2.0);
    Some((
        Rect::ltrb(cx - hw, cy - hh, cx + hw, cy + hh),
        size * k,
        rot,
    ))
}

/// 以中心縮放外框。
fn scale_about_center(r: Rect, k: f64) -> Rect {
    let (cx, cy) = center(&r);
    let (hw, hh) = (r.width_pt() * k / 2.0, r.height_pt() * k / 2.0);
    Rect::ltrb(cx - hw, cy - hh, cx + hw, cy + hh)
}

/// 外框繞中心旋轉 `rot_deg` 後的軸對齊外接矩形。
pub(crate) fn rotated_bounds(r: Rect, rot_deg: f64) -> Rect {
    if rot_deg == 0.0 {
        return r;
    }
    let (s, c) = rot_deg.to_radians().sin_cos();
    let (hw, hh) = (r.width_pt() / 2.0, r.height_pt() / 2.0);
    let (ew, eh) = (hw * c.abs() + hh * s.abs(), hw * s.abs() + hh * c.abs());
    let (cx, cy) = (
        (r.left_pt + r.right_pt) / 2.0,
        (r.top_pt + r.bottom_pt) / 2.0,
    );
    Rect::ltrb(cx - ew, cy - eh, cx + ew, cy + eh)
}

/// 未配對的 Vision 框有這個比例以上落在 SVG 文字框內時，視為同一段文字（Vision 讀錯）。
const ABSORB_OVERLAP: f64 = 0.5;

fn absorbed(r: &Rect, svg_bounds: &[Rect]) -> bool {
    let area = r.width_pt().max(0.0) * r.height_pt().max(0.0);
    area > 0.0
        && svg_bounds.iter().any(|b| {
            let w = (r.right_pt.min(b.right_pt) - r.left_pt.max(b.left_pt)).max(0.0);
            let h = (r.bottom_pt.min(b.bottom_pt) - r.top_pt.max(b.top_pt)).max(0.0);
            w * h / area >= ABSORB_OVERLAP
        })
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    Some(if n.is_multiple_of(2) {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    } else {
        v[n / 2]
    })
}

fn align_of(anchor: TextAnchor) -> Align {
    match anchor {
        TextAnchor::Start => Align::Left,
        TextAnchor::Middle => Align::Center,
        TextAnchor::End => Align::Right,
    }
}

/// 把 Scene 的文字與 Vision 觀測配對，每個 SVG `<text>` 輸出一個文字框，未配對的 Vision 區塊另外輸出。
///
/// - `sx`、`sy`：場景單位 → 投影片 pt（x、y 各自縮放）。
/// - `layout_scale`：Vision（layout）單位 → 投影片 pt，同 `estimate_font_size` 的 `scale`。
pub(crate) fn anchor_texts(
    scene: &Scene,
    layout: &LayoutPage,
    sx: f64,
    sy: f64,
    layout_scale: f64,
) -> Vec<AnchoredText> {
    // SVG 行。
    let mut items: Vec<(usize, usize, &TextItem)> = Vec::new();
    let mut svg_lines: Vec<SvgLine> = Vec::new();
    for (li, layer) in scene.layers.iter().enumerate() {
        for (ii, item) in layer.items.iter().enumerate() {
            let Item::Text(t) = item else { continue };
            items.push((li, ii, t));
            for line in &t.lines {
                let text = line_text(line);
                if text.is_empty() {
                    continue;
                }
                let placed = match &t.on_path {
                    Some(cmds) => path_line_rect(line, cmds, scene, sx, sy)
                        .map(|(rect, size_pt, rot)| (rect, size_pt, Some(rot))),
                    None => svg_line_rect(line, t.anchor, scene, sx, sy)
                        .map(|(rect, size_pt)| (rect, size_pt, None)),
                };
                if let Some((rect, size_pt, rot_deg)) = placed {
                    svg_lines.push(SvgLine {
                        layer: li,
                        item: ii,
                        norm: normalize(&text),
                        rect,
                        size_pt,
                        rot_deg,
                    });
                }
            }
        }
    }

    // Vision 行。
    let blocks = counted_blocks(layout);
    let mut vision_lines: Vec<VisionLine> = Vec::new();
    for &(bi, block) in &blocks {
        let before = vision_lines.len();
        for line in &block.lines {
            let (Some(b), text) = (line.bbox, line.text()) else {
                continue;
            };
            if text.trim().is_empty() {
                continue;
            }
            vision_lines.push(VisionLine {
                block: bi,
                norm: normalize(&text),
                rect: scale_bbox(b, layout_scale),
            });
        }
        if vision_lines.len() == before {
            vision_lines.push(VisionLine {
                block: bi,
                norm: normalize(&block_text(block)),
                rect: scale_bbox(block.bbox, layout_scale),
            });
        }
    }

    // 候選配對與一對一貪婪選取。
    let (_, _, vw, vh) = scene.view_box;
    let diag = ((vw * sx).powi(2) + (vh * sy).powi(2)).sqrt().max(1.0);
    let mut candidates: Vec<(f64, usize, usize)> = Vec::new();
    for (si, s) in svg_lines.iter().enumerate() {
        for (vi, v) in vision_lines.iter().enumerate() {
            let sim = strsim::normalized_levenshtein(&s.norm, &v.norm);
            if sim < MIN_SIMILARITY {
                continue;
            }
            let (a, b) = (center(&s.rect), center(&v.rect));
            let d = ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
            let score = sim * (-d / (PROXIMITY_SCALE * diag)).exp();
            if score >= MIN_MATCH_SCORE {
                candidates.push((score, si, vi));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut svg_match: Vec<Option<usize>> = vec![None; svg_lines.len()];
    let mut vision_taken = vec![false; vision_lines.len()];
    for (_, si, vi) in candidates {
        if svg_match[si].is_none() && !vision_taken[vi] {
            svg_match[si] = Some(vi);
            vision_taken[vi] = true;
        }
    }

    // Vision 區塊字級（pt），以及本頁 Vision／SVG 字級比中位數。
    let block_size = |bi: usize| crate::estimate_font_size(&layout.blocks[bi], layout_scale);
    let ratios: Vec<f64> = svg_lines
        .iter()
        .zip(&svg_match)
        .filter(|(s, _)| s.rot_deg.is_none())
        .filter_map(|(s, m)| {
            m.map(|vi| block_size(vision_lines[vi].block) / s.size_pt.max(f64::EPSILON))
        })
        .collect();
    let page_ratio = median(ratios).unwrap_or(DEFAULT_SIZE_RATIO);

    let mut out = Vec::new();
    for (li, ii, t) in items {
        let mine: Vec<usize> = (0..svg_lines.len())
            .filter(|&k| svg_lines[k].layer == li && svg_lines[k].item == ii)
            .collect();
        let Some(&first_k) = mine.first() else {
            continue;
        };
        if let Some(rot) = svg_lines[first_k].rot_deg {
            // 沿路徑文字：位置與角度取自路徑；Vision 字級在可信範圍內才採用。
            let base = &svg_lines[first_k];
            let svg_size = base.size_pt * page_ratio;
            let vision_size = svg_match[first_k]
                .map(|vi| block_size(vision_lines[vi].block))
                .filter(|v| {
                    (PATH_SIZE_TRUST.0 * svg_size..=PATH_SIZE_TRUST.1 * svg_size).contains(v)
                });
            let font_size_pt = vision_size.unwrap_or(svg_size);
            let run = t.lines.iter().flat_map(|l| l.runs.first()).next();
            out.push(AnchoredText {
                layer_index: li,
                item_index: ii,
                lines: t
                    .lines
                    .iter()
                    .map(line_text)
                    .filter(|l| !l.is_empty())
                    .collect(),
                rect: scale_about_center(base.rect, font_size_pt / base.size_pt.max(f64::EPSILON)),
                font_size_pt,
                rgb: run.map_or([0, 0, 0], |r| r.fill),
                family: run.and_then(|r| r.family.clone()),
                bold: run.is_some_and(|r| r.weight >= 600),
                align: Align::Center,
                letter_spacing_pt: run.map_or(0.0, |r| r.letter_spacing * (sx + sy) / 2.0),
                rot_deg: rot,
                source: if vision_size.is_some() {
                    TextSource::Matched
                } else {
                    TextSource::SvgOnly
                },
            });
            continue;
        }
        let mut rect: Option<Rect> = None;
        let mut matched_sizes = Vec::new();
        for &k in &mine {
            let r = match svg_match[k] {
                Some(vi) => {
                    matched_sizes.push(block_size(vision_lines[vi].block));
                    vision_lines[vi].rect
                }
                None => svg_lines[k].rect,
            };
            rect = Some(match rect {
                Some(acc) => union(acc, &r),
                None => r,
            });
        }
        let source = if matched_sizes.is_empty() {
            TextSource::SvgOnly
        } else {
            TextSource::Matched
        };
        let font_size_pt = median(matched_sizes).unwrap_or(svg_lines[first_k].size_pt * page_ratio);
        let run = t.lines.iter().flat_map(|l| l.runs.first()).next();
        out.push(AnchoredText {
            layer_index: li,
            item_index: ii,
            lines: t
                .lines
                .iter()
                .map(line_text)
                .filter(|l| !l.is_empty())
                .collect(),
            rect: rect.unwrap_or(svg_lines[first_k].rect),
            font_size_pt,
            rgb: run.map_or([0, 0, 0], |r| r.fill),
            family: run.and_then(|r| r.family.clone()),
            bold: run.is_some_and(|r| r.weight >= 600),
            align: align_of(t.anchor),
            letter_spacing_pt: run.map_or(0.0, |r| r.letter_spacing * sx),
            rot_deg: 0.0,
            source,
        });
    }

    // 沒有任何一行被配對的 Vision 區塊；落在 SVG 文字框底下的視為已配對（Vision 讀錯）。
    let svg_bounds: Vec<Rect> = out
        .iter()
        .map(|a| rotated_bounds(a.rect, a.rot_deg))
        .collect();
    for &(bi, block) in &blocks {
        let any_matched = vision_lines
            .iter()
            .zip(&vision_taken)
            .any(|(v, taken)| v.block == bi && *taken);
        if any_matched || absorbed(&scale_bbox(block.bbox, layout_scale), &svg_bounds) {
            continue;
        }
        out.push(AnchoredText {
            layer_index: usize::MAX,
            item_index: bi,
            lines: block_text(block).lines().map(str::to_owned).collect(),
            rect: scale_bbox(block.bbox, layout_scale),
            font_size_pt: block_size(bi),
            rgb: [0, 0, 0],
            family: None,
            bold: false,
            align: Align::Left,
            letter_spacing_pt: 0.0,
            rot_deg: 0.0,
            source: TextSource::VisionOnly,
        });
    }
    out
}

fn scale_bbox(b: n2p_core::BBox, scale: f64) -> Rect {
    Rect::ltrb(
        b.left as f64 * scale,
        b.top as f64 * scale,
        b.right as f64 * scale,
        b.bottom as f64 * scale,
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use n2p_core::BBox;
    use n2p_layout::{Block, BlockKind, LayoutPage};
    use n2p_svgscene::{
        Item, Layer, Raster, RectF, Scene, TextAnchor, TextItem, TextLine, TextRunSpec,
    };

    pub(crate) fn block(text: &str, l: i64, t: i64, r: i64, b: i64) -> Block {
        let mut block = Block::new(BlockKind::Text, BBox::new(l, t, r, b));
        block.text = text.into();
        block.lines = vec![n2p_layout::Line {
            spans: vec![n2p_layout::Span {
                text: Some(text.into()),
                ..Default::default()
            }],
            bbox: Some(BBox::new(l, t, r, b)),
            ..Default::default()
        }];
        block
    }

    pub(crate) fn layout(blocks: Vec<Block>) -> LayoutPage {
        LayoutPage {
            size_pt: (1000.0, 500.0),
            blocks,
            ..Default::default()
        }
    }

    pub(crate) fn text_item(text: &str, x: f64, y: f64, size: f64) -> TextItem {
        TextItem {
            lines: vec![TextLine {
                x,
                y,
                runs: vec![TextRunSpec {
                    text: text.into(),
                    family: Some("Noto Sans TC".into()),
                    weight: 700,
                    size,
                    fill: [1, 2, 3],
                    letter_spacing: 0.0,
                }],
            }],
            anchor: TextAnchor::Start,
            on_path: None,
        }
    }

    pub(crate) fn bg_raster(w: f64, h: f64) -> Raster {
        Raster {
            mime: "image/png".into(),
            data_b64: String::new(),
            rect: RectF {
                x: 0.0,
                y: 0.0,
                w,
                h,
            },
            clip: None,
            opacity: 1.0,
        }
    }

    pub(crate) fn scene(texts: Vec<TextItem>) -> Scene {
        Scene {
            view_box: (0.0, 0.0, 1000.0, 500.0),
            layers: vec![
                Layer {
                    id: "bg".into(),
                    items: vec![Item::Raster(bg_raster(1000.0, 500.0))],
                },
                Layer {
                    id: "t".into(),
                    items: texts.into_iter().map(Item::Text).collect(),
                },
            ],
        }
    }

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    fn rect_eq(r: &Rect, l: f64, t: f64, rr: f64, b: f64) -> bool {
        approx(r.left_pt, l)
            && approx(r.top_pt, t)
            && approx(r.right_pt, rr)
            && approx(r.bottom_pt, b)
    }

    #[test]
    fn matches_by_text_and_position_not_order() {
        // 兩個相同文字、位置不同；Vision 區塊順序與 SVG 相反。
        let s = scene(vec![
            text_item("重點說明", 100.0, 100.0, 40.0),
            text_item("重點說明", 100.0, 300.0, 40.0),
        ]);
        let l = layout(vec![
            block("重點說明", 100, 266, 260, 306),
            block("重點說明", 102, 68, 262, 106),
        ]);
        let out = anchor_texts(&s, &l, 1.0, 1.0, 1.0);
        assert_eq!(out.len(), 2, "{out:#?}");
        assert!(out.iter().all(|a| a.source == TextSource::Matched));
        assert_eq!((out[0].layer_index, out[0].item_index), (1, 0));
        assert!(
            rect_eq(&out[0].rect, 102.0, 68.0, 262.0, 106.0),
            "{:?}",
            out[0].rect
        );
        assert!(
            rect_eq(&out[1].rect, 100.0, 266.0, 260.0, 306.0),
            "{:?}",
            out[1].rect
        );
    }

    #[test]
    fn rejects_match_when_text_differs() {
        let s = scene(vec![text_item("今天天氣很好", 100.0, 100.0, 40.0)]);
        let l = layout(vec![block("完全不同內容", 100, 66, 340, 106)]);
        let out = anchor_texts(&s, &l, 1.0, 1.0, 1.0);
        let sources: Vec<TextSource> = out.iter().map(|a| a.source).collect();
        // 文字不同 → 不配對；Vision 框落在 SVG 文字框內 → 吸收，不另出文字框。
        assert_eq!(sources, [TextSource::SvgOnly]);
    }

    #[test]
    fn matched_rect_comes_from_vision_bbox() {
        // Vision 座標單位 × layout_scale(2.0) = pt。
        let s = scene(vec![text_item("標題文字", 100.0, 100.0, 40.0)]);
        let b = block("標題文字", 55, 35, 135, 55);
        let expected_size = crate::estimate_font_size(&b, 2.0);
        let out = anchor_texts(&s, &layout(vec![b]), 1.0, 1.0, 2.0);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].source, TextSource::Matched);
        assert!(
            rect_eq(&out[0].rect, 110.0, 70.0, 270.0, 110.0),
            "{:?}",
            out[0].rect
        );
        assert!(approx(out[0].font_size_pt, expected_size));
        assert_eq!(out[0].rgb, [1, 2, 3]);
        assert!(out[0].bold);
        assert_eq!(out[0].family.as_deref(), Some("Noto Sans TC"));
        assert_eq!(out[0].lines, ["標題文字"]);
    }

    #[test]
    fn full_width_punctuation_matches_half_width() {
        let s = scene(vec![text_item("目標：提升", 100.0, 100.0, 40.0)]);
        let l = layout(vec![block("目標:提升", 100, 66, 300, 106)]);
        let out = anchor_texts(&s, &l, 1.0, 1.0, 1.0);
        assert_eq!(out.len(), 1, "{out:#?}");
        assert_eq!(out[0].source, TextSource::Matched);
    }

    #[test]
    fn svg_only_size_uses_page_median_ratio() {
        // Vision 字寬 88／96／104 pt、4 個全形字 → 22／24／26 pt；SVG 20 pt → 比值 1.1／1.2／1.3。
        let s = scene(vec![
            text_item("甲乙丙丁", 100.0, 100.0, 20.0),
            text_item("戊己庚辛", 100.0, 200.0, 20.0),
            text_item("壬癸子丑", 100.0, 300.0, 20.0),
            text_item("寅卯辰巳午", 100.0, 450.0, 30.0),
        ]);
        let l = layout(vec![
            block("甲乙丙丁", 100, 80, 188, 102),
            block("戊己庚辛", 100, 180, 196, 204),
            block("壬癸子丑", 100, 280, 204, 306),
        ]);
        let out = anchor_texts(&s, &l, 1.0, 1.0, 1.0);
        assert_eq!(out.len(), 4, "{out:#?}");
        assert_eq!(out[3].source, TextSource::SvgOnly);
        assert!(approx(out[3].font_size_pt, 36.0), "{}", out[3].font_size_pt);
    }

    #[test]
    fn svg_only_size_defaults_to_1_15_without_matches() {
        let out = anchor_texts(
            &scene(vec![text_item("孤單", 100.0, 100.0, 20.0)]),
            &layout(vec![]),
            1.0,
            1.0,
            1.0,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].source, TextSource::SvgOnly);
        assert!(approx(out[0].font_size_pt, 23.0), "{}", out[0].font_size_pt);
    }

    #[test]
    fn middle_anchor_centers_svg_rect_and_scales_x_y_separately() {
        let mut item = text_item("中央", 500.0, 100.0, 40.0);
        item.anchor = TextAnchor::Middle;
        // sx = 2、sy = 0.5：外框 x 以 sx、y 以 sy 換算。
        let out = anchor_texts(&scene(vec![item]), &layout(vec![]), 2.0, 0.5, 1.0);
        assert_eq!(out[0].align, Align::Center);
        assert!(
            rect_eq(&out[0].rect, 920.0, 33.0, 1080.0, 53.0),
            "{:?}",
            out[0].rect
        );
    }
    fn path_item(text: &str, cmds: Vec<n2p_svgscene::PathCmd>) -> TextItem {
        let mut t = text_item(text, 0.0, 0.0, 20.0);
        t.anchor = TextAnchor::Middle;
        t.on_path = Some(cmds);
        t
    }

    #[test]
    fn text_path_label_sits_at_path_midpoint_with_tangent() {
        use n2p_svgscene::PathCmd::{LineTo, MoveTo};
        let s = scene(vec![
            path_item("水平標籤", vec![MoveTo(10.0, 250.0), LineTo(410.0, 250.0)]),
            path_item("垂直標籤", vec![MoveTo(500.0, 50.0), LineTo(500.0, 450.0)]),
        ]);
        let out = anchor_texts(&s, &layout(vec![]), 1.0, 1.0, 1.0);
        assert_eq!(out.len(), 2);
        let c = |r: &Rect| {
            (
                (r.left_pt + r.right_pt) / 2.0,
                (r.top_pt + r.bottom_pt) / 2.0,
            )
        };
        let (h, v) = (&out[0], &out[1]);
        assert!(h.rot_deg.abs() < 1e-9, "{}", h.rot_deg);
        let (x, y) = c(&h.rect);
        assert!(
            (x - 210.0).abs() < 1e-6 && (y - 250.0).abs() < 1e-6,
            "({x},{y})"
        );
        assert!(
            h.rect.width_pt() > h.rect.height_pt(),
            "文字框沿路徑方向較寬"
        );
        assert!((v.rot_deg - 90.0).abs() < 1e-9, "{}", v.rot_deg);
        let (x, y) = c(&v.rect);
        assert!(
            (x - 500.0).abs() < 1e-6 && (y - 250.0).abs() < 1e-6,
            "({x},{y})"
        );
    }
    #[test]
    fn garbled_vision_line_under_svg_text_is_absorbed() {
        // 弧形文字 Vision 常讀錯（例如「春天花開」讀成「春夭花閞」），相似度低於門檻；
        // 但它就在 SVG 文字框底下，不能再補一個 VisionOnly 文字框。
        use n2p_svgscene::PathCmd::{LineTo, MoveTo};
        let s = scene(vec![path_item(
            "春天花開",
            vec![MoveTo(10.0, 250.0), LineTo(410.0, 250.0)],
        )]);
        let l = layout(vec![
            block("春夭花閞", 170, 238, 250, 262),
            block("遠處的字", 600, 400, 700, 430),
        ]);
        let out = anchor_texts(&s, &l, 1.0, 1.0, 1.0);
        let vision_only: Vec<_> = out
            .iter()
            .filter(|a| a.source == TextSource::VisionOnly)
            .collect();
        assert_eq!(vision_only.len(), 1);
        assert_eq!(vision_only[0].lines.join(""), "遠處的字");
        assert_eq!(vision_only[0].layer_index, usize::MAX);
        assert_eq!(
            vision_only[0].item_index, 1,
            "VisionOnly 的 item_index 是區塊索引"
        );
    }
}
