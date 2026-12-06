//! 針對真實範例圖（`assets/demo-after.png`、`assets/demo-v1.1-original.jpg`）與合成樣本的
//! 品質升級驗證：局部容器底色、色彩屏障膨脹、護欄修補、行內螢光底色、智慧去水印、
//! UI 容器／表格偵測、透明反混色切圖與 `vtracer` SVG 向量化。

use std::path::PathBuf;

use n2p_image::{
    BBox, ContainerKind, InpaintMethod, Mask, RgbImage, analyze_line_runs, analyze_text_region,
    color_distance, detect_grid_tables, detect_ui_containers, dilate_color_bounded,
    inpaint_mask_color_guarded, inpaint_watermark_smart, rgba_cutout_unmixed,
    sample_local_container_bg, stroke_thickness_ratio, textmask, trace_rgba_to_svg, watermark_box,
};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn load_asset(rel: &str) -> RgbImage {
    let path = repo_root().join(rel);
    let img = image::open(&path)
        .unwrap_or_else(|e| panic!("讀取 {path:?} 失敗：{e}"))
        .to_rgb8();
    RgbImage::from_raw(img.width(), img.height(), img.into_raw()).unwrap()
}

fn norm_bbox(img: &RgbImage, x: f64, y: f64, w: f64, h: f64) -> BBox {
    BBox::new(
        (x * img.width as f64).floor() as i64,
        (y * img.height as f64).floor() as i64,
        ((x + w) * img.width as f64).ceil() as i64,
        ((y + h) * img.height as f64).ceil() as i64,
    )
}

fn even_char_boxes(text: &str, line_bbox: BBox) -> Vec<(char, BBox)> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len().max(1) as f64;
    let w = line_bbox.width() as f64 / n;
    chars
        .into_iter()
        .enumerate()
        .map(|(i, ch)| {
            let l = line_bbox.left + (i as f64 * w).floor() as i64;
            let r = line_bbox.left + (((i + 1) as f64) * w).ceil() as i64;
            (
                ch,
                BBox::new(l, line_bbox.top, r.max(l + 1), line_bbox.bottom),
            )
        })
        .collect()
}

#[test]
fn alpha6_yellow_ribbon_local_bg_and_guarded_inpaint() {
    let img = load_asset("assets/demo-after.png");
    // Vision 實測座標：1. 機制 (0.638, 0.160, 0.065, 0.042)
    let bbox = norm_bbox(&img, 0.638, 0.160, 0.065, 0.042);
    let analysis = textmask::analyze_with_line_height(&img, bbox, bbox.height() as f64);
    let cbg = sample_local_container_bg(&img, bbox, &analysis.mask);

    assert!(
        cbg.color[0] > 210 && cbg.color[1] > 165 && cbg.color[2] < 90,
        "『1. 機制』局部底色應為黃色，實際 {:?}",
        cbg.color
    );
    assert!(
        cbg.is_colored_container,
        "『1. 機制』應判定為彩色容器，實際 {cbg:?}"
    );
    assert!(
        cbg.outer_color[0] > 220 && cbg.outer_color[1] > 220 && cbg.outer_color[2] > 220,
        "外圍投影片底色應為近白，實際 {:?}",
        cbg.outer_color
    );

    // 色彩屏障膨脹 + 護欄修補後，遮罩內所有像素都必須留在黃色系，絕不可被外白漂白
    let limit = BBox::new(bbox.left - 8, bbox.top - 8, bbox.right + 8, bbox.bottom + 8);
    let expanded = dilate_color_bounded(
        &analysis.mask,
        &img,
        limit,
        4,
        cbg.color,
        analysis.color,
        cbg.is_colored_container,
    );
    let mut cleaned = img.clone();
    inpaint_mask_color_guarded(&mut cleaned, &expanded, cbg.color, 40);

    for y in limit.top.max(0)..limit.bottom.min(img.height as i64) {
        for x in limit.left.max(0)..limit.right.min(img.width as i64) {
            if expanded.get(x as u32, y as u32) {
                let p = cleaned.pixel(x as u32, y as u32);
                assert!(
                    color_distance(p, cbg.color) <= 45.0,
                    "({x},{y}) 黃色色帶內修補被漂白：實得 {:?}，參考 {:?}",
                    p,
                    cbg.color
                );
            }
        }
    }
}

