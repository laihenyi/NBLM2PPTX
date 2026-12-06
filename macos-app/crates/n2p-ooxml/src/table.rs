//! `p:graphicFrame` / `a:tbl` 寫入器：原生 PowerPoint 表格。

use crate::emu::{Rect, centipoint_from_pt, emu_from_pt};
use crate::shape::Align;
use crate::xml::Element;

/// DrawingML 表格 `a:graphicData/@uri`。
pub const TABLE_URI: &str = "http://schemas.openxmlformats.org/drawingml/2006/table";

/// 表格單一儲存格規格。
#[derive(Debug, Clone, PartialEq)]
pub struct TableCell {
    pub text: String,
    pub bold: bool,
    pub color_rgb: [u8; 3],
    pub fill_rgb: Option<[u8; 3]>,
    pub align: Align,
    pub font_size_pt: Option<f64>,
}

impl Default for TableCell {
    fn default() -> Self {
        Self {
            text: String::new(),
            bold: false,
            color_rgb: [0, 0, 0],
            fill_rgb: None,
            align: Align::Left,
            font_size_pt: None,
        }
    }
}

impl TableCell {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }

    pub fn bold(mut self, bold: bool) -> Self {
        self.bold = bold;
        self
    }

    pub fn color(mut self, rgb: [u8; 3]) -> Self {
        self.color_rgb = rgb;
        self
    }

    pub fn fill(mut self, rgb: [u8; 3]) -> Self {
        self.fill_rgb = Some(rgb);
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    pub fn font_size(mut self, size_pt: f64) -> Self {
        self.font_size_pt = Some(size_pt);
        self
    }
}

/// 原生表格形狀規格（`<p:graphicFrame>` 內含 `<a:tbl>`）。
#[derive(Debug, Clone)]
pub struct TableShape {
    pub name: String,
    pub rect: Rect,
    pub col_widths_pt: Vec<f64>,
    pub row_heights_pt: Vec<f64>,
    pub rows: Vec<Vec<TableCell>>,
    pub border_rgb: Option<[u8; 3]>,
    pub border_width_pt: f64,
    pub font_family: String,
    pub east_asian_font_family: Option<String>,
    pub font_size_pt: f64,
    pub lang: String,
    pub first_row: bool,
    pub band_row: bool,
}

impl TableShape {
    pub fn new(
        name: impl Into<String>,
        rect: Rect,
        col_widths_pt: Vec<f64>,
        row_heights_pt: Vec<f64>,
        rows: Vec<Vec<TableCell>>,
    ) -> Self {
        Self {
            name: name.into(),
            rect,
            col_widths_pt,
            row_heights_pt,
            rows,
            border_rgb: None,
            border_width_pt: 0.75,
            font_family: "Calibri".to_owned(),
            east_asian_font_family: None,
            font_size_pt: 12.0,
            lang: "en-US".to_owned(),
            first_row: true,
            band_row: true,
        }
    }

    pub fn border(mut self, rgb: [u8; 3], width_pt: f64) -> Self {
        self.border_rgb = Some(rgb);
        self.border_width_pt = width_pt;
        self
    }

    pub fn border_rgb(mut self, rgb: Option<[u8; 3]>) -> Self {
        self.border_rgb = rgb;
        self
    }

    pub fn font(mut self, family: impl Into<String>, size_pt: f64) -> Self {
        self.font_family = family.into();
        self.font_size_pt = size_pt;
        self
    }

    pub fn east_asian_font(mut self, family: impl Into<String>) -> Self {
        self.east_asian_font_family = Some(family.into());
        self
    }

    pub fn lang(mut self, lang: impl Into<String>) -> Self {
        self.lang = lang.into();
        self
    }

    pub fn first_row(mut self, first_row: bool) -> Self {
        self.first_row = first_row;
        self
    }

    pub fn band_row(mut self, band_row: bool) -> Self {
        self.band_row = band_row;
        self
    }

