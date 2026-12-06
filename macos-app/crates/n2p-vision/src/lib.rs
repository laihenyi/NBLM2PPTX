//! macOS Vision OCR → [`n2p_layout::LayoutPage`] 與富版面結構 [`RichVisionBlock`]。
//!
//! 這是取代 Windows 版「微軟電腦管家智慧圈選」的那一層：在裝置端辨識文字與邊界框，
//! 不上傳任何影像，也不需要外部服務。
//!
//! ## 座標
//!
//! Vision 的 `boundingBox` 是**正規化**且**原點在左下、y 向上**；這裡轉成
//! 「pt、原點左上、y 向下」，與其他 provider 一致。

use n2p_core::{BBox, RgbImage};
use n2p_layout::{
    Block, BlockKind, Error as LayoutError, LayoutPage, LayoutProvider, Line, ParagraphAlign,
    Result as LayoutResult, Span, TextDirection,
};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod vertical;
#[cfg(target_os = "windows")]
mod windows;

/// 一筆辨識結果。
#[derive(Debug, Clone, PartialEq)]
pub struct Observation {
    pub text: String,
    /// 0.0 ~ 1.0。
    pub confidence: f32,
    /// 正規化邊界框：`(x, y, width, height)`，**原點左上、y 向下**。
    pub bbox_norm: (f64, f64, f64, f64),
    /// 逐字正規化邊界框：`(char, (x, y, width, height))`，原點左上、y 向下。
    pub char_boxes_norm: Vec<(char, (f64, f64, f64, f64))>,
}

/// 區塊對齊方式（從多行幾何或頁面位置推斷）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VisionAlign {
    #[default]
    Auto,
    Left,
    Center,
    Right,
}

/// 文字書寫方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VisionDirection {
    #[default]
    Horizontal,
    VerticalEa,
}

/// 富版面資訊的單行文字（含逐字座標與信心度）。
#[derive(Debug, Clone, PartialEq)]
pub struct RichVisionLine {
    pub text: String,
    pub bbox: BBox,
    pub bbox_norm: (f64, f64, f64, f64),
    pub char_boxes: Vec<(char, BBox)>,
    pub char_boxes_norm: Vec<(char, (f64, f64, f64, f64))>,
    pub confidence: f32,
}

/// 富版面資訊的文字區塊（含對齊、直橫排與逐字框）。
#[derive(Debug, Clone, PartialEq)]
pub struct RichVisionBlock {
    pub bbox: BBox,
    pub bbox_norm: (f64, f64, f64, f64),
    pub text: String,
    pub lines: Vec<RichVisionLine>,
    pub align: VisionAlign,
    pub direction: VisionDirection,
}

impl RichVisionBlock {
    /// 轉成標準 [`n2p_layout::Block`]，完整保留直橫排、對齊、項目符號與逐字座標。
    pub fn to_layout_block(&self) -> Block {
        let mut block = Block::new(BlockKind::Text, self.bbox);
        block.text = self.text.clone();
        block.direction = match self.direction {
            VisionDirection::Horizontal => TextDirection::Horizontal,
            VisionDirection::VerticalEa => TextDirection::VerticalEa,
        };
        let block_align = match self.align {
            VisionAlign::Auto => ParagraphAlign::Auto,
            VisionAlign::Left => ParagraphAlign::Left,
            VisionAlign::Center => ParagraphAlign::Center,
            VisionAlign::Right => ParagraphAlign::Right,
        };
        let mut in_bullet_item = false;
        let mut prev_bullet_left: Option<i64> = None;
        let mut heading_left: Option<i64> = None;
        block.lines = self
            .lines
            .iter()
            .map(|line| {
                let trimmed = line.text.trim();
                let bullet = trimmed.chars().next().filter(|c| {
                    matches!(
                        c,
                        '•' | '‧'
                            | '∙'
                            | '◦'
                            | '○'
                            | '●'
                            | '◎'
                            | '◇'
                            | '◆'
                            | '■'
                            | '□'
                            | '▪'
                            | '▫'
                            | '▸'
                            | '‣'
                            | '⁃'
                            | '·'
                    )
                });
                let looks_like_subheading = trimmed.ends_with('：')
                    || trimmed.ends_with(':')
                    || starts_with_section_number(trimmed);
                let is_continuation = if bullet.is_some() {
                    in_bullet_item = true;
                    prev_bullet_left = Some(line.bbox.left);
                    false
                } else if looks_like_subheading {
                    in_bullet_item = false;
                    heading_left =
                        Some(heading_left.map_or(line.bbox.left, |hl| hl.min(line.bbox.left)));
                    false
                } else if in_bullet_item {
                    let line_h = line.bbox.height().max(1);
                    let aligned_with_heading =
                        heading_left.is_some_and(|hl| (line.bbox.left - hl).abs() <= line_h / 2);
                    let indented_after_bullet = prev_bullet_left.is_some_and(|bl| {
                        line.bbox.left >= bl + line_h / 4 && line.bbox.left <= bl + line_h * 3
                    });
                    let cont = !aligned_with_heading && indented_after_bullet;
                    if !cont {
                        in_bullet_item = false;
                    }
                    cont
                } else {
                    heading_left =
                        Some(heading_left.map_or(line.bbox.left, |hl| hl.min(line.bbox.left)));
                    false
                };
                let spans = if !line.char_boxes.is_empty() {
                    line.char_boxes
                        .iter()
                        .map(|(ch, cb)| Span {
                            text: Some(ch.to_string()),
                            bbox: Some(*cb),
                            ..Default::default()
                        })
                        .collect()
                } else {
                    vec![Span::text_only(line.text.clone())]
                };
                Line {
                    spans,
                    bbox: Some(line.bbox),
                    align: block_align,
                    bullet,
                    is_continuation,
                }
            })
            .collect();
        block
    }
}

/// 辨識設定。
#[derive(Debug, Clone)]
pub struct VisionConfig {
    /// 語言優先序，例如 `["zh-Hant", "en-US"]`。
    pub languages: Vec<String>,
    /// `true` 用 `Accurate`（預設），`false` 用 `Fast`。
    pub accurate: bool,
    /// 是否開啟語言校正。
    pub language_correction: bool,
    /// 最小文字高度（相對於影像高度的比例）。太小的文字會被忽略。
    pub minimum_text_height: f32,
    /// 低於此信心度的觀測會被丟棄。
    pub min_confidence: f32,
    /// 是否把相鄰的行合併成一個區塊（讓文字框數量接近 MinerU 的區塊數）。
    pub group_lines: bool,
}