#[test]
fn alpha6_detects_inline_yellow_highlights() {
    let img = load_asset("assets/demo-after.png");

    // 1) 「但可以分享提示 幫助其他隊。」(0.660, 0.261, 0.238, 0.039) on white slide bg
    let line1 = norm_bbox(&img, 0.660, 0.261, 0.238, 0.039);
    let chars1 = even_char_boxes("但可以分享提示 幫助其他隊。", line1);
    let res1 = analyze_line_runs(&img, line1, &chars1, line1.height() as f64, [255, 255, 255]);
    let hl1: Vec<&str> = res1
        .runs
        .iter()
        .filter(|r| r.highlight.is_some())
        .map(|r| r.text.as_str())
        .collect();
    assert!(
        hl1.iter().any(|t| t.contains("分享") || t.contains("提示")),
        "應偵測到『分享提示』黃色螢光標記，實際 runs={:?}",
        res1.runs
    );
    assert!(
        !res1.highlight_mask.is_empty(),
        "highlight_mask 應覆蓋黃色螢光條"
    );

    // 2) 「成功條件：所有小隊都達標後，聯合」(0.660, 0.302, 0.285, 0.039) on white slide bg
    let line2 = norm_bbox(&img, 0.660, 0.302, 0.285, 0.039);
    let chars2 = even_char_boxes("成功條件：所有小隊都達標後，聯合", line2);
    let res2 = analyze_line_runs(&img, line2, &chars2, line2.height() as f64, [255, 255, 255]);
    let hl2: String = res2
        .runs
        .iter()
        .filter(|r| r.highlight.is_some())
        .map(|r| r.text.as_str())
        .collect();
    assert!(
        hl2.contains("小隊都達標"),
        "應偵測到『所有小隊都達標』黃色螢光標記，實際 hl={hl2:?}, runs={:?}",
        res2.runs
    );

    // 3) 左下卷軸「此模式結合了競爭 與合作，你需要在追求個人目標的」(0.083, 0.822, 0.458, 0.052)
    let line3 = norm_bbox(&img, 0.083, 0.822, 0.458, 0.052);
    let chars3 = even_char_boxes("此模式結合了競爭 與合作，你需要在追求個人目標的", line3);
    let res3 = analyze_line_runs(&img, line3, &chars3, line3.height() as f64, [235, 235, 235]);
    let hl3_runs: Vec<&str> = res3
        .runs
        .iter()
        .filter(|r| r.highlight.is_some())
        .map(|r| r.text.as_str())
        .collect();
    assert!(
        hl3_runs.iter().any(|t| t.contains("競爭")) && hl3_runs.iter().any(|t| t.contains("合作")),
        "左下卷軸應偵測到『競爭』與『合作』兩段螢光標記，實際 {:?}",
        res3.runs
    );
}

