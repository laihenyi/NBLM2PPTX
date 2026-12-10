//! `n2p-svgscene` 解析測試：每個測試讀一份手寫合成 fixture。

use n2p_svgscene::{
    Clip, Effect, Geom, Item, Paint, PathCmd, RectF, Scene, SceneError, TextAnchor, TextItem, parse,
};

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("讀取 {path}：{e}"))
}

fn scene(name: &str) -> Scene {
    parse(&fixture(name)).unwrap_or_else(|e| panic!("{name} 解析失敗：{e}"))
}

fn items(scene: &Scene) -> Vec<&Item> {
    scene.layers.iter().flat_map(|l| l.items.iter()).collect()
}

fn texts(scene: &Scene) -> Vec<&TextItem> {
    items(scene)
        .into_iter()
        .filter_map(|i| match i {
            Item::Text(t) => Some(t),
            _ => None,
        })
        .collect()
}

fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// 頂層散落元素（`use`、形狀）依文件順序各自成層，不併到第一個散落元素的位置。
#[test]
fn scattered_root_elements_keep_document_order() {
    let s = scene("scattered_root.svg");
    let ids: Vec<&str> = s.layers.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["bg", "obj-a", "card", "obj-b", "obj-b-2", "root6"]
    );
    // 相鄰的散落形狀併成同一層
    assert_eq!(s.layers[5].items.len(), 2);
}

/// `transform` 的旋轉分量記在文字上，起點是旋轉中心（斜切不影響角度）。
#[test]
fn rotated_text_reports_its_angle() {
    let s = parse(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100">
  <g id="a">
    <text x="100" y="50" font-size="10" transform="rotate(-12, 100, 50)">左傾</text>
    <text x="40" y="60" font-size="10" text-anchor="middle" transform="translate(40, 60) rotate(17) skewX(-4) translate(-40, -60)">右傾</text>
    <text x="10" y="20" font-size="10">水平</text>
  </g>
</svg>"##,
    )
    .expect("解析");
    let t = texts(&s);
    assert!((t[0].rot_deg + 12.0).abs() < 1e-9, "{}", t[0].rot_deg);
    assert!(approx(t[0].lines[0].x, 100.0) && approx(t[0].lines[0].y, 50.0));
    assert!((t[1].rot_deg - 17.0).abs() < 1e-9, "{}", t[1].rot_deg);
    assert!(approx(t[1].lines[0].x, 40.0) && approx(t[1].lines[0].y, 60.0));
    assert!(t[2].rot_deg.abs() < 1e-9, "{}", t[2].rot_deg);
}

#[test]
fn layers_follow_top_level_groups_in_order() {
    let s = scene("layers.svg");
    let ids: Vec<&str> = s.layers.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, ["bg", "card", "title"]);
    assert_eq!(s.view_box, (0.0, 0.0, 100.0, 50.0));
}

#[test]
fn items_outside_top_level_groups_go_to_root_layer() {
    let s = scene("loose_items.svg");
    let ids: Vec<&str> = s.layers.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, ["root0", "top"]);
    // 沒有 viewBox 時用 width/height。
    assert_eq!(s.view_box, (0.0, 0.0, 200.0, 100.0));
}

#[test]
fn raster_rect_comes_from_attributes_not_pixels() {
    let s = scene("raster.svg");
    let Item::Raster(r) = items(&s)[0] else {
        panic!("應為 Raster")
    };
    assert_eq!(
        r.rect,
        RectF {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1080.0
        }
    );
    assert_eq!(r.mime, "image/png");
    let img = r.decode().unwrap();
    assert_eq!((img.width(), img.height()), (4, 2));
    assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 128]);
}

#[test]
fn nested_transforms_accumulate() {
    let s = scene("transforms.svg");
    let Item::Shape(shape) = items(&s)[0] else {
        panic!("應為 Shape")
    };
    let Geom::Rect { rect, .. } = &shape.geom else {
        panic!("應為 Rect：{:?}", shape.geom)
    };
    assert!(approx(rect.x, 20.0) && approx(rect.y, 20.0));
    assert!(approx(rect.w, 2.0) && approx(rect.h, 2.0));
}

