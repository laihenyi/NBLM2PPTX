//! 版面模型 + 頁面影像 → PPTX。
//!
//! 移植自 `ppt_creater.py`（`create_ppt_from_paddle_json` 的主流程）與
//! `ppt_refiner.py` 的背景處理段落。
//!
//! ## 每一頁的組成
//!
//! ```text
//! 1. 建立一頁（從內嵌的空白範本複製，共用同一套 master/layout/theme）
//! 2. 文字區塊 → 文字框（依 bbox 高度推算字級、依 label 決定對齊與留白）
//! 3. 圖片/表格/圖表區塊 → 從頁面影像裁切 → 置底的圖片形狀
//! 4. 擦除已轉成文字框或圖片的區域 → 剩下的影像當投影片背景
//! ```
//!
//! 第 2 步先做、第 3 步置底，因此視覺層序是：背景 < 圖片 < 文字。
//!
//! ## 與 Python 版的刻意差異
//!
//! * **不需要 `clean_ppt`**：自己產生 XML，不會有 Spire 的評估水印。
//! * **背景解析度可選**：Python 版把頁面 PNG 縮到「點數尺寸」（例如 2867×1600
//!   縮成 1376×768）再當背景，等於丟掉一半解析度。這裡預設維持原行為以求等價，
//!   但可以用 [`BackgroundResolution::FullImage`] 保留完整解析度。

mod elements;
pub mod fonts;
pub mod fontsize;
mod nb3;

use n2p_core::{BBox, RgbImage};
use n2p_image::{ContainerBg, ContainerKind, Mask, edge_diversity};
use n2p_layout::{Block, BlockKind, LayoutPage, TextDirection};
use n2p_ooxml::merge;
use n2p_ooxml::{Align, Anchor, AutoFit, Deck, Package, Rect, SlideSize, TextBox};

/// 內嵌的空白簡報範本。
///
/// 由 Spire.Presentation 產生後移除所有形狀與評估水印，只留下 master/layout/theme。
/// 27 KB，含 11 個版面配置。
pub const BLANK_TEMPLATE: &[u8] = include_bytes!("../assets/blank.pptx");

/// 文字框的垂直位移（`delta_y = 2`）。
const TEXT_DELTA_Y_PT: f64 = 2.0;
/// 一般文字的垂直留白。
const V_PADDING_PT: f64 = 5.0;
/// 一般文字的水平留白（Python 版是 `h_padding + h_padding`，各 15）。
const H_PADDING_BODY_PT: f64 = 15.0;
/// 標題的水平留白。
const H_PADDING_TITLE_PT: f64 = 5.0;
/// 最小字級。
const MIN_FONT_SIZE_PT: f64 = 8.0;
/// PowerPoint 單行行距約為 1.2 em。
const LINE_PITCH_RATIO: f64 = 1.2;
/// 文字框排版用的行距倍率（略大於 1.2，含 CJK 字型的額外行高）。
const LINE_SPACING_RATIO: f64 = 1.3;
/// 額外留白（以行數計），吸收字型升降部的差異。
const TEXT_SLACK_LINES: f64 = 0.25;
/// 非中文簡報的預設拉丁字型。
const DEFAULT_LATIN_FONT: &str = "Calibri";
/// 字級上限，避免異常邊界框產生荒謬結果。
const MAX_FONT_SIZE_PT: f64 = 400.0;
/// 使用者沒有指定字型時，代表「自動挑選」。
pub const AUTO_FONT: &str = "auto";

/// 內文是否以中文（全形字）為主。
fn deck_is_cjk_dominant(inputs: &[PageInput<'_>]) -> bool {
    let mut full = 0usize;
    let mut total = 0usize;
    for input in inputs {
        for block in input.layout.text_blocks() {
            for c in block.text.chars().filter(|c| !c.is_whitespace()) {
                total += 1;
                if fontsize::is_full_width(c) {
                    full += 1;
                }
            }
        }
    }
    total > 0 && (full as f64 / total as f64) >= 0.5
}
/// 背景擦除時用的顏色容差（`tolerance=20`）。
const ERASE_TOLERANCE: u8 = 20;
/// 前景圖片向外擴張的像素數（`expand_px=2`）。
const FOREGROUND_EXPAND_PX: i64 = 2;

/// 錯誤型別。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("PPTX 操作失敗：{0}")]
    Ooxml(#[from] n2p_ooxml::Error),

    #[error("影像操作失敗：{0}")]
    Image(String),

    #[error("沒有可用的頁面")]
    NoPages,

    #[error("頁面尺寸不合法：{0}")]
    BadPageSize(String),

    #[error("已取消")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, Error>;

/// 文字與背景的合成方式。
///
/// * [`TextMode::Erase`]：先從背景圖擦掉原稿文字，再把文字框疊上去。
///   需要「像素級正確」的擦除 —— 位置、子彈點、漸層、外框光暈都要對，
///   任何一點沒對上就是可見瑕疵。
/// * [`TextMode::Cover`]：**背景圖完全不動**，每個文字框自帶不透明底色矩形，
///   直接把原稿的文字（連同外框光暈）蓋掉。圖示、裝飾因此不可能被破壞。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextMode {
    /// 覆蓋式：背景不動，文字框自帶底色把原稿文字蓋掉。
    ///
    /// 實測**不比擦除式好**：覆蓋矩形必須比原稿文字大才蓋得住，於是又會壓到
    /// 旁邊的圖示；底色是單一顏色，遇到漸層就看得出來。保留為可選項。
    Cover,
    /// 擦除式（預設）：先擦背景再疊文字。
    #[default]
    Erase,
    /// 疊加式：**背景完全不動**，文字設為全透明。
    ///
    /// 視覺上等於原稿（逐像素相同），文字框仍可選取、可編輯 —— 改動它
    /// （或改顏色）就會顯示出來。這是「文字帶大片光暈、壓在照片上」這類
    /// 無法可靠擦除的頁面的正解（例如 CH7 的深色攝影背景簡報）。
    Overlay,
}

/// 背景擦除的方式。
///
/// Python 版是「把區塊填成邊緣主色」（[`EraseMode::Flat`]）：背景是純色時看不出來，
/// 但遇到漸層或跨越兩種顏色（例如文字壓在藍色圓角框上）就會留下明顯方塊。
///
/// [`EraseMode::Inpaint`] 改用 `n2p-image` 的修補引擎，從四周既有像素插值，
/// 對插圖型簡報明顯較好。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EraseMode {
    /// 填單一顏色。與 Python 版等價。
    Flat,
    /// 從四周插值。
    Inpaint,
    /// 只修補文字筆畫（預設）。子彈點、光暈、圖示因為不是文字色，
    /// 完全不會被動到 —— 不需要任何幾何啟發式。
    #[default]
    StrokeMask,
    /// 用 LaMa 模型重建筆畫（與筆畫周圍的光暈）底下的紋理。
    /// 木紋、照片、漸層光束都能補得合理；代價是要載入 199 MiB 的模型。
    Lama,
}

/// 背景圖的解析度策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackgroundResolution {
    /// 縮到頁面點數尺寸。與 Python 版等價，但會丟失解析度。
    #[default]
    PageSize,
    /// 保留原始點陣化解析度（檔案較大，但背景更清晰）。
    FullImage,
}

/// 產生選項。
#[derive(Debug, Clone)]
pub struct BuildOptions {
    pub font_name: String,
    /// 東亞字型。`None` 時依內文是否以中文為主自動選擇。
    pub east_asian_font_name: Option<String>,
    /// 是否把頁面調整成 16:9。
    pub widescreen: bool,
    /// 是否在背景圖上擦除已轉成文字/圖片的區域。
    pub erase_background_regions: bool,
    /// 擦除方式（僅 `TextMode::Erase` 時有效）。
    pub erase_mode: EraseMode,
    /// 文字與背景的合成方式。
    pub text_mode: TextMode,
    pub background_resolution: BackgroundResolution,
    /// 文字框是否寫入 `<a:normAutofit/>`。
    ///
    /// Python 版（經 Spire）不會寫，因此溢出時文字會超出框外；開啟可修好這件事。
    pub text_autofit: bool,
    /// 把平坦底色背景上的獨立物件切成可移動的圖片（僅 `TextMode::Erase` 有效）。
    pub extract_objects: bool,
    /// 在 `extract_objects` 開啟時，把扁平圖示與色塊物件向量化為 `<asvg:svgBlip>`。
    pub vectorize_objects: bool,
    /// 自動偵測並重建乾淨的原生 UI 卡片（`<p:grpSp>`，物件模式）與原生表格（`<a:tbl>`）。
    pub extract_containers: bool,
    /// `BackgroundResolution::FullImage` 下，若無損 PNG > 700KB 且 92% JPEG 小於 PNG 一半，
    /// 改以 JPEG 內嵌背景圖，顯著縮小攝影類簡報體積。
    pub smart_jpeg_background: bool,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            font_name: AUTO_FONT.to_owned(),
            east_asian_font_name: None,
            widescreen: false,
            erase_background_regions: true,
            erase_mode: EraseMode::default(),
            text_mode: TextMode::default(),
            background_resolution: BackgroundResolution::PageSize,
            text_autofit: false,
            extract_objects: false,
            vectorize_objects: true,
            extract_containers: true,
            smart_jpeg_background: true,
        }
    }
}

/// 一頁 NB3 場景的來源。組到這一頁時才呼叫 `load`，組完即釋放場景。
pub trait SceneSource: Sync {
    fn load(&self) -> std::result::Result<n2p_svgscene::Scene, String>;
}

/// 回傳複本（給測試與小型呼叫端）。
impl SceneSource for n2p_svgscene::Scene {
    fn load(&self) -> std::result::Result<n2p_svgscene::Scene, String> {
        Ok(self.clone())
    }
}

/// 一頁的輸入。
pub struct PageInput<'a> {
    pub layout: &'a LayoutPage,
    /// 已去水印（或未去水印）的頁面影像，像素座標。
    pub image: &'a RgbImage,
    /// NB3 圖層場景。有值時改用場景組頁，品質檢查不過或載入失敗再退回本機流程。
    pub scene: Option<&'a dyn SceneSource>,
}

/// 這一頁用哪條流程產生。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PageSource {
    /// 本機流程（Vision＋LaMa＋SAM）。
    #[default]
    Local,
    /// NB3 圖層場景。
    Nb3,
    /// 有 NB3 場景但退回本機流程；內容是原因。
    Nb3Fallback(String),
}

/// 單頁建置的統計，方便診斷「為什麼某頁沒有文字」。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageReport {
    pub text_boxes: usize,
    pub skipped_text: usize,
    pub pictures: usize,
    pub source: PageSource,
}

/// 整體建置結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildReport {
    pub pages: Vec<PageReport>,
    pub slide_size: SlideSize,
}

impl Default for BuildReport {
    fn default() -> Self {
        Self {
            pages: Vec::new(),
            slide_size: SlideSize::Screen4x3,
        }
    }
}

/// 自訂整頁複雜區域修補回呼（例如選配 Gemini 遮罩合成式生成修補）。
pub type CustomInpaintHook<'a, 'b> = &'a mut (dyn FnMut(&mut RgbImage, &Mask) -> Result<()> + 'b);