#[test]
fn alpha6_smart_watermark_removes_logo_and_preserves_tech_border() {
    let img = load_asset("assets/demo-after.png");
    let wbox = watermark_box(img.width, img.height).unwrap();
    let cleaned = inpaint_watermark_smart(&img, InpaintMethod::BackgroundSmooth).unwrap();

    // 1) 水印框外完全不可被改動
    let mut outside_diffs = 0usize;
    for y in 0..img.height {
        for x in 0..img.width {
            let inside = x as i64 >= wbox.left
                && (x as i64) < wbox.right
                && y as i64 >= wbox.top
                && (y as i64) < wbox.bottom;
            if !inside && cleaned.pixel(x, y) != img.pixel(x, y) {
                outside_diffs += 1;
            }
        }
    }
    assert_eq!(outside_diffs, 0, "水印框外不應被改動");

    // 2) 水印框下半部的 NotebookLM 文字區（避開上半部保留下來的灰色科技邊框）應被完全清除
    let mut dark_before = 0usize;
    let mut dark_after = 0usize;
    for y in (wbox.top + wbox.height() / 2)..(wbox.bottom - 2) {
        for x in (wbox.left + wbox.width() / 4)..(wbox.right - 2) {
            let pb = img.pixel(x as u32, y as u32);
            let pa = cleaned.pixel(x as u32, y as u32);
            if color_distance(pb, [255, 255, 255]) > 45.0 {
                dark_before += 1;
            }
            if color_distance(pa, [255, 255, 255]) > 45.0 {
                dark_after += 1;
            }
        }
    }
    assert!(dark_before > 200, "原圖水印文字區應含深色筆畫");
    assert!(
        dark_after * 10 < dark_before,
        "水印筆畫應幾乎完全清除：before={dark_before}, after={dark_after}"
    );

    // 3) 檢查從水印框上緣斜切進入的黑色科技邊框角與左緣進入的灰色邊框條（不含已擦掉的水印字）皆被完整保留
    let mut diag_total = 0usize;
    let mut diag_preserved = 0usize;
    for y in wbox.top..(wbox.top + 24).min(wbox.bottom) {
        for x in wbox.left..wbox.right {
            let orig = img.pixel(x as u32, y as u32);
            if color_distance(orig, [255, 255, 255]) > 40.0 {
                diag_total += 1;
                if cleaned.pixel(x as u32, y as u32) == orig {
                    diag_preserved += 1;
                }
            }
        }
    }
    assert!(
        diag_total > 50 && diag_preserved * 100 >= diag_total * 95,
        "右上斜切科技邊框應完整保留：{diag_preserved}/{diag_total}"
    );

    let mut left_border_total = 0usize;
    let mut left_border_preserved = 0usize;
    for y in (wbox.top + 20)..(wbox.top + 38).min(wbox.bottom) {
        for x in wbox.left..(wbox.left + 50).min(wbox.right) {
            let orig = img.pixel(x as u32, y as u32);
            if color_distance(orig, [255, 255, 255]) > 25.0 {
                left_border_total += 1;
                if cleaned.pixel(x as u32, y as u32) == orig {
                    left_border_preserved += 1;
                }
            }
        }
    }
    assert!(
        left_border_total > 100 && left_border_preserved * 100 >= left_border_total * 90,
        "左緣灰色科技邊框條應完整保留：{left_border_preserved}/{left_border_total}"
    );
}