#[test]
fn rect_rx_is_kept() {
    let s = scene("rect_rx.svg");
    let Item::Shape(shape) = items(&s)[0] else {
        panic!("應為 Shape")
    };
    assert!(matches!(shape.geom, Geom::Rect { rx, .. } if approx(rx, 12.0)));
    assert!(matches!(
        shape.fill,
        Paint::Solid {
            rgb: [0x12, 0x34, 0x56],
            ..
        }
    ));
}

#[test]
fn arc_becomes_cubics_within_tolerance() {
    let s = scene("arc.svg");
    let Item::Shape(shape) = items(&s)[0] else {
        panic!("應為 Shape")
    };
    let Geom::Path(cmds) = &shape.geom else {
        panic!("應為 Path")
    };
    let cubics: Vec<&PathCmd> = cmds
        .iter()
        .filter(|c| matches!(c, PathCmd::CubicTo(..)))
        .collect();
    assert_eq!(cubics.len(), 2, "半圓應拆成 2 段 90°：{cmds:?}");
    let PathCmd::CubicTo(.., x, y) = cubics[1] else {
        unreachable!()
    };
    assert!(approx(*x, 100.0) && approx(*y, 0.0));
    let PathCmd::CubicTo(.., mx, my) = cubics[0] else {
        unreachable!()
    };
    // 順時針（sweep=1）在 y 向下座標系往上（y 為負）經過頂點 (50,-50)。
    assert!(approx(*mx, 50.0) && approx(*my, -50.0), "中點 ({mx},{my})");
    assert!(shape.stroke.is_some());
    assert!(matches!(shape.fill, Paint::None));
}

#[test]
fn css_class_sets_font_family_and_weight() {
    let s = scene("css.svg");
    let t = texts(&s)[0];
    let run = &t.lines[0].runs[0];
    assert_eq!(run.text, "標題");
    assert_eq!(run.family.as_deref(), Some("Noto Sans TC"));
    assert_eq!(run.weight, 700);
    assert!(approx(run.size, 40.0));
    assert_eq!(run.fill, [0x11, 0x22, 0x33]);
    assert!(approx(run.letter_spacing, 2.0));
}

#[test]
fn css_skips_at_import_rules() {
    // 同一份 fixture 以 @import 開頭；若沒略過，class 規則不會生效。
    let s = scene("css.svg");
    assert_eq!(texts(&s)[0].lines[0].runs[0].weight, 700);
}

#[test]
fn tspans_become_separate_lines() {
    let s = scene("tspans.svg");
    let t = texts(&s)[0];
    assert_eq!(t.lines.len(), 2);
    assert_eq!(t.lines[0].runs[0].text, "第一行");
    assert_eq!(t.lines[1].runs[0].text, "第二行");
    assert!(approx(t.lines[0].y, 20.0));
    assert!(approx(t.lines[1].y, 32.0));
    assert!(approx(t.lines[1].x, 10.0));
    assert_eq!(t.anchor, TextAnchor::Start);
}

#[test]
fn missing_text_fill_defaults_to_black() {
    let s = scene("no_fill.svg");
    let run = &texts(&s)[0].lines[0].runs[0];
    assert_eq!(run.fill, [0, 0, 0]);
    assert_eq!(run.weight, 700, "bold 應視為 700");
}

#[test]
fn gradient_object_bbox_units_resolve_to_absolute() {
    let s = scene("gradients.svg");
    let Item::Shape(shape) = items(&s)[0] else {
        panic!("應為 Shape")
    };
    let Paint::Linear {
        stops,
        x1,
        y1,
        x2,
        y2,
    } = &shape.fill
    else {
        panic!("應為 Linear：{:?}", shape.fill)
    };
    assert!(approx(*x1, 100.0) && approx(*x2, 300.0));
    assert!(approx(*y1, 10.0) && approx(*y2, 10.0));
    assert_eq!(stops.len(), 2);
    assert_eq!(stops[1].rgb, [0, 0, 255]);
    assert!((stops[1].alpha - 0.5).abs() < 1e-6);
}

