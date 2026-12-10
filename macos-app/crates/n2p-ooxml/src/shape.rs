//! `p:sp` 寫入器：矩形文字框。
//!
//! 節點結構與屬性逐項對照 `assets/probe-pptx/1_text.pptx` 的
//! `ppt/slides/slide1.xml`（Spire.Presentation 11.8.1 實測輸出），
//! 由 `tests/golden.rs` 做結構比對。

use crate::emu::{Rect, centipoint_from_pt, emu_from_pt};
use crate::xml::Element;

/// 段落水平對齊，對應 `TextAlignmentType`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
    Justify,
    Distributed,
}

impl Align {
    pub fn token(self) -> &'static str {
        match self {
            Self::Left => "l",
            Self::Center => "ctr",
            Self::Right => "r",
            Self::Justify => "just",
            Self::Distributed => "dist",
        }
    }
}

/// 文字框垂直錨點。Spire 建立新形狀時預設居中（`ctr`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    Top,
    Middle,
    Bottom,
}

impl Anchor {
    pub fn token(self) -> &'static str {
        match self {
            Self::Top => "t",
            Self::Middle => "ctr",
            Self::Bottom => "b",
        }
    }
}

/// 文字換行方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Wrap {
    /// 依框寬自動換行（PowerPoint 預設）。
    #[default]
    Square,
    /// 不換行（`wrap="none"`）。本專案預設：每個視覺行就是一行，
    /// 換行會讓字數與原稿不符，也會讓框高算不準。
    None,
}

/// 文字自動縮放。預設 `None` 是**刻意還原 Spire 的既有行為**。
///
/// 實測 Spire 11.8.1 對 `TextFrame.FitTextToShape = True` 不寫任何 autofit 元素，
/// 因此目前產出的 PPTX 完全依賴 PowerPoint 預設排版 —— 這也是 MinerU 重排版後
/// 文字偶爾溢出的原因。改成 `AutoFit::Normal` 可修好這件事，但屬於行為變更。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoFit {
    /// 不寫 autofit（Spire 等價）。
    None,
    /// `<a:normAutofit/>`：縮放文字與行距以塞入框內。
    Normal,
    /// `<a:spAutoFit/>`：反過來把框縮到文字大小。
    Shape,
}

/// 多行文字的表示方式。
///
/// 實測 Spire 11.8.1 對 `TextFrame.Text = "a\\nb"` 的處理是：**單一段落，換行字元
/// 原樣寫進 `<a:t>`**：
///
/// ```xml
/// <a:t>line one
/// line two</a:t>
/// ```
///
/// 這是 PowerPoint 與 LibreOffice 都容忍、但 DrawingML 規格上不算正規的寫法
/// （換行的正式表示法是 `<a:br/>`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NewlineMode {
    /// 用 `<a:br/>` 分段。規格正確、視覺與 `Literal` 相同。**預設。**
    #[default]
    LineBreak,
    /// 換行字元原樣寫進 `a:t`。與 Spire 逐位元等價，便於回歸比對。
    Literal,
    /// 每個換行變成獨立段落 `a:p`。段落間距可能與前兩者不同。
    Paragraph,
}

/// 富文本單一字元片段（對應 `<a:r>`）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextRun {
    pub text: String,
    pub color_rgb: Option<[u8; 3]>,
    pub highlight_rgb: Option<[u8; 3]>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub font_size_pt: Option<f64>,
}

impl TextRun {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }

    pub fn color(mut self, rgb: [u8; 3]) -> Self {
        self.color_rgb = Some(rgb);
        self
    }

    pub fn highlight(mut self, rgb: [u8; 3]) -> Self {
        self.highlight_rgb = Some(rgb);
        self
    }

    pub fn bold(mut self, bold: bool) -> Self {
        self.bold = Some(bold);
        self
    }

    pub fn italic(mut self, italic: bool) -> Self {
        self.italic = Some(italic);
        self
    }

    pub fn font_size(mut self, size_pt: f64) -> Self {
        self.font_size_pt = Some(size_pt);
        self
    }
}