    /// 產生 `<p:graphicFrame>`。
    pub fn build(&self, shape_id: u32) -> Element {
        let (x, y) = self.rect.emu_offset();
        let (cx, cy) = self.rect.emu_extent();

        let col_count = self
            .col_widths_pt
            .len()
            .max(self.rows.iter().map(Vec::len).max().unwrap_or(0));

        let col_widths: Vec<f64> = if self.col_widths_pt.len() >= col_count {
            self.col_widths_pt[..col_count].to_vec()
        } else if col_count > 0 {
            let fallback = self.rect.width_pt().max(1.0) / col_count as f64;
            let mut widths = self.col_widths_pt.clone();
            widths.resize(col_count, fallback);
            widths
        } else {
            Vec::new()
        };

        let mut tbl_pr = Element::new("a:tblPr");
        if self.first_row {
            tbl_pr.set_attr("firstRow", "1");
        }
        if self.band_row {
            tbl_pr.set_attr("bandRow", "1");
        }

        let mut tbl_grid = Element::new("a:tblGrid");
        for w in &col_widths {
            tbl_grid = tbl_grid
                .child(Element::new("a:gridCol").attr("w", emu_from_pt(*w).max(0).to_string()));
        }

        let default_row_h = self.rect.height_pt().max(1.0) / self.rows.len().max(1) as f64;
        let mut tbl = Element::new("a:tbl").child(tbl_pr).child(tbl_grid);

        for (row_idx, row) in self.rows.iter().enumerate() {
            let row_h = self
                .row_heights_pt
                .get(row_idx)
                .copied()
                .unwrap_or(default_row_h);
            let mut tr = Element::new("a:tr").attr("h", emu_from_pt(row_h).max(0).to_string());

            let empty_cell = TableCell::default();
            for col_idx in 0..col_count {
                let cell = row.get(col_idx).unwrap_or(&empty_cell);
                tr = tr.child(self.build_cell(cell));
            }
            tbl = tbl.child(tr);
        }

        Element::new("p:graphicFrame")
            .child(
                Element::new("p:nvGraphicFramePr")
                    .child(
                        Element::new("p:cNvPr")
                            .attr("id", shape_id.to_string())
                            .attr("name", self.name.as_str()),
                    )
                    .child(
                        Element::new("p:cNvGraphicFramePr")
                            .child(Element::new("a:graphicFrameLocks").attr("noGrp", "1")),
                    )
                    .child(Element::new("p:nvPr")),
            )
            .child(
                Element::new("p:xfrm")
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
                Element::new("a:graphic").child(
                    Element::new("a:graphicData")
                        .attr("uri", TABLE_URI)
                        .child(tbl),
                ),
            )
    }

    fn build_cell(&self, cell: &TableCell) -> Element {
        let size_pt = cell.font_size_pt.unwrap_or(self.font_size_pt);
        let paragraphs: Vec<Element> = cell
            .text
            .split('\n')
            .map(|line| {
                let mut r_pr = Element::new("a:rPr")
                    .attr("lang", self.lang.as_str())
                    .attr("sz", centipoint_from_pt(size_pt).to_string());
                if cell.bold {
                    r_pr.set_attr("b", "1");
                }
                r_pr.set_attr("dirty", "1");
                r_pr = r_pr
                    .child(
                        Element::new("a:solidFill").child(Element::new("a:srgbClr").attr(
                            "val",
                            format!(
                                "{:02X}{:02X}{:02X}",
                                cell.color_rgb[0], cell.color_rgb[1], cell.color_rgb[2]
                            ),
                        )),
                    )
                    .child(Element::new("a:latin").attr("typeface", self.font_family.as_str()));
                if let Some(ea) = &self.east_asian_font_family {
                    r_pr = r_pr.child(Element::new("a:ea").attr("typeface", ea.as_str()));
                }

                Element::new("a:p")
                    .child(Element::new("a:pPr").attr("algn", cell.align.token()))
                    .child(
                        Element::new("a:r")
                            .child(r_pr)
                            .child(Element::text("a:t", line)),
                    )
            })
            .collect();

        let tx_body = Element::new("a:txBody")
            .child(Element::new("a:bodyPr"))
            .child(Element::new("a:lstStyle"))
            .children(paragraphs);

        // Strict ECMA-376 CT_TableCellProperties child order:
        // lnL -> lnR -> lnT -> lnB -> EG_FillProperties (solidFill / noFill)
        let mut tc_pr = Element::new("a:tcPr").attr("anchor", "ctr");
        for edge in ["a:lnL", "a:lnR", "a:lnT", "a:lnB"] {
            tc_pr = tc_pr.child(self.build_border_line(edge));
        }
        tc_pr = match cell.fill_rgb {
            Some(rgb) => tc_pr.child(
                Element::new("a:solidFill").child(
                    Element::new("a:srgbClr")
                        .attr("val", format!("{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])),
                ),
            ),
            None => tc_pr.child(Element::new("a:noFill")),
        };

        Element::new("a:tc").child(tx_body).child(tc_pr)
    }

    fn build_border_line(&self, tag: &str) -> Element {
        match self.border_rgb {
            Some(rgb) => Element::new(tag)
                .attr("w", emu_from_pt(self.border_width_pt).max(0).to_string())
                .child(
                    Element::new("a:solidFill").child(
                        Element::new("a:srgbClr")
                            .attr("val", format!("{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])),
                    ),
                ),
            None => Element::new(tag).child(Element::new("a:noFill")),
        }
    }
}
