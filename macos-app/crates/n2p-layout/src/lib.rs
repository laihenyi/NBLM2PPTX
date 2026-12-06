//! 中立的版面模型。
//!
//! 這一層刻意與來源解耦：MinerU JSON、PaddleOCR JSON、macOS Vision OCR 都先轉成
//! [`LayoutPage`]，再由 `n2p-build` 產生 PPTX。這樣「換 OCR 引擎」不會動到產生器。
//!
//! 座標一律是**原始頁面點數（pt）**，原點在左上角，單位為點而非像素 ——
//! 與 MinerU 的 `bbox` 一致。

use n2p_core::BBox;

/// 區塊種類。
///
/// `title`／`text` 等字串與 MinerU 的 label 對齊，因此可以直接互轉。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BlockKind {
    Title,
    ParagraphTitle,
    Text,
    Header,
    Footer,
    Reference,
    Algorithm,
    Image,
    Table,
    Chart,
    /// 其他來源自訂的 label，原樣保留。
    Other(String),
}

impl BlockKind {
    /// 由 MinerU／Paddle 的 label 建立。
    pub fn parse(label: &str) -> Self {
        let normalized = label.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "title" => Self::Title,
            "paragraph_title" => Self::ParagraphTitle,
            "text" => Self::Text,
            "header" => Self::Header,
            "footer" => Self::Footer,
            "reference" => Self::Reference,
            "algorithm" => Self::Algorithm,
            // MinerU 用 `image_body`／`table_body`，Paddle 用 `image`／`table`
            "image" | "image_body" => Self::Image,
            "table" | "table_body" => Self::Table,
            "chart" => Self::Chart,
            other => Self::Other(other.to_owned()),
        }
    }

    /// 原始 label。
    pub fn label(&self) -> &str {
        match self {
            Self::Title => "title",
            Self::ParagraphTitle => "paragraph_title",
            Self::Text => "text",
            Self::Header => "header",
            Self::Footer => "footer",
            Self::Reference => "reference",
            Self::Algorithm => "algorithm",
            Self::Image => "image",
            Self::Table => "table",
            Self::Chart => "chart",
            Self::Other(other) => other,
        }
    }

    /// 是否會變成文字框（對應 `should_skip_text_block` 的白名單）。
    pub fn is_text(&self) -> bool {
        matches!(
            self,
            Self::Text
                | Self::Title
                | Self::Header
                | Self::Footer
                | Self::Reference
                | Self::ParagraphTitle
                | Self::Algorithm
        )
    }

    /// 是否要被裁切成獨立圖片（`extract_foreground_element` 的條件）。
    pub fn is_foreground_image(&self) -> bool {
        matches!(self, Self::Image | Self::Table | Self::Chart)
    }

    /// 是否要在背景圖上擦除（`erasable_labels`）。
    pub fn is_erasable(&self) -> bool {
        self.is_text() || self.is_foreground_image()
    }
}

/// 文字書寫方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextDirection {
    #[default]
    Horizontal,
    /// 東亞直排（由上到下、由右到左，對應 DrawingML `vert="eaVert"`）。
    VerticalEa,
}

/// 段落水平對齊。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParagraphAlign {
    #[default]
    Auto,
    Left,
    Center,
    Right,
}

/// 一行文字中的片段。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Span {
    pub text: Option<String>,
    /// 若這個 span 代表一張圖，這裡是來源路徑或 URL。
    pub image_path: Option<String>,
    /// 這個 span 自身的邊界框（pt，選填）。
    pub bbox: Option<BBox>,
    /// 文字前景色 RGB（選填）。
    pub color: Option<[u8; 3]>,
    /// 文字螢光筆底色 RGB（選填）。
    pub highlight: Option<[u8; 3]>,
    /// 是否粗體（選填）。
    pub bold: Option<bool>,
    /// 是否斜體（選填）。
    pub italic: Option<bool>,
}

impl Span {
    /// 建立只含純文字的片段，其餘屬性為預設值。
    pub fn text_only(s: impl Into<String>) -> Self {
        Self {
            text: Some(s.into()),
            ..Default::default()
        }
    }
}

