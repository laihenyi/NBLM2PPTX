//! 向量形狀：自訂幾何（`custGeom`）、預設幾何、純色／漸層填色、透明度、外框線。
//!
//! `spPr` 子節點順序依 CT_ShapeProperties：`xfrm → prstGeom|custGeom → 填色 → ln → effectLst`。

use crate::emu::{Rect, emu_from_pt};
use crate::xml::Element;

/// 一個可編輯的向量形狀。
#[derive(Debug, Clone, PartialEq)]
pub struct VectorShape {
    pub name: String,
    pub rect: Rect,
    pub geom: Geometry,
    pub fill: Fill,
    pub line: Option<LineSpec>,
    pub effects: Vec<EffectSpec>,
    /// 順時針旋轉角度（度）。
    pub rot_deg: f64,
}

/// 幾何。`Custom` 的座標是形狀外框內的局部 EMU（左上角為原點）。
#[derive(Debug, Clone, PartialEq)]
pub enum Geometry {
    Preset { prst: String, adj: Option<u32> },
    Custom { w: i64, h: i64, cmds: Vec<GeomCmd> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeomCmd {
    MoveTo(i64, i64),
    LineTo(i64, i64),
    CubicTo(i64, i64, i64, i64, i64, i64),
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Fill {
    None,
    Solid {
        rgb: [u8; 3],
        alpha: f32,
    },
    /// `angle_deg`：DrawingML 角度，0° 為由左到右、順時針增加。
    Linear {
        stops: Vec<GradStop>,
        angle_deg: f64,
    },
    /// `center`：外框內的比例座標 `0..=1`。
    Radial {
        stops: Vec<GradStop>,
        center: (f64, f64),
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradStop {
    /// `0..=1`。
    pub pos: f32,
    pub rgb: [u8; 3],
    pub alpha: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineSpec {
    pub rgb: [u8; 3],
    pub alpha: f32,
    pub width_pt: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EffectSpec {
    OuterShadow {
        dist_pt: f64,
        dir_deg: f64,
        blur_pt: f64,
        rgb: [u8; 3],
        alpha: f32,
    },
    Glow {
        radius_pt: f64,
        rgb: [u8; 3],
        alpha: f32,
    },
}

/// 千分之一百分比（1.0 → 100000）。
fn per_mille_percent(v: f64) -> i64 {
    (v.clamp(0.0, 1.0) * 100_000.0).round() as i64
}

/// 六萬分之一度，正規化到 `0..21600000`。
fn angle_units(deg: f64) -> i64 {
    ((deg * 60_000.0).round() as i64).rem_euclid(21_600_000)
}

fn srgb(rgb: [u8; 3], alpha: f32) -> Element {
    let el = Element::new("a:srgbClr")
        .attr("val", format!("{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]));
    let a = per_mille_percent(alpha as f64);
    if a >= 100_000 {
        el
    } else {
        el.child(Element::new("a:alpha").attr("val", a.to_string()))
    }
}

fn gs_lst(stops: &[GradStop]) -> Element {
    Element::new("a:gsLst").children(stops.iter().map(|s| {
        Element::new("a:gs")
            .attr("pos", per_mille_percent(s.pos as f64).to_string())
            .child(srgb(s.rgb, s.alpha))
    }))
}

fn fill_element(fill: &Fill) -> Element {
    match fill {
        Fill::None => Element::new("a:noFill"),
        Fill::Solid { rgb, alpha } => Element::new("a:solidFill").child(srgb(*rgb, *alpha)),
        Fill::Linear { stops, angle_deg } => Element::new("a:gradFill")
            .attr("rotWithShape", "1")
            .child(gs_lst(stops))
            .child(
                Element::new("a:lin")
                    .attr("ang", angle_units(*angle_deg).to_string())
                    .attr("scaled", "0"),
            ),
        Fill::Radial { stops, center } => {
            let (cx, cy) = (center.0.clamp(0.0, 1.0), center.1.clamp(0.0, 1.0));
            Element::new("a:gradFill")
                .attr("rotWithShape", "1")
                .child(gs_lst(stops))
                .child(
                    Element::new("a:path").attr("path", "circle").child(
                        Element::new("a:fillToRect")
                            .attr("l", per_mille_percent(cx).to_string())
                            .attr("t", per_mille_percent(cy).to_string())
                            .attr("r", per_mille_percent(1.0 - cx).to_string())
                            .attr("b", per_mille_percent(1.0 - cy).to_string()),
                    ),
                )
        }
    }
}

fn pt(x: i64, y: i64) -> Element {
    Element::new("a:pt")
        .attr("x", x.to_string())
        .attr("y", y.to_string())
}

fn geometry_element(geom: &Geometry) -> Element {
    match geom {
        Geometry::Preset { prst, adj } => {
            let av_lst = match adj {
                Some(val) => Element::new("a:avLst").child(
                    Element::new("a:gd")
                        .attr("name", "adj")
                        .attr("fmla", format!("val {val}")),
                ),
                None => Element::new("a:avLst"),
            };
            Element::new("a:prstGeom")
                .attr("prst", prst.as_str())
                .child(av_lst)
        }
        Geometry::Custom { w, h, cmds } => {
            let path = Element::new("a:path")
                .attr("w", w.to_string())
                .attr("h", h.to_string())
                .children(cmds.iter().map(|c| {
                    match *c {
                        GeomCmd::MoveTo(x, y) => Element::new("a:moveTo").child(pt(x, y)),
                        GeomCmd::LineTo(x, y) => Element::new("a:lnTo").child(pt(x, y)),
                        GeomCmd::CubicTo(x1, y1, x2, y2, x, y) => Element::new("a:cubicBezTo")
                            .child(pt(x1, y1))
                            .child(pt(x2, y2))
                            .child(pt(x, y)),
                        GeomCmd::Close => Element::new("a:close"),
                    }
                }));
            Element::new("a:custGeom")
                .child(Element::new("a:avLst"))
                .child(Element::new("a:gdLst"))
                .child(Element::new("a:ahLst"))
                .child(Element::new("a:cxnLst"))
                .child(
                    Element::new("a:rect")
                        .attr("l", "0")
                        .attr("t", "0")
                        .attr("r", "r")
                        .attr("b", "b"),
                )
                .child(Element::new("a:pathLst").child(path))
        }
    }
}

/// `a:effectLst`，子節點依 CT_EffectList 順序：`glow` 在 `outerShdw` 之前。沒有效果時回傳 `None`。
fn effect_list(effects: &[EffectSpec]) -> Option<Element> {
    if effects.is_empty() {
        return None;
    }
    let glows = effects.iter().filter_map(|e| match *e {
        EffectSpec::Glow {
            radius_pt,
            rgb,
            alpha,
        } => Some(
            Element::new("a:glow")
                .attr("rad", emu_from_pt(radius_pt).max(0).to_string())
                .child(srgb(rgb, alpha)),
        ),
        _ => None,
    });
    let shadows = effects.iter().filter_map(|e| match *e {
        EffectSpec::OuterShadow {
            dist_pt,
            dir_deg,
            blur_pt,
            rgb,
            alpha,
        } => Some(
            Element::new("a:outerShdw")
                .attr("blurRad", emu_from_pt(blur_pt).max(0).to_string())
                .attr("dist", emu_from_pt(dist_pt).max(0).to_string())
                .attr("dir", angle_units(dir_deg).to_string())
                .attr("algn", "ctr")
                .attr("rotWithShape", "0")
                .child(srgb(rgb, alpha)),
        ),
        _ => None,
    });
    Some(Element::new("a:effectLst").children(glows.chain(shadows)))
}

fn line_element(line: Option<&LineSpec>) -> Element {
    match line {
        Some(l) => Element::new("a:ln")
            .attr("w", emu_from_pt(l.width_pt).max(0).to_string())
            .child(Element::new("a:solidFill").child(srgb(l.rgb, l.alpha))),
        None => Element::new("a:ln").child(Element::new("a:noFill")),
    }
}

impl VectorShape {
    /// 產生 `<p:sp>`。`effects` 為空時不輸出 `effectLst`。
    pub fn build(&self, shape_id: u32) -> Element {
        let (x, y) = self.rect.emu_offset();
        let (cx, cy) = self.rect.emu_extent();
        let mut xfrm = Element::new("a:xfrm");
        let rot = angle_units(self.rot_deg);
        if rot != 0 {
            xfrm = xfrm.attr("rot", rot.to_string());
        }
        let xfrm = xfrm
            .child(
                Element::new("a:off")
                    .attr("x", x.to_string())
                    .attr("y", y.to_string()),
            )
            .child(
                Element::new("a:ext")
                    .attr("cx", cx.max(0).to_string())
                    .attr("cy", cy.max(0).to_string()),
            );
        let mut sp_pr = Element::new("p:spPr")
            .child(xfrm)
            .child(geometry_element(&self.geom))
            .child(fill_element(&self.fill))
            .child(line_element(self.line.as_ref()));
        if let Some(effects) = effect_list(&self.effects) {
            sp_pr = sp_pr.child(effects);
        }
        Element::new("p:sp")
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
            .child(sp_pr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::{Document, Node, to_bytes};

    fn xml_of(el: Element) -> String {
        let bytes = to_bytes(&Document {
            declaration: None,
            root: el,
        })
        .unwrap();
        String::from_utf8(bytes).unwrap()
    }

    fn names(el: &Element) -> Vec<&str> {
        el.children
            .iter()
            .filter_map(|n| match n {
                Node::Element(e) => Some(e.name.as_str()),
                _ => None,
            })
            .collect()
    }

    fn shape(geom: Geometry, fill: Fill) -> VectorShape {
        VectorShape {
            name: "NB3_bg_shape_1".into(),
            rect: Rect::ltrb(10.0, 20.0, 110.0, 70.0),
            geom,
            fill,
            line: None,
            effects: Vec::new(),
            rot_deg: 0.0,
        }
    }

    fn rect_geom() -> Geometry {
        Geometry::Preset {
            prst: "rect".into(),
            adj: None,
        }
    }

    fn stops() -> Vec<GradStop> {
        vec![
            GradStop {
                pos: 0.0,
                rgb: [255, 0, 0],
                alpha: 1.0,
            },
            GradStop {
                pos: 1.0,
                rgb: [0, 0, 255],
                alpha: 0.5,
            },
        ]
    }

    fn sp_pr(el: &Element) -> &Element {
        el.child_el("p:spPr").expect("p:spPr")
    }

    #[test]
    fn solid_fill_with_alpha_writes_alpha_child() {
        let s = shape(
            rect_geom(),
            Fill::Solid {
                rgb: [0x12, 0x34, 0x56],
                alpha: 0.5,
            },
        );
        let xml = xml_of(s.build(7));
        assert!(
            xml.contains(r#"<a:srgbClr val="123456"><a:alpha val="50000"/></a:srgbClr>"#),
            "{xml}"
        );
    }

    #[test]
    fn opaque_fill_omits_alpha() {
        let s = shape(
            rect_geom(),
            Fill::Solid {
                rgb: [1, 2, 3],
                alpha: 1.0,
            },
        );
        let xml = xml_of(s.build(7));
        assert!(xml.contains(r#"<a:srgbClr val="010203"/>"#), "{xml}");
        assert!(!xml.contains("a:alpha"), "{xml}");
    }

    #[test]
    fn linear_gradient_writes_stops_and_angle() {
        let s = shape(
            rect_geom(),
            Fill::Linear {
                stops: stops(),
                angle_deg: 90.0,
            },
        );
        let xml = xml_of(s.build(7));
        assert_eq!(xml.matches("<a:gs ").count(), 2, "{xml}");
        assert!(xml.contains(r#"<a:gs pos="0">"#), "{xml}");
        assert!(xml.contains(r#"<a:gs pos="100000">"#), "{xml}");
        assert!(
            xml.contains(r#"<a:lin ang="5400000" scaled="0"/>"#),
            "{xml}"
        );
        assert!(xml.contains(r#"<a:alpha val="50000"/>"#), "{xml}");
    }

    #[test]
    fn radial_gradient_uses_circle_path() {
        let s = shape(
            rect_geom(),
            Fill::Radial {
                stops: stops(),
                center: (0.5, 0.25),
            },
        );
        let xml = xml_of(s.build(7));
        assert!(
            xml.contains(r#"<a:path path="circle"><a:fillToRect l="50000" t="25000" r="50000" b="75000"/></a:path>"#),
            "{xml}"
        );
    }

    #[test]
    fn custom_geometry_has_required_children_in_order() {
        let s = shape(
            Geometry::Custom {
                w: 1000,
                h: 500,
                cmds: vec![
                    GeomCmd::MoveTo(0, 0),
                    GeomCmd::LineTo(1000, 0),
                    GeomCmd::LineTo(1000, 500),
                    GeomCmd::Close,
                ],
            },
            Fill::None,
        );
        let el = s.build(7);
        let cust = sp_pr(&el).child_el("a:custGeom").expect("a:custGeom");
        assert_eq!(
            names(cust),
            [
                "a:avLst",
                "a:gdLst",
                "a:ahLst",
                "a:cxnLst",
                "a:rect",
                "a:pathLst"
            ]
        );
        let xml = xml_of(el);
        assert!(
            xml.contains(r#"<a:rect l="0" t="0" r="r" b="b"/>"#),
            "{xml}"
        );
        assert!(xml.contains(r#"<a:path w="1000" h="500">"#), "{xml}");
        assert!(
            xml.contains(r#"<a:moveTo><a:pt x="0" y="0"/></a:moveTo>"#),
            "{xml}"
        );
        assert!(xml.contains("<a:close/>"), "{xml}");
    }

    #[test]
    fn cubic_command_writes_three_points() {
        let s = shape(
            Geometry::Custom {
                w: 100,
                h: 100,
                cmds: vec![
                    GeomCmd::MoveTo(0, 0),
                    GeomCmd::CubicTo(10, 20, 30, 40, 50, 60),
                ],
            },
            Fill::None,
        );
        let xml = xml_of(s.build(7));
        assert!(
            xml.contains(r#"<a:cubicBezTo><a:pt x="10" y="20"/><a:pt x="30" y="40"/><a:pt x="50" y="60"/></a:cubicBezTo>"#),
            "{xml}"
        );
    }

    #[test]
    fn sppr_children_follow_schema_order() {
        let mut s = shape(
            rect_geom(),
            Fill::Solid {
                rgb: [0, 0, 0],
                alpha: 1.0,
            },
        );
        s.line = Some(LineSpec {
            rgb: [9, 9, 9],
            alpha: 1.0,
            width_pt: 2.0,
        });
        s.rot_deg = 90.0;
        let el = s.build(7);
        assert_eq!(
            names(sp_pr(&el)),
            ["a:xfrm", "a:prstGeom", "a:solidFill", "a:ln"]
        );
        let xml = xml_of(el);
        assert!(xml.contains(r#"<a:xfrm rot="5400000">"#), "{xml}");
        assert!(
            xml.contains(r#"<p:cNvPr id="7" name="NB3_bg_shape_1"/>"#),
            "{xml}"
        );
        assert!(xml.contains(r#"<a:ln w="25400">"#), "{xml}");
    }

    #[test]
    fn shadow_writes_outer_shdw_with_emu_and_angle() {
        let mut s = shape(rect_geom(), Fill::None);
        s.effects = vec![EffectSpec::OuterShadow {
            dist_pt: 3.0,
            dir_deg: 90.0,
            blur_pt: 4.0,
            rgb: [0x11, 0x22, 0x33],
            alpha: 0.5,
        }];
        let xml = xml_of(s.build(7));
        assert!(
            xml.contains(concat!(
                r#"</a:ln><a:effectLst><a:outerShdw blurRad="50800" dist="38100" dir="5400000" algn="ctr" rotWithShape="0">"#,
                r#"<a:srgbClr val="112233"><a:alpha val="50000"/></a:srgbClr></a:outerShdw></a:effectLst>"#
            )),
            "{xml}"
        );
    }

    #[test]
    fn negative_shadow_direction_wraps_into_range() {
        let mut s = shape(rect_geom(), Fill::None);
        s.effects = vec![EffectSpec::OuterShadow {
            dist_pt: 1.0,
            dir_deg: -90.0,
            blur_pt: 1.0,
            rgb: [0, 0, 0],
            alpha: 1.0,
        }];
        assert!(xml_of(s.build(7)).contains(r#"dir="16200000""#));
    }

    #[test]
    fn glow_precedes_outer_shadow_in_effect_list() {
        let mut s = shape(rect_geom(), Fill::None);
        s.effects = vec![
            EffectSpec::OuterShadow {
                dist_pt: 0.0,
                dir_deg: 0.0,
                blur_pt: 1.0,
                rgb: [0, 0, 0],
                alpha: 1.0,
            },
            EffectSpec::Glow {
                radius_pt: 2.0,
                rgb: [0xFD, 0xF4, 0xDC],
                alpha: 0.8,
            },
        ];
        let xml = xml_of(s.build(7));
        assert!(
            xml.contains(concat!(
                r#"<a:effectLst><a:glow rad="25400"><a:srgbClr val="FDF4DC"><a:alpha val="80000"/></a:srgbClr></a:glow>"#,
                r#"<a:outerShdw blurRad="12700" dist="0" dir="0" algn="ctr" rotWithShape="0">"#
            )),
            "{xml}"
        );
    }

    #[test]
    fn no_effects_means_no_effect_list() {
        let s = shape(rect_geom(), Fill::None);
        let xml = xml_of(s.build(7));
        assert!(!xml.contains("effectLst"), "{xml}");
        assert!(!xml.contains("rot="), "旋轉 0 應省略：{xml}");
    }
}