#[test]
fn kitchen_zero_hair_bleed_and_consistent_bold_and_red_card_and_svg() {
    let img = load_asset("assets/demo-v1.1-original.jpg");

    // 1) 標題「靜香的廚房：結束對脂肪的戰爭」緊鄰靜香黑髮，不可滲色也不能吃掉黑髮
    let title_box = norm_bbox(&img, 0.046, 0.051, 0.579, 0.089);
    let title_an = textmask::analyze_with_line_height(&img, title_box, title_box.height() as f64);
    let title_bg = sample_local_container_bg(&img, title_box, &title_an.mask);
    // 刻意把 limit 往下拉到侵入靜香黑髮的區域，驗證 dilate_color_bounded 仍不會跨進黑髮
    let extended_limit = BBox::new(
        title_box.left - 4,
        title_box.top - 4,
        title_box.right + 4,
        (title_box.bottom + 14).min(img.height as i64),
    );
    let expanded = dilate_color_bounded(
        &title_an.mask,
        &img,
        extended_limit,
        5,
        title_bg.color,
        title_an.color,
        title_bg.is_colored_container,
    );
    // 確認「戰爭」正下方靜香黑髮的深色像素未被納入膨脹遮罩
    let hair_x0 = (img.width as f64 * 0.53) as u32;
    let hair_x1 = (img.width as f64 * 0.62) as u32;
    let hair_y0 = title_box.bottom as u32;
    let hair_y1 = (title_box.bottom + 12).min(img.height as i64) as u32;
    let mut hair_pixels = 0usize;
    let mut hair_masked = 0usize;
    for y in hair_y0..hair_y1 {
        for x in hair_x0..hair_x1 {
            let p = img.pixel(x, y);
            if p[0] < 50 && p[1] < 50 && p[2] < 50 {
                hair_pixels += 1;
                if expanded.get(x, y) {
                    hair_masked += 1;
                }
            }
        }
    }
    assert!(hair_pixels > 20, "應採樣到「戰爭」下方的靜香黑髮像素");
    assert_eq!(
        hair_masked, 0,
        "色彩屏障膨脹絕不可跨進靜香黑髮：被誤吞 {hair_masked}/{hair_pixels}"
    );

    let mut cleaned = img.clone();
    inpaint_mask_color_guarded(&mut cleaned, &expanded, title_bg.color, 35);
    for y in extended_limit.top.max(0)..extended_limit.bottom {
        for x in extended_limit.left.max(0)..extended_limit.right {
            if expanded.get(x as u32, y as u32) {
                let p = cleaned.pixel(x as u32, y as u32);
                assert!(
                    color_distance(p, title_bg.color) <= 40.0,
                    "標題修補不可出現黑髮滲色：({x},{y})={p:?} vs bg={:?}",
                    title_bg.color
                );
            }
        }
    }

    // 2) 內文多行粗細一致性（短行不因右側大片空白而被誤判為細體）
    let body_line1 = norm_bbox(&img, 0.050, 0.656, 0.275, 0.045);
    let body_line2 = norm_bbox(&img, 0.047, 0.746, 0.145, 0.042); // 擁抱天然油脂：
    let body_line3 = norm_bbox(&img, 0.062, 0.790, 0.540, 0.044); // • 主要的脂肪應來自全食物...
    let a1 = analyze_text_region(&img, body_line1);
    let a2 = analyze_text_region(&img, body_line2);
    let a3 = analyze_text_region(&img, body_line3);
    assert_eq!(
        a1.is_bold, a2.is_bold,
        "同級內文短行與長行粗細應一致：line1={}, line2={}",
        a1.is_bold, a2.is_bold
    );
    assert_eq!(
        a2.is_bold, a3.is_bold,
        "同級內文短行與長行粗細應一致：line2={}, line3={}",
        a2.is_bold, a3.is_bold
    );

    // 3) 紅框圓角警示卡偵測
    let card_text = norm_bbox(&img, 0.760, 0.795, 0.160, 0.090);
    let text_bboxes = vec![title_box, body_line1, body_line2, body_line3, card_text];
    let containers = detect_ui_containers(&img, &text_bboxes);
    let red_card = containers
        .iter()
        .find(|c| c.kind == ContainerKind::BorderedCard)
        .unwrap_or_else(|| panic!("應偵測到 kitchen 紅框警示卡，實際：{containers:?}"));
    let stroke = red_card.stroke_rgb.expect("應有紅色邊框色");
    assert!(
        stroke[0] > 160 && stroke[1] < 70 && stroke[2] < 70,
        "邊框應為紅色，實際 {stroke:?}"
    );
    assert!(red_card.is_rounded, "警示卡應辨識為圓角矩形");
    assert!(
        red_card.text_indices.contains(&4),
        "應關聯到『拒絕：加工種子油』文字框"
    );

    // 4) 切出紅色禁止手掌圖示並以 vtracer 向量化成合法 SVG
    let icon_box = norm_bbox(&img, 0.678, 0.765, 0.075, 0.135);
    let mut icon_mask = Mask::new(img.width, img.height);
    for y in icon_box.top..icon_box.bottom {
        for x in icon_box.left..icon_box.right {
            let p = img.pixel(x as u32, y as u32);
            if color_distance(p, [255, 255, 255]) > 30.0 {
                icon_mask.set(x as u32, y as u32, true);
            }
        }
    }
    let (png_bytes, rgba) = rgba_cutout_unmixed(&img, &icon_mask, icon_box, Some([255, 255, 255]));
    assert!(png_bytes.starts_with(b"\x89PNG"), "應輸出合法 RGBA PNG");
    let svg_bytes = trace_rgba_to_svg(&rgba).expect("vtracer 應成功將禁止手掌圖示向量化為 SVG");
    let svg_str = std::str::from_utf8(&svg_bytes).expect("SVG 應為有效 UTF-8");
    assert!(svg_str.contains("<svg"), "應包含 <svg 標籤");
    assert!(svg_str.contains("<path"), "應包含向量路徑 <path");
}