/// 一行。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    pub spans: Vec<Span>,
    /// 這一行的聯集邊界框（pt）。
    pub bbox: Option<BBox>,
    pub align: ParagraphAlign,
    pub bullet: Option<char>,
    pub is_continuation: bool,
}

impl Line {
    /// 串接該行所有文字。
    pub fn text(&self) -> String {
        self.spans
            .iter()
            .filter_map(|s| s.text.as_deref())
            .collect::<Vec<_>>()
            .join("")
    }
}

/// 一個版面區塊。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub kind: BlockKind,
    /// 邊界框（pt，左上原點）。
    pub bbox: BBox,
    /// 區塊文字（多行以 `\n` 連接）。
    pub text: String,
    pub lines: Vec<Line>,
    pub direction: TextDirection,
    pub font_hint: Option<String>,
}

impl Block {
    pub fn new(kind: BlockKind, bbox: BBox) -> Self {
        Self {
            kind,
            bbox,
            text: String::new(),
            lines: Vec::new(),
            direction: TextDirection::Horizontal,
            font_hint: None,
        }
    }

    /// 若這個區塊含圖片 span，回傳第一個路徑。
    pub fn image_path(&self) -> Option<&str> {
        self.lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .find_map(|s| s.image_path.as_deref())
    }
}

/// 容器幾何形狀種類（Track B 原生向量元件）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeGeom {
    Rect,
    RoundRect { adj: u32 },
    RibbonTag,
}

/// 可重建成原生 PowerPoint AutoShape 的卡片／色塊容器。
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerShape {
    pub bbox: BBox,
    pub geom: ShapeGeom,
    pub fill_rgb: Option<[u8; 3]>,
    pub stroke_rgb: Option<[u8; 3]>,
    pub stroke_width_pt: f64,
    pub name: String,
}

/// 原生表格單一儲存格內容與樣式。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableCellData {
    pub text: String,
    pub bold: bool,
    pub color_rgb: [u8; 3],
    pub fill_rgb: Option<[u8; 3]>,
    pub align: ParagraphAlign,
}

/// 可重建成原生 PowerPoint 表格的結構區塊。
#[derive(Debug, Clone, PartialEq)]
pub struct TableBlock {
    pub bbox: BBox,
    pub col_widths_pt: Vec<f64>,
    pub row_heights_pt: Vec<f64>,
    pub rows: Vec<Vec<TableCellData>>,
    pub border_rgb: Option<[u8; 3]>,
}

/// 一頁的版面。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayoutPage {
    /// 頁面尺寸（pt）。
    pub size_pt: (f64, f64),
    pub blocks: Vec<Block>,
    pub shapes: Vec<ContainerShape>,
    pub tables: Vec<TableBlock>,
}

impl LayoutPage {
    pub fn text_blocks(&self) -> impl Iterator<Item = &Block> {
        self.blocks.iter().filter(|b| b.kind.is_text())
    }

    pub fn foreground_blocks(&self) -> impl Iterator<Item = &Block> {
        self.blocks.iter().filter(|b| b.kind.is_foreground_image())
    }

    pub fn erasable_blocks(&self) -> impl Iterator<Item = &Block> {
        self.blocks.iter().filter(|b| b.kind.is_erasable())
    }

    /// 依比例縮放所有座標（例如把 pt 換成像素）。
    pub fn scaled(&self, factor: f64) -> LayoutPage {
        LayoutPage {
            size_pt: (self.size_pt.0 * factor, self.size_pt.1 * factor),
            blocks: self
                .blocks
                .iter()
                .map(|b| Block {
                    kind: b.kind.clone(),
                    bbox: b.bbox.scale(factor),
                    text: b.text.clone(),
                    lines: b
                        .lines
                        .iter()
                        .map(|l| Line {
                            spans: l
                                .spans
                                .iter()
                                .map(|s| Span {
                                    bbox: s.bbox.map(|bb| bb.scale(factor)),
                                    ..s.clone()
                                })
                                .collect(),
                            bbox: l.bbox.map(|bb| bb.scale(factor)),
                            align: l.align,
                            bullet: l.bullet,
                            is_continuation: l.is_continuation,
                        })
                        .collect(),
                    direction: b.direction,
                    font_hint: b.font_hint.clone(),
                })
                .collect(),
            shapes: self
                .shapes
                .iter()
                .map(|s| ContainerShape {
                    bbox: s.bbox.scale(factor),
                    geom: s.geom,
                    fill_rgb: s.fill_rgb,
                    stroke_rgb: s.stroke_rgb,
                    stroke_width_pt: s.stroke_width_pt * factor,
                    name: s.name.clone(),
                })
                .collect(),
            tables: self
                .tables
                .iter()
                .map(|t| TableBlock {
                    bbox: t.bbox.scale(factor),
                    col_widths_pt: t.col_widths_pt.iter().map(|w| w * factor).collect(),
                    row_heights_pt: t.row_heights_pt.iter().map(|h| h * factor).collect(),
                    rows: t.rows.clone(),
                    border_rgb: t.border_rgb,
                })
                .collect(),
        }
    }