/// 段落項目符號設定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulletSpec {
    /// `<a:buNone/>`
    None,
    /// `<a:buChar char="..."/>`
    Char(char),
}

/// 富文本段落內的項目：文字 run 或換行 `<a:br/>`。
#[derive(Debug, Clone, PartialEq)]
pub enum RichItem {
    Run(TextRun),
    Break,
}

/// 單一富文本段落（對應 `<a:p>`）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RichParagraph {
    pub align: Option<Align>,
    pub bullet: Option<BulletSpec>,
    pub mar_l_pt: Option<f64>,
    pub indent_pt: Option<f64>,
    pub space_before_pt: Option<f64>,
    pub items: Vec<RichItem>,
}

/// 一個矩形文字框的完整規格。
#[derive(Debug, Clone)]
pub struct TextBox {
    pub name: String,
    /// 可含 `\n`；每個換行會變成獨立段落（`a:p`）。
    pub text: String,
    pub rect: Rect,
    pub font_family: String,
    /// 東亞字型（`<a:ea>`）。CJK 字元實際用的是這個，不是 `a:latin`。
    ///
    /// 不指定時 PowerPoint 會落到主題字型（`+mn-ea`），渲染結果與原稿的字型
    /// 不一致，字高會有約一成的偏差。
    pub east_asian_font_family: Option<String>,
    pub font_size_pt: f64,
    pub color_rgb: [u8; 3],
    pub align: Align,
    pub anchor: Anchor,
    pub lang: String,
    /// 是否把四邊內距設為 0（對應 `MarginLeft/Right/Top/Bottom = 0`）。
    pub zero_insets: bool,
    pub autofit: AutoFit,
    /// 是否輸出 `<p:style>` 子樹。Spire 會輸出，可省略而不影響視覺。
    pub emit_style: bool,
    /// 多行文字如何表示。
    pub newline: NewlineMode,
    /// 換行方式。
    pub wrap: Wrap,
    /// 文字框填色。`Some` 時畫一個不透明的底色矩形（覆蓋式做法），
    /// `None` 時無填色（靠背景已被擦除）。
    pub fill: Option<[u8; 3]>,
    /// 文字透明度（0 = 完全透明，即 OCR overlay 做法）。
    pub text_alpha: Option<u8>,
    /// 是否粗體。
    pub bold: bool,
    /// 是否東亞直排（`vert="eaVert"`）。
    pub vertical: bool,
    /// 富文本段落；非空時優先於 `text` / `newline`。
    pub rich_paragraphs: Vec<RichParagraph>,
    /// 順時針旋轉角度（度），繞文字框中心。0 時不輸出 `rot`。
    pub rot_deg: f64,
    /// 字距（pt），寫入每個 run 的 `spc`。0 時不輸出。
    pub letter_spacing_pt: f64,
}

impl Default for TextBox {
    fn default() -> Self {
        Self {
            name: "Block_text".to_owned(),
            text: String::new(),
            rect: Rect::ltrb(60.0, 40.0, 660.0, 120.0),
            font_family: "Calibri".to_owned(),
            east_asian_font_family: None,
            font_size_pt: 24.0,
            color_rgb: [0, 0, 0],
            align: Align::Center,
            anchor: Anchor::Middle,
            lang: "en-US".to_owned(),
            zero_insets: true,
            autofit: AutoFit::None,
            emit_style: true,
            newline: NewlineMode::default(),
            wrap: Wrap::default(),
            fill: None,
            text_alpha: None,
            bold: false,
            vertical: false,
            rich_paragraphs: Vec::new(),
            rot_deg: 0.0,
            letter_spacing_pt: 0.0,
        }
    }
}

impl TextBox {
    pub fn new(name: impl Into<String>, text: impl Into<String>, rect: Rect) -> Self {
        Self {
            name: name.into(),
            text: text.into(),
            rect,
            ..Default::default()
        }
    }

    pub fn font(mut self, family: impl Into<String>, size_pt: f64) -> Self {
        self.font_family = family.into();
        self.font_size_pt = size_pt;
        self
    }