#[test]
fn gradient_user_space_units_are_absolute() {
    let s = scene("gradients.svg");
    let Item::Shape(shape) = items(&s)[1] else {
        panic!("應為 Shape")
    };
    let Paint::Linear { x1, y1, x2, y2, .. } = &shape.fill else {
        panic!("應為 Linear")
    };
    assert!(approx(*x1, 50.0) && approx(*y1, 60.0) && approx(*x2, 70.0) && approx(*y2, 80.0));
}

#[test]
fn clip_path_with_rounded_rect_attaches_to_raster() {
    let s = scene("clip.svg");
    let Item::Raster(r) = items(&s)[0] else {
        panic!("應為 Raster")
    };
    match &r.clip {
        Some(Clip::Rect { rect, rx }) => {
            assert!(approx(rect.x, 10.0) && approx(rect.w, 80.0) && approx(rect.h, 40.0));
            assert!(approx(*rx, 8.0));
        }
        other => panic!("應為圓角矩形裁切：{other:?}"),
    }
}

#[test]
fn unknown_elements_are_reported_sorted() {
    match parse(&fixture("unknown.svg")) {
        Err(SceneError::Unsupported(names)) => assert_eq!(names, ["foreignObject", "mask"]),
        other => panic!("應回報清單外元素：{other:?}"),
    }
}

fn shape_at(scene: &Scene, layer: &str) -> n2p_svgscene::Shape {
    let l = scene.layers.iter().find(|l| l.id == layer).expect("圖層");
    match &l.items[0] {
        Item::Shape(s) => s.clone(),
        other => panic!("應為 Shape：{other:?}"),
    }
}

#[test]
fn drop_shadow_becomes_shadow_effect() {
    let s = scene("filters.svg");
    // 圖層 a 有 scale(2)：位移與模糊跟著放大。
    assert_eq!(
        shape_at(&s, "a").effect,
        Some(Effect::Shadow {
            dx: 2.0,
            dy: 4.0,
            blur: 6.0,
            rgb: [0x11, 0x22, 0x33],
            alpha: 0.5,
        })
    );
}

#[test]
fn blur_merge_becomes_glow_effect() {
    let s = scene("filters.svg");
    assert_eq!(
        shape_at(&s, "b").effect,
        Some(Effect::Glow {
            radius: 8.0,
            rgb: [0xfd, 0xf4, 0xdc],
            alpha: 0.8,
        })
    );
}

#[test]
fn unknown_filter_keeps_shape_without_effect() {
    let s = scene("filters.svg");
    let shape = shape_at(&s, "c");
    assert_eq!(shape.effect, None);
    assert!(matches!(
        shape.fill,
        Paint::Solid {
            rgb: [0, 0, 255],
            ..
        }
    ));
}

#[test]
fn blur_offset_merge_becomes_shadow_and_group_filter_applies_to_children() {
    // 子元素的濾鏡認不得時沿用群組的濾鏡。
    let s = scene("filters.svg");
    assert_eq!(
        shape_at(&s, "d").effect,
        Some(Effect::Shadow {
            dx: 0.0,
            dy: 5.0,
            blur: 10.0,
            rgb: [0x2a, 0x1d, 0x12],
            alpha: 0.28,
        })
    );
}