#[test]
fn alpha6_containers_ignore_manga_panel_and_detect_yellow_badges() {
    let img = load_asset("assets/demo-after.png");
    let text_bboxes = vec![
        norm_bbox(&img, 0.458, 0.004, 0.079, 0.043), // Alpha-6
        norm_bbox(&img, 0.638, 0.160, 0.065, 0.042), // 1. 機制
        norm_bbox(&img, 0.637, 0.408, 0.106, 0.047), // 2.實戰情境
        norm_bbox(&img, 0.638, 0.654, 0.105, 0.050), // 3.英雄洞見
        norm_bbox(&img, 0.516, 0.200, 0.048, 0.361), // 直排氣泡（在漫畫主面板內！）
    ];
    let containers = detect_ui_containers(&img, &text_bboxes);
    let badges: Vec<_> = containers
        .iter()
        .filter(|c| c.kind == ContainerKind::FilledBadge)
        .collect();
    assert!(
        badges.len() >= 3,
        "應偵測到黃色章節色帶標籤，實際：{containers:?}"
    );
    // 嚴格守門：絕不可把左側巨大的漫畫主面板誤判成卡片
    let page_area = (img.width as f64) * (img.height as f64);
    for c in &containers {
        let area = (c.bbox.width() * c.bbox.height()) as f64;
        assert!(
            area < page_area * 0.25,
            "不應把漫畫主面板誤判為 UI 容器：{c:?}"
        );
    }
    assert!(
        detect_grid_tables(&img).is_empty(),
        "漫畫版面不應被誤判成表格"
    );
}

#[test]
fn detects_clean_orthogonal_grid_table_with_header() {
    let mut img = RgbImage::filled(600, 400, [255, 255, 255]);
    // 畫一張 3 列 × 3 欄的乾淨表格（表頭為淺藍底）
    let row_ys = [60i64, 120, 200, 280];
    let col_xs = [80i64, 220, 360, 500];
    let header_bg = [210, 230, 250];
    for y in row_ys[0]..row_ys[1] {
        for x in col_xs[0]..col_xs[3] {
            img.set_pixel(x as u32, y as u32, header_bg);
        }
    }
    let line_color = [60, 60, 60];
    for &ry in &row_ys {
        for dy in 0..2 {
            for x in col_xs[0]..=col_xs[3] {
                img.set_pixel(x as u32, (ry + dy) as u32, line_color);
            }
        }
    }
    for &cx in &col_xs {
        for dx in 0..2 {
            for y in row_ys[0]..=row_ys[3] {
                img.set_pixel((cx + dx) as u32, y as u32, line_color);
            }
        }
    }

    let tables = detect_grid_tables(&img);
    assert_eq!(tables.len(), 1, "應偵測到 1 張表格，實際：{tables:?}");
    assert_eq!(tables[0].row_ys.len(), 4);
    assert_eq!(tables[0].col_xs.len(), 4);
    let hfill = tables[0].header_fill_rgb.expect("應偵測到表頭底色");
    assert!(color_distance(hfill, header_bg) < 20.0);
}

#[test]
fn stroke_thickness_ratio_is_immune_to_whitespace_dilution() {
    let mut mask_short = Mask::new(300, 60);
    let mut mask_padded = Mask::new(300, 60);
    // 同樣的 6px 寬直筆畫，分別放在 80px 窄框與 280px 寬框（右側大片空白）
    for y in 10..50 {
        for x in 10..16 {
            mask_short.set(x, y, true);
            mask_padded.set(x, y, true);
        }
        for x in 30..36 {
            mask_short.set(x, y, true);
            mask_padded.set(x, y, true);
        }
    }
    let r_short = stroke_thickness_ratio(&mask_short, BBox::new(5, 5, 85, 55), 40.0);
    let r_padded = stroke_thickness_ratio(&mask_padded, BBox::new(5, 5, 285, 55), 40.0);
    assert!(
        (r_short - r_padded).abs() < 1e-9,
        "右側留白絕不該稀釋筆畫厚度比：{r_short} vs {r_padded}"
    );
    assert!(r_short > 0.12, "6px / 40px 筆畫比應 > 0.12，實際 {r_short}");
}