    /// 水平平移所有座標並指定新頁寬（16:9 寬屏化時補白／裁切用）。
    ///
    /// 擴寬時 `dx` 為正（右移），裁切時為負（左移）；`new_width_pt` 是寬屏化後的頁寬。
    pub fn translated_x(&self, dx: f64, new_width_pt: f64) -> LayoutPage {
        let shift = |b: BBox| {
            BBox::new(
                b.left + dx.round() as i64,
                b.top,
                b.right + dx.round() as i64,
                b.bottom,
            )
        };
        LayoutPage {
            size_pt: (new_width_pt, self.size_pt.1),
            blocks: self
                .blocks
                .iter()
                .map(|b| Block {
                    kind: b.kind.clone(),
                    bbox: shift(b.bbox),
                    text: b.text.clone(),
                    lines: b
                        .lines
                        .iter()
                        .map(|l| Line {
                            spans: l
                                .spans
                                .iter()
                                .map(|s| Span {
                                    bbox: s.bbox.map(shift),
                                    ..s.clone()
                                })
                                .collect(),
                            bbox: l.bbox.map(shift),
                            align: l.align,
                            bullet: l.bullet,
                            is_continuation: l.is_continuation,
                        })
                        .collect(),
                    direction: b.direction,
                    font_hint: b.font_hint.clone(),
                })
                .collect(),
            shapes: self
                .shapes
                .iter()
                .map(|s| ContainerShape {
                    bbox: shift(s.bbox),
                    ..s.clone()
                })
                .collect(),
            tables: self
                .tables
                .iter()
                .map(|t| TableBlock {
                    bbox: shift(t.bbox),
                    ..t.clone()
                })
                .collect(),
        }
    }
}

/// 錯誤型別。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("版面資料格式不正確：{0}")]
    Malformed(String),

    #[error("頁索引 {index} 超出範圍（共 {count} 頁）")]
    PageOutOfRange { index: usize, count: usize },
}

pub type Result<T> = std::result::Result<T, Error>;

/// 版面來源。
pub trait LayoutProvider {
    /// 顯示用名稱（例如 `mineru`、`vision`）。
    fn name(&self) -> &str;

    fn page_count(&self) -> usize;

    fn page(&self, index: usize) -> Result<LayoutPage>;