/// 依版面與影像產生整份簡報。
pub fn build_deck(inputs: &[PageInput<'_>], options: &BuildOptions) -> Result<(Deck, BuildReport)> {
    build_deck_with_progress(inputs, options, &mut |_| true)
}

/// 同 [`build_deck`]，每開始一頁前回報頁序（0 起算）。回呼回傳 `false` 時中止，
/// 回傳 [`Error::Cancelled`]。
pub fn build_deck_with_progress(
    inputs: &[PageInput<'_>],
    options: &BuildOptions,
    progress: &mut dyn FnMut(usize) -> bool,
) -> Result<(Deck, BuildReport)> {
    build_deck_with_hooks(inputs, options, progress, None)
}

/// 同 [`build_deck_with_progress`]，另支援傳入自訂複雜背景修補回呼（如 Gemini 雲端修補）。
pub fn build_deck_with_hooks(
    inputs: &[PageInput<'_>],
    options: &BuildOptions,
    progress: &mut dyn FnMut(usize) -> bool,
    mut custom_inpaint: Option<CustomInpaintHook<'_, '_>>,
) -> Result<(Deck, BuildReport)> {
    if inputs.is_empty() {
        return Err(Error::NoPages);
    }

    // 空白範本：只留一頁，其餘頁面靠附加複製。
    let template = Deck::from_package(Package::from_bytes(BLANK_TEMPLATE).map_err(Error::Ooxml)?)
        .map_err(Error::Ooxml)?;
    let mut deck = template.clone();
    deck.keep_only_slide(0).map_err(Error::Ooxml)?;

    let first = &inputs[0];
    let slide_size = SlideSize::from_ratio(first.layout.size_pt.0, first.layout.size_pt.1);
    deck.set_slide_size(slide_size).map_err(Error::Ooxml)?;

    // CJK 字元用的是 `<a:ea>` 而不是 `<a:latin>`。不指定就會落到主題字型，
    // 字高與原稿差約一成。以內文是否以中文為主來決定預設值。
    //
    // 寫死字型名很危險：沒安裝時 PowerPoint 會靜默落到主題字型，等於沒設定。
    // 因此改成偵測系統實際裝了什麼，挑第一個可用的候選。
    let cjk = deck_is_cjk_dominant(inputs);
    let picked = cjk.then(fonts::pick_east_asian).flatten();
    let east_asian = options
        .east_asian_font_name
        .clone()
        .or_else(|| picked.map(str::to_owned));

    // 中文簡報若沒指定拉丁字型，也用同一個字型 —— Noto Sans CJK 含完整拉丁字形，
    // 整份簡報只用一個字型最接近原稿。
    let latin = if options.font_name == AUTO_FONT {
        picked.unwrap_or(DEFAULT_LATIN_FONT).to_owned()
    } else {
        options.font_name.clone()
    };

    let mut report = BuildReport {
        pages: Vec::with_capacity(inputs.len()),
        slide_size,
    };

    for (index, input) in inputs.iter().enumerate() {
        if !progress(index) {
            return Err(Error::Cancelled);
        }
        if index > 0 {
            merge::append_slide(&mut deck, &template, 0).map_err(Error::Ooxml)?;
        }
        // 組到這一頁才載入場景，這一頁組完即釋放
        let page_report = match input.scene.map(SceneSource::load) {
            Some(Ok(scene)) => nb3::build_scene_page(
                &mut deck,
                index,
                input,
                &scene,
                &slide_size,
                options,
                east_asian.as_deref(),
                &latin,
                custom_inpaint.as_deref_mut(),
            )?,
            Some(Err(reason)) => PageReport {
                source: PageSource::Nb3Fallback(reason),
                ..build_page(
                    &mut deck,
                    index,
                    input,
                    &slide_size,
                    options,
                    east_asian.as_deref(),
                    &latin,
                    custom_inpaint.as_deref_mut(),
                )?
            },
            None => build_page(
                &mut deck,
                index,
                input,
                &slide_size,
                options,
                east_asian.as_deref(),
                &latin,
                custom_inpaint.as_deref_mut(),
            )?,
        };
        report.pages.push(page_report);
    }

    deck.sync_app_properties().map_err(Error::Ooxml)?;
    Ok((deck, report))
}

#[allow(clippy::too_many_arguments)]
fn build_page(
    deck: &mut Deck,
    index: usize,
    input: &PageInput<'_>,
    slide_size: &SlideSize,
    options: &BuildOptions,
    east_asian_font: Option<&str>,
    latin_font: &str,
    custom_inpaint: Option<CustomInpaintHook<'_, '_>>,
) -> Result<PageReport> {
    let layout = input.layout;
    let (slide_cx, slide_cy) = slide_size.emu();
    let slide_width_pt = slide_cx as f64 / 12_700.0;
    let slide_height_pt = slide_cy as f64 / 12_700.0;

    if layout.size_pt.0 <= 0.0 || layout.size_pt.1 <= 0.0 {
        return Err(Error::BadPageSize(format!("{:?}", layout.size_pt)));
    }
    let scale = slide_width_pt / layout.size_pt.0;
    let image_scale = input.image.width as f64 / layout.size_pt.0;
    let px_to_slide = scale / image_scale.max(f64::EPSILON);

    let mut report = PageReport::default();
    let mut erase_regions: Vec<EraseRegion> = Vec::new();

    let text_blocks: Vec<&Block> = layout.text_blocks().collect();
    let mut consumed = vec![false; text_blocks.len()];

    let env = TextEnv {
        scale,
        layout_width_pt: layout.size_pt.0,
        slide_width_pt,
        slide_height_pt,
        latin_font,
        east_asian_font,
        text_autofit: options.text_autofit,
        text_mode: options.text_mode,
    };

    // ── 1A. 原生表格（layout.tables 與影像正交格線偵測）────────────────────────
    let mut emitted_table_bboxes: Vec<BBox> = Vec::new();
    if options.text_mode != TextMode::Overlay {
        for (tbl_idx, tbl) in layout.tables.iter().enumerate() {
            let shape =
                elements::table_shape_from_layout(tbl, tbl_idx, scale, latin_font, east_asian_font);
            deck.push_table(index, &shape).map_err(Error::Ooxml)?;
            emitted_table_bboxes.push(tbl.bbox);
            for (idx, block) in text_blocks.iter().enumerate() {
                if consumed[idx] {
                    continue;
                }
                let cx = (block.bbox.left + block.bbox.right) / 2;
                let cy = (block.bbox.top + block.bbox.bottom) / 2;
                if cx >= tbl.bbox.left - 4
                    && cx <= tbl.bbox.right + 4
                    && cy >= tbl.bbox.top - 4
                    && cy <= tbl.bbox.bottom + 4
                {
                    consumed[idx] = true;
                }
            }
            if options.text_mode == TextMode::Erase {
                let tbl_px = tbl
                    .bbox
                    .scale(image_scale)
                    .clamp(input.image.width as i64, input.image.height as i64);
                erase_regions.push(EraseRegion {
                    region: tbl.bbox,
                    mask: Mask::from_bbox(input.image.width, input.image.height, tbl_px),
                    highlight_mask: None,
                    expand_px: 2,
                    container_bg: elements::sample_box_outer_bg(input.image, tbl_px),
                    stroke_color: [0, 0, 0],
                    full_box_erase: true,
                });
            }
        }

        if options.extract_containers {
            let detected_grids = n2p_image::detect_grid_tables(input.image);
            for grid in detected_grids {
                let grid_layout_bbox = BBox::new(
                    (grid.bbox.left as f64 / image_scale).floor() as i64,
                    (grid.bbox.top as f64 / image_scale).floor() as i64,
                    (grid.bbox.right as f64 / image_scale).ceil() as i64,
                    (grid.bbox.bottom as f64 / image_scale).ceil() as i64,
                );
                if emitted_table_bboxes
                    .iter()
                    .any(|b| b.iou(&grid_layout_bbox) > 0.3)
                {
                    continue;
                }
                if let Some((shape, layout_bbox, matched)) = elements::table_shape_from_grid(
                    input.image,
                    &grid,
                    emitted_table_bboxes.len(),
                    &text_blocks,
                    &consumed,
                    image_scale,
                    scale,
                    latin_font,
                    east_asian_font,
                ) {
                    deck.push_table(index, &shape).map_err(Error::Ooxml)?;
                    elements::push_table_header_icons(
                        deck,
                        index,
                        input.image,
                        &grid,
                        &text_blocks,
                        &matched,
                        image_scale,
                        px_to_slide,
                        options.vectorize_objects,
                        emitted_table_bboxes.len(),
                    )?;
                    emitted_table_bboxes.push(layout_bbox);
                    for idx in matched {
                        consumed[idx] = true;
                    }
                    if options.text_mode == TextMode::Erase {
                        erase_regions.push(EraseRegion {
                            region: layout_bbox,
                            mask: Mask::from_bbox(input.image.width, input.image.height, grid.bbox),
                            highlight_mask: None,
                            expand_px: 2,
                            container_bg: elements::sample_box_outer_bg(input.image, grid.bbox),
                            stroke_color: grid.line_color,
                            full_box_erase: true,
                        });
                    }
                }
            }
        }
    }

    // ── 1B. 原生 UI 帶框卡片群組（物件模式 + extract_containers）──────────────
    if options.extract_objects
        && options.extract_containers
        && options.text_mode == TextMode::Erase
        && options.erase_background_regions
    {
        let mut active_indices = Vec::new();
        let mut text_bboxes_px = Vec::new();
        for (idx, block) in text_blocks.iter().enumerate() {
            if consumed[idx] || should_skip(block) {
                continue;
            }
            active_indices.push(idx);
            text_bboxes_px.push(
                block
                    .bbox
                    .scale(image_scale)
                    .clamp(input.image.width as i64, input.image.height as i64),
            );
        }

        let containers = n2p_image::detect_ui_containers(input.image, &text_bboxes_px);
        let mut card_count = 0usize;
        for card in containers
            .into_iter()
            .filter(|c| c.kind == ContainerKind::BorderedCard)
        {
            let card_layout_bbox = BBox::new(
                (card.bbox.left as f64 / image_scale).floor() as i64,
                (card.bbox.top as f64 / image_scale).floor() as i64,
                (card.bbox.right as f64 / image_scale).ceil() as i64,
                (card.bbox.bottom as f64 / image_scale).ceil() as i64,
            );
            // 絕不與已建置的原生表格重疊（避免把表格儲存格再包成重複卡片群組）
            let overlaps_table = emitted_table_bboxes.iter().any(|tbl| {
                if tbl.iou(&card_layout_bbox) > 0.05 {
                    return true;
                }
                let ix0 = tbl.left.max(card_layout_bbox.left);
                let iy0 = tbl.top.max(card_layout_bbox.top);
                let ix1 = tbl.right.min(card_layout_bbox.right);
                let iy1 = tbl.bottom.min(card_layout_bbox.bottom);
                if ix1 > ix0 && iy1 > iy0 {
                    let inter = ((ix1 - ix0) * (iy1 - iy0)) as f64;
                    let card_area =
                        (card_layout_bbox.width().max(1) * card_layout_bbox.height().max(1)) as f64;
                    inter / card_area > 0.15
                } else {
                    false
                }
            });
            if overlaps_table {
                continue;
            }

            let mut card_text_boxes = Vec::new();
            let mut card_text_px = Vec::new();
            let mut card_consumed_indices = Vec::new();

            for &local_idx in &card.text_indices {
                let Some(&block_idx) = active_indices.get(local_idx) else {
                    continue;
                };
                if consumed[block_idx] {
                    continue;
                }
                let block = text_blocks[block_idx];
                if let Some((tb, _)) =
                    build_text_box_and_erase(input.image, block, image_scale, &env)
                {
                    card_text_boxes.push(tb);
                    card_text_px.push(text_bboxes_px[local_idx]);
                    card_consumed_indices.push(block_idx);
                }
            }

            if card_text_boxes.is_empty() {
                continue;
            }

            let icons = elements::extract_card_interior_icons(
                deck,
                index,
                input.image,
                &card,
                &card_text_px,
                px_to_slide,
                options.vectorize_objects,
                card_count,
            )?;
            let group =
                elements::build_card_group(&card, card_count, px_to_slide, icons, card_text_boxes);
            deck.push_group(index, &group).map_err(Error::Ooxml)?;
            card_count += 1;

            for block_idx in card_consumed_indices {
                consumed[block_idx] = true;
                report.text_boxes += 1;
            }

            erase_regions.push(EraseRegion {
                region: card_layout_bbox,
                mask: Mask::from_bbox(input.image.width, input.image.height, card.bbox),
                highlight_mask: None,
                expand_px: 2,
                container_bg: elements::sample_box_outer_bg(input.image, card.bbox),
                stroke_color: card.stroke_rgb.unwrap_or([0, 0, 0]),
                full_box_erase: true,
            });
        }
    }

    // ── 1C. 其餘獨立文字框 ─────────────────────────────────────────────────
    //
    // 同時記下「真的轉成文字框」的區塊與其擦除範圍。背景擦除只處理這些 ——
    // 沒轉成文字框的區塊（例如只有一個 `◎` 的子彈點）必須留在背景上，
    // 擦掉就等於把原稿的圖示刪了。
    for (idx, block) in text_blocks.iter().enumerate() {
        if consumed[idx] {
            continue;
        }
        let Some((text_box, block_erases)) =
            build_text_box_and_erase(input.image, block, image_scale, &env)
        else {
            report.skipped_text += 1;
            continue;
        };
        deck.push_text_box(index, &text_box).map_err(Error::Ooxml)?;
        report.text_boxes += 1;

        if options.text_mode != TextMode::Overlay {
            erase_regions.extend(block_erases);
        }
    }

    // ── 2. 前景圖片（裁切後置底）───────────────────────────────────────────
    for block in layout.foreground_blocks() {
        let expanded = expand_bbox(block.bbox, FOREGROUND_EXPAND_PX)
            .clamp(input.image.width as i64, input.image.height as i64);
        if expanded.is_empty() {
            continue;
        }
        let crop = input.image.crop(expanded);
        let png = crop.to_png().map_err(|e| Error::Image(e.to_string()))?;
        let rect = ppt_rect(block.bbox, scale);
        deck.insert_picture_at_bottom(index, png, "png", rect, "fg")
            .map_err(Error::Ooxml)?;
        report.pictures += 1;
    }

    // ── 3. 背景 ────────────────────────────────────────────────────────────
    let (background, bg_ext, objects) =
        prepare_background(input, options, &erase_regions, custom_inpaint)?;
    deck.set_background_picture(index, background, bg_ext)
        .map_err(Error::Ooxml)?;
    // 物件置底（在文字之下、背景之上）。
    for (number, object) in objects.into_iter().enumerate() {
        let rect = Rect::ltrb(
            object.layout_ltrb[0] * scale,
            object.layout_ltrb[1] * scale,
            object.layout_ltrb[2] * scale,
            object.layout_ltrb[3] * scale,
        );
        let name = format!("object-{}", number + 1);
        if let Some(svg) = object.svg {
            deck.insert_svg_picture_at_bottom(index, object.png, svg, rect, &name)
                .map_err(Error::Ooxml)?;
        } else {
            deck.insert_picture_at_bottom(index, object.png, "png", rect, &name)
                .map_err(Error::Ooxml)?;
        }
        report.pictures += 1;
    }

    Ok(report)
}

/// 分析單一文字區塊並建構可編輯 `TextBox` 與對應的 `EraseRegion` 清單。
fn build_text_box_and_erase(
    image: &RgbImage,
    block: &Block,
    image_scale: f64,
    env: &TextEnv<'_>,
) -> Option<(TextBox, Vec<EraseRegion>)> {
    if should_skip(block) {
        return None;
    }

    let is_vertical = block.direction == TextDirection::VerticalEa;
    let has_structured_bullets = block.lines.iter().any(|l| l.bullet.is_some());

    // 非直排、非結構化條列時，用幾何投影排除左側裝飾小圖示（保留於背景）；
    // 結構化條列（`<a:buChar>`）則保留原 `block.bbox` 連同原稿黑點一起擦除。
    let text_region = if is_vertical || has_structured_bullets {
        block.bbox
    } else {
        trim_block_icon(image, block.bbox, image_scale, &block.text)
    };

    // 短小的非中文區塊若壓在圖形上，通常是 Vision 把裝飾讀成文字
    if !is_vertical && is_decoration_block(image, text_region, image_scale, &block.text) {
        return None;
    }

    let font_size_pt = estimate_font_size(block, env.scale);
    let em_px = font_size_pt / env.scale.max(f64::EPSILON) * image_scale;
    let region_px = text_region
        .scale(image_scale)
        .clamp(image.width as i64, image.height as i64);

    let analysis = n2p_image::textmask::analyze_with_line_height(image, region_px, em_px);
    let container_bg = n2p_image::sample_local_container_bg(image, region_px, &analysis.mask);

    let rich = elements::analyze_rich_block(
        image,
        block,
        text_region,
        &analysis.mask,
        analysis.color,
        analysis.is_bold,
        em_px,
        font_size_pt,
        image_scale,
        env.text_mode == TextMode::Overlay,
        BULLET_CHARS,
    );

    let text_color = if rich.use_rich {
        rich.dominant_color
    } else {
        analysis.color
    };
    let mut text_box = text_box_for(block, text_region, env, text_color, rich.has_bullets)?;
    text_box = text_box.bold(if rich.use_rich {
        rich.is_bold
    } else {
        analysis.is_bold
    });
    if rich.use_rich && !rich.paragraphs.is_empty() {
        text_box = text_box.rich_paragraphs(rich.paragraphs);
    }

    let text_box = if env.text_mode == TextMode::Overlay {
        text_box.text_alpha(0)
    } else if env.text_mode == TextMode::Cover {
        let pad_px =
            (text_box.font_size_pt / env.scale.max(f64::EPSILON) * image_scale * 0.35) as i64 + 3;
        let fill = background_color(image, region_px, pad_px);
        text_box.fill(fill)
    } else {
        text_box
    };

    let erases = if env.text_mode == TextMode::Overlay {
        Vec::new()
    } else {
        // 若多行水平區塊橫跨明暗反差極大的不同底色帶（例如亮銀色標題條＋深黑底內文），
        // 整塊單次 Otsu 會把亮色條誤認成筆畫抹黑；改為逐行各自分析並以該行局部底色修補。
        let line_boxes: Vec<BBox> = if !is_vertical && block.lines.len() >= 2 {
            block
                .lines
                .iter()
                .filter_map(|l| (!l.text().trim().is_empty()).then_some(l.bbox?))
                .collect()
        } else {
            Vec::new()
        };
        let mut per_line_erases: Option<Vec<EraseRegion>> = None;
        if line_boxes.len() >= 2 {
            let mut min_luma = f64::INFINITY;
            let mut max_luma = f64::NEG_INFINITY;
            let mut line_data = Vec::with_capacity(line_boxes.len());
            for lb in &line_boxes {
                let lb_px = lb
                    .scale(image_scale)
                    .clamp(image.width as i64, image.height as i64);
                if lb_px.is_empty() {
                    continue;
                }
                let la = n2p_image::textmask::analyze_with_line_height(image, lb_px, em_px);
                let lbg = n2p_image::sample_local_container_bg(image, lb_px, &la.mask);
                let luma = 0.299 * lbg.color[0] as f64
                    + 0.587 * lbg.color[1] as f64
                    + 0.114 * lbg.color[2] as f64;
                min_luma = min_luma.min(luma);
                max_luma = max_luma.max(luma);
                line_data.push((*lb, lb_px, la, lbg));
            }
            if max_luma - min_luma > 65.0 && line_data.len() >= 2 {
                let mut out = Vec::with_capacity(line_data.len());
                for (lb, lb_px, la, lbg) in line_data {
                    out.push(EraseRegion {
                        region: lb,
                        mask: la.mask,
                        highlight_mask: None,
                        expand_px: mask_expand_px(image, lb_px, em_px, la.color, lbg.mad),
                        container_bg: lbg,
                        stroke_color: la.color,
                        full_box_erase: false,
                    });
                }
                per_line_erases = Some(out);
            }
        }
        if let Some(lines) = per_line_erases {
            lines
        } else {
            vec![EraseRegion {
                region: text_region,
                mask: analysis.mask,
                highlight_mask: rich.highlight_mask,
                expand_px: mask_expand_px(image, region_px, em_px, text_color, container_bg.mad),
                container_bg,
                stroke_color: text_color,
                full_box_erase: false,
            }]
        }
    };

    Some((text_box, erases))
}

/// 產生文字框所需的環境資訊（避免參數列過長）。
struct TextEnv<'a> {
    scale: f64,
    layout_width_pt: f64,
    slide_width_pt: f64,
    slide_height_pt: f64,
    latin_font: &'a str,
    east_asian_font: Option<&'a str>,
    text_autofit: bool,
    text_mode: TextMode,
}

fn text_box_for(
    block: &Block,
    region: BBox,
    env: &TextEnv<'_>,
    text_color: [u8; 3],
    has_structured_bullets: bool,
) -> Option<TextBox> {
    let TextEnv {
        scale,
        layout_width_pt,
        slide_width_pt,
        slide_height_pt,
        latin_font,
        east_asian_font,
        text_autofit,
        text_mode,
    } = *env;
    if should_skip(block) {
        return None;
    }

    let bx1 = region.left as f64;
    let by1 = region.top as f64;
    let bx2 = region.right as f64;
    let by2 = region.bottom as f64;

    let font_size_pt = estimate_font_size(block, scale);
    let left = bx1 * scale;
    let top = by1 * scale + TEXT_DELTA_Y_PT;
    let right = bx2 * scale;
    let bottom = by2 * scale + TEXT_DELTA_Y_PT;

    let box_width_pt = right - left;
    let box_height_pt = bottom - top;
    if box_width_pt <= 0.0 || box_height_pt <= 0.0 {
        return None;
    }

    // 東亞直排（`vert="eaVert"`）：上下多留 `0.4 * font_size_pt` 防止 PowerPoint 截斷「／！」。
    if block.direction == TextDirection::VerticalEa {
        let col_count = block.lines.len().max(1) as f64;
        let max_col_units = block
            .lines
            .iter()
            .map(|l| fontsize::full_width_units(&l.text()))
            .fold(0.0_f64, f64::max)
            .max(fontsize::full_width_units(&block.text) / col_count);
        let needed_height_pt = (max_col_units * font_size_pt).max(box_height_pt);
        let needed_width_pt =
            ((col_count * LINE_SPACING_RATIO + TEXT_SLACK_LINES) * font_size_pt).max(box_width_pt);
        let v_pad = (font_size_pt * 0.4).max(V_PADDING_PT);
        let h_pad = H_PADDING_TITLE_PT;
        let cx = (left + right) / 2.0;
        let cy = (top + bottom) / 2.0;
        let rect = Rect::ltrb(
            (cx - needed_width_pt / 2.0 - h_pad).max(0.0),
            (cy - needed_height_pt / 2.0 - v_pad).max(0.0),
            (cx + needed_width_pt / 2.0 + h_pad).min(slide_width_pt),
            (cy + needed_height_pt / 2.0 + v_pad).min(slide_height_pt),
        );
        if rect.width_pt() <= 0.0 || rect.height_pt() <= 0.0 {
            return None;
        }
        let mut text_box = TextBox::new(
            format!("Block_{}", block.kind.label()),
            block.text.clone(),
            rect,
        )
        .font(latin_font, font_size_pt)
        .color(text_color)
        .align(Align::Center)
        .vertical(true)
        .wrap(n2p_ooxml::Wrap::None);
        text_box.anchor = Anchor::Middle;
        if let Some(ea) = east_asian_font {
            text_box = text_box.east_asian_font(ea);
        }
        if text_autofit {
            text_box = text_box.autofit(AutoFit::Normal);
        }
        return Some(text_box);
    }

    let is_title = block.kind == BlockKind::ParagraphTitle;
    let (alignment, h_padding) = if is_title {
        let explicit = explicit_block_align(block);
        (explicit.unwrap_or(Align::Left), H_PADDING_TITLE_PT)
    } else if has_structured_bullets {
        (Align::Left, H_PADDING_BODY_PT)
    } else {
        (
            body_alignment_with_page(
                block,
                font_size_pt / scale.max(f64::EPSILON),
                layout_width_pt,
            ),
            H_PADDING_BODY_PT,
        )
    };

    // 依「字級 × 行數」重算需要的空間。
    let line_count = block.lines.len().max(1) as f64;
    let units = block
        .lines
        .iter()
        .map(|line| fontsize::full_width_units(strip_leading_bullet(&line.text()).0))
        .fold(0.0_f64, f64::max)
        .max(fontsize::full_width_units(strip_leading_bullet(&block.text).0) / line_count);
    let bullet_indent_extra = if has_structured_bullets {
        font_size_pt * 1.35
    } else {
        0.0
    };
    let needed_width_pt = (units * font_size_pt + bullet_indent_extra).max(box_width_pt);
    let needed_height_pt =
        ((line_count * LINE_SPACING_RATIO + TEXT_SLACK_LINES) * font_size_pt).max(box_height_pt);
    let cover_padding_pt = if text_mode == TextMode::Cover {
        font_size_pt * 0.18
    } else {
        0.0
    };

    let rect = match (alignment, is_title) {
        // 置中的內文：以原 bbox 中心為中心放大
        (Align::Center, _) => {
            let cx = (left + right) / 2.0;
            let cy = (top + bottom) / 2.0;
            let half_w = (needed_width_pt / 2.0) + h_padding;
            let half_h = (needed_height_pt / 2.0) + V_PADDING_PT;
            Rect::ltrb(
                (cx - half_w).max(0.0),
                (cy - half_h).max(0.0),
                (cx + half_w).min(slide_width_pt),
                (cy + half_h).min(slide_height_pt),
            )
        }
        // 靠右的內文（如右下角署名 `—— 某某某`）：右緣貼齊原稿
        (Align::Right, _) => {
            let cy = (top + bottom) / 2.0;
            let half_h = (needed_height_pt / 2.0) + V_PADDING_PT;
            Rect::ltrb(
                (right - needed_width_pt - h_padding * 2.0).max(0.0),
                (cy - half_h).max(0.0),
                right.min(slide_width_pt),
                (cy + half_h).min(slide_height_pt),
            )
        }
        // 靠左的內文：左緣貼齊原稿，垂直仍以原 bbox 中心為中心
        (_, false) => {
            let cy = (top + bottom) / 2.0;
            let half_h = (needed_height_pt / 2.0) + V_PADDING_PT;
            Rect::ltrb(
                left.max(0.0),
                (cy - half_h).max(0.0),
                (left + needed_width_pt + h_padding * 2.0).min(slide_width_pt),
                (cy + half_h).min(slide_height_pt),
            )
        }
        // 標題（MinerU 的 paragraph_title）：保留左緣
        _ => Rect::ltrb(
            left.max(0.0),
            (top - V_PADDING_PT).max(0.0),
            (left + needed_width_pt + h_padding * 2.0).min(slide_width_pt),
            (bottom + needed_height_pt - box_height_pt + V_PADDING_PT).min(slide_height_pt),
        ),
    };
    if rect.width_pt() <= 0.0 || rect.height_pt() <= 0.0 {
        return None;
    }
    let rect = Rect::ltrb(
        (rect.left_pt - cover_padding_pt).max(0.0),
        (rect.top_pt - cover_padding_pt).max(0.0),
        (rect.right_pt + cover_padding_pt).min(slide_width_pt),
        (rect.bottom_pt + cover_padding_pt).min(slide_height_pt),
    );

    let mut text_box = TextBox::new(
        format!("Block_{}", block.kind.label()),
        strip_leading_bullet(&block.text).0.to_owned(),
        rect,
    )
    .font(latin_font, font_size_pt)
    .color(text_color)
    .align(alignment)
    .wrap(n2p_ooxml::Wrap::None);
    if let Some(ea) = east_asian_font {
        text_box = text_box.east_asian_font(ea);
    }
    if text_autofit {
        text_box = text_box.autofit(AutoFit::Normal);
    }
    Some(text_box)
}

/// 若區塊內行皆明確指定同一種非 `Auto` 對齊，回傳該對齊。
fn explicit_block_align(block: &Block) -> Option<Align> {
    let mut found: Option<Align> = None;
    for line in &block.lines {
        if let Some(a) = elements::map_paragraph_align(line.align) {
            if let Some(prev) = found {
                if prev != a {
                    return Some(prev);
                }
            } else {
                found = Some(a);
            }
        }
    }
    found
}

/// 內文的對齊方式：支援左對齊、右對齊（含多行右齊與單行右半部署名 `——`）、否則置中。
#[cfg_attr(not(test), allow(dead_code))]
fn body_alignment(block: &Block, em: f64) -> Align {
    body_alignment_with_page(block, em, 0.0)
}

fn body_alignment_with_page(block: &Block, em: f64, layout_width_pt: f64) -> Align {
    if let Some(explicit) = explicit_block_align(block) {
        return explicit;
    }
    if block.lines.iter().any(|l| l.bullet.is_some()) {
        return Align::Left;
    }
    let boxes: Vec<BBox> = block.lines.iter().filter_map(|line| line.bbox).collect();
    if boxes.len() < 2 || em <= 0.0 {
        let trimmed = block.text.trim_start();
        let is_attribution =
            trimmed.starts_with("——") || trimmed.starts_with('—') || trimmed.starts_with("--");
        if is_attribution
            && (layout_width_pt <= 0.0 || block.bbox.right as f64 > layout_width_pt * 0.55)
        {
            return Align::Right;
        }
        return Align::Center;
    }
    let spread = |values: &[f64]| {
        let max = values.iter().copied().fold(f64::MIN, f64::max);
        let min = values.iter().copied().fold(f64::MAX, f64::min);
        max - min
    };
    let lefts: Vec<f64> = boxes.iter().map(|b| b.left as f64).collect();
    let rights: Vec<f64> = boxes.iter().map(|b| b.right as f64).collect();
    let centers: Vec<f64> = boxes
        .iter()
        .map(|b| (b.left + b.right) as f64 / 2.0)
        .collect();
    let (left_spread, center_spread, right_spread) =
        (spread(&lefts), spread(&centers), spread(&rights));
    if right_spread <= 1.5 * em && left_spread >= 1.2 * em && right_spread < left_spread {
        Align::Right
    } else if left_spread <= 2.0 * em && center_spread - left_spread >= em {
        Align::Left
    } else {
        Align::Center
    }
}

/// 判斷是否為「裝飾被誤讀成文字」的區塊。
///
/// 條件：去符號後 ≤ 3 個字元、不含中日韓文字，而且所在區域色彩複雜
/// （代表它壓在圖形上，原稿的裝飾本來就會留在背景）。
fn is_decoration_block(image: &RgbImage, region: BBox, image_scale: f64, text: &str) -> bool {
    let display = strip_leading_bullet(text).0.trim();
    let count = display.chars().count();
    if count == 0 || count > 3 || display.chars().any(fontsize::is_full_width) {
        return false;
    }
    let bbox = region
        .scale(image_scale)
        .clamp(image.width as i64, image.height as i64);
    if bbox.is_empty() {
        return false;
    }
    let (diversity, _) = edge_diversity(image, bbox, ERASE_TOLERANCE);
    diversity > 0.35
}

/// 把文字區塊左側的項目符號／小圖示排除，回傳「純文字」的邊界框（layout pt）。
///
/// 兩階段：先用寬度粗估字級，拿它當「圖示最大寬度」去投影找空隙，再用縮小後的
/// 寬度重估字級。這樣字級、置中、擦除三者都對齊同一塊區域。
fn trim_block_icon(image: &RgbImage, bbox: BBox, image_scale: f64, text: &str) -> BBox {
    let units = fontsize::full_width_units(strip_leading_bullet(text).0);
    if units < 0.5 {
        return bbox;
    }
    let prelim_em = (bbox.width() as f64 / units).max(1.0);
    let trimmed = trim_leading_icon(image, bbox.scale(image_scale), prelim_em * image_scale);
    let trimmed = BBox::new(
        (trimmed.left as f64 / image_scale).round() as i64,
        (trimmed.top as f64 / image_scale).round() as i64,
        (trimmed.right as f64 / image_scale).round() as i64,
        (trimmed.bottom as f64 / image_scale).round() as i64,
    );
    if trimmed.width() >= 3 { trimmed } else { bbox }
}

/// 當作項目符號／裝飾的符號。
///
/// 這些是 Unicode 字元，Vision 會把它們讀成文字，於是同一個子彈點同時存在於
/// 背景圖（原稿的向量圖形）與文字框（我們新增的），看起來就是重疊錯位。
/// 全形標點（`「」`、`，`）**不在**此列 —— 那是內容的一部分。
const BULLET_CHARS: &[char] = &[
    '•', '‧', '∙', '◦', '○', '●', '◎', '◇', '◆', '■', '□', '▪', '▫', '▸', '‣', '⁃', '·', '※', '★',
    '☆', '✓', '✔', '→', '⇒', '➤', '❖', '❚',
];

/// 剝掉行首的項目符號，回傳 `(剩餘文字, 被剝掉的寬度（em）)`。
///
/// 只剝「行首連續的符號 + 空白」，內文的符號不動。
///
/// 回傳的 em 寬度用來決定**擦除要從哪裡開始** —— 原稿的子彈點是背景圖的一部分，
/// 擦掉就沒了，所以擦除範圍必須往右縮。
fn strip_leading_bullet(text: &str) -> (&str, f64) {
    let mut rest = text.trim_start();
    let mut advance = 0.0;
    while let Some(c) = rest.chars().next() {
        if BULLET_CHARS.contains(&c) {
            advance += if fontsize::is_full_width(c) { 1.0 } else { 0.5 };
            rest = &rest[c.len_utf8()..];
        } else if c.is_whitespace() {
            advance += 0.25;
            rest = &rest[c.len_utf8()..];
        } else {
            break;
        }
    }
    (rest, advance)
}

/// 對應 `should_skip_text_block`。
fn should_skip(block: &Block) -> bool {
    if !block.kind.is_text() {
        return true;
    }
    if strip_leading_bullet(&block.text).0.trim().is_empty() {
        // 純符號區塊（例如只有一個 `◎`）：不要產生文字框，讓原稿的圖示留在背景。
        return true;
    }
    // 跳過 NotebookLM 的頁尾水印文字
    if block.kind == BlockKind::Footer && block.text.to_lowercase().contains("notebooklm") {
        return true;
    }
    false
}

/// 估算區塊的字級（點）。
///
/// 三個訊號依可靠度排序，取加權結果：
///
/// 1. **行距**（多行時最穩）：與字形無關，PowerPoint 單行行距約 1.2 em。
/// 2. **字寬**（中文為主時最準）：CJK 等寬全形，一個字就是一個 em。
/// 3. **墨跡高度**（備援）：同一字級下 `一二三` 與 `提學國` 的墨跡差到 40%，
///    因此信心值最低。
///
/// 舊版用 `bbox高度 × 0.75`，對 Vision 的貼齊墨跡框會系統性偏小 30% 以上。
fn estimate_font_size(block: &Block, scale: f64) -> f64 {
    if block.direction == TextDirection::VerticalEa {
        let height_pt = block.bbox.height().max(1) as f64 * scale;
        let width_pt = block.bbox.width().max(1) as f64 * scale;
        let col_count = block.lines.len().max(1) as f64;
        let units = block
            .lines
            .iter()
            .map(|l| fontsize::full_width_units(&l.text()))
            .fold(0.0_f64, f64::max)
            .max(fontsize::full_width_units(&block.text) / col_count)
            .max(1.0);
        let by_h = height_pt / units;
        let max_by_w = ((width_pt / col_count) * 0.90).max(MIN_FONT_SIZE_PT);
        return by_h
            .min(max_by_w)
            .clamp(MIN_FONT_SIZE_PT, MAX_FONT_SIZE_PT)
            .round();
    }

    // 行距
    let by_pitch = line_pitch_pt(block)
        .map(|pitch| pitch * scale)
        .and_then(|pitch| fontsize::from_line_pitch(pitch, LINE_PITCH_RATIO));

    // 字寬 —— 用最寬的那一行，避免最後一行字少而被低估
    let widest = block
        .lines
        .iter()
        .filter_map(|line| line.bbox.map(|b| (line.text(), b.width() as f64 * scale)))
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let by_width = widest
        .as_ref()
        .and_then(|(text, width)| fontsize::from_width(text, *width));

    // 墨跡高度
    let ink_height = block.bbox.height().max(1) as f64 * scale / block.lines.len().max(1) as f64;
    let by_height = fontsize::from_ink_height(
        &block.text,
        ink_height,
        fontsize::ink_ratio_for(&block.text),
    );

    let em = if fontsize::full_width_ratio(&block.text) >= 0.5 {
        // 中文簡報：字寬幾乎是精確的，不要讓不可靠的墨跡高度把它拉走。
        by_width
            .map(|e| e.em_pt)
            .or_else(|| by_pitch.map(|e| e.em_pt))
            .or_else(|| by_height.map(|e| e.em_pt))
    } else {
        // 拉丁文字：字寬取決於字元組成、墨跡高度取決於有無升降部，兩者都不準。
        // 有行距就信行距，否則取兩者平均。
        by_pitch
            .map(|e| e.em_pt)
            .or_else(|| fontsize::blend(by_width, by_height))
    };

    let em = em
        .unwrap_or(MIN_FONT_SIZE_PT)
        .clamp(MIN_FONT_SIZE_PT, MAX_FONT_SIZE_PT)
        .round();
    if std::env::var("N2P_DEBUG_FONT").is_ok() {
        eprintln!(
            "[font] {:?} bbox={:?} em={em} units={:.2} lineWidth={:?} pitch={:?} height={:?} text={:?}",
            block.kind,
            block.bbox,
            fontsize::full_width_units(&block.text),
            widest.as_ref().map(|(_, w)| *w),
            by_pitch.map(|e| e.em_pt),
            by_height.map(|e| e.em_pt),
            block.text.chars().take(18).collect::<String>(),
        );
    }
    em
}

/// 相鄰行的垂直間距（取中位數，抗離群）。
fn line_pitch_pt(block: &Block) -> Option<f64> {
    let tops: Vec<f64> = block
        .lines
        .iter()
        .filter_map(|line| line.bbox.map(|b| b.top as f64))
        .collect();
    if tops.len() < 2 {
        return None;
    }
    let mut gaps: Vec<f64> = tops
        .windows(2)
        .map(|w| w[1] - w[0])
        .filter(|g| *g > 0.5)
        .collect();
    if gaps.is_empty() {
        return None;
    }
    gaps.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(gaps[gaps.len() / 2])
}

fn ppt_rect(bbox: BBox, scale: f64) -> Rect {
    Rect::ltrb(
        bbox.left as f64 * scale,
        bbox.top as f64 * scale,
        bbox.right as f64 * scale,
        bbox.bottom as f64 * scale,
    )
}

fn expand_bbox(bbox: BBox, expand: i64) -> BBox {
    BBox::new(
        bbox.left - expand,
        bbox.top - expand,
        bbox.right + expand,
        bbox.bottom + expand,
    )
}

/// 估計文字區塊的背景色。
///
/// **不能直接用 bbox 內的最常見顏色**：Vision 的框貼齊文字，密集段落裡文字的
/// 面積往往大於空白，主色會變成文字色，後續「與背景不同 = 墨跡」的判斷就整個
/// 反過來。改成從 bbox 往外擴 `pad` 之後再取樣 —— 那一圈基本上是背景。
fn background_color(image: &RgbImage, bbox: BBox, pad: i64) -> [u8; 3] {
    let outer = BBox::new(
        bbox.left - pad,
        bbox.top - pad,
        bbox.right + pad,
        bbox.bottom + pad,
    )
    .clamp(image.width as i64, image.height as i64);
    if outer.is_empty() {
        return [255, 255, 255];
    }
    // 只取「外框減去 bbox」的那一圈。直接用整個外擴矩形不行：文字密集的區塊
    // 即使外擴了，框內仍是文字佔多數，主色會變成文字色。
    let mut counts: std::collections::HashMap<[u8; 3], usize> = std::collections::HashMap::new();
    for y in outer.top..outer.bottom {
        for x in outer.left..outer.right {
            let inside = x >= bbox.left && x < bbox.right && y >= bbox.top && y < bbox.bottom;
            if inside {
                continue;
            }
            *counts.entry(image.pixel(x as u32, y as u32)).or_insert(0) += 1;
        }
    }
    counts
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .map(|(c, _)| c)
        .unwrap_or([255, 255, 255])
}

/// 若區域左側是一個「孤立的窄圖形」（項目符號、小圖示），把它排除在擦除範圍外。
///
/// 判斷依據是**墨跡的水平投影**：原稿的子彈點與文字之間有明顯空隙，而文字本身
/// 字與字相連。所以「最左側的墨跡島寬度 ≤ 1.3 em，且後面接一個 ≥ 0.25 em 的空隙」
/// 就視為圖示，把擦除的左緣移到空隙之後。
///
/// 這比「靠 OCR 有沒有讀到符號」可靠：Vision 有時把 `◎` 讀成文字，有時完全不提，
/// 但幾何上空隙一定在。
fn trim_leading_icon(image: &RgbImage, bbox: BBox, em_px: f64) -> BBox {
    let bbox = bbox.clamp(image.width as i64, image.height as i64);
    if bbox.width() < 3 || bbox.height() < 3 || em_px <= 0.0 || !em_px.is_finite() {
        return bbox;
    }
    let background = background_color(image, bbox, (em_px * 0.5) as i64);
    // 每欄是否有「與背景明顯不同」的像素
    let mut ink = vec![false; bbox.width() as usize];
    for x in bbox.left..bbox.right {
        let mut has_ink = false;
        for y in bbox.top..bbox.bottom {
            let pixel = image.pixel(x as u32, y as u32);
            let distance = pixel
                .iter()
                .zip(background.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            if distance > 40 {
                has_ink = true;
                break;
            }
        }
        ink[(x - bbox.left) as usize] = has_ink;
    }

    // 最左側的連續墨跡島
    let Some(first) = ink.iter().position(|v| *v) else {
        return bbox;
    };
    let island_end = ink[first..]
        .iter()
        .position(|v| !*v)
        .map(|p| first + p)
        .unwrap_or(ink.len());
    let island_width = (island_end - first) as f64;
    // 這個簡報的子彈點是約 1.5 em 的圓形圖形，不是窄符號，門檻要放寬。
    if island_width > em_px * 2.5 {
        return bbox; // 太寬，是一整段文字
    }

    // 之後必須有夠寬的空隙才判定為圖示
    let gap_end = ink[island_end..]
        .iter()
        .position(|v| *v)
        .map(|p| island_end + p)
        .unwrap_or(ink.len());
    let gap_width = (gap_end - island_end) as f64;
    // 空隙要夠寬（文字的字距不會這麼大），而且後面要接一大段墨跡。
    if gap_width < em_px * 0.4 || gap_end >= ink.len() {
        return bbox;
    }
    let rest_ink = ink[gap_end..].iter().filter(|v| **v).count() as f64;
    if rest_ink < em_px * 2.0 || rest_ink <= island_width {
        return bbox;
    }

    if std::env::var("N2P_DEBUG_TRIM").is_ok() {
        eprintln!(
            "[trim] bbox={:?} em_px={:.1} island={:.0} gap={:.0} gap_end={} bg={:?}",
            bbox, em_px, island_width, gap_width, gap_end, background
        );
    }
    BBox::new(
        bbox.left + gap_end as i64,
        bbox.top,
        bbox.right,
        bbox.bottom,
    )
}

/// 字高超過此值視為大標題。
const LARGE_TEXT_EM_PX: f64 = 46.0;
/// 文字亮度超過此值視為亮字（可能帶暗色投影）。
const LIGHT_TEXT_LUMA: f64 = 160.0;

/// 一個要從背景移除的區域。
/// LaMa 修補時遮罩要往外擴幾個像素。
///
/// 這個值不能大，也不能是 0：
///
/// - **0** → 筆畫的抗鋸齒亮邊沒被遮住，LaMa 補完之後那些亮邊就框出字的
///   輪廓，看起來像留了一層鬼影（CH7 第 9 頁實測）。插值修補反而沒這問題，
///   因為它是用四周像素往外擴散。
/// - **0.25–0.4 個字高** → 連文字光暈整片抹掉，LaMa 只能憑空補一大塊，
///   結果是比周圍亮的模糊色塊，比原本的光暈更明顯（CH7 第 1 頁）。
/// - **3–6 px**（本函式）→ 剛好蓋掉亮邊，光暈本身留著當新文字的自然外光。
///
/// `N2P_GLOW` 可覆寫（除錯用）。
fn mask_expand_px(
    image: &n2p_core::RgbImage,
    bbox: BBox,
    em_px: f64,
    text_color: [u8; 3],
    container_mad: f64,
) -> u32 {
    let text_luma = 0.2126 * text_color[0] as f64
        + 0.7152 * text_color[1] as f64
        + 0.0722 * text_color[2] as f64;
    if let Ok(value) = std::env::var("N2P_GLOW") {
        if let Ok(parsed) = value.parse::<f64>() {
            return parsed.round().clamp(0.0, 256.0) as u32;
        }
    }
    if container_mad < 8.0 || is_flat_background(image, bbox, em_px) {
        // 平坦背景或純色色帶：連柔邊光暈一起擦，搭配色彩護欄修補極乾淨。
        ((em_px * 0.28).round() as u32).clamp(4, 32)
    } else {
        // 有紋理：只擦到抗鋸齒亮邊，光暈留著當新文字的外光。
        if em_px > LARGE_TEXT_EM_PX && text_luma > LIGHT_TEXT_LUMA {
            ((em_px * 0.13).round() as u32).clamp(6, 24)
        } else {
            ((em_px * 0.04).round() as u32).clamp(3, 6)
        }
    }
}

/// 背景是否平坦（色塊、漸層）。只看文字外圍一圈的亮度中位數絕對偏差，
/// 所以旁邊的裝飾（引號、標靶圖案）不會把「平坦藍底」誤判成有紋理。
fn is_flat_background(image: &n2p_core::RgbImage, bbox: BBox, em_px: f64) -> bool {
    let band = (em_px * 0.6).round().max(4.0) as i64;
    n2p_image::textmask::ring_luma_mad(image, bbox, band) < 6.0
}

struct EraseRegion {
    region: BBox,
    /// 已算好的筆畫遮罩（只含文字筆畫，或 `full_box_erase` 時為整塊卡片／表格遮罩）。
    mask: Mask,
    /// 行內螢光底色遮罩（需要與文字一併移除，不殘留黃底條）。
    highlight_mask: Option<Mask>,
    /// 擦除前遮罩要往外擴幾個像素（吃掉抗鋸齒亮邊與光暈）。
    expand_px: u32,
    /// 容器局部背景資訊（區分平坦底／彩色色帶與複雜紋理）。
    container_bg: ContainerBg,
    /// 文字筆畫主色（供色彩受限膨脹分辨反鋸齒過渡 vs 異色插畫）。
    stroke_color: [u8; 3],
    /// `true` 表示移除整個容器／表格區域（如已重建的卡片或表格）。
    full_box_erase: bool,
}

/// 整個行程共用的 LaMa 引擎（每頁重載 208 MiB 的模型會間歇性失敗）。
/// `erase_mode` 不是 LaMa 時回傳 `None`；尚未載入時嘗試載入，失敗則內容為 `None`（改用插值）。
pub(crate) fn lama_guard(
    options: &BuildOptions,
) -> Option<std::sync::MutexGuard<'static, Option<n2p_image::Lama>>> {
    let mut guard = (options.erase_mode == EraseMode::Lama).then(|| {
        n2p_image::lama::shared()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    });
    if let Some(guard) = &mut guard
        && guard.is_none()
    {
        // 第一次載入失敗或已被釋放（GUI 在工作之間會釋放）：重新載入
        match n2p_image::Lama::load_default() {
            Ok(engine) => **guard = Some(engine),
            Err(error) => eprintln!(
                "  ! LaMa 不可用（{error}），改用插值修補；可執行 `n2p models fetch` 下載"
            ),
        }
    }
    guard
}

/// 依 `erase_regions` 擦掉 `image` 上的文字（本機流程的去字），回傳已擦除的範圍（`image` 的尺寸）。
///
/// - `layout_width_pt`：版面寬（pt），`erase_regions` 的 `region` 以版面單位記錄。
/// - `source_width`：產生筆畫遮罩時的影像寬；`image` 若已縮小，遮罩會換算過來。
pub(crate) fn erase_text_regions(
    image: &mut RgbImage,
    layout_width_pt: f64,
    source_width: u32,
    options: &BuildOptions,
    erase_regions: &[EraseRegion],
    custom_inpaint: Option<CustomInpaintHook<'_, '_>>,
    mut engine: Option<&mut n2p_image::Lama>,
) -> Mask {
    // 已擦字／已重建卡片區域（以背景圖當下的尺寸記錄）。SAM 與平坦物件切圖會避開這些區域。
    let mut erased_text = Mask::new(image.width, image.height);
    // 頁面級複雜背景待修補遮罩：若啟用雲端生成式去字，整頁合併只呼叫一次 API。
    let mut page_complex_mask = Mask::new(image.width, image.height);
    let has_custom_inpaint = custom_inpaint.is_some();

    if options.erase_background_regions && options.text_mode == TextMode::Erase {
        let image_scale = image.width as f64 / layout_width_pt;
        let ratio = source_width as f64 / image.width as f64;
        for EraseRegion {
            region,
            mask,
            highlight_mask,
            expand_px,
            container_bg,
            stroke_color,
            full_box_erase,
        } in erase_regions
        {
            let bbox = region
                .scale(image_scale)
                .clamp(image.width as i64, image.height as i64);
            if bbox.is_empty() {
                continue;
            }

            // 整塊容器（原生卡片／表格）移除：用外圍背景色填平，並寫入 erased_text 防止 SAM 重複切出
            if *full_box_erase {
                let pad_box = expand_bbox(bbox, 2).clamp(image.width as i64, image.height as i64);
                let box_mask = Mask::from_bbox(image.width, image.height, pad_box);
                mark_bbox(&mut erased_text, pad_box);
                if container_bg.mad < 8.0 {
                    n2p_image::inpaint_mask_color_guarded(
                        image,
                        &box_mask,
                        container_bg.outer_color,
                        36,
                    );
                } else if has_custom_inpaint {
                    merge_scaled(&mut page_complex_mask, &box_mask);
                } else if let Some(engine) = engine.as_deref_mut() {
                    if let Err(error) = engine.inpaint_mask(image, &box_mask) {
                        eprintln!("  ! LaMa 容器修補失敗（{error}），改用插值");
                        n2p_image::inpaint_mask_in_place(
                            image,
                            &box_mask,
                            n2p_image::InpaintMethod::NearestNeighbour,
                        );
                    }
                } else {
                    n2p_image::inpaint_mask_in_place(
                        image,
                        &box_mask,
                        n2p_image::InpaintMethod::NearestNeighbour,
                    );
                }
                continue;
            }

            // 筆畫遮罩是以原始頁面影像的尺寸算的；背景縮成頁面尺寸（預設）時要換算過來。
            let scaled_mask;
            let (mask, expand_px) = if mask.width == image.width && mask.height == image.height {
                (mask, *expand_px)
            } else {
                let mut converted = Mask::new(image.width, image.height);
                merge_scaled(&mut converted, mask);
                scaled_mask = converted;
                (
                    &scaled_mask,
                    ((*expand_px as f64 / ratio).round() as u32).max(1),
                )
            };

            let scaled_hl: Option<Mask> = highlight_mask.as_ref().and_then(|hl| {
                if hl.is_empty() {
                    return None;
                }
                if hl.width == image.width && hl.height == image.height {
                    Some(hl.clone())
                } else {
                    let mut converted = Mask::new(image.width, image.height);
                    merge_scaled(&mut converted, hl);
                    Some(converted)
                }
            });

            match options.erase_mode {
                EraseMode::Flat => {
                    mark_bbox(&mut erased_text, bbox);
                    let (_, fill_color) = edge_diversity(image, bbox, ERASE_TOLERANCE);
                    for y in bbox.top..bbox.bottom {
                        for x in bbox.left..bbox.right {
                            image.set_pixel(x as u32, y as u32, fill_color);
                        }
                    }
                }
                EraseMode::Inpaint => {
                    mark_bbox(&mut erased_text, bbox);
                    n2p_image::inpaint_bbox_in_place(
                        image,
                        bbox,
                        n2p_image::InpaintMethod::BackgroundSmooth,
                    );
                }
                EraseMode::StrokeMask | EraseMode::Lama => {
                    if container_bg.mad < 8.0 {
                        // 平坦投影片或純色色帶／標籤：受限膨脹 + 色彩護欄修補，絕不滲色到插畫或被外部漂白。
                        // 若含有行內螢光條遮罩，且局部取樣被螢光條佔多數而誤判為彩色容器，改以外圍真實底色還原。
                        let erase_bg = if scaled_hl.is_some() && container_bg.is_colored_container {
                            container_bg.outer_color
                        } else {
                            container_bg.color
                        };
                        let colored = container_bg.is_colored_container && scaled_hl.is_none();
                        let limit = expand_bbox(bbox, (expand_px as i64).min(16) + 2);
                        let mut expanded = n2p_image::dilate_color_bounded(
                            mask,
                            image,
                            limit,
                            expand_px,
                            erase_bg,
                            *stroke_color,
                            colored,
                        );
                        if let Some(ref hl) = scaled_hl {
                            merge_scaled(&mut expanded, hl);
                        }
                        merge_scaled(&mut erased_text, &expanded);
                        n2p_image::inpaint_mask_color_guarded(image, &expanded, erase_bg, 32);
                    } else {
                        // 複雜紋理背景（照片／木紋／漫畫）：保守受限膨脹 3..6 px 後交由雲端或 LaMa 修補。
                        if let Some(ref hl) = scaled_hl {
                            let hl_bg = if container_bg.is_colored_container {
                                container_bg.outer_color
                            } else {
                                container_bg.color
                            };
                            merge_scaled(&mut erased_text, hl);
                            n2p_image::inpaint_mask_color_guarded(image, hl, hl_bg, 32);
                        }
                        let radius = expand_px.clamp(3, 6);
                        let limit = expand_bbox(bbox, radius as i64 + 2);
                        let expanded = n2p_image::dilate_color_bounded(
                            mask,
                            image,
                            limit,
                            radius,
                            container_bg.color,
                            *stroke_color,
                            container_bg.is_colored_container,
                        );
                        merge_scaled(&mut erased_text, &expanded);
                        if has_custom_inpaint {
                            merge_scaled(&mut page_complex_mask, &expanded);
                        } else if options.erase_mode == EraseMode::Lama
                            && let Some(engine) = engine.as_deref_mut()
                        {
                            if let Err(error) = engine.inpaint_mask(image, &expanded) {
                                eprintln!("  ! LaMa 修補失敗（{error}），改用插值");
                                n2p_image::inpaint_mask_in_place(
                                    image,
                                    &expanded,
                                    n2p_image::InpaintMethod::BackgroundSmooth,
                                );
                            }
                        } else {
                            n2p_image::inpaint_mask_in_place(
                                image,
                                &expanded,
                                n2p_image::InpaintMethod::BackgroundSmooth,
                            );
                        }
                    }
                }
            }
        }

        // 若有頁面級複雜遮罩且設定了雲端生成式修補回呼，整頁一次執行；失敗則優雅回退本地修補。
        if !page_complex_mask.is_empty()
            && let Some(hook) = custom_inpaint
            && let Err(error) = hook(image, &page_complex_mask)
        {
            eprintln!("  ! 自訂生成式修補失敗（{error}），改用本地修補");
            if options.erase_mode == EraseMode::Lama
                && let Some(engine) = engine
            {
                if let Err(lama_err) = engine.inpaint_mask(image, &page_complex_mask) {
                    eprintln!("  ! LaMa 修補失敗（{lama_err}），改用插值");
                    n2p_image::inpaint_mask_in_place(
                        image,
                        &page_complex_mask,
                        n2p_image::InpaintMethod::BackgroundSmooth,
                    );
                }
            } else {
                n2p_image::inpaint_mask_in_place(
                    image,
                    &page_complex_mask,
                    n2p_image::InpaintMethod::BackgroundSmooth,
                );
            }
        }
    }
    erased_text
}

fn prepare_background(
    input: &PageInput<'_>,
    options: &BuildOptions,
    erase_regions: &[EraseRegion],
    custom_inpaint: Option<CustomInpaintHook<'_, '_>>,
) -> Result<(Vec<u8>, &'static str, Vec<ExtractedObject>)> {
    let layout = input.layout;
    let mut image = match options.background_resolution {
        BackgroundResolution::FullImage => input.image.clone(),
        BackgroundResolution::PageSize => resize_to(
            input.image,
            layout.size_pt.0.round().max(1.0) as u32,
            layout.size_pt.1.round().max(1.0) as u32,
        )?,
    };

    let mut engine_guard = lama_guard(options);
    let mut erased_text = erase_text_regions(
        &mut image,
        layout.size_pt.0,
        input.image.width,
        options,
        erase_regions,
        custom_inpaint,
        engine_guard.as_mut().and_then(|guard| guard.as_mut()),
    );

    let objects = if options.extract_objects
        && options.text_mode == TextMode::Erase
        && options.erase_background_regions
    {
        // LaMa 的塗抹會略超出遮罩，排除區多留一圈（高解析度約 8 px）。
        let grow = ((image.width as f64 * 0.003).round() as u32).max(2);
        erased_text.dilate(env_px("N2P_EXCLUDE_GROW", grow));
        let lama = engine_guard.as_mut().and_then(|guard| guard.as_mut());
        extract_objects(
            &mut image,
            layout.size_pt.0,
            &erased_text,
            lama,
            options.vectorize_objects,
        )?
    } else {
        Vec::new()
    };

    let allow_smart_jpeg = options.background_resolution == BackgroundResolution::FullImage
        && options.smart_jpeg_background;
    let (bg_bytes, bg_ext) = elements::encode_background_image(&image, allow_smart_jpeg)?;
    Ok((bg_bytes, bg_ext, objects))
}

/// 切出來的一個獨立物件：帶透明度的 PNG（與選填 SVG 向量圖）及版面座標（pt）。
struct ExtractedObject {
    png: Vec<u8>,
    svg: Option<Vec<u8>>,
    /// 版面座標（pt）的 left/top/right/bottom。
    layout_ltrb: [f64; 4],
}

/// 在（已擦字的）背景上找獨立物件，切成反混色透明 PNG（與選填 SVG），並把它們從背景擦掉。
///
/// - 平坦底色頁面：與底色不同的連通區塊（確定性、免模型），擦除時直接填底色。
/// - 其他頁面：MobileSAM 自動分割（需 `n2p models fetch`），擦除時交給 LaMa。
///   `erased_text` 用來濾掉文字擦除後的塗抹塊與已重建卡片。
fn extract_objects(
    image: &mut RgbImage,
    layout_width_pt: f64,
    erased_text: &Mask,
    lama: Option<&mut n2p_image::Lama>,
    vectorize_objects: bool,
) -> Result<Vec<ExtractedObject>> {
    let flat_color = n2p_image::flat_background_color(image, &n2p_image::ObjectOptions::default());
    let detected: Vec<(BBox, Mask)> = match flat_color {
        Some(_) => {
            n2p_image::find_flat_background_objects(image, &n2p_image::ObjectOptions::default())
                .into_iter()
                .map(|o| (o.bbox, o.mask))
                .collect()
        }
        None => {
            let mut guard = n2p_image::sam::shared()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.is_none() {
                *guard = n2p_image::sam::Sam::load_default().ok();
            }
            match guard.as_mut() {
                Some(sam) => {
                    let proposals = n2p_image::propose_foreground_boxes(image, Some(erased_text));
                    let options = n2p_image::sam::SamOptions {
                        exclude: Some(erased_text),
                        extra_boxes: &proposals,
                        ..n2p_image::sam::SamOptions::default()
                    };
                    sam.segment(image, &options)
                        .map_err(|e| Error::Image(e.to_string()))?
                        .into_iter()
                        .map(|o| (o.bbox, o.mask))
                        .collect()
                }
                None => {
                    static WARNED: std::sync::Once = std::sync::Once::new();
                    WARNED.call_once(|| {
                        eprintln!(
                            "  ! SAM 不可用，非平坦背景的頁面不切物件；可執行 `n2p models fetch` 下載"
                        );
                    });
                    Vec::new()
                }
            }
        }
    };
    if detected.is_empty() {
        return Ok(Vec::new());
    }
    let px_per_layout = image.width as f64 / layout_width_pt;
    let mut extracted = Vec::with_capacity(detected.len());
    let mut union = Mask::new(image.width, image.height);
    let mut erase_targets: Vec<(BBox, Mask)> = Vec::with_capacity(detected.len());

    for (raw_bbox, raw_mask) in &detected {
        // 非平坦背景（SAM 256×144 低解析度上採樣）在切圖前先做全解析度 1px 邊界精修，
        // 背景擦除仍合併原始 SAM 遮罩（raw ∪ refined）以連同物件外圍柔光一併清乾淨。
        let (cut_bbox, cut_mask) = if flat_color.is_none() {
            n2p_image::refine_object_mask(image, raw_mask, *raw_bbox)
                .unwrap_or_else(|| (*raw_bbox, raw_mask.clone()))
        } else {
            (*raw_bbox, raw_mask.clone())
        };

        let pad = 2i64;
        let crop_box = expand_bbox(cut_bbox, pad).clamp(image.width as i64, image.height as i64);
        let (png, rgba) = n2p_image::rgba_cutout_unmixed(image, &cut_mask, crop_box, flat_color);
        let svg = if vectorize_objects {
            n2p_image::trace_rgba_to_svg(&rgba)
        } else {
            None
        };

        extracted.push(ExtractedObject {
            png,
            svg,
            layout_ltrb: [
                crop_box.left as f64 / px_per_layout,
                crop_box.top as f64 / px_per_layout,
                crop_box.right as f64 / px_per_layout,
                crop_box.bottom as f64 / px_per_layout,
            ],
        });

        let mut combined_mask = raw_mask.clone();
        for y in cut_bbox.top as u32..cut_bbox.bottom as u32 {
            for x in cut_bbox.left as u32..cut_bbox.right as u32 {
                if cut_mask.get(x, y) {
                    combined_mask.set(x, y, true);
                }
            }
        }
        let combined_bbox = BBox::new(
            raw_bbox.left.min(cut_bbox.left),
            raw_bbox.top.min(cut_bbox.top),
            raw_bbox.right.max(cut_bbox.right),
            raw_bbox.bottom.max(cut_bbox.bottom),
        );
        for y in combined_bbox.top as u32..combined_bbox.bottom as u32 {
            for x in combined_bbox.left as u32..combined_bbox.right as u32 {
                if combined_mask.get(x, y) {
                    union.set(x, y, true);
                }
            }
        }
        erase_targets.push((combined_bbox, combined_mask));
    }

    // 從背景擦掉。物件的柔邊、光暈與投影比偵測門檻淡，只擦遮罩本身會留下殘影。
    // - 平坦底色：6 px 就夠，直接填底色。
    // - 非平坦背景：縮小膨脹半徑至頁寬 0.35%（5–12 px）。
    //   只有極平滑小區塊（outer_bg.mad < 4.8 且 <= 140,000 px）逐件用色彩護欄填補；
    //   其餘紋理／實景／大塊一律交由 LaMa 修補，絕不把多物件聯集成全頁 BackgroundSmooth
    //   （避免外環取樣為空退回純白或把木紋背景糊成灰霧）。
    let grow = if flat_color.is_some() {
        6
    } else {
        ((image.width as f64 * 0.0035).round() as u32).clamp(5, 12)
    };
    let grow = env_px("N2P_OBJECT_GROW", grow);
    if let Some(color) = flat_color {
        union.dilate(grow);
        for y in 0..image.height {
            for x in 0..image.width {
                if union.get(x, y) {
                    image.set_pixel(x, y, color);
                }
            }
        }
    } else {
        let mut smooth_small: Vec<(Mask, [u8; 3])> = Vec::new();
        let mut complex_targets: Vec<(BBox, Mask, [u8; 3])> = Vec::new();
        let mut complex_union = Mask::new(image.width, image.height);

        for (bbox, mask) in &erase_targets {
            let outer_bg = elements::sample_box_outer_bg(image, *bbox);
            let mut obj_mask = mask.clone();
            obj_mask.dilate(grow);
            if outer_bg.mad < 4.8 && obj_mask.count() <= 140_000 {
                smooth_small.push((obj_mask, outer_bg.color));
            } else {
                for y in bbox.top as u32..bbox.bottom as u32 {
                    for x in bbox.left as u32..bbox.right as u32 {
                        if mask.get(x, y) {
                            complex_union.set(x, y, true);
                        }
                    }
                }
                complex_targets.push((*bbox, obj_mask, outer_bg.color));
            }
        }

        for (obj_mask, ref_bg) in &smooth_small {
            n2p_image::inpaint_mask_color_guarded(image, obj_mask, *ref_bg, 32);
        }
        if !complex_union.is_empty() {
            complex_union.dilate(grow);
            let lama_ok = match lama {
                Some(engine) => match engine.inpaint_mask(image, &complex_union) {
                    Ok(()) => true,
                    Err(error) => {
                        eprintln!("  ! LaMa 修補失敗（{error}），改用逐物件色彩護欄修補");
                        false
                    }
                },
                None => false,
            };
            if !lama_ok {
                for (_, obj_mask, ref_bg) in &complex_targets {
                    n2p_image::inpaint_mask_color_guarded(image, obj_mask, *ref_bg, 42);
                }
            }
        }
    }
    Ok(extracted)
}

/// 除錯用：以環境變數覆寫像素數。
fn env_px(name: &str, fallback: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(fallback)
}

/// 在 `target` 標記一個矩形。
fn mark_bbox(target: &mut Mask, bbox: BBox) {
    let bbox = bbox.clamp(target.width as i64, target.height as i64);
    for y in bbox.top..bbox.bottom {
        for x in bbox.left..bbox.right {
            target.set(x as u32, y as u32, true);
        }
    }
}

/// 把 `source` 併入 `target`；兩者尺寸不同時（背景圖縮成頁面尺寸）按比例對應。
fn merge_scaled(target: &mut Mask, source: &Mask) {
    let Some(bbox) = source.bbox() else {
        return;
    };
    if source.width == target.width && source.height == target.height {
        for y in bbox.top as u32..bbox.bottom as u32 {
            for x in bbox.left as u32..bbox.right as u32 {
                if source.get(x, y) {
                    target.set(x, y, true);
                }
            }
        }
        return;
    }
    let (rx, ry) = (
        source.width as f64 / target.width as f64,
        source.height as f64 / target.height as f64,
    );
    let left = (bbox.left as f64 / rx).floor() as u32;
    let top = (bbox.top as f64 / ry).floor() as u32;
    let right = ((bbox.right as f64 / rx).ceil() as u32).min(target.width);
    let bottom = ((bbox.bottom as f64 / ry).ceil() as u32).min(target.height);
    for y in top..bottom {
        let sy = (((y as f64 + 0.5) * ry) as u32).min(source.height - 1);
        for x in left..right {
            let sx = (((x as f64 + 0.5) * rx) as u32).min(source.width - 1);
            if source.get(sx, sy) {
                target.set(x, y, true);
            }
        }
    }
}

/// 用 Lanczos3 縮放（對應 Pillow 的 `Image.LANCZOS`）。
fn resize_to(image: &RgbImage, width: u32, height: u32) -> Result<RgbImage> {
    if image.width == width && image.height == height {
        return Ok(image.clone());
    }
    let buffer = image::RgbImage::from_raw(image.width, image.height, image.data.clone())
        .ok_or_else(|| Error::Image("無法建立影像緩衝".into()))?;
    let resized = image::imageops::resize(
        &buffer,
        width,
        height,
        image::imageops::FilterType::Lanczos3,
    );
    RgbImage::from_raw(width, height, resized.into_raw()).map_err(|e| Error::Image(e.to_string()))
}

/// 便利函式：把一組頁面直接輸出成單一 PPTX 檔。
pub fn build_to_file(
    inputs: &[PageInput<'_>],
    out: impl AsRef<std::path::Path>,
    options: &BuildOptions,
) -> Result<BuildReport> {
    let (deck, report) = build_deck(inputs, options)?;
    deck.save(out).map_err(Error::Ooxml)?;
    Ok(report)
}

/// 讀取內嵌範本（供測試與診斷）。
pub fn blank_template() -> Result<Deck> {
    Deck::from_package(Package::from_bytes(BLANK_TEMPLATE).map_err(Error::Ooxml)?)
        .map_err(Error::Ooxml)
}

#[cfg(test)]
mod tests {
    use super::*;
    use n2p_layout::{Line, Span};

    fn page() -> LayoutPage {
        LayoutPage {
            size_pt: (960.0, 540.0),
            blocks: vec![
                Block {
                    kind: BlockKind::ParagraphTitle,
                    bbox: BBox::new(60, 30, 660, 80),
                    text: "標題".into(),
                    lines: vec![Line {
                        spans: vec![Span {
                            text: Some("標題".into()),
                            image_path: None,
                            ..Default::default()
                        }],
                        bbox: None,
                        ..Default::default()
                    }],
                    direction: Default::default(),
                    font_hint: None,
                },
                Block {
                    kind: BlockKind::Text,
                    bbox: BBox::new(60, 200, 660, 260),
                    text: "內文".into(),
                    lines: vec![Line {
                        spans: vec![Span {
                            text: Some("內文".into()),
                            image_path: None,
                            ..Default::default()
                        }],
                        bbox: None,
                        ..Default::default()
                    }],
                    direction: Default::default(),
                    font_hint: None,
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn font_size_uses_line_width_for_chinese() {
        // 8 個全形字、框寬 336 pt → em 應約 42 pt，而不是舊公式的 336*0.75=252
        let mut block = Block::new(BlockKind::Text, BBox::new(0, 0, 336, 50));
        block.text = "提升學生正向幸福".into();
        block.lines = vec![n2p_layout::Line {
            spans: vec![n2p_layout::Span {
                text: Some(block.text.clone()),
                image_path: None,
                ..Default::default()
            }],
            bbox: Some(BBox::new(0, 0, 336, 50)),
            ..Default::default()
        }];
        let size = estimate_font_size(&block, 1.0);
        assert!((size - 42.0).abs() <= 1.0, "應約 42 pt，實際 {size}");
    }

    #[test]
    fn font_size_uses_line_pitch_for_multiline() {
        // 三行、行距 60 pt → em 應約 50 pt（60 / 1.2）
        let mut block = Block::new(BlockKind::Text, BBox::new(0, 0, 400, 160));
        block.text = "第一行\n第二行\n第三行".into();
        block.lines = (0..3)
            .map(|i| n2p_layout::Line {
                spans: vec![n2p_layout::Span {
                    text: Some(["第一行", "第二行", "第三行"][i].to_string()),
                    image_path: None,
                    ..Default::default()
                }],
                bbox: Some(BBox::new(0, i as i64 * 60, 150, i as i64 * 60 + 50)),
                ..Default::default()
            })
            .collect();
        let size = estimate_font_size(&block, 1.0);
        assert!((size - 50.0).abs() <= 2.0, "應約 50 pt，實際 {size}");
    }

    fn block_with_lines(boxes: &[(i64, i64)]) -> Block {
        let mut block = Block::new(BlockKind::Text, BBox::new(0, 0, 600, 200));
        block.lines = boxes
            .iter()
            .enumerate()
            .map(|(i, &(left, right))| n2p_layout::Line {
                spans: vec![n2p_layout::Span {
                    text: Some("字".repeat(((right - left) / 20) as usize)),
                    image_path: None,
                    ..Default::default()
                }],
                bbox: Some(BBox::new(left, i as i64 * 24, right, i as i64 * 24 + 20)),
                ..Default::default()
            })
            .collect();
        block
    }

    #[test]
    fn ragged_right_paragraph_is_left_aligned() {
        // 左緣齊、右緣參差（含子彈點後內縮 1 個字的續行）
        let block = block_with_lines(&[(100, 180), (100, 500), (120, 360)]);
        assert_eq!(body_alignment(&block, 20.0), Align::Left);
    }

    #[test]
    fn centered_lines_stay_centered() {
        // 中心對齊、左緣相差 6 個字
        let block = block_with_lines(&[(100, 500), (220, 380), (160, 440)]);
        assert_eq!(body_alignment(&block, 20.0), Align::Center);
    }

    #[test]
    fn single_or_same_width_lines_stay_centered() {
        assert_eq!(
            body_alignment(&block_with_lines(&[(100, 400)]), 20.0),
            Align::Center
        );
        // 等寬行：左緣與中心一樣齊，分不出來 → 維持原本的置中
        let block = block_with_lines(&[(100, 400), (102, 401)]);
        assert_eq!(body_alignment(&block, 20.0), Align::Center);
    }

    #[test]
    fn font_size_is_clamped_to_sane_range() {
        let mut block = Block::new(BlockKind::Text, BBox::new(0, 0, 2, 2));
        block.text = "x".into();
        block.lines = vec![n2p_layout::Line {
            spans: vec![n2p_layout::Span {
                text: Some("x".into()),
                image_path: None,
                ..Default::default()
            }],
            bbox: Some(BBox::new(0, 0, 2, 2)),
            ..Default::default()
        }];
        let size = estimate_font_size(&block, 1.0);
        assert!(size >= MIN_FONT_SIZE_PT, "實際 {size}");
        assert!(size <= MAX_FONT_SIZE_PT);
    }

    #[test]
    fn footer_watermark_is_skipped() {
        let mut block = Block::new(BlockKind::Footer, BBox::new(0, 0, 10, 10));
        block.text = "Made with NotebookLM".into();
        assert!(should_skip(&block));
        block.text = "第 1 頁".into();
        assert!(!should_skip(&block));
    }

    #[test]
    fn empty_text_is_skipped() {
        let block = Block::new(BlockKind::Text, BBox::new(0, 0, 10, 10));
        assert!(should_skip(&block));
    }

    #[test]
    fn blank_template_is_usable() {
        let deck = blank_template().unwrap();
        assert_eq!(deck.slide_count().unwrap(), 1);
        let names = n2p_ooxml::slide::shape_names(&deck.slide(0).unwrap()).unwrap();
        assert!(names.is_empty(), "範本不應含任何形狀，實際 {names:?}");
    }

    #[test]
    fn merge_scaled_maps_a_mask_onto_a_smaller_canvas() {
        let mut source = Mask::new(800, 400);
        for y in 200..280 {
            for x in 200..600 {
                source.set(x, y, true);
            }
        }
        let mut target = Mask::new(400, 200);
        merge_scaled(&mut target, &source);
        assert_eq!(target.bbox(), Some(BBox::new(100, 100, 300, 140)));
        assert_eq!(target.count(), 200 * 40);
    }

    fn page_with_square() -> RgbImage {
        let mut image = RgbImage::filled(1920, 1080, [250, 240, 210]);
        for y in 600..800 {
            for x in 1400..1600 {
                image.set_pixel(x, y, [180, 90, 40]);
            }
        }
        image
    }

    #[test]
    fn extract_objects_turns_a_standalone_shape_into_a_picture_below_the_text() {
        let layout = page();
        let image = page_with_square();
        let inputs = vec![PageInput {
            layout: &layout,
            image: &image,
            scene: None,
        }];
        let options = BuildOptions {
            extract_objects: true,
            ..BuildOptions::default()
        };
        let (deck, report) = build_deck(&inputs, &options).unwrap();

        assert_eq!(report.pages[0].pictures, 1);
        // 物件在最底層（文字之下）
        let doc = deck.slide(0).unwrap();
        let kinds = n2p_ooxml::slide::shape_kinds(&doc).unwrap();
        assert_eq!(kinds, vec!["p:pic", "p:sp", "p:sp"], "實際 {kinds:?}");
    }

    #[test]
    fn objects_are_not_extracted_unless_requested() {
        let layout = page();
        let image = page_with_square();
        let inputs = vec![PageInput {
            layout: &layout,
            image: &image,
            scene: None,
        }];
        let (_, report) = build_deck(&inputs, &BuildOptions::default()).unwrap();
        assert_eq!(report.pages[0].pictures, 0);
    }

    #[test]
    fn builds_one_slide_per_page_with_text_and_background() {
        let layout = page();
        let image = RgbImage::filled(1920, 1080, [240, 240, 240]);
        let inputs = vec![
            PageInput {
                layout: &layout,
                image: &image,
                scene: None,
            },
            PageInput {
                layout: &layout,
                image: &image,
                scene: None,
            },
        ];
        let (deck, report) = build_deck(&inputs, &BuildOptions::default()).unwrap();

        assert_eq!(deck.slide_count().unwrap(), 2);
        assert_eq!(report.pages.len(), 2);
        assert_eq!(report.pages[0].text_boxes, 2);
        assert_eq!(report.slide_size, SlideSize::Screen16x9);

        for index in 0..2 {
            let doc = deck.slide(index).unwrap();
            assert!(
                n2p_ooxml::slide::background(&doc).is_some(),
                "第 {index} 頁應有背景"
            );
            let names = n2p_ooxml::slide::shape_names(&doc).unwrap();
            assert_eq!(
                names,
                vec![
                    "Block_paragraph_title".to_string(),
                    "Block_text".to_string()
                ]
            );
            assert!(n2p_ooxml::slide::background_blip_rid(&doc).is_some());
        }
    }

    #[test]
    fn foreground_blocks_become_pictures_below_text() {
        let layout = LayoutPage {
            size_pt: (960.0, 540.0),
            blocks: vec![
                Block::new(BlockKind::Text, BBox::new(10, 10, 100, 40)),
                Block::new(BlockKind::Image, BBox::new(200, 200, 400, 400)),
            ],
            ..Default::default()
        };
        let image = RgbImage::filled(1920, 1080, [120, 130, 140]);
        let (deck, report) = build_deck(
            &[PageInput {
                layout: &layout,
                image: &image,
                scene: None,
            }],
            &BuildOptions::default(),
        )
        .unwrap();

        assert_eq!(report.pages[0].pictures, 1);
        let doc = deck.slide(0).unwrap();
        let kinds = n2p_ooxml::slide::shape_kinds(&doc).unwrap();
        assert_eq!(
            kinds.first(),
            Some(&"p:pic"),
            "圖片應在最底層，實際 {kinds:?}"
        );
    }

    #[test]
    fn inpaint_erase_preserves_coloured_background_better_than_flat_fill() {
        // 重現第 1 頁的白斑：文字只有一部分壓在藍色方塊上，其餘在白色背景上。
        // 邊緣像素以白色居多 → 純色填色會整塊填白，把藍色方塊挖出一個白洞。
        let mut image = RgbImage::filled(400, 200, [255, 255, 255]);
        let blue = [80u8, 150, 220];
        for y in 60..140 {
            for x in 100..200 {
                image.set_pixel(x, y, blue);
            }
        }
        let text_bbox = BBox::new(150, 80, 300, 120);
        // 黑色「文字」只出現在藍色方塊內的那一段
        for y in 85..115 {
            for x in 155..195 {
                image.set_pixel(x, y, [0, 0, 0]);
            }
        }

        let mut block = Block::new(BlockKind::Text, text_bbox);
        block.text = "文字文字文字".into();
        block.lines = vec![n2p_layout::Line {
            spans: vec![n2p_layout::Span {
                text: Some(block.text.clone()),
                image_path: None,
                ..Default::default()
            }],
            bbox: Some(text_bbox),
            ..Default::default()
        }];
        let layout = LayoutPage {
            size_pt: (400.0, 200.0),
            blocks: vec![block],
            ..Default::default()
        };
        let base = BuildOptions {
            background_resolution: BackgroundResolution::FullImage,
            text_mode: TextMode::Erase,
            ..Default::default()
        };

        let background_of = |mode: EraseMode| -> RgbImage {
            let options = BuildOptions {
                erase_mode: mode,
                ..base.clone()
            };
            let (deck, _) = build_deck(
                &[PageInput {
                    layout: &layout,
                    image: &image,
                    scene: None,
                }],
                &options,
            )
            .unwrap();
            let media = deck
                .package()
                .part_names()
                .find(|p| p.starts_with("ppt/media/"))
                .expect("應有背景影像")
                .to_owned();
            RgbImage::from_png_bytes(deck.package().part(&media).unwrap()).unwrap()
        };

        let flat = background_of(EraseMode::Flat);
        let inpainted = background_of(EraseMode::Inpaint);

        // 兩者都必須把黑字弄掉
        assert!(
            flat.pixel(175, 100)[0] > 100,
            "Flat 應移除黑字，實際 {:?}",
            flat.pixel(175, 100)
        );
        assert!(
            inpainted.pixel(175, 100)[0] > 100,
            "Inpaint 應移除黑字，實際 {:?}",
            inpainted.pixel(175, 100)
        );

        // 關鍵差異：該處真正的背景是藍色，插值版本應接近它，填色版本會填成白色
        let distance = |a: [u8; 3], b: [u8; 3]| -> i32 {
            a.iter()
                .zip(b.iter())
                .map(|(x, y)| (*x as i32 - *y as i32).abs())
                .max()
                .unwrap()
        };
        let flat_pixel = flat.pixel(175, 100);
        let inpainted_pixel = inpainted.pixel(175, 100);
        assert!(
            distance(inpainted_pixel, blue) < distance(flat_pixel, blue),
            "插值應更接近背景藍：inpaint={inpainted_pixel:?} flat={flat_pixel:?} 藍={blue:?}"
        );
        assert!(
            distance(flat_pixel, blue) > 60,
            "這個情境下 Flat 應該明顯偏離藍色（重現白斑），實際 {flat_pixel:?}"
        );
    }

    /// 在區域內畫出「像文字」的垂直細條紋（實心方塊屬於低頻，不會被遮罩判為筆畫）。
    fn draw_glyph_stripes(image: &mut RgbImage, bbox: BBox, color: [u8; 3]) {
        for y in bbox.top..bbox.bottom {
            for x in bbox.left..bbox.right {
                if (x - bbox.left) % 24 < 3 {
                    image.set_pixel(x as u32, y as u32, color);
                }
            }
        }
    }

    /// 區域平均亮度，用來判斷「筆畫有沒有被擦掉」。
    fn mean_luma(image: &RgbImage, bbox: BBox) -> f64 {
        let mut sum = 0f64;
        let mut count = 0f64;
        for y in bbox.top..bbox.bottom {
            for x in bbox.left..bbox.right {
                let p = image.pixel(x as u32, y as u32);
                sum += 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
                count += 1.0;
            }
        }
        sum / count.max(1.0)
    }

    #[test]
    fn bullet_only_block_is_skipped_and_left_in_background() {
        // 第 7 頁的 `◎`：Vision 把它讀成一個獨立文字區塊。
        // 它應該被跳過（不產生文字框），而且**不能被擦除** —— 原稿的圖示要留在背景。
        let mut bullet = Block::new(BlockKind::Text, BBox::new(100, 100, 120, 130));
        bullet.text = "◎".into();
        bullet.lines = vec![n2p_layout::Line {
            spans: vec![n2p_layout::Span {
                text: Some("◎".into()),
                image_path: None,
                ..Default::default()
            }],
            bbox: Some(bullet.bbox),
            ..Default::default()
        }];
        let mut body = Block::new(BlockKind::Text, BBox::new(200, 100, 380, 140));
        body.text = "差異的根源".into();
        body.lines = vec![n2p_layout::Line {
            spans: vec![n2p_layout::Span {
                text: Some("差異的根源".into()),
                image_path: None,
                ..Default::default()
            }],
            bbox: Some(body.bbox),
            ..Default::default()
        }];

        let layout = LayoutPage {
            size_pt: (400.0, 200.0),
            blocks: vec![bullet, body],
            ..Default::default()
        };
        let mut image = RgbImage::filled(400, 200, [255, 255, 255]);
        // 子彈點位置畫一個紅色圓（模擬原稿的圖示）
        for y in 100..130 {
            for x in 100..120 {
                image.set_pixel(x, y, [200, 40, 40]);
            }
        }
        // 內文位置畫「像文字」的細條紋
        let text_bbox = BBox::new(205, 105, 375, 135);
        draw_glyph_stripes(&mut image, text_bbox, [0, 0, 0]);

        let options = BuildOptions {
            background_resolution: BackgroundResolution::FullImage,
            text_mode: TextMode::Erase,
            ..Default::default()
        };
        let (deck, report) = build_deck(
            &[PageInput {
                layout: &layout,
                image: &image,
                scene: None,
            }],
            &options,
        )
        .unwrap();

        assert_eq!(report.pages[0].text_boxes, 1, "只有內文該變成文字框");
        assert_eq!(report.pages[0].skipped_text, 1, "純符號區塊應被跳過");

        let media = deck
            .package()
            .part_names()
            .find(|p| p.starts_with("ppt/media/"))
            .unwrap()
            .to_owned();
        let background = RgbImage::from_png_bytes(deck.package().part(&media).unwrap()).unwrap();

        // 圖示必須原樣保留
        assert_eq!(
            background.pixel(110, 115),
            [200, 40, 40],
            "子彈點圖示不該被擦除"
        );
        // 內文的筆畫必須被擦掉（用平均亮度判斷，單點可能剛好落在條紋間隙）
        assert!(
            mean_luma(&background, text_bbox) > mean_luma(&image, text_bbox) + 20.0,
            "內文筆畫應被擦除：擦除前 {:.0}、擦除後 {:.0}",
            mean_luma(&image, text_bbox),
            mean_luma(&background, text_bbox)
        );
    }

    #[test]
    fn leading_bullet_is_stripped_from_text_but_kept_on_background() {
        let mut block = Block::new(BlockKind::Text, BBox::new(100, 100, 400, 140));
        block.text = "◎ 差異的根源".into();
        block.lines = vec![n2p_layout::Line {
            spans: vec![n2p_layout::Span {
                text: Some(block.text.clone()),
                image_path: None,
                ..Default::default()
            }],
            bbox: Some(block.bbox),
            ..Default::default()
        }];
        let layout = LayoutPage {
            size_pt: (400.0, 200.0),
            blocks: vec![block],
            ..Default::default()
        };
        // 幾何要接近真實比例：子彈點約 1 em、間隙約 0.5 em。
        // 這個區塊的 em 粗估為 (400-100)/5 = 60 px。
        let mut image = RgbImage::filled(400, 200, [255, 255, 255]);
        for y in 100..140 {
            for x in 100..160 {
                image.set_pixel(x, y, [200, 40, 40]); // 子彈點（1 em）
            }
        }
        let text_bbox = BBox::new(190, 100, 395, 140);
        draw_glyph_stripes(&mut image, text_bbox, [0, 0, 0]); // 文字（間隙 0.5 em）

        let options = BuildOptions {
            background_resolution: BackgroundResolution::FullImage,
            text_mode: TextMode::Erase,
            ..Default::default()
        };
        let (deck, _) = build_deck(
            &[PageInput {
                layout: &layout,
                image: &image,
                scene: None,
            }],
            &options,
        )
        .unwrap();

        // 文字框不該含子彈點字元
        let names = n2p_ooxml::slide::text_shapes(&deck.slide(0).unwrap()).unwrap();
        assert_eq!(names.len(), 1);
        assert_eq!(names[0].text, "差異的根源", "行首符號應被剝掉");

        let media = deck
            .package()
            .part_names()
            .find(|p| p.starts_with("ppt/media/"))
            .unwrap()
            .to_owned();
        let background = RgbImage::from_png_bytes(deck.package().part(&media).unwrap()).unwrap();
        assert_eq!(
            background.pixel(130, 120),
            [200, 40, 40],
            "擦除要從文字起點開始，子彈點必須留在背景"
        );
        assert!(
            mean_luma(&background, text_bbox) > mean_luma(&image, text_bbox) + 20.0,
            "文字筆畫應被擦除：擦除前 {:.0}、擦除後 {:.0}",
            mean_luma(&image, text_bbox),
            mean_luma(&background, text_bbox)
        );
    }

    #[test]
    fn cover_mode_leaves_the_background_untouched() {
        // 覆蓋式的架構優點：背景圖完全不動，所以圖示、裝飾不可能被破壞。
        let mut block = Block::new(BlockKind::Text, BBox::new(100, 100, 300, 140));
        block.text = "測試文字".into();
        block.lines = vec![n2p_layout::Line {
            spans: vec![n2p_layout::Span {
                text: Some(block.text.clone()),
                image_path: None,
                ..Default::default()
            }],
            bbox: Some(block.bbox),
            ..Default::default()
        }];
        let layout = LayoutPage {
            size_pt: (400.0, 200.0),
            blocks: vec![block],
            ..Default::default()
        };
        let mut image = RgbImage::filled(400, 200, [255, 255, 255]);
        for y in 100..140 {
            for x in 100..300 {
                image.set_pixel(x, y, [0, 0, 0]);
            }
        }

        let options = BuildOptions {
            background_resolution: BackgroundResolution::FullImage,
            text_mode: TextMode::Cover,
            ..Default::default()
        };
        let (deck, _) = build_deck(
            &[PageInput {
                layout: &layout,
                image: &image,
                scene: None,
            }],
            &options,
        )
        .unwrap();

        let media = deck
            .package()
            .part_names()
            .find(|p| p.starts_with("ppt/media/"))
            .unwrap()
            .to_owned();
        let background = RgbImage::from_png_bytes(deck.package().part(&media).unwrap()).unwrap();
        assert_eq!(background, image, "覆蓋式不該改動背景任何一個像素");

        // 但文字框本身要帶底色，否則原稿文字會露出來
        let doc = deck.slide(0).unwrap();
        let sp = doc
            .root
            .path(&["p:sld", "p:cSld", "p:spTree"])
            .unwrap()
            .elements("p:sp")
            .next()
            .unwrap();
        assert!(
            sp.path(&["p:spPr", "a:solidFill"]).is_some(),
            "覆蓋式的文字框必須有不透明底色"
        );
    }

    #[test]
    fn low_contrast_text_is_erased_not_skipped() {
        // CH7 第 3 頁的失敗案例：白字壓在淺色木地板上，對比很低。
        // 舊版「顏色距離」在這裡失效，只好退回透明文字；改用
        // Otsu ∪ 自適應之後應該能直接把筆畫擦掉。
        let mut block = Block::new(BlockKind::Text, BBox::new(100, 100, 300, 140));
        block.text = "測試文字".into();
        block.lines = vec![n2p_layout::Line {
            spans: vec![n2p_layout::Span {
                text: Some(block.text.clone()),
                image_path: None,
                ..Default::default()
            }],
            bbox: Some(block.bbox),
            ..Default::default()
        }];
        let layout = LayoutPage {
            size_pt: (400.0, 200.0),
            blocks: vec![block],
            ..Default::default()
        };

        // 淺色背景 + 只亮一點點的「文字」條紋
        let mut image = RgbImage::filled(400, 200, [150, 145, 140]);
        draw_glyph_stripes(&mut image, BBox::new(100, 100, 300, 140), [205, 200, 195]);
        let before = image.clone();
        let text_bbox = BBox::new(100, 100, 300, 140);

        let options = BuildOptions {
            background_resolution: BackgroundResolution::FullImage,
            text_mode: TextMode::Erase,
            ..Default::default()
        };
        let (deck, _) = build_deck(
            &[PageInput {
                layout: &layout,
                image: &image,
                scene: None,
            }],
            &options,
        )
        .unwrap();

        let media = deck
            .package()
            .part_names()
            .find(|p| p.starts_with("ppt/media/"))
            .unwrap()
            .to_owned();
        let background = RgbImage::from_png_bytes(deck.package().part(&media).unwrap()).unwrap();

        assert_ne!(background, before, "低對比文字也應該被擦除");
        assert!(
            mean_luma(&background, text_bbox) < mean_luma(&before, text_bbox) - 5.0,
            "筆畫應被抹掉：擦除前 {:.0}、擦除後 {:.0}",
            mean_luma(&before, text_bbox),
            mean_luma(&background, text_bbox)
        );

        // 文字框不該是透明的 —— 這次是真的把它換掉了
        let xml =
            String::from_utf8_lossy(&n2p_ooxml::xml::to_bytes(&deck.slide(0).unwrap()).unwrap())
                .to_string();
        assert!(!xml.contains("<a:alpha val=\"0\"/>"), "不該設為透明文字");
    }

    #[test]
    fn text_is_erased_when_background_is_downscaled_to_page_size() {
        // 預設背景解析度會把頁面影像縮成頁面尺寸；筆畫遮罩卻是用原圖尺寸算的。
        // 沒換算時遮罩座標全部落在影像外，文字一個像素都不會被擦掉。
        let mut block = Block::new(BlockKind::Text, BBox::new(100, 100, 300, 140));
        block.text = "測試文字".into();
        block.lines = vec![n2p_layout::Line {
            spans: vec![n2p_layout::Span {
                text: Some(block.text.clone()),
                image_path: None,
                ..Default::default()
            }],
            bbox: Some(block.bbox),
            ..Default::default()
        }];
        let layout = LayoutPage {
            size_pt: (400.0, 200.0),
            blocks: vec![block],
            ..Default::default()
        };
        // 原圖是頁面的 2 倍
        let background_color = [150u8, 145, 140];
        let mut image = RgbImage::filled(800, 400, background_color);
        draw_glyph_stripes(&mut image, BBox::new(200, 200, 600, 280), [250, 250, 250]);

        let options = BuildOptions {
            background_resolution: BackgroundResolution::PageSize,
            text_mode: TextMode::Erase,
            ..Default::default()
        };
        let (deck, _) = build_deck(
            &[PageInput {
                layout: &layout,
                image: &image,
                scene: None,
            }],
            &options,
        )
        .unwrap();
        let media = deck
            .package()
            .part_names()
            .find(|p| p.starts_with("ppt/media/"))
            .unwrap()
            .to_owned();
        let background = RgbImage::from_png_bytes(deck.package().part(&media).unwrap()).unwrap();
        assert_eq!((background.width, background.height), (400, 200));

        let plain = RgbImage::filled(400, 200, background_color);
        let text_bbox = BBox::new(100, 100, 300, 140);
        let residual = mean_luma(&background, text_bbox) - mean_luma(&plain, text_bbox);
        assert!(
            residual.abs() < 4.0,
            "筆畫應被擦掉，殘留亮度差 {residual:.1}"
        );
    }

    #[test]
    fn empty_input_is_rejected() {
        assert!(matches!(
            build_deck(&[], &BuildOptions::default()),
            Err(Error::NoPages)
        ));
    }

    #[test]
    fn full_image_background_keeps_resolution() {
        let layout = page();
        let image = RgbImage::filled(1920, 1080, [1, 2, 3]);
        let options = BuildOptions {
            background_resolution: BackgroundResolution::FullImage,
            erase_background_regions: false,
            ..Default::default()
        };
        let (deck, _) = build_deck(
            &[PageInput {
                layout: &layout,
                image: &image,
                scene: None,
            }],
            &options,
        )
        .unwrap();
        let media = deck
            .package()
            .part_names()
            .find(|p| p.starts_with("ppt/media/"))
            .expect("應有背景影像")
            .to_owned();
        let bytes = deck.package().part(&media).unwrap();
        let decoded = RgbImage::from_png_bytes(bytes).unwrap();
        assert_eq!((decoded.width, decoded.height), (1920, 1080));
    }

    #[test]
    fn vertical_cjk_block_emits_ea_vert_text_box() {
        let mut block = Block::new(BlockKind::Text, BBox::new(80, 60, 120, 260));
        block.text = "「直排測試！」".into();
        block.direction = TextDirection::VerticalEa;
        block.lines = vec![Line {
            spans: vec![Span::text_only(block.text.clone())],
            bbox: Some(block.bbox),
            ..Default::default()
        }];
        let layout = LayoutPage {
            size_pt: (400.0, 300.0),
            blocks: vec![block],
            ..Default::default()
        };
        let mut image = RgbImage::filled(400, 300, [250, 250, 250]);
        draw_glyph_stripes(&mut image, BBox::new(82, 65, 118, 255), [20, 20, 20]);

        let (deck, report) = build_deck(
            &[PageInput {
                layout: &layout,
                image: &image,
                scene: None,
            }],
            &BuildOptions::default(),
        )
        .unwrap();
        assert_eq!(report.pages[0].text_boxes, 1);
        let xml =
            String::from_utf8(n2p_ooxml::xml::to_bytes(&deck.slide(0).unwrap()).unwrap()).unwrap();
        assert!(
            xml.contains("vert=\"eaVert\""),
            "直排文字框應含 vert=\"eaVert\""
        );
    }

    #[test]
    fn right_aligned_attribution_and_bullets_emit_expected_xml() {
        let mut bullets = Block::new(BlockKind::Text, BBox::new(60, 80, 420, 180));
        bullets.text = "• 第一點\n續行內容\n• 第二點".into();
        bullets.lines = vec![
            Line {
                spans: vec![Span::text_only("• 第一點")],
                bbox: Some(BBox::new(60, 80, 360, 105)),
                bullet: Some('•'),
                ..Default::default()
            },
            Line {
                spans: vec![Span::text_only("續行內容")],
                bbox: Some(BBox::new(85, 112, 320, 137)),
                is_continuation: true,
                ..Default::default()
            },
            Line {
                spans: vec![Span::text_only("• 第二點")],
                bbox: Some(BBox::new(60, 145, 340, 170)),
                bullet: Some('•'),
                ..Default::default()
            },
        ];

        let mut quote = Block::new(BlockKind::Text, BBox::new(560, 420, 880, 450));
        quote.text = "—— 某某作者".into();
        quote.lines = vec![Line {
            spans: vec![Span::text_only("—— 某某作者")],
            bbox: Some(quote.bbox),
            ..Default::default()
        }];

        let layout = LayoutPage {
            size_pt: (960.0, 540.0),
            blocks: vec![bullets, quote],
            ..Default::default()
        };
        let image = RgbImage::filled(960, 540, [255, 255, 255]);
        let (deck, report) = build_deck(
            &[PageInput {
                layout: &layout,
                image: &image,
                scene: None,
            }],
            &BuildOptions::default(),
        )
        .unwrap();
        assert_eq!(report.pages[0].text_boxes, 2);
        let xml =
            String::from_utf8(n2p_ooxml::xml::to_bytes(&deck.slide(0).unwrap()).unwrap()).unwrap();
        assert!(xml.contains("<a:buChar char=\"•\"/>"), "應輸出原生項目符號");
        assert!(xml.contains("<a:br/>"), "續行應在同一段落以 <a:br/> 分隔");
        assert!(xml.contains("algn=\"r\""), "右下署名應靠右對齊");
        assert!(!xml.contains("• 第一點"), "行首圓點不應與 buChar 重複");
    }

    #[test]
    fn inline_highlight_emits_highlight_xml_and_erases_yellow_bar() {
        let mut block = Block::new(BlockKind::Text, BBox::new(60, 100, 340, 140));
        block.text = "普通重點詞語".into();
        block.lines = vec![Line {
            spans: vec![
                Span {
                    text: Some("普通".into()),
                    bbox: Some(BBox::new(60, 100, 140, 140)),
                    ..Default::default()
                },
                Span {
                    text: Some("重點".into()),
                    bbox: Some(BBox::new(140, 100, 240, 140)),
                    highlight: Some([255, 240, 80]),
                    ..Default::default()
                },
                Span {
                    text: Some("詞語".into()),
                    bbox: Some(BBox::new(240, 100, 340, 140)),
                    ..Default::default()
                },
            ],
            bbox: Some(block.bbox),
            ..Default::default()
        }];

        let mut image = RgbImage::filled(400, 200, [255, 255, 255]);
        // 在中間畫黃色螢光條 + 黑色文字條紋
        for y in 100..140 {
            for x in 140..240 {
                image.set_pixel(x, y, [255, 240, 80]);
            }
        }
        draw_glyph_stripes(&mut image, BBox::new(65, 105, 335, 135), [20, 20, 20]);

        let layout = LayoutPage {
            size_pt: (400.0, 200.0),
            blocks: vec![block],
            ..Default::default()
        };
        let options = BuildOptions {
            background_resolution: BackgroundResolution::FullImage,
            ..Default::default()
        };
        let (deck, _) = build_deck(
            &[PageInput {
                layout: &layout,
                image: &image,
                scene: None,
            }],
            &options,
        )
        .unwrap();

        let xml =
            String::from_utf8(n2p_ooxml::xml::to_bytes(&deck.slide(0).unwrap()).unwrap()).unwrap();
        assert!(xml.contains("<a:highlight>"), "應輸出行內螢光標記");

        let media = deck
            .package()
            .part_names()
            .find(|p| p.starts_with("ppt/media/"))
            .unwrap()
            .to_owned();
        let bg = RgbImage::from_png_bytes(deck.package().part(&media).unwrap()).unwrap();
        let p = bg.pixel(190, 120);
        assert!(p[2] > 220, "黃色螢光條應被從背景抹除回白色，實際 {p:?}");
    }

    #[test]
    fn custom_inpaint_hook_runs_for_textured_background() {
        let mut block = Block::new(BlockKind::Text, BBox::new(80, 60, 320, 120));
        block.text = "紋理背景文字".into();
        block.lines = vec![Line {
            spans: vec![Span::text_only(block.text.clone())],
            bbox: Some(block.bbox),
            ..Default::default()
        }];
        let layout = LayoutPage {
            size_pt: (400.0, 200.0),
            blocks: vec![block],
            ..Default::default()
        };
        // 多色階雜訊紋理背景（mad >= 8.0）+ 深色筆畫
        let mut image = RgbImage::filled(400, 200, [140, 140, 140]);
        for y in 0..200u32 {
            for x in 0..400u32 {
                let v = (80 + ((x * 17 + y * 31) % 120)) as u8;
                image.set_pixel(x, y, [v, v, v]);
            }
        }
        draw_glyph_stripes(&mut image, BBox::new(85, 65, 315, 115), [10, 10, 10]);

        let mut called = 0usize;
        let mut hook = |_img: &mut RgbImage, mask: &Mask| -> Result<()> {
            assert!(!mask.is_empty());
            called += 1;
            Ok(())
        };
        let options = BuildOptions {
            background_resolution: BackgroundResolution::FullImage,
            ..Default::default()
        };
        build_deck_with_hooks(
            &[PageInput {
                layout: &layout,
                image: &image,
                scene: None,
            }],
            &options,
            &mut |_| true,
            Some(&mut hook),
        )
        .unwrap();
        assert_eq!(called, 1, "複雜紋理頁面應整頁呼叫一次自訂修補回呼");
    }
}
