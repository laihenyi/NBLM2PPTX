//! 測試富文本（highlight 順序、直排 eaVert、項目符號與懸掛縮排）、SVG 內嵌、
//! AutoShape、GroupShape 與 TableShape 的 OOXML 結構與封裝往返。

use std::path::PathBuf;

use n2p_ooxml::opc::{CT_PART, Package};
use n2p_ooxml::table::TABLE_URI;
use n2p_ooxml::xml::{Element, Node};
use n2p_ooxml::{
    Align, AutoShape, BulletSpec, Deck, GroupMember, GroupShape, Picture, Rect, RichItem,
    RichParagraph, TableCell, TableShape, TextBox, TextRun, emu_from_pt,
};
use n2p_ooxml::{Fill, GeomCmd, Geometry, GradStop, LineSpec, VectorShape};

fn xml_of(el: Element) -> String {
    let doc = n2p_ooxml::xml::Document {
        declaration: None,
        root: el,
    };
    String::from_utf8(n2p_ooxml::xml::to_bytes(&doc).unwrap()).unwrap()
}

#[test]
fn text_box_rotation_writes_xfrm_rot() {
    let mut tb = TextBox::new("T", "沿弧", Rect::ltrb(0.0, 0.0, 100.0, 20.0));
    tb.rot_deg = 30.0;
    let xml = xml_of(tb.build(5));
    assert!(xml.contains(r#"<a:xfrm rot="1800000">"#), "{xml}");
}

#[test]
fn zero_rotation_omits_rot() {
    let tb = TextBox::new("T", "沿弧", Rect::ltrb(0.0, 0.0, 100.0, 20.0));
    let xml = xml_of(tb.build(5));
    assert!(!xml.contains("rot="), "{xml}");
    assert!(!xml.contains("spc="), "字距 0 應省略：{xml}");
}

#[test]
fn letter_spacing_writes_spc_on_plain_and_rich_runs() {
    let mut plain = TextBox::new("T", "字距", Rect::ltrb(0.0, 0.0, 100.0, 20.0));
    plain.letter_spacing_pt = 1.5;
    assert!(xml_of(plain.build(5)).contains(r#"spc="150""#));
    let mut rich = TextBox::new("T", "", Rect::ltrb(0.0, 0.0, 100.0, 20.0)).rich_paragraphs(vec![
        RichParagraph {
            items: vec![RichItem::Run(TextRun::new("字距"))],
            ..Default::default()
        },
    ]);
    rich.letter_spacing_pt = 1.5;
    assert!(xml_of(rich.build(5)).contains(r#"spc="150""#));
}

fn blank_deck() -> Deck {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/probe-pptx/sz_16x9.pptx");
    let mut deck = Deck::open(path).expect("開啟 sz_16x9.pptx");
    deck.with_slide(0, |doc| {
        let tree = n2p_ooxml::slide::sp_tree_mut(doc)?;
        tree.retain_elements(|e| e.name == "p:nvGrpSpPr" || e.name == "p:grpSpPr");
        Ok(())
    })
    .expect("清空範本投影片形狀");
    deck
}

fn child_element_names(el: &Element) -> Vec<&str> {
    el.children
        .iter()
        .filter_map(|n| match n {
            Node::Element(e) => Some(e.name.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn rich_text_highlight_order_and_ea_font() {
    let tb = TextBox::new("Rich_1", "", Rect::ltrb(20.0, 30.0, 420.0, 130.0))
        .font("Helvetica", 18.0)
        .east_asian_font("PingFang TC")
        .align(Align::Left)
        .rich_paragraphs(vec![RichParagraph {
            align: Some(Align::Left),
            bullet: None,
            mar_l_pt: None,
            indent_pt: None,
            space_before_pt: None,
            items: vec![
                RichItem::Run(
                    TextRun::new("重點")
                        .color([0x11, 0x22, 0x33])
                        .highlight([0xFF, 0xEE, 0x00])
                        .bold(true)
                        .italic(true),
                ),
                RichItem::Run(TextRun::new("一般").font_size(14.0)),
            ],
        }]);

    let sp = tb.build(2);
    let tx_body = sp.child_el("p:txBody").expect("p:txBody");
    let p = tx_body.child_el("a:p").expect("a:p");
    let runs: Vec<&Element> = p.elements("a:r").collect();
    assert_eq!(runs.len(), 2);

    // 第一個 run：有 highlight、bold、italic，嚴格遵守 ECMA-376 子節點順序
    let r_pr0 = runs[0].child_el("a:rPr").expect("a:rPr");
    assert_eq!(r_pr0.get_attr("b"), Some("1"));
    assert_eq!(r_pr0.get_attr("i"), Some("1"));
    assert_eq!(r_pr0.get_attr("sz"), Some("1800"));
    assert_eq!(
        child_element_names(r_pr0),
        vec!["a:solidFill", "a:highlight", "a:latin", "a:ea"]
    );
    assert_eq!(
        r_pr0
            .path(&["a:solidFill", "a:srgbClr"])
            .and_then(|e| e.get_attr("val")),
        Some("112233")
    );
    assert_eq!(
        r_pr0
            .path(&["a:highlight", "a:srgbClr"])
            .and_then(|e| e.get_attr("val")),
        Some("FFEE00")
    );

    // 第二個 run：無 highlight，覆寫字級
    let r_pr1 = runs[1].child_el("a:rPr").expect("a:rPr");
    assert_eq!(r_pr1.get_attr("b"), None);
    assert_eq!(r_pr1.get_attr("i"), None);
    assert_eq!(r_pr1.get_attr("sz"), Some("1400"));
    assert_eq!(
        child_element_names(r_pr1),
        vec!["a:solidFill", "a:latin", "a:ea"]
    );
}

#[test]
fn vertical_ea_body_pr_and_bullet_hanging_indent() {
    let tb = TextBox::new("Vert_Bullet", "", Rect::ltrb(10.0, 10.0, 210.0, 310.0))
        .vertical(true)
        .rich_paragraphs(vec![
            RichParagraph {
                align: Some(Align::Left),
                bullet: Some(BulletSpec::Char('•')),
                mar_l_pt: Some(18.0),
                indent_pt: Some(-12.0),
                space_before_pt: Some(6.0),
                items: vec![
                    RichItem::Run(TextRun::new("第一行")),
                    RichItem::Break,
                    RichItem::Run(TextRun::new("續行")),
                ],
            },
            RichParagraph {
                align: Some(Align::Right),
                bullet: Some(BulletSpec::None),
                mar_l_pt: None,
                indent_pt: None,
                space_before_pt: None,
                items: vec![RichItem::Run(TextRun::new("無項目符號"))],
            },
        ]);

    let sp = tb.build(5);
    let body_pr = sp.path(&["p:txBody", "a:bodyPr"]).expect("a:bodyPr");
    assert_eq!(body_pr.get_attr("vert"), Some("eaVert"));

    let paragraphs: Vec<&Element> = sp.child_el("p:txBody").unwrap().elements("a:p").collect();
    assert_eq!(paragraphs.len(), 2);

    // 第一段：spcBef 必須在 buChar 之前，且帶 marL 與負 indent，內含 a:br
    let p_pr0 = paragraphs[0].child_el("a:pPr").expect("a:pPr");
    assert_eq!(
        p_pr0.get_attr("marL"),
        Some(emu_from_pt(18.0).to_string().as_str())
    );
    assert_eq!(
        p_pr0.get_attr("indent"),
        Some(emu_from_pt(-12.0).to_string().as_str())
    );
    assert_eq!(p_pr0.get_attr("algn"), Some("l"));
    assert_eq!(child_element_names(p_pr0), vec!["a:spcBef", "a:buChar"]);
    assert_eq!(
        p_pr0
            .path(&["a:spcBef", "a:spcPts"])
            .and_then(|e| e.get_attr("val")),
        Some("600")
    );
    assert_eq!(
        p_pr0.child_el("a:buChar").and_then(|e| e.get_attr("char")),
        Some("•")
    );
    assert_eq!(
        child_element_names(paragraphs[0]),
        vec!["a:pPr", "a:r", "a:br", "a:r"]
    );

    // 第二段：buNone 與右對齊
    let p_pr1 = paragraphs[1].child_el("a:pPr").expect("a:pPr");
    assert_eq!(p_pr1.get_attr("algn"), Some("r"));
    assert_eq!(child_element_names(p_pr1), vec!["a:buNone"]);
}

#[test]
fn svg_picture_embeds_svg_blip_and_registers_content_type() {
    let mut deck = blank_deck();
    let png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\"/>".to_vec();

    let (shape_id, png_rid, svg_rid) = deck
        .insert_svg_picture_at_bottom(
            0,
            png,
            svg,
            Rect::ltrb(40.0, 50.0, 240.0, 150.0),
            "Icon_SVG",
        )
        .expect("insert_svg_picture_at_bottom");

    // 往返 zip 驗證
    let bytes = deck.to_bytes().expect("to_bytes");
    let reopened = Deck::from_package(Package::from_bytes(&bytes).unwrap()).unwrap();

    // Content-Types 含 svg
    let ct = reopened.package().xml(CT_PART).unwrap();
    let has_svg_ct = ct.root.elements("Default").any(|e| {
        e.get_attr("Extension") == Some("svg") && e.get_attr("ContentType") == Some("image/svg+xml")
    });
    assert!(has_svg_ct, "[Content_Types].xml 缺少 svg Default");

    // 投影片 XML 含 asvg:svgBlip
    let slide = reopened.slide(0).unwrap();
    let pic = slide
        .root
        .path(&["p:sld", "p:cSld", "p:spTree"])
        .unwrap()
        .elements("p:pic")
        .next()
        .expect("p:pic");
    assert_eq!(
        pic.path(&["p:nvPicPr", "p:cNvPr"])
            .and_then(|e| e.get_attr("id")),
        Some(shape_id.to_string().as_str())
    );
    let blip = pic.path(&["p:blipFill", "a:blip"]).expect("a:blip");
    assert_eq!(blip.get_attr("r:embed"), Some(png_rid.as_str()));
    let ext = blip.path(&["a:extLst", "a:ext"]).expect("a:ext");
    assert_eq!(
        ext.get_attr("uri"),
        Some("{96DAC541-7B7A-43D3-8B79-37D633B846F1}")
    );
    let svg_blip = ext.child_el("asvg:svgBlip").expect("asvg:svgBlip");
    assert_eq!(
        svg_blip.get_attr("xmlns:asvg"),
        Some("http://schemas.microsoft.com/office/drawing/2016/SVG/main")
    );
    assert_eq!(svg_blip.get_attr("r:embed"), Some(svg_rid.as_str()));
}

#[test]
fn auto_shape_geometry_fill_stroke_and_optional_text() {
    let mut deck = blank_deck();

    let card = AutoShape::round_rect("Card_1", Rect::ltrb(20.0, 20.0, 320.0, 180.0), 12000)
        .fill([0xF5, 0xF7, 0xFA])
        .stroke([0x33, 0x66, 0x99], 1.5);
    let ribbon = AutoShape::new(
        "Ribbon_1",
        "snip2DiagRect",
        Rect::ltrb(30.0, 10.0, 150.0, 40.0),
    )
    .fill([0x22, 0x55, 0x88])
    .text_box(TextBox::new(
        "Ribbon_Text",
        "重點標籤",
        Rect::ltrb(30.0, 10.0, 150.0, 40.0),
    ));

    let card_id = deck.insert_auto_shape_at_bottom(0, &card).unwrap();
    let ribbon_id = deck.push_auto_shape(0, &ribbon).unwrap();
    assert_ne!(card_id, ribbon_id);

    let slide = deck.slide(0).unwrap();
    let sps: Vec<&Element> = slide
        .root
        .path(&["p:sld", "p:cSld", "p:spTree"])
        .unwrap()
        .elements("p:sp")
        .collect();
    assert_eq!(sps.len(), 2);

    // Card_1：roundRect + adj + fill + stroke，無 p:txBody
    let card_el = sps[0];
    assert_eq!(
        card_el
            .path(&["p:spPr", "a:prstGeom"])
            .and_then(|e| e.get_attr("prst")),
        Some("roundRect")
    );
    let gd = card_el
        .path(&["p:spPr", "a:prstGeom", "a:avLst", "a:gd"])
        .expect("a:gd");
    assert_eq!(gd.get_attr("name"), Some("adj"));
    assert_eq!(gd.get_attr("fmla"), Some("val 12000"));
    assert_eq!(
        card_el
            .path(&["p:spPr", "a:solidFill", "a:srgbClr"])
            .and_then(|e| e.get_attr("val")),
        Some("F5F7FA")
    );
    let ln = card_el.path(&["p:spPr", "a:ln"]).expect("a:ln");
    assert_eq!(
        ln.get_attr("w"),
        Some(emu_from_pt(1.5).to_string().as_str())
    );
    assert_eq!(
        ln.path(&["a:solidFill", "a:srgbClr"])
            .and_then(|e| e.get_attr("val")),
        Some("336699")
    );
    assert!(card_el.child_el("p:txBody").is_none());

    // Ribbon_1：snip2DiagRect + text_box
    let ribbon_el = sps[1];
    assert_eq!(
        ribbon_el
            .path(&["p:spPr", "a:prstGeom"])
            .and_then(|e| e.get_attr("prst")),
        Some("snip2DiagRect")
    );
    assert!(ribbon_el.child_el("p:txBody").is_some());
}

#[test]
fn group_shape_coordinates_and_sequential_ids() {
    let mut deck = blank_deck();
    let (png_rid, svg_rid) = deck
        .add_svg_image(
            0,
            vec![0x89, b'P', b'N', b'G'],
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(),
        )
        .unwrap();

    let group_rect = Rect::ltrb(50.0, 60.0, 350.0, 260.0);
    let group = GroupShape::new("CardGroup_1", group_rect)
        .member(GroupMember::AutoShape(
            AutoShape::round_rect("Bg", group_rect, 10000).fill([0xFF, 0xFF, 0xFF]),
        ))
        .member(GroupMember::Picture(
            Picture::new("Icon", png_rid, Rect::ltrb(60.0, 70.0, 100.0, 110.0)).svg_embed(svg_rid),
        ))
        .member(GroupMember::TextBox(TextBox::new(
            "Title",
            "標題",
            Rect::ltrb(110.0, 70.0, 340.0, 110.0),
        )));

    let grp_id = deck.insert_group_at_bottom(0, &group).unwrap();
    // 後續再加文字框時 id 不能與群組成員衝突（grp_id, +1, +2, +3 已佔用）
    let next_tb_id = deck
        .push_text_box(
            0,
            &TextBox::new("After", "ok", Rect::ltrb(0.0, 0.0, 100.0, 20.0)),
        )
        .unwrap();
    assert_eq!(next_tb_id, grp_id + 4);

    let slide = deck.slide(0).unwrap();
    let grp_el = slide
        .root
        .path(&["p:sld", "p:cSld", "p:spTree", "p:grpSp"])
        .expect("p:grpSp");

    let xfrm = grp_el.path(&["p:grpSpPr", "a:xfrm"]).expect("a:xfrm");
    let off = xfrm.child_el("a:off").unwrap();
    let ch_off = xfrm.child_el("a:chOff").unwrap();
    assert_eq!(off.attrs, ch_off.attrs);

    let ext = xfrm.child_el("a:ext").unwrap();
    let ch_ext = xfrm.child_el("a:chExt").unwrap();
    assert_eq!(ext.attrs, ch_ext.attrs);

    // 確認成員順序與遞增 id
    assert_eq!(
        child_element_names(grp_el),
        vec!["p:nvGrpSpPr", "p:grpSpPr", "p:sp", "p:pic", "p:sp"]
    );
    let mut ids = Vec::new();
    grp_el.collect_c_nv_pr_ids(&mut ids);
    assert_eq!(ids, vec![grp_id, grp_id + 1, grp_id + 2, grp_id + 3]);
}

#[test]
fn table_shape_structure_and_tc_pr_ecma_order() {
    let mut deck = blank_deck();

    let table = TableShape::new(
        "Table_1",
        Rect::ltrb(40.0, 80.0, 540.0, 200.0),
        vec![200.0, 300.0],
        vec![40.0, 80.0],
        vec![
            vec![
                TableCell::new("欄位 A")
                    .bold(true)
                    .color([0xFF, 0xFF, 0xFF])
                    .fill([0x2B, 0x57, 0x9A])
                    .align(Align::Center),
                TableCell::new("欄位 B")
                    .bold(true)
                    .color([0xFF, 0xFF, 0xFF])
                    .fill([0x2B, 0x57, 0x9A])
                    .align(Align::Center),
            ],
            vec![
                TableCell::new("數值 1").align(Align::Left),
                TableCell::new("第一行\n第二行").align(Align::Right),
            ],
        ],
    )
    .border([0xCC, 0xCC, 0xCC], 1.0)
    .font("Calibri", 12.0)
    .east_asian_font("PingFang TC");

    let tbl_id = deck.push_table(0, &table).unwrap();

    // 往返 zip 驗證
    let bytes = deck.to_bytes().unwrap();
    let reopened = Deck::from_package(Package::from_bytes(&bytes).unwrap()).unwrap();
    let slide = reopened.slide(0).unwrap();

    let gf = slide
        .root
        .path(&["p:sld", "p:cSld", "p:spTree", "p:graphicFrame"])
        .expect("p:graphicFrame");
    assert_eq!(
        gf.path(&["p:nvGraphicFramePr", "p:cNvPr"])
            .and_then(|e| e.get_attr("id")),
        Some(tbl_id.to_string().as_str())
    );
    assert!(gf.child_el("p:xfrm").is_some());

    let gd = gf
        .path(&["a:graphic", "a:graphicData"])
        .expect("a:graphicData");
    assert_eq!(gd.get_attr("uri"), Some(TABLE_URI));

    let tbl = gd.child_el("a:tbl").expect("a:tbl");
    let tbl_pr = tbl.child_el("a:tblPr").expect("a:tblPr");
    assert_eq!(tbl_pr.get_attr("firstRow"), Some("1"));
    assert_eq!(tbl_pr.get_attr("bandRow"), Some("1"));

    let grid_cols: Vec<&Element> = tbl
        .child_el("a:tblGrid")
        .unwrap()
        .elements("a:gridCol")
        .collect();
    assert_eq!(grid_cols.len(), 2);
    assert_eq!(
        grid_cols[0].get_attr("w"),
        Some(emu_from_pt(200.0).to_string().as_str())
    );

    let rows: Vec<&Element> = tbl.elements("a:tr").collect();
    assert_eq!(rows.len(), 2);
    let header_cells: Vec<&Element> = rows[0].elements("a:tc").collect();
    assert_eq!(header_cells.len(), 2);

    // 驗證 a:tcPr 子節點嚴格符合 ECMA-376：四邊線在 solidFill 之前
    let tc_pr = header_cells[0].child_el("a:tcPr").expect("a:tcPr");
    assert_eq!(
        child_element_names(tc_pr),
        vec!["a:lnL", "a:lnR", "a:lnT", "a:lnB", "a:solidFill"]
    );

    // 第二列第二格有 2 個段落
    let body_cells: Vec<&Element> = rows[1].elements("a:tc").collect();
    let p_count = body_cells[1]
        .child_el("a:txBody")
        .unwrap()
        .elements("a:p")
        .count();
    assert_eq!(p_count, 2);
}

fn vector(name: &str, rect: Rect, geom: Geometry, fill: Fill) -> VectorShape {
    VectorShape {
        name: name.into(),
        rect,
        geom,
        fill,
        line: None,
        effects: Vec::new(),
        rot_deg: 0.0,
    }
}

fn two_stops() -> Vec<GradStop> {
    vec![
        GradStop {
            pos: 0.0,
            rgb: [0xE0, 0x40, 0x40],
            alpha: 1.0,
        },
        GradStop {
            pos: 1.0,
            rgb: [0x40, 0x40, 0xE0],
            alpha: 0.6,
        },
    ]
}

fn vector_samples() -> Vec<VectorShape> {
    let wave = Geometry::Custom {
        w: emu_from_pt(200.0),
        h: emu_from_pt(80.0),
        cmds: vec![
            GeomCmd::MoveTo(0, emu_from_pt(80.0)),
            GeomCmd::CubicTo(
                emu_from_pt(50.0),
                0,
                emu_from_pt(150.0),
                emu_from_pt(80.0),
                emu_from_pt(200.0),
                0,
            ),
            GeomCmd::LineTo(emu_from_pt(200.0), emu_from_pt(80.0)),
            GeomCmd::Close,
        ],
    };
    let mut open_line = vector(
        "NB3_l_path_open",
        Rect::ltrb(400.0, 300.0, 600.0, 380.0),
        Geometry::Custom {
            w: 200,
            h: 80,
            cmds: vec![
                GeomCmd::MoveTo(0, 80),
                GeomCmd::LineTo(100, 0),
                GeomCmd::LineTo(200, 80),
            ],
        },
        Fill::None,
    );
    open_line.line = Some(LineSpec {
        rgb: [0x20, 0x20, 0x20],
        alpha: 0.8,
        width_pt: 3.0,
    });
    let mut rotated = vector(
        "NB3_l_rect_rot",
        Rect::ltrb(650.0, 300.0, 800.0, 380.0),
        Geometry::Preset {
            prst: "roundRect".into(),
            adj: Some(20000),
        },
        Fill::Solid {
            rgb: [0x30, 0xA0, 0x60],
            alpha: 1.0,
        },
    );
    rotated.rot_deg = 15.0;
    vec![
        vector(
            "NB3_l_rect_alpha",
            Rect::ltrb(40.0, 40.0, 240.0, 140.0),
            Geometry::Preset {
                prst: "rect".into(),
                adj: None,
            },
            Fill::Solid {
                rgb: [0xF0, 0xA0, 0x20],
                alpha: 0.5,
            },
        ),
        vector(
            "NB3_l_path_wave",
            Rect::ltrb(280.0, 40.0, 480.0, 120.0),
            wave,
            Fill::Solid {
                rgb: [0x20, 0x80, 0xC0],
                alpha: 1.0,
            },
        ),
        vector(
            "NB3_l_rect_linear",
            Rect::ltrb(520.0, 40.0, 720.0, 140.0),
            Geometry::Preset {
                prst: "rect".into(),
                adj: None,
            },
            Fill::Linear {
                stops: two_stops(),
                angle_deg: 45.0,
            },
        ),
        vector(
            "NB3_l_ellipse_radial",
            Rect::ltrb(40.0, 200.0, 240.0, 380.0),
            Geometry::Preset {
                prst: "ellipse".into(),
                adj: None,
            },
            Fill::Radial {
                stops: two_stops(),
                center: (0.3, 0.3),
            },
        ),
        open_line,
        rotated,
    ]
}

#[test]
fn push_vector_shape_appends_shapes_with_sequential_ids() {
    let mut deck = blank_deck();
    let ids: Vec<u32> = vector_samples()
        .iter()
        .map(|s| deck.push_vector_shape(0, s).expect("push_vector_shape"))
        .collect();
    assert!(ids.windows(2).all(|w| w[1] == w[0] + 1), "{ids:?}");
    let bytes = deck.to_bytes().expect("to_bytes");
    let reopened = Deck::from_package(Package::from_bytes(&bytes).expect("重新開啟")).unwrap();
    let mut slide = reopened.slide(0).expect("slide 0");
    let tree = n2p_ooxml::slide::sp_tree_mut(&mut slide).expect("spTree");
    let names: Vec<&str> = tree
        .children
        .iter()
        .filter_map(|n| match n {
            Node::Element(e) if e.name == "p:sp" => e
                .child_el("p:nvSpPr")
                .and_then(|nv| nv.child_el("p:cNvPr"))
                .and_then(|c| c.attrs.iter().find(|(k, _)| k == "name"))
                .map(|(_, v)| v.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(names.len(), 6, "{names:?}");
    assert_eq!(names[0], "NB3_l_rect_alpha");
}

/// 寫出含每種填色與幾何的範例檔，供 `cargo run -p xtask -- compat --file target/vector-sample.pptx` 檢查。
#[test]
#[ignore]
fn write_vector_sample() {
    let mut deck = blank_deck();
    for s in vector_samples() {
        deck.push_vector_shape(0, &s).unwrap();
    }
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/vector-sample.pptx");
    deck.save(&out).unwrap();
    println!("寫出 {}", out.display());
}