    /// 指定東亞字型（CJK 字元實際採用的字型）。
    pub fn east_asian_font(mut self, family: impl Into<String>) -> Self {
        self.east_asian_font_family = Some(family.into());
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    pub fn color(mut self, rgb: [u8; 3]) -> Self {
        self.color_rgb = rgb;
        self
    }

    pub fn autofit(mut self, autofit: AutoFit) -> Self {
        self.autofit = autofit;
        self
    }

    pub fn newline(mut self, mode: NewlineMode) -> Self {
        self.newline = mode;
        self
    }

    pub fn wrap(mut self, wrap: Wrap) -> Self {
        self.wrap = wrap;
        self
    }

    /// 設定文字框填色（覆蓋式做法：用底色矩形蓋住原稿的文字）。
    pub fn fill(mut self, rgb: [u8; 3]) -> Self {
        self.fill = Some(rgb);
        self
    }

    /// 設定文字透明度。`0` 表示文字看不見但仍可選取、編輯（OCR overlay）。
    pub fn text_alpha(mut self, alpha: u8) -> Self {
        self.text_alpha = Some(alpha);
        self
    }

    pub fn bold(mut self, bold: bool) -> Self {
        self.bold = bold;
        self
    }

    pub fn vertical(mut self, vertical: bool) -> Self {
        self.vertical = vertical;
        self
    }

    pub fn rich_paragraphs(mut self, paragraphs: Vec<RichParagraph>) -> Self {
        self.rich_paragraphs = paragraphs;
        self
    }

    /// 產生 `<p:txBody>`，供 `TextBox::build` 與 `AutoShape::build` 共用。
    pub(crate) fn build_tx_body(&self) -> Element {
        let mut body_pr = Element::new("a:bodyPr");
        if self.vertical {
            body_pr.set_attr("vert", "eaVert");
        }
        if self.zero_insets {
            body_pr.set_attr("lIns", "0");
            body_pr.set_attr("tIns", "0");
            body_pr.set_attr("rIns", "0");
            body_pr.set_attr("bIns", "0");
        }
        if self.wrap == Wrap::None {
            body_pr.set_attr("wrap", "none");
        }
        body_pr.set_attr("rtlCol", "0");
        body_pr.set_attr("anchor", self.anchor.token());
        match self.autofit {
            AutoFit::None => {}
            AutoFit::Normal => body_pr = body_pr.child(Element::new("a:normAutofit")),
            AutoFit::Shape => body_pr = body_pr.child(Element::new("a:spAutoFit")),
        }

        let paragraphs = if !self.rich_paragraphs.is_empty() {
            self.rich_paragraphs
                .iter()
                .map(|p| self.build_rich_paragraph(p))
                .collect()
        } else {
            match self.newline {
                NewlineMode::Literal => {
                    vec![self.build_paragraph_from_runs(vec![Patch::Text(&self.text)])]
                }
                NewlineMode::LineBreak => {
                    let mut runs = Vec::new();
                    for (index, line) in self.text.split('\n').enumerate() {
                        if index > 0 {
                            runs.push(Patch::Break);
                        }
                        runs.push(Patch::Text(line));
                    }
                    vec![self.build_paragraph_from_runs(runs)]
                }
                NewlineMode::Paragraph => self
                    .text
                    .split('\n')
                    .map(|line| self.build_paragraph_from_runs(vec![Patch::Text(line)]))
                    .collect(),
            }
        };

        Element::new("p:txBody")
            .child(body_pr)
            .child(Element::new("a:lstStyle"))
            .children(paragraphs)
    }

    /// 產生 `<p:sp>`。
    pub fn build(&self, shape_id: u32) -> Element {
        let (x, y) = self.rect.emu_offset();
        let (cx, cy) = self.rect.emu_extent();

        let tx_body = self.build_tx_body();

        let mut xfrm = Element::new("a:xfrm");
        let rot = ((self.rot_deg * 60_000.0).round() as i64).rem_euclid(21_600_000);
        if rot != 0 {
            xfrm = xfrm.attr("rot", rot.to_string());
        }
        let mut sp_pr = Element::new("p:spPr").child(
            xfrm.child(
                Element::new("a:off")
                    .attr("x", x.to_string())
                    .attr("y", y.to_string()),
            )
            .child(
                Element::new("a:ext")
                    .attr("cx", cx.to_string())
                    .attr("cy", cy.to_string()),
            ),
        );
        sp_pr = sp_pr.child(Element::new("a:prstGeom").attr("prst", "rect"));
        // 覆蓋式：填底色蓋住原稿文字；否則無填色
        sp_pr = match self.fill {
            Some(rgb) => sp_pr.child(
                Element::new("a:solidFill").child(
                    Element::new("a:srgbClr")
                        .attr("val", format!("{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])),
                ),
            ),
            None => sp_pr.child(Element::new("a:noFill")),
        };
        // Line.FillType = none
        sp_pr = sp_pr.child(Element::new("a:ln").child(Element::new("a:noFill")));

        let mut sp = Element::new("p:sp")
            .child(
                Element::new("p:nvSpPr")
                    .child(
                        Element::new("p:cNvPr")
                            .attr("id", shape_id.to_string())
                            .attr("name", self.name.as_str()),
                    )
                    .child(Element::new("p:cNvSpPr"))
                    .child(Element::new("p:nvPr")),
            )
            .child(sp_pr);

        if self.emit_style {
            sp = sp.child(default_shape_style());
        }
        sp.child(tx_body)
    }

    fn build_rich_paragraph(&self, para: &RichParagraph) -> Element {
        let mut p_pr = Element::new("a:pPr");
        if let Some(mar_l) = para.mar_l_pt {
            p_pr.set_attr("marL", emu_from_pt(mar_l).to_string());
        }
        if let Some(indent) = para.indent_pt {
            p_pr.set_attr("indent", emu_from_pt(indent).to_string());
        }
        p_pr.set_attr("algn", para.align.unwrap_or(self.align).token());

        // ECMA-376 CT_TextParagraphProperties order: spcBef -> EG_TextBullet
        if let Some(spc_bef) = para.space_before_pt {
            p_pr = p_pr.child(
                Element::new("a:spcBef").child(
                    Element::new("a:spcPts")
                        .attr("val", centipoint_from_pt(spc_bef).max(0).to_string()),
                ),
            );
        }
        if let Some(bullet) = para.bullet {
            match bullet {
                BulletSpec::None => {
                    p_pr = p_pr.child(Element::new("a:buNone"));
                }
                BulletSpec::Char(ch) => {
                    p_pr = p_pr.child(Element::new("a:buChar").attr("char", ch.to_string()));
                }
            }
        }

        let mut paragraph = Element::new("a:p").child(p_pr);
        for item in &para.items {
            match item {
                RichItem::Run(run) => paragraph = paragraph.child(self.build_rich_run(run)),
                RichItem::Break => paragraph = paragraph.child(Element::new("a:br")),
            }
        }
        paragraph
    }

    fn build_rich_run(&self, run: &TextRun) -> Element {
        let size_pt = run.font_size_pt.unwrap_or(self.font_size_pt);
        let bold = run.bold.unwrap_or(self.bold);
        let italic = run.italic.unwrap_or(false);
        let rgb = run.color_rgb.unwrap_or(self.color_rgb);

        let mut r_pr = Element::new("a:rPr")
            .attr("lang", self.lang.as_str())
            .attr("sz", centipoint_from_pt(size_pt).to_string());
        if bold {
            r_pr.set_attr("b", "1");
        }
        if italic {
            r_pr.set_attr("i", "1");
        }
        r_pr.set_attr("dirty", "1");
        self.set_spacing(&mut r_pr);

        // Strict ECMA-376 CT_TextCharacterProperties order:
        // solidFill -> highlight (optional) -> latin -> ea (optional)
        let color = Element::new("a:srgbClr")
            .attr("val", format!("{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]));
        let color = match self.text_alpha {
            Some(alpha) => color
                .child(Element::new("a:alpha").attr("val", ((alpha as u32) * 1000).to_string())),
            None => color,
        };
        r_pr = r_pr.child(Element::new("a:solidFill").child(color));

        if let Some(hl) = run.highlight_rgb {
            r_pr = r_pr.child(
                Element::new("a:highlight").child(
                    Element::new("a:srgbClr")
                        .attr("val", format!("{:02X}{:02X}{:02X}", hl[0], hl[1], hl[2])),
                ),
            );
        }

        r_pr = r_pr.child(Element::new("a:latin").attr("typeface", self.font_family.as_str()));
        if let Some(ea) = &self.east_asian_font_family {
            r_pr = r_pr.child(Element::new("a:ea").attr("typeface", ea.as_str()));
        }

        Element::new("a:r")
            .child(r_pr)
            .child(Element::text("a:t", run.text.as_str()))
    }

    fn build_paragraph_from_runs(&self, runs: Vec<Patch<'_>>) -> Element {
        let mut paragraph =
            Element::new("a:p").child(Element::new("a:pPr").attr("algn", self.align.token()));
        for run in runs {
            match run {
                Patch::Text(text) => paragraph = paragraph.child(self.build_run(text)),
                Patch::Break => paragraph = paragraph.child(Element::new("a:br")),
            }
        }
        paragraph
    }

    /// 字距寫成 `spc`（百分之一點）。
    fn set_spacing(&self, r_pr: &mut Element) {
        let spc = (self.letter_spacing_pt * 100.0).round() as i64;
        if spc != 0 {
            r_pr.set_attr("spc", spc.to_string());
        }
    }

    fn build_run(&self, text: &str) -> Element {
        let mut r_pr = Element::new("a:rPr")
            .attr("lang", self.lang.as_str())
            .attr("sz", centipoint_from_pt(self.font_size_pt).to_string())
            .attr("dirty", "1");
        if self.bold {
            r_pr.set_attr("b", "1");
        }
        self.set_spacing(&mut r_pr);
        let r_pr = r_pr
            .child(Element::new("a:solidFill").child({
                let color = Element::new("a:srgbClr").attr(
                    "val",
                    format!(
                        "{:02X}{:02X}{:02X}",
                        self.color_rgb[0], self.color_rgb[1], self.color_rgb[2]
                    ),
                );
                match self.text_alpha {
                    Some(alpha) => color.child(
                        Element::new("a:alpha").attr("val", ((alpha as u32) * 1000).to_string()),
                    ),
                    None => color,
                }
            }))
            .child(Element::new("a:latin").attr("typeface", self.font_family.as_str()));
        let r_pr = match &self.east_asian_font_family {
            Some(ea) => r_pr.child(Element::new("a:ea").attr("typeface", ea.as_str())),
            None => r_pr,
        };

        Element::new("a:r")
            .child(r_pr)
            .child(Element::text("a:t", text))
    }
}

/// 通用幾何形狀（卡片、圓角矩形、絲帶標籤等），可選擇內嵌文字框。
#[derive(Debug, Clone)]
pub struct AutoShape {
    pub name: String,
    pub rect: Rect,
    /// DrawingML 預設幾何名稱，例如 `"rect"`、`"roundRect"`、`"snip2DiagRect"`。
    pub prst: String,
    /// 幾何調整值（例如 `roundRect` 的圓角比例 `adj`，範圍 `0..=50000`）。
    pub adj: Option<u32>,
    pub fill_rgb: Option<[u8; 3]>,
    /// 外框線 `(rgb, width_pt)`；`None` 時輸出 `<a:ln><a:noFill/></a:ln>`。
    pub stroke: Option<([u8; 3], f64)>,
    pub text_box: Option<TextBox>,
}

impl AutoShape {
    pub fn new(name: impl Into<String>, prst: impl Into<String>, rect: Rect) -> Self {
        Self {
            name: name.into(),
            rect,
            prst: prst.into(),
            adj: None,
            fill_rgb: None,
            stroke: None,
            text_box: None,
        }
    }

    pub fn rect(name: impl Into<String>, rect: Rect) -> Self {
        Self::new(name, "rect", rect)
    }

    pub fn round_rect(name: impl Into<String>, rect: Rect, adj: u32) -> Self {
        Self::new(name, "roundRect", rect).adj(adj)
    }

    pub fn adj(mut self, adj: u32) -> Self {
        self.adj = Some(adj);
        self
    }

    pub fn fill(mut self, rgb: [u8; 3]) -> Self {
        self.fill_rgb = Some(rgb);
        self
    }

    pub fn stroke(mut self, rgb: [u8; 3], width_pt: f64) -> Self {
        self.stroke = Some((rgb, width_pt));
        self
    }

    pub fn text_box(mut self, text_box: TextBox) -> Self {
        self.text_box = Some(text_box);
        self
    }

    /// 產生 `<p:sp>`。
    pub fn build(&self, shape_id: u32) -> Element {
        let (x, y) = self.rect.emu_offset();
        let (cx, cy) = self.rect.emu_extent();

        let av_lst = match self.adj {
            Some(val) => Element::new("a:avLst").child(
                Element::new("a:gd")
                    .attr("name", "adj")
                    .attr("fmla", format!("val {val}")),
            ),
            None => Element::new("a:avLst"),
        };

        let mut sp_pr = Element::new("p:spPr")
            .child(
                Element::new("a:xfrm")
                    .child(
                        Element::new("a:off")
                            .attr("x", x.to_string())
                            .attr("y", y.to_string()),
                    )
                    .child(
                        Element::new("a:ext")
                            .attr("cx", cx.to_string())
                            .attr("cy", cy.to_string()),
                    ),
            )
            .child(
                Element::new("a:prstGeom")
                    .attr("prst", self.prst.as_str())
                    .child(av_lst),
            );

        sp_pr = match self.fill_rgb {
            Some(rgb) => sp_pr.child(
                Element::new("a:solidFill").child(
                    Element::new("a:srgbClr")
                        .attr("val", format!("{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])),
                ),
            ),
            None => sp_pr.child(Element::new("a:noFill")),
        };

        sp_pr = match self.stroke {
            Some((rgb, width_pt)) => sp_pr.child(
                Element::new("a:ln")
                    .attr("w", emu_from_pt(width_pt).max(0).to_string())
                    .child(
                        Element::new("a:solidFill").child(
                            Element::new("a:srgbClr")
                                .attr("val", format!("{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])),
                        ),
                    ),
            ),
            None => sp_pr.child(Element::new("a:ln").child(Element::new("a:noFill"))),
        };

        let mut sp = Element::new("p:sp")
            .child(
                Element::new("p:nvSpPr")
                    .child(
                        Element::new("p:cNvPr")
                            .attr("id", shape_id.to_string())
                            .attr("name", self.name.as_str()),
                    )
                    .child(Element::new("p:cNvSpPr"))
                    .child(Element::new("p:nvPr")),
            )
            .child(sp_pr);

        if let Some(tb) = &self.text_box {
            sp = sp.child(tb.build_tx_body());
        }
        sp
    }
}

/// 段落內的一個片段。
#[derive(Debug, Clone, Copy)]
enum Patch<'a> {
    Text(&'a str),
    Break,
}

/// Spire 對新建形狀附加的預設主題參照。
///
/// 視覺上被 `spPr` 的 `a:noFill` / `a:ln/a:noFill` 覆蓋，省略不影響呈現，
/// 但保留可讓輸出與既有版本更接近。
fn default_shape_style() -> Element {
    Element::new("p:style")
        .child(
            Element::new("a:lnRef").attr("idx", "2").child(
                Element::new("a:schemeClr")
                    .attr("val", "accent1")
                    .child(Element::new("a:shade").attr("val", "50000")),
            ),
        )
        .child(
            Element::new("a:fillRef")
                .attr("idx", "1")
                .child(Element::new("a:schemeClr").attr("val", "accent1")),
        )
        .child(
            Element::new("a:effectRef")
                .attr("idx", "0")
                .child(Element::new("a:schemeClr").attr("val", "accent1")),
        )
        .child(
            Element::new("a:fontRef")
                .attr("idx", "minor")
                .child(Element::new("a:schemeClr").attr("val", "lt1")),
        )
}