    /// 方便走訪所有頁。
    fn pages(&self) -> Result<Vec<LayoutPage>> {
        (0..self.page_count()).map(|i| self.page(i)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_parsing_covers_mineru_and_paddle_labels() {
        assert_eq!(BlockKind::parse("image_body"), BlockKind::Image);
        assert_eq!(BlockKind::parse("image"), BlockKind::Image);
        assert_eq!(BlockKind::parse("table_body"), BlockKind::Table);
        assert_eq!(BlockKind::parse("Title"), BlockKind::Title);
        assert_eq!(BlockKind::parse("weird"), BlockKind::Other("weird".into()));
        assert_eq!(BlockKind::parse("weird").label(), "weird");
    }

    #[test]
    fn text_and_erasable_classification() {
        assert!(BlockKind::Text.is_text());
        assert!(BlockKind::ParagraphTitle.is_text());
        assert!(!BlockKind::Image.is_text());
        assert!(BlockKind::Image.is_erasable());
        assert!(!BlockKind::Other("x".into()).is_erasable());
    }

    #[test]
    fn line_text_joins_spans() {
        let line = Line {
            spans: vec![Span::text_only("Hello "), Span::text_only("world")],
            ..Default::default()
        };
        assert_eq!(line.text(), "Hello world");
    }

    #[test]
    fn scaling_and_shifting() {
        let mut block = Block::new(BlockKind::Text, BBox::new(10, 10, 20, 20));
        block.direction = TextDirection::VerticalEa;
        block.font_hint = Some("Noto Sans TC".into());
        block.lines.push(Line {
            spans: vec![Span {
                text: Some("hi".into()),
                bbox: Some(BBox::new(10, 10, 15, 20)),
                color: Some([255, 0, 0]),
                highlight: Some([255, 255, 0]),
                bold: Some(true),
                italic: Some(false),
                image_path: None,
            }],
            bbox: Some(BBox::new(10, 10, 20, 20)),
            align: ParagraphAlign::Center,
            bullet: Some('•'),
            is_continuation: false,
        });
        let page = LayoutPage {
            size_pt: (100.0, 50.0),
            blocks: vec![block],
            shapes: vec![ContainerShape {
                bbox: BBox::new(5, 5, 45, 25),
                geom: ShapeGeom::RoundRect { adj: 16667 },
                fill_rgb: Some([240, 240, 240]),
                stroke_rgb: Some([100, 100, 100]),
                stroke_width_pt: 1.5,
                name: "card_1".into(),
            }],
            tables: vec![TableBlock {
                bbox: BBox::new(10, 30, 90, 48),
                col_widths_pt: vec![40.0, 40.0],
                row_heights_pt: vec![18.0],
                rows: vec![vec![
                    TableCellData {
                        text: "A".into(),
                        bold: true,
                        color_rgb: [0, 0, 0],
                        fill_rgb: Some([230, 230, 230]),
                        align: ParagraphAlign::Left,
                    },
                    TableCellData {
                        text: "B".into(),
                        ..Default::default()
                    },
                ]],
                border_rgb: Some([180, 180, 180]),
            }],
        };

        let doubled = page.scaled(2.0);
        assert_eq!(doubled.size_pt, (200.0, 100.0));
        assert_eq!(doubled.blocks[0].bbox, BBox::new(20, 20, 40, 40));
        assert_eq!(doubled.blocks[0].direction, TextDirection::VerticalEa);
        assert_eq!(doubled.blocks[0].font_hint.as_deref(), Some("Noto Sans TC"));
        assert_eq!(
            doubled.blocks[0].lines[0].spans[0].bbox,
            Some(BBox::new(20, 20, 30, 40))
        );
        assert_eq!(doubled.blocks[0].lines[0].bullet, Some('•'));
        assert_eq!(doubled.shapes[0].bbox, BBox::new(10, 10, 90, 50));
        assert_eq!(doubled.shapes[0].stroke_width_pt, 3.0);
        assert_eq!(doubled.tables[0].bbox, BBox::new(20, 60, 180, 96));
        assert_eq!(doubled.tables[0].col_widths_pt, vec![80.0, 80.0]);
        assert_eq!(doubled.tables[0].row_heights_pt, vec![36.0]);

        let shifted = page.translated_x(5.0, 130.0);
        assert_eq!(shifted.blocks[0].bbox, BBox::new(15, 10, 25, 20));
        assert_eq!(
            shifted.blocks[0].lines[0].spans[0].bbox,
            Some(BBox::new(15, 10, 20, 20))
        );
        assert_eq!(shifted.shapes[0].bbox, BBox::new(10, 5, 50, 25));
        assert_eq!(shifted.tables[0].bbox, BBox::new(15, 30, 95, 48));
        assert_eq!(shifted.size_pt, (130.0, 50.0));
    }

    #[test]
    fn defaults_and_block_new() {
        assert_eq!(TextDirection::default(), TextDirection::Horizontal);
        assert_eq!(ParagraphAlign::default(), ParagraphAlign::Auto);
        let b = Block::new(BlockKind::Title, BBox::new(0, 0, 10, 10));
        assert_eq!(b.direction, TextDirection::Horizontal);
        assert_eq!(b.font_hint, None);
    }
}
