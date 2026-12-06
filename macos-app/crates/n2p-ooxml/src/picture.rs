//! `p:pic` 寫入器：插入圖片。
//!
//! 對照 `assets/probe-pptx/3_picture.pptx`。
//!
//! 注意 `<p:pic>` 與 `<p:sp>` 的子節點順序不同：
//! `pic` 是 `nvPicPr` → `blipFill` → `spPr`；`sp` 是 `nvSpPr` → `spPr` → `txBody`。

use crate::emu::Rect;
use crate::xml::Element;

/// 圖片形狀規格。
#[derive(Debug, Clone)]
pub struct Picture {
    pub name: String,
    /// 影像 part 的關聯 id（由 `Package::add_image_for` 取得）。
    pub embed_rid: String,
    pub rect: Rect,
    /// 是否關閉外框線（對應 `Line.FillType = none`）。
    pub no_line: bool,
    /// 選填的向量 SVG 關聯 id（透過 `<asvg:svgBlip>` 內嵌，PNG 作為降級預覽）。
    pub svg_embed_rid: Option<String>,
}

impl Picture {
    pub fn new(name: impl Into<String>, embed_rid: impl Into<String>, rect: Rect) -> Self {
        Self {
            name: name.into(),
            embed_rid: embed_rid.into(),
            rect,
            no_line: true,
            svg_embed_rid: None,
        }
    }

    pub fn svg_embed(mut self, rid: impl Into<String>) -> Self {
        self.svg_embed_rid = Some(rid.into());
        self
    }

    /// 產生 `<p:pic>`。
    pub fn build(&self, shape_id: u32) -> Element {
        let (x, y) = self.rect.emu_offset();
        let (cx, cy) = self.rect.emu_extent();

        let mut sp_pr = Element::new("p:spPr").child(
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
        );
        sp_pr = sp_pr.child(Element::new("a:prstGeom").attr("prst", "rect"));
        if self.no_line {
            sp_pr = sp_pr.child(Element::new("a:ln").child(Element::new("a:noFill")));
        }

        let mut blip = Element::new("a:blip").attr("r:embed", self.embed_rid.as_str());
        if let Some(svg_rid) = &self.svg_embed_rid {
            blip = blip.child(
                Element::new("a:extLst").child(
                    Element::new("a:ext")
                        .attr("uri", "{96DAC541-7B7A-43D3-8B79-37D633B846F1}")
                        .child(
                            Element::new("asvg:svgBlip")
                                .attr(
                                    "xmlns:asvg",
                                    "http://schemas.microsoft.com/office/drawing/2016/SVG/main",
                                )
                                .attr("r:embed", svg_rid.as_str()),
                        ),
                ),
            );
        }

        Element::new("p:pic")
            .child(
                Element::new("p:nvPicPr")
                    .child(
                        Element::new("p:cNvPr")
                            .attr("id", shape_id.to_string())
                            .attr("name", self.name.as_str()),
                    )
                    .child(Element::new("p:cNvPicPr"))
                    .child(Element::new("p:nvPr")),
            )
            .child(
                Element::new("p:blipFill")
                    .child(blip)
                    .child(Element::new("a:srcRect"))
                    .child(Element::new("a:stretch").child(Element::new("a:fillRect"))),
            )
            .child(sp_pr)
    }
}
