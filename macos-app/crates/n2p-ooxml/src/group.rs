//! `p:grpSp` 寫入器：形狀群組。
//!
//! 群組的 `a:chOff` 與 `a:chExt` 與群組自身的 `a:off`、`a:ext` 相同，
//! 因此成員形狀直接使用與投影片一致的 EMU 座標系，不需另外做群組內座標轉換。

use crate::emu::Rect;
use crate::picture::Picture;
use crate::shape::{AutoShape, TextBox};
use crate::vector::VectorShape;
use crate::xml::Element;

/// 可放進 `<p:grpSp>` 的成員形狀。
#[derive(Debug, Clone)]
pub enum GroupMember {
    AutoShape(AutoShape),
    TextBox(TextBox),
    Picture(Picture),
    Vector(VectorShape),
}

impl GroupMember {
    pub fn build(&self, shape_id: u32) -> Element {
        match self {
            Self::AutoShape(s) => s.build(shape_id),
            Self::TextBox(t) => t.build(shape_id),
            Self::Picture(p) => p.build(shape_id),
            Self::Vector(v) => v.build(shape_id),
        }
    }
}

/// 群組形狀規格（`<p:grpSp>`）。
#[derive(Debug, Clone)]
pub struct GroupShape {
    pub name: String,
    pub rect: Rect,
    pub members: Vec<GroupMember>,
}

impl GroupShape {
    pub fn new(name: impl Into<String>, rect: Rect) -> Self {
        Self {
            name: name.into(),
            rect,
            members: Vec::new(),
        }
    }

    pub fn member(mut self, member: GroupMember) -> Self {
        self.members.push(member);
        self
    }

    pub fn members(mut self, members: Vec<GroupMember>) -> Self {
        self.members = members;
        self
    }

    /// 產生 `<p:grpSp>`，依序配置 `first_shape_id` 給群組本身、`first_shape_id + 1..` 給成員，
    /// 並回傳 `(群組元素, 下一個可用 id)`。
    pub fn build_with_next_id(&self, first_shape_id: u32) -> (Element, u32) {
        let (x, y) = self.rect.emu_offset();
        let (cx, cy) = self.rect.emu_extent();

        let grp_sp_pr = Element::new("p:grpSpPr").child(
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
                )
                .child(
                    Element::new("a:chOff")
                        .attr("x", x.to_string())
                        .attr("y", y.to_string()),
                )
                .child(
                    Element::new("a:chExt")
                        .attr("cx", cx.to_string())
                        .attr("cy", cy.to_string()),
                ),
        );

        let mut grp = Element::new("p:grpSp")
            .child(
                Element::new("p:nvGrpSpPr")
                    .child(
                        Element::new("p:cNvPr")
                            .attr("id", first_shape_id.to_string())
                            .attr("name", self.name.as_str()),
                    )
                    .child(Element::new("p:cNvGrpSpPr"))
                    .child(Element::new("p:nvPr")),
            )
            .child(grp_sp_pr);

        let mut next_id = first_shape_id.saturating_add(1);
        for member in &self.members {
            grp = grp.child(member.build(next_id));
            next_id = next_id.saturating_add(1);
        }

        (grp, next_id)
    }

    /// 產生 `<p:grpSp>`。
    pub fn build(&self, first_shape_id: u32) -> Element {
        self.build_with_next_id(first_shape_id).0
    }
}