impl Default for VisionConfig {
    fn default() -> Self {
        Self {
            languages: vec!["zh-Hant".to_owned(), "en-US".to_owned()],
            accurate: true,
            language_correction: true,
            minimum_text_height: 0.008,
            min_confidence: 0.3,
            group_lines: true,
        }
    }
}

/// 錯誤型別。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Vision OCR 不支援此平台（支援 macOS 與 Windows）")]
    Unsupported,

    #[error("Vision 執行失敗：{0}")]
    Vision(String),

    #[error("編碼影像失敗：{0}")]
    Encode(String),

    #[error("頁面尺寸與影像數量不符：{pages} vs {images}")]
    PageCountMismatch { pages: usize, images: usize },
}

pub type Result<T> = std::result::Result<T, Error>;

/// 對一張影像做文字辨識（含直排 CJK 回退偵測）。
pub fn recognize(image: &RgbImage, config: &VisionConfig) -> Result<Vec<Observation>> {
    let png = image.to_png().map_err(|e| Error::Encode(e.to_string()))?;
    let mut observations = recognize_png(&png, config)?;
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let extra = vertical::recognize_vertical_cjk_fallback(image, &observations, config);
        observations.extend(extra);
    }
    Ok(observations)
}

/// 對 PNG bytes 做文字辨識。
pub fn recognize_png(png: &[u8], config: &VisionConfig) -> Result<Vec<Observation>> {
    #[cfg(target_os = "macos")]
    {
        macos::recognize_png(png, config)
    }
    #[cfg(target_os = "windows")]
    {
        windows::recognize_png(png, config)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (png, config);
        Err(Error::Unsupported)
    }
}

#[inline]
fn is_cjk_or_fullwidth(ch: char) -> bool {
    is_cjk_char(ch)
        || matches!(
            ch as u32,
            0x3000..=0x303F | 0xFF00..=0xFFEF | 0x2010..=0x2027
        )
}

pub(crate) type PixelRect = (f64, f64, f64, f64);