#[test]
fn text_path_keeps_path_and_text() {
    let s = scene("text_path.svg");
    let t = texts(&s);
    assert_eq!(t.len(), 1);
    let item = t[0];
    assert_eq!(
        item.on_path.as_deref(),
        Some(&[PathCmd::MoveTo(15.0, 50.0), PathCmd::LineTo(95.0, 50.0)][..]),
        "路徑套用 <g> 的位移"
    );
    assert_eq!(item.anchor, TextAnchor::Middle, "textPath 的 text-anchor");
    assert_eq!(item.lines.len(), 1);
    let line = &item.lines[0];
    assert!(approx(line.x, 0.0) && approx(line.y, 0.0));
    assert_eq!(line.runs[0].text, "弧形 文字");
    assert_eq!(line.runs[0].fill, [0x11, 0x22, 0x33]);
    assert!(approx(line.runs[0].size, 10.0));
}

#[test]
fn use_expands_referenced_element_with_offset() {
    let s = scene("use.svg");
    let shapes: Vec<_> = items(&s)
        .into_iter()
        .filter_map(|i| match i {
            Item::Shape(sh) => Some(sh),
            _ => None,
        })
        .collect();
    assert_eq!(shapes.len(), 2, "defs 裡的原件不輸出");
    let Geom::Path(cmds) = &shapes[0].geom else {
        panic!("應為 Path")
    };
    assert_eq!(cmds[0], PathCmd::MoveTo(30.0, 24.0));
    assert!(
        matches!(
            shapes[0].fill,
            Paint::Solid {
                rgb: [255, 0, 0],
                ..
            }
        ),
        "fill 從 use 繼承"
    );
    let Geom::Path(cmds) = &shapes[1].geom else {
        panic!("應為 Path")
    };
    // transform 先於 x、y：scale(2) · translate(1, 1)。
    assert_eq!(cmds[0], PathCmd::MoveTo(2.0, 10.0));
    assert!(matches!(
        shapes[1].fill,
        Paint::Solid {
            rgb: [0, 255, 0],
            ..
        }
    ));
}

#[test]
fn cyclic_use_is_invalid() {
    match parse(&fixture("use_cycle.svg")) {
        Err(SceneError::Invalid(msg)) => assert!(msg.contains("use"), "{msg}"),
        other => panic!("循環引用應回傳 Invalid：{other:?}"),
    }
}

#[test]
fn opacity_multiplies_down_the_tree() {
    let s = scene("opacity.svg");
    let Item::Shape(shape) = items(&s)[0] else {
        panic!("應為 Shape")
    };
    let Paint::Solid { alpha, rgb } = shape.fill else {
        panic!("應為 Solid")
    };
    assert_eq!(rgb, [255, 0, 0]);
    assert!((alpha - 0.25).abs() < 1e-6, "alpha = {alpha}");
}

#[test]
fn polyline_polygon_ellipse_circle_become_paths() {
    let s = scene("shapes_extra.svg");
    let all = items(&s);
    assert_eq!(all.len(), 4);
    for item in all {
        let Item::Shape(shape) = item else {
            panic!("應為 Shape")
        };
        assert!(matches!(shape.geom, Geom::Path(_)), "{:?}", shape.geom);
    }
}

/// 本機實測 SVG（不進 repo）：每份都應能解析，或只因 textPath／use 回報清單外。
#[test]
#[ignore]
fn probe_svgs_parse_or_report_unsupported() {
    let dir = std::env::var("N2P_NB3_SVG_DIR").expect("請設定 N2P_NB3_SVG_DIR");
    let mut files = Vec::new();
    collect_svgs(std::path::Path::new(&dir), &mut files);
    assert!(!files.is_empty(), "{dir} 下沒有 .svg");
    for file in files {
        let svg = std::fs::read_to_string(&file).unwrap();
        match parse(&svg) {
            Ok(scene) => println!("OK   {} 圖層 {}", file.display(), scene.layers.len()),
            Err(SceneError::Unsupported(names)) if names.iter().all(|n| n == "mask") => {
                println!("略過 {} {names:?}", file.display())
            }
            Err(e) => panic!("{}：{e}", file.display()),
        }
    }
}

fn collect_svgs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_svgs(&path, out);
        } else if path.extension().is_some_and(|e| e == "svg") {
            out.push(path);
        }
    }
}