/// 將單行 OCR 詞塊（像素座標 `(x, y, w, h)`，原點左上）組裝為一或多個正規化 [`Observation`]。
///
/// - 遇大水平間距（`> 1.6 × 平均字高`）切分為不同欄位的獨立觀測，避免跨欄或跨表格儲存格黏連。
/// - 相鄰 CJK／全形字元不補空白（修正 Windows OCR 在中文字間插入空白的特性）；
///   相鄰拉丁詞塊有間距時保留單一空白並內插空白字元框。
#[allow(dead_code)]
pub(crate) fn assemble_word_observations(
    words: &[(String, PixelRect)],
    img_w: f64,
    img_h: f64,
) -> Vec<Observation> {
    if words.is_empty() || img_w <= 0.0 || img_h <= 0.0 {
        return Vec::new();
    }

    let mut valid: Vec<(&str, PixelRect)> = words
        .iter()
        .filter(|(t, (_, _, w, h))| !t.is_empty() && *w > 0.0 && *h > 0.0)
        .map(|(t, r)| (t.as_str(), *r))
        .collect();
    if valid.is_empty() {
        return Vec::new();
    }
    valid.sort_by(|a, b| {
        a.1.0
            .partial_cmp(&b.1.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let avg_h = valid.iter().map(|(_, (_, _, _, h))| *h).sum::<f64>() / valid.len() as f64;
    let col_split_gap = (avg_h * 1.6).max(8.0);
    let space_gap = avg_h * 0.18;

    let mut groups: Vec<Vec<(&str, PixelRect)>> = Vec::new();
    for item in valid {
        if let Some(last_group) = groups.last_mut() {
            let (_, (px, _, pw, _)) = *last_group.last().unwrap();
            let gap = item.1.0 - (px + pw);
            if gap > col_split_gap {
                groups.push(vec![item]);
            } else {
                last_group.push(item);
            }
        } else {
            groups.push(vec![item]);
        }
    }

    let mut out = Vec::with_capacity(groups.len());
    for group in groups {
        let mut text = String::new();
        let mut char_boxes_norm = Vec::new();
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;

        let mut prev_end: Option<(char, f64, f64, f64)> = None;
        for (word, (wx, wy, ww, wh)) in group {
            let first_ch = word.chars().next().unwrap();
            if let Some((prev_ch, prev_right, prev_y, prev_h)) = prev_end {
                let gap = wx - prev_right;
                let need_space = if is_cjk_or_fullwidth(prev_ch) || is_cjk_or_fullwidth(first_ch) {
                    false
                } else {
                    gap > space_gap
                        || (prev_ch.is_ascii_alphanumeric() && first_ch.is_ascii_alphanumeric())
                };
                if need_space {
                    text.push(' ');
                    let sx = prev_right.min(wx);
                    let sw = (wx - prev_right).max(1.0);
                    let sy = prev_y.min(wy);
                    let sh = prev_h.max(wh);
                    char_boxes_norm.push((
                        ' ',
                        (
                            (sx / img_w).clamp(0.0, 1.0),
                            (sy / img_h).clamp(0.0, 1.0),
                            (sw / img_w).clamp(0.0, 1.0),
                            (sh / img_h).clamp(0.0, 1.0),
                        ),
                    ));
                }
            }

            min_x = min_x.min(wx);
            min_y = min_y.min(wy);
            max_x = max_x.max(wx + ww);
            max_y = max_y.max(wy + wh);

            let chars: Vec<char> = word.chars().collect();
            let step = ww / chars.len().max(1) as f64;
            for (idx, ch) in chars.iter().copied().enumerate() {
                let cx = wx + idx as f64 * step;
                text.push(ch);
                char_boxes_norm.push((
                    ch,
                    (
                        (cx / img_w).clamp(0.0, 1.0),
                        (wy / img_h).clamp(0.0, 1.0),
                        (step / img_w).clamp(0.0, 1.0),
                        (wh / img_h).clamp(0.0, 1.0),
                    ),
                ));
            }
            if let Some(&last_ch) = chars.last() {
                prev_end = Some((last_ch, wx + ww, wy, wh));
            }
        }

        if !text.is_empty() && max_x > min_x && max_y > min_y {
            out.push(Observation {
                text,
                confidence: 0.95,
                bbox_norm: (
                    (min_x / img_w).clamp(0.0, 1.0),
                    (min_y / img_h).clamp(0.0, 1.0),
                    ((max_x - min_x) / img_w).clamp(0.0, 1.0),
                    ((max_y - min_y) / img_h).clamp(0.0, 1.0),
                ),
                char_boxes_norm,
            });
        }
    }
    out
}

/// 一份由 Vision 產生的版面文件。
#[derive(Debug, Clone, Default)]
pub struct VisionDocument {
    pages: Vec<LayoutPage>,
    rich_pages: Vec<Vec<RichVisionBlock>>,
    observations: Vec<Vec<Observation>>,
    /// 每頁被丟棄的低信心度觀測數，方便診斷「為什麼這頁字很少」。
    dropped: Vec<usize>,
}

impl VisionDocument {
    /// 對每張頁面影像做 OCR，產生版面。
    ///
    /// `page_sizes_pt` 是每頁的實際尺寸（pt）；若為空則以影像像素數當作 pt（1:1）。
    pub fn from_images(
        images: &[RgbImage],
        page_sizes_pt: &[(f64, f64)],
        config: &VisionConfig,
    ) -> Result<Self> {
        if !page_sizes_pt.is_empty() && page_sizes_pt.len() != images.len() {
            return Err(Error::PageCountMismatch {
                pages: page_sizes_pt.len(),
                images: images.len(),
            });
        }

        let mut pages = Vec::with_capacity(images.len());
        let mut rich_pages = Vec::with_capacity(images.len());
        let mut all_observations = Vec::with_capacity(images.len());
        let mut dropped = Vec::with_capacity(images.len());

        for (index, image) in images.iter().enumerate() {
            let size_pt = page_sizes_pt
                .get(index)
                .copied()
                .unwrap_or((image.width as f64, image.height as f64));
            let observations = recognize(image, config)?;
            let total = observations.len();
            let kept: Vec<Observation> = observations
                .into_iter()
                .filter(|o| o.confidence >= config.min_confidence && !o.text.trim().is_empty())
                .collect();
            dropped.push(total - kept.len());

            let rich_blocks = if config.group_lines {
                group_observations_rich(&kept, size_pt)
            } else {
                kept.iter()
                    .map(|o| rich_block_from_single(o, size_pt))
                    .collect()
            };
            let blocks = rich_blocks
                .iter()
                .map(RichVisionBlock::to_layout_block)
                .collect();

            pages.push(LayoutPage {
                size_pt,
                blocks,
                ..Default::default()
            });
            rich_pages.push(rich_blocks);
            all_observations.push(kept);
        }

        Ok(Self {
            pages,
            rich_pages,
            observations: all_observations,
            dropped,
        })
    }

    pub fn dropped(&self) -> &[usize] {
        &self.dropped
    }

    /// 取得每頁的富版面區塊（含逐字框、對齊、直橫排）。
    pub fn rich_pages(&self) -> &[Vec<RichVisionBlock>] {
        &self.rich_pages
    }

    /// 取得每頁過濾後的原始 Vision 觀測列表。
    pub fn observations(&self) -> &[Vec<Observation>] {
        &self.observations
    }
}

impl LayoutProvider for VisionDocument {
    fn name(&self) -> &str {
        "vision"
    }

    fn page_count(&self) -> usize {
        self.pages.len()
    }

    fn page(&self, index: usize) -> LayoutResult<LayoutPage> {
        self.pages
            .get(index)
            .cloned()
            .ok_or(LayoutError::PageOutOfRange {
                index,
                count: self.pages.len(),
            })
    }
}

/// 正規化座標 → 像素／點座標。
///
/// 先把乘完的值吸附到 1e-6 精度再取整，避免 `0.16 + 0.05 = 0.21000000000000002`
/// 這種浮點誤差讓 `ceil` 多跳一格。
fn norm_to_px(value: f64, scale: f64, round_up: bool) -> i64 {
    let scaled = value * scale;
    let snapped = (scaled * 1e6).round() / 1e6;
    if round_up {
        snapped.ceil() as i64
    } else {
        snapped.floor() as i64
    }
}

fn norm_box_to_bbox(b: (f64, f64, f64, f64), size_pt: (f64, f64)) -> BBox {
    BBox::new(
        norm_to_px(b.0, size_pt.0, false),
        norm_to_px(b.1, size_pt.1, false),
        norm_to_px(b.0 + b.2, size_pt.0, true),
        norm_to_px(b.1 + b.3, size_pt.1, true),
    )
}

fn normalize_attribution_text(observation: &Observation) -> Option<String> {
    if !starts_with_attribution_dash(&observation.text) || observation.bbox_norm.0 <= 0.45 {
        return None;
    }
    let rest = observation
        .text
        .trim_start()
        .trim_start_matches(['—', '─', '–', '-', '·', ' ']);
    if rest.is_empty() {
        return None;
    }
    let normalized = format!("—— {rest}");
    (normalized != observation.text).then_some(normalized)
}

fn rich_line_from_observation(observation: &Observation, size_pt: (f64, f64)) -> RichVisionLine {
    let bbox = norm_box_to_bbox(observation.bbox_norm, size_pt);
    let (text, char_boxes_norm) = if let Some(norm_text) = normalize_attribution_text(observation) {
        // 正規化破折號後若字數改變，退回空逐字框由下游依行框均分
        (norm_text, Vec::new())
    } else {
        (
            observation.text.clone(),
            observation.char_boxes_norm.clone(),
        )
    };
    let char_boxes = char_boxes_norm
        .iter()
        .map(|&(ch, cb)| (ch, norm_box_to_bbox(cb, size_pt)))
        .collect();
    RichVisionLine {
        text,
        bbox,
        bbox_norm: observation.bbox_norm,
        char_boxes,
        char_boxes_norm,
        confidence: observation.confidence,
    }
}

fn rich_block_from_single(observation: &Observation, size_pt: (f64, f64)) -> RichVisionBlock {
    let direction = if is_tall_vertical_cjk(observation, size_pt) {
        VisionDirection::VerticalEa
    } else {
        VisionDirection::Horizontal
    };
    let line = rich_line_from_observation(observation, size_pt);
    let align = infer_single_line_align(observation);
    RichVisionBlock {
        bbox: line.bbox,
        bbox_norm: observation.bbox_norm,
        text: line.text.clone(),
        lines: vec![line],
        align,
        direction,
    }
}

/// 判斷字元是否為 CJK 漢字或常見中日文標點。
pub(crate) fn is_cjk_char(ch: char) -> bool {
    let c = ch as u32;
    (0x4E00..=0x9FFF).contains(&c)
        || (0x3400..=0x4DBF).contains(&c)
        || (0xF900..=0xFAFF).contains(&c)
        || (0x3040..=0x30FF).contains(&c)
        || (0x20000..=0x2A6DF).contains(&c)
}

fn is_cjk_or_punct(ch: char) -> bool {
    is_cjk_char(ch)
        || matches!(
            ch,
            '「' | '」'
                | '『'
                | '』'
                | '！'
                | '？'
                | '。'
                | '，'
                | '、'
                | '：'
                | '；'
                | '（'
                | '）'
                | '《'
                | '》'
                | '〈'
                | '〉'
                | '—'
                | '…'
                | '!'
                | '?'
        )
}

fn is_tall_vertical_cjk(obs: &Observation, size_pt: (f64, f64)) -> bool {
    let (_, _, w, h) = obs.bbox_norm;
    let w_pt = w * size_pt.0.max(1.0);
    let h_pt = h * size_pt.1.max(1.0);
    if w_pt <= 0.0 || h_pt <= 1.7 * w_pt {
        return false;
    }
    let cjk_count = obs.text.chars().filter(|&ch| is_cjk_char(ch)).count();
    cjk_count >= 2
}

fn is_vertical_stack_candidate(obs: &Observation, size_pt: (f64, f64)) -> bool {
    let trimmed = obs.text.trim();
    let char_count = trimmed.chars().count();
    if char_count == 0 || char_count > 2 {
        return false;
    }
    let (_, _, w, h) = obs.bbox_norm;
    let w_pt = w * size_pt.0.max(1.0);
    let h_pt = h * size_pt.1.max(1.0);
    if w_pt <= 0.0 || h_pt <= 0.0 || w_pt > h_pt * 1.45 {
        return false;
    }
    // 兩個中文字的橫排標籤（如「學校」「社區」）物理寬約為高的 2 倍，不可併成直排欄位；
    // 僅允許單字 CJK、1 個中文字＋標點（如「弱），或本身已呈直排比例的 2 字框。
    if char_count == 2 {
        let cjk_n = trimmed.chars().filter(|&c| is_cjk_char(c)).count();
        if cjk_n >= 2 && h_pt <= w_pt * 1.35 {
            return false;
        }
    }
    trimmed.chars().all(is_cjk_or_punct) && trimmed.chars().any(is_cjk_or_punct)
}

fn starts_with_attribution_dash(text: &str) -> bool {
    let t = text.trim_start();
    if t.starts_with("——")
        || t.starts_with("──")
        || t.starts_with("--")
        || t.starts_with('—')
        || t.starts_with('─')
    {
        return true;
    }
    if let Some(rest) = t.strip_prefix('-') {
        let rest = rest.trim_start();
        return rest
            .chars()
            .next()
            .is_some_and(|c| !c.is_ascii_digit() && !c.is_ascii_punctuation());
    }
    false
}

fn is_standalone_bullet(text: &str) -> bool {
    let t = text.trim();
    matches!(t, "•" | "·" | "▪" | "●" | "◆" | "▸" | "‣")
}

fn starts_with_section_number(text: &str) -> bool {
    let t = text.trim_start();
    let mut chars = t.chars().peekable();
    let mut digits = 0usize;
    while chars.peek().is_some_and(char::is_ascii_digit) {
        chars.next();
        digits += 1;
    }
    digits > 0 && digits <= 2 && matches!(chars.next(), Some('.' | '、'))
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end()
        .chars()
        .last()
        .is_some_and(|c| matches!(c, '。' | '！' | '？' | '」' | '』' | '.' | '!' | '?'))
}

/// 把相鄰的觀測合併成標準 [`Block`]（多欄安全、含直排偵測）。
pub fn group_observations(observations: &[Observation], size_pt: (f64, f64)) -> Vec<Block> {
    group_observations_rich(observations, size_pt)
        .into_iter()
        .map(|b| b.to_layout_block())
        .collect()
}

/// 把相鄰的觀測合併成含富版面資訊的 [`RichVisionBlock`]。
///
/// 修正原本只看 `groups.last_mut()` 導致左右並排多欄被切碎的問題：
/// 1. 先辨識直排 CJK 觀測（細長直排框或垂直堆疊的單字 CJK 欄），輸出為 `VisionDirection::VerticalEa`。
/// 2. 水平觀測依 `y`、`x` 排序後，往前搜尋 `groups.iter_mut().rev()` 找到同欄最近且無其他觀測橫插在中間的群組。
/// 3. 右對齊署名（如 `—— 邦古大師`）不會被併入左／置中內文段落。
pub fn group_observations_rich(
    observations: &[Observation],
    size_pt: (f64, f64),
) -> Vec<RichVisionBlock> {
    if observations.is_empty() {
        return Vec::new();
    }

    let mut used = vec![false; observations.len()];
    let mut rich_blocks: Vec<RichVisionBlock> = Vec::new();

    // Step 1a: 明確的細長直排 CJK 觀測 (h_pt > 1.7 * w_pt && >= 2 CJK chars)
    for (idx, obs) in observations.iter().enumerate() {
        if is_tall_vertical_cjk(obs, size_pt) {
            used[idx] = true;
            rich_blocks.push(rich_block_from_single(obs, size_pt));
        }
    }

    // Step 1b: 垂直堆疊的單字 CJK 觀測（例如 Vision 把漫畫直排氣泡拆成逐字框）
    let mut stack_candidates: Vec<usize> = observations
        .iter()
        .enumerate()
        .filter(|(idx, obs)| !used[*idx] && is_vertical_stack_candidate(obs, size_pt))
        .map(|(idx, _)| idx)
        .collect();
    stack_candidates.sort_by(|&a, &b| {
        observations[a]
            .bbox_norm
            .1
            .partial_cmp(&observations[b].bbox_norm.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                observations[a]
                    .bbox_norm
                    .0
                    .partial_cmp(&observations[b].bbox_norm.0)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });

    let mut stacks: Vec<Vec<usize>> = Vec::new();
    for &idx in &stack_candidates {
        let ob = observations[idx].bbox_norm;
        let ob_cx = ob.0 + ob.2 * 0.5;
        let mut best_stack: Option<(usize, f64)> = None;
        for (s_idx, stack) in stacks.iter().enumerate().rev() {
            let last_idx = *stack.last().unwrap();
            let lb = observations[last_idx].bbox_norm;
            let lb_cx = lb.0 + lb.2 * 0.5;
            let w_ref = lb.2.max(ob.2);
            let h_small = lb.3.min(ob.3);
            let h_large = lb.3.max(ob.3);
            if h_small <= 0.0 || w_ref <= 0.0 {
                continue;
            }
            let dx = (ob_cx - lb_cx).abs();
            let dy = ob.1 - (lb.1 + lb.3);
            if dx <= 0.6 * w_ref
                && dy >= -0.35 * h_small
                && dy <= 0.8 * h_small
                && h_large / h_small <= 2.0
            {
                let score = dy.abs() + dx;
                if best_stack.is_none_or(|(_, best)| score < best) {
                    best_stack = Some((s_idx, score));
                }
            }
        }
        if let Some((s_idx, _)) = best_stack {
            stacks[s_idx].push(idx);
        } else {
            stacks.push(vec![idx]);
        }
    }

    for stack in stacks {
        let total_cjk: usize = stack
            .iter()
            .map(|&i| {
                observations[i]
                    .text
                    .chars()
                    .filter(|&c| is_cjk_char(c))
                    .count()
            })
            .sum();
        if stack.len() >= 2 && total_cjk >= 2 {
            let mut union = observations[stack[0]].bbox_norm;
            for &i in &stack[1..] {
                union = union_of(union, observations[i].bbox_norm);
            }
            // 確認堆疊後的確是細長直排，避免誤併兩個上下相鄰的普通短字框
            if union.3 > union.2 * 1.45 {
                let mut combined_text = String::new();
                let mut combined_char_boxes_norm = Vec::new();
                let mut conf_sum = 0.0f32;
                for &i in &stack {
                    used[i] = true;
                    let o = &observations[i];
                    let trimmed = o.text.trim();
                    combined_text.push_str(trimmed);
                    conf_sum += o.confidence;
                    if o.char_boxes_norm.is_empty() {
                        let chars: Vec<char> = trimmed.chars().collect();
                        let count = chars.len().max(1) as f64;
                        let step = o.bbox_norm.3 / count;
                        for (k, ch) in chars.into_iter().enumerate() {
                            combined_char_boxes_norm.push((
                                ch,
                                (
                                    o.bbox_norm.0,
                                    o.bbox_norm.1 + step * k as f64,
                                    o.bbox_norm.2,
                                    step,
                                ),
                            ));
                        }
                    } else {
                        combined_char_boxes_norm.extend_from_slice(&o.char_boxes_norm);
                    }
                }
                let bbox = norm_box_to_bbox(union, size_pt);
                let char_boxes = combined_char_boxes_norm
                    .iter()
                    .map(|&(ch, cb)| (ch, norm_box_to_bbox(cb, size_pt)))
                    .collect();
                let line = RichVisionLine {
                    text: combined_text.clone(),
                    bbox,
                    bbox_norm: union,
                    char_boxes,
                    char_boxes_norm: combined_char_boxes_norm,
                    confidence: conf_sum / stack.len() as f32,
                };
                rich_blocks.push(RichVisionBlock {
                    bbox,
                    bbox_norm: union,
                    text: combined_text,
                    lines: vec![line],
                    align: VisionAlign::Center,
                    direction: VisionDirection::VerticalEa,
                });
            }
        }
    }

    // Step 1.5: 合併同行左側被 Vision 拆開的單字元項目符號（如 `•` 與緊接右側的文字）
    let mut merged_storage: Vec<Observation> = Vec::new();
    let mut active_indices: Vec<usize> = Vec::new();
    {
        let mut horiz_indices: Vec<usize> = (0..observations.len()).filter(|&i| !used[i]).collect();
        horiz_indices.sort_by(|&a, &b| {
            observations[a]
                .bbox_norm
                .1
                .partial_cmp(&observations[b].bbox_norm.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(
                    observations[a]
                        .bbox_norm
                        .0
                        .partial_cmp(&observations[b].bbox_norm.0)
                        .unwrap_or(std::cmp::Ordering::Equal),
                )
        });
        let mut consumed = vec![false; observations.len()];
        // 第一輪：先處理獨立項目符號與同行右側文字的合併，避免右側文字已先被推入而重複。
        for &idx in &horiz_indices {
            if consumed[idx] {
                continue;
            }
            let obs = &observations[idx];
            if !is_standalone_bullet(&obs.text) {
                continue;
            }
            let ob = obs.bbox_norm;
            let ob_cy = ob.1 + ob.3 * 0.5;
            let ob_right = ob.0 + ob.2;
            let partner = horiz_indices.iter().copied().find(|&j| {
                if j == idx || consumed[j] || is_standalone_bullet(&observations[j].text) {
                    return false;
                }
                let jb = observations[j].bbox_norm;
                let jb_cy = jb.1 + jb.3 * 0.5;
                let h_max = ob.3.max(jb.3);
                let dx = jb.0 - ob_right;
                (ob_cy - jb_cy).abs() <= h_max * 0.45 && dx >= -ob.2 * 0.5 && dx <= h_max * 1.2
            });
            if let Some(j) = partner {
                consumed[idx] = true;
                consumed[j] = true;
                let target = &observations[j];
                let combined_bbox = union_of(ob, target.bbox_norm);
                let bullet_trimmed = obs.text.trim();
                let combined_text = format!("{bullet_trimmed} {}", target.text);
                let mut combined_chars = Vec::new();
                if obs.char_boxes_norm.is_empty() {
                    for ch in bullet_trimmed.chars() {
                        combined_chars.push((ch, ob));
                    }
                } else {
                    combined_chars.extend_from_slice(&obs.char_boxes_norm);
                }
                let sp_x = ob_right.min(target.bbox_norm.0);
                let sp_w = (target.bbox_norm.0 - ob_right).max(1e-6);
                combined_chars.push((' ', (sp_x, target.bbox_norm.1, sp_w, target.bbox_norm.3)));
                combined_chars.extend_from_slice(&target.char_boxes_norm);
                let new_idx = merged_storage.len();
                merged_storage.push(Observation {
                    text: combined_text,
                    confidence: obs.confidence.min(target.confidence),
                    bbox_norm: combined_bbox,
                    char_boxes_norm: combined_chars,
                });
                active_indices.push(new_idx);
            }
        }
        // 第二輪：收錄所有未被合併的觀測
        for &idx in &horiz_indices {
            if consumed[idx] {
                continue;
            }
            let new_idx = merged_storage.len();
            merged_storage.push(observations[idx].clone());
            active_indices.push(new_idx);
        }
    }

    // Step 2: 水平多欄安全分群
    let mut sorted: Vec<(usize, &Observation)> = active_indices
        .into_iter()
        .map(|i| (i, &merged_storage[i]))
        .collect();
    sorted.sort_by(|(_, a), (_, b)| {
        a.bbox_norm
            .1
            .partial_cmp(&b.bbox_norm.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                a.bbox_norm
                    .0
                    .partial_cmp(&b.bbox_norm.0)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });

    struct OpenGroup<'a> {
        members: Vec<(usize, &'a Observation)>,
        union: (f64, f64, f64, f64),
    }

    let mut groups: Vec<OpenGroup<'_>> = Vec::new();
    for (obs_idx, observation) in &sorted {
        let obs = *observation;
        let ob = obs.bbox_norm;
        let obs_left = ob.0;
        let obs_right = ob.0 + ob.2;
        let obs_top = ob.1;
        let obs_cy = ob.1 + ob.3 * 0.5;

        let mut best_group: Option<(usize, f64)> = None;
        for (g_idx, group) in groups.iter().enumerate().rev() {
            let (_, last) = *group.members.last().unwrap();
            let lb = last.bbox_norm;
            let last_left = lb.0;
            let last_right = lb.0 + lb.2;
            let last_bottom = lb.1 + lb.3;
            let last_cy = lb.1 + lb.3 * 0.5;
            let group_left = group.union.0;
            let group_right = group.union.0 + group.union.2;

            let small = lb.3.min(ob.3);
            let large = lb.3.max(ob.3);
            if small <= 0.0 {
                continue;
            }
            let vertical_gap = obs_top - last_bottom;
            // 允許 Vision 略微偏高的框產生小幅負間距（-0.35 * small），但仍要求行中心嚴格在下
            if vertical_gap < -0.35 * small
                || vertical_gap > 0.65 * small
                || obs_cy <= last_cy + 0.45 * small
            {
                continue;
            }
            if large / small > 1.45 {
                continue;
            }

            // 編號章節標題（如 `1. 機制`、`2.實戰情境`、`3.英雄洞見`）不併入前一段落末尾，
            // 也不吸收下方明顯不同結構的段落。
            if starts_with_section_number(&obs.text)
                && (ends_sentence(&last.text) || vertical_gap > 0.35 * small)
            {
                continue;
            }
            if starts_with_section_number(&last.text)
                && (last.text.trim().chars().count() <= 14 || vertical_gap > 0.35 * small)
            {
                continue;
            }

            let overlap = overlap_ratio(lb, ob);
            let same_left = (last_left - obs_left).abs() <= small * 1.8 && obs_left < group_right;
            if !(overlap > 0.35 || same_left) {
                continue;
            }

            // 保護右對齊署名（例如 `—— 邦古大師`）：不併入左／置中內文段落
            let right_aligned_attribution = (obs_left - last_left > small * 3.0
                || obs_left - group_left > small * 3.0)
                && ((obs_right - last_right).abs() <= 2.0 * small
                    || (obs_right - group_right).abs() <= 2.5 * small);
            if right_aligned_attribution {
                continue;
            }
            if starts_with_attribution_dash(&obs.text) && (obs_left - group_left) > small * 2.0 {
                continue;
            }

            // 確認沒有其他觀測橫插在 `last` 與 `obs` 之間
            let corridor_left = last_left.min(obs_left);
            let corridor_right = last_right.max(obs_right);
            let corridor_top = lb.1;
            let corridor_bottom = ob.1 + ob.3;
            let blocked = sorted.iter().any(|(other_idx, other)| {
                if *other_idx == *obs_idx
                    || group.members.iter().any(|(m_idx, _)| m_idx == other_idx)
                {
                    return false;
                }
                let xb = other.bbox_norm;
                let other_cy = xb.1 + xb.3 * 0.5;
                // 嚴格落在 last 與 obs 垂直區間之間，且水平侵入同一欄廊道
                let vertically_between = other_cy > lb.1 + lb.3 * 0.5
                    && other_cy < ob.1 + ob.3 * 0.5
                    && xb.1 >= corridor_top
                    && (xb.1 + xb.3) <= corridor_bottom;
                if !vertically_between {
                    return false;
                }
                let x_inter = (corridor_right.min(xb.0 + xb.2) - corridor_left.max(xb.0)).max(0.0);
                x_inter > 0.2 * xb.2.min(corridor_right - corridor_left)
            });
            if blocked {
                continue;
            }

            // 選擇垂直距離最近（同欄貼齊優先）的群組
            let score = vertical_gap.abs() - overlap * 0.01;
            if best_group.is_none_or(|(_, best)| score < best) {
                best_group = Some((g_idx, score));
            }
        }

        if let Some((g_idx, _)) = best_group {
            groups[g_idx].members.push((*obs_idx, obs));
            groups[g_idx].union = union_of(groups[g_idx].union, ob);
        } else {
            groups.push(OpenGroup {
                members: vec![(*obs_idx, obs)],
                union: ob,
            });
        }
    }

    for group in groups {
        let members: Vec<&Observation> = group.members.into_iter().map(|(_, o)| o).collect();
        let union = group.union;
        let bbox = norm_box_to_bbox(union, size_pt);
        let lines: Vec<RichVisionLine> = members
            .iter()
            .map(|o| rich_line_from_observation(o, size_pt))
            .collect();
        let text = lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let align = infer_group_align(&members);
        rich_blocks.push(RichVisionBlock {
            bbox,
            bbox_norm: union,
            text,
            lines,
            align,
            direction: VisionDirection::Horizontal,
        });
    }

    // 依版面閱讀順序（上到下、左到右）排序所有區塊
    rich_blocks.sort_by(|a, b| {
        a.bbox_norm
            .1
            .partial_cmp(&b.bbox_norm.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                a.bbox_norm
                    .0
                    .partial_cmp(&b.bbox_norm.0)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });

    rich_blocks
}

fn infer_single_line_align(obs: &Observation) -> VisionAlign {
    let (x, _, w, _) = obs.bbox_norm;
    let cx = x + w * 0.5;
    if starts_with_attribution_dash(&obs.text) && x > 0.45 {
        return VisionAlign::Right;
    }
    if (cx - 0.5).abs() < 0.04 && w < 0.75 {
        return VisionAlign::Center;
    }
    VisionAlign::Auto
}

fn infer_group_align(members: &[&Observation]) -> VisionAlign {
    if members.is_empty() {
        return VisionAlign::Auto;
    }
    if members.len() == 1 {
        return infer_single_line_align(members[0]);
    }
    let avg_h = members.iter().map(|o| o.bbox_norm.3).sum::<f64>() / members.len() as f64;
    let tol = (avg_h * 0.7).max(0.012);

    let left_min = members
        .iter()
        .map(|o| o.bbox_norm.0)
        .fold(f64::INFINITY, f64::min);
    let left_max = members
        .iter()
        .map(|o| o.bbox_norm.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let left_spread = left_max - left_min;

    let center_min = members
        .iter()
        .map(|o| o.bbox_norm.0 + o.bbox_norm.2 * 0.5)
        .fold(f64::INFINITY, f64::min);
    let center_max = members
        .iter()
        .map(|o| o.bbox_norm.0 + o.bbox_norm.2 * 0.5)
        .fold(f64::NEG_INFINITY, f64::max);
    let center_spread = center_max - center_min;

    let right_min = members
        .iter()
        .map(|o| o.bbox_norm.0 + o.bbox_norm.2)
        .fold(f64::INFINITY, f64::min);
    let right_max = members
        .iter()
        .map(|o| o.bbox_norm.0 + o.bbox_norm.2)
        .fold(f64::NEG_INFINITY, f64::max);
    let right_spread = right_max - right_min;

    if left_spread <= tol && left_spread <= center_spread {
        VisionAlign::Left
    } else if center_spread <= tol {
        VisionAlign::Center
    } else if right_spread <= tol {
        VisionAlign::Right
    } else {
        VisionAlign::Auto
    }
}

fn overlap_ratio(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> f64 {
    let left = a.0.max(b.0);
    let right = (a.0 + a.2).min(b.0 + b.2);
    let intersection = (right - left).max(0.0);
    let smaller = a.2.min(b.2);
    if smaller <= 0.0 {
        0.0
    } else {
        intersection / smaller
    }
}

fn union_of(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    let left = a.0.min(b.0);
    let top = a.1.min(b.1);
    let right = (a.0 + a.2).max(b.0 + b.2);
    let bottom = (a.1 + a.3).max(b.1 + b.3);
    (left, top, right - left, bottom - top)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(text: &str, x: f64, y: f64, w: f64, h: f64) -> Observation {
        Observation {
            text: text.into(),
            confidence: 0.9,
            bbox_norm: (x, y, w, h),
            char_boxes_norm: Vec::new(),
        }
    }

    #[test]
    fn groups_adjacent_lines_with_overlap() {
        let observations = vec![
            obs("第一行", 0.1, 0.10, 0.4, 0.05),
            obs("第二行", 0.1, 0.16, 0.4, 0.05),
            obs("遠處", 0.1, 0.80, 0.4, 0.05),
        ];
        let blocks = group_observations(&observations, (1000.0, 500.0));
        assert_eq!(blocks.len(), 2, "前兩行應合併，第三行獨立");
        assert_eq!(blocks[0].text, "第一行\n第二行");
        assert_eq!(blocks[0].lines.len(), 2);
        assert_eq!(blocks[1].text, "遠處");
    }

    #[test]
    fn does_not_group_lines_with_very_different_sizes() {
        let observations = vec![
            obs("好好愛他們！", 0.238, 0.406, 0.508, 0.185),
            obs("創造共享的溫暖", 0.552, 0.649, 0.217, 0.062),
        ];
        let blocks = group_observations(&observations, (1376.0, 768.0));
        assert_eq!(blocks.len(), 2, "字級差 3 倍的行不該併成同一區塊");
    }

    #[test]
    fn still_groups_lines_of_similar_size() {
        let observations = vec![
            obs("提升學生正向幸福", 0.217, 0.649, 0.244, 0.060),
            obs("感的課堂領導力", 0.229, 0.716, 0.217, 0.067),
        ];
        let blocks = group_observations(&observations, (1376.0, 768.0));
        assert_eq!(blocks.len(), 1, "同級的小字應該併成一個區塊");
        assert_eq!(blocks[0].lines.len(), 2);
    }

    #[test]
    fn does_not_group_unrelated_columns() {
        let observations = vec![
            obs("左欄", 0.05, 0.10, 0.2, 0.05),
            obs("右欄", 0.70, 0.11, 0.2, 0.05),
        ];
        let blocks = group_observations(&observations, (1000.0, 500.0));
        assert_eq!(blocks.len(), 2, "水平不重疊不應合併");
    }

    #[test]
    fn multi_column_interleaved_lines_do_not_shred() {
        // 兩欄並排且 Y 座標交錯（模擬 alpha6 底部左右卷軸）
        let observations = vec![
            obs("左欄第一行文字", 0.08, 0.75, 0.42, 0.035),
            obs("右欄第一行文字", 0.65, 0.76, 0.28, 0.035),
            obs("左欄第二行文字", 0.08, 0.80, 0.42, 0.035),
            obs("右欄第二行文字", 0.65, 0.81, 0.28, 0.035),
            obs("左欄第三行", 0.08, 0.85, 0.20, 0.035),
            obs("右欄第三行", 0.65, 0.86, 0.22, 0.035),
            obs("—— 邦古大師", 0.82, 0.905, 0.11, 0.035),
        ];
        let blocks = group_observations_rich(&observations, (1376.0, 768.0));
        assert_eq!(blocks.len(), 3, "應分為左欄段落、右欄段落、右對齊署名三塊");
        assert_eq!(blocks[0].lines.len(), 3);
        assert_eq!(blocks[1].lines.len(), 3);
        assert_eq!(blocks[2].text, "—— 邦古大師");
        assert_eq!(blocks[2].align, VisionAlign::Right);
    }

    #[test]
    fn detects_vertical_cjk_stacked_chars() {
        let observations = vec![
            obs("弱", 0.52, 0.22, 0.04, 0.055),
            obs("點", 0.52, 0.28, 0.04, 0.055),
            obs("在", 0.52, 0.34, 0.04, 0.055),
            obs("腹", 0.52, 0.40, 0.04, 0.055),
            obs("部", 0.52, 0.46, 0.04, 0.055),
        ];
        let blocks = group_observations_rich(&observations, (1376.0, 768.0));
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].direction, VisionDirection::VerticalEa);
        assert_eq!(blocks[0].text, "弱點在腹部");
    }

    #[test]
    fn converts_normalized_boxes_to_points() {
        let observations = vec![obs("x", 0.25, 0.5, 0.5, 0.1)];
        let blocks = group_observations(&observations, (1000.0, 400.0));
        assert_eq!(blocks[0].bbox, BBox::new(250, 200, 750, 240));
    }

    #[test]
    fn union_grows_with_each_line() {
        let observations = vec![
            obs("a", 0.10, 0.10, 0.30, 0.05),
            obs("b", 0.20, 0.16, 0.50, 0.05),
        ];
        let blocks = group_observations(&observations, (100.0, 100.0));
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].bbox, BBox::new(10, 10, 70, 21));
    }

    #[test]
    fn empty_input_yields_no_blocks() {
        assert!(group_observations(&[], (100.0, 100.0)).is_empty());
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    #[test]
    fn non_macos_reports_unsupported() {
        let image = RgbImage::filled(10, 10, [0, 0, 0]);
        assert!(matches!(
            recognize(&image, &VisionConfig::default()),
            Err(Error::Unsupported)
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn recognizes_text_in_a_generated_image() {
        let image = RgbImage::filled(400, 120, [255, 255, 255]);
        let observations = recognize(&image, &VisionConfig::default()).unwrap();
        assert!(
            observations.len() < 5,
            "空白圖竟辨識出 {} 筆",
            observations.len()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn vision_document_exposes_pages() {
        let image = RgbImage::filled(200, 100, [255, 255, 255]);
        let doc =
            VisionDocument::from_images(&[image], &[(200.0, 100.0)], &VisionConfig::default())
                .unwrap();
        assert_eq!(doc.page_count(), 1);
        assert_eq!(doc.page(0).unwrap().size_pt, (200.0, 100.0));
        assert_eq!(doc.rich_pages().len(), 1);
        assert_eq!(doc.dropped().len(), 1);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn demo_alpha6_captures_vertical_bubble_and_preserves_columns() {
        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let alpha_path = repo_root.join("assets/demo-after.png");
        let img = image::open(&alpha_path)
            .expect("open demo-after.png")
            .to_rgb8();
        let rgb = RgbImage::from_raw(img.width(), img.height(), img.into_raw()).unwrap();
        let obs = recognize(&rgb, &VisionConfig::default()).unwrap();

        // 每個非空觀測都應具備與字元數一致的逐字框
        for o in &obs {
            assert_eq!(
                o.char_boxes_norm.len(),
                o.text.chars().count(),
                "逐字框數與字元數不符：{:?}",
                o.text
            );
        }

        let rich = group_observations_rich(&obs, (rgb.width as f64, rgb.height as f64));
        // 直排漫畫氣泡「弱點在腹部！」必須被捕獲為 VerticalEa
        let vertical = rich
            .iter()
            .find(|b| b.direction == VisionDirection::VerticalEa && b.text.contains("弱點在腹部"))
            .unwrap_or_else(|| panic!("未偵測到直排『弱點在腹部』，實際區塊：{:#?}", rich));
        assert!(vertical.bbox_norm.3 > vertical.bbox_norm.2 * 2.0);

        // 底部左右兩張卷軸必須各自合併成 3 行，不能被多欄交錯切碎
        let left_scroll = rich
            .iter()
            .find(|b| b.text.contains("一個人衝太快沒有用"))
            .expect("應有左卷軸");
        assert_eq!(left_scroll.lines.len(), 3, "左卷軸應完整合併為 3 行");

        let right_scroll = rich
            .iter()
            .find(|b| b.text.contains("武道的最高境界"))
            .expect("應有右卷軸");
        assert_eq!(right_scroll.lines.len(), 3, "右卷軸內文應完整合併為 3 行");
        assert!(
            !right_scroll.text.contains("邦古大師"),
            "右對齊署名不應併入右卷軸內文"
        );

        let attribution = rich
            .iter()
            .find(|b| b.text.contains("邦古大師"))
            .expect("應有獨立署名區塊");
        assert_eq!(attribution.align, VisionAlign::Right);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn demo_kitchen_vision_groups_cleanly_without_false_verticals() {
        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let kitchen_path = repo_root.join("assets/demo-v1.1-original.jpg");
        let kimg = image::open(&kitchen_path).expect("open kitchen").to_rgb8();
        let krgb = RgbImage::from_raw(kimg.width(), kimg.height(), kimg.into_raw()).unwrap();
        let kobs = recognize(&krgb, &VisionConfig::default()).unwrap();
        let krich = group_observations_rich(&kobs, (krgb.width as f64, krgb.height as f64));
        assert!(
            krich
                .iter()
                .all(|b| b.direction == VisionDirection::Horizontal),
            "kitchen 不應出現直排誤判"
        );
        assert!(krich.iter().any(|b| b.text.contains("靜香的廚房")));
        assert!(
            krich
                .iter()
                .any(|b| b.text.contains("拒絕") && b.lines.len() == 2)
        );
    }

    #[test]
    fn assemble_words_joins_cjk_without_spaces_and_splits_columns() {
        let words = vec![
            ("歡".to_owned(), (100.0, 50.0, 20.0, 20.0)),
            ("迎".to_owned(), (122.0, 50.0, 20.0, 20.0)),
            ("Hello".to_owned(), (400.0, 50.0, 50.0, 20.0)),
            ("World".to_owned(), (458.0, 50.0, 52.0, 20.0)),
        ];
        let obs = assemble_word_observations(&words, 1000.0, 500.0);
        assert_eq!(obs.len(), 2, "大間距應切成兩個獨立欄位觀測");
        assert_eq!(obs[0].text, "歡迎");
        assert_eq!(obs[0].char_boxes_norm.len(), 2);
        assert_eq!(obs[1].text, "Hello World");
        assert_eq!(obs[1].char_boxes_norm.len(), "Hello World".chars().count());
    }
}
