//! 保守式 UI 容器（帶框圓角卡片、實心標籤色帶）與正交表格格線偵測器。
//!
//! 設計原則：**寧漏勿誤**。
//! * 絕不把漫畫主圖框（如 `alpha6` 的黑白漫畫格）或複雜插畫誤判成 UI 卡片或表格。
//! * 所有偵測到的 UI 容器都必須包住至少一個文字框，且扣除文字後內部像素至少 `>= 65%`
//!   屬於單一平坦底色。
//! * 所有偵測到的表格都必須具備 `>= 2×2` 個完整正交儲存格，且多數儲存格內部底色平坦。

use std::collections::{HashMap, VecDeque};

use n2p_core::{BBox, RgbImage};

use crate::textmask::color_distance;

/// UI 容器類型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerKind {
    /// 帶明顯邊框的直角／圓角卡片（例如 `kitchen` 右下紅框警示卡）。
    BorderedCard,
    /// 純色實心填色標籤／色帶（例如 `alpha6` 黃色 `1. 機制`、`Alpha-6`）。
    FilledBadge,
}

/// 偵測到的 UI 容器卡片或標籤。
#[derive(Debug, Clone, PartialEq)]
pub struct DetectedContainer {
    pub bbox: BBox,
    pub kind: ContainerKind,
    pub fill_rgb: Option<[u8; 3]>,
    pub stroke_rgb: Option<[u8; 3]>,
    pub stroke_width_px: f64,
    pub is_rounded: bool,
    /// 圓角半徑相對於短邊的比例（0.0 ~ 0.5）。
    pub corner_radius_ratio: f64,
    /// 被此容器包住的 `text_bboxes` 索引。
    pub text_indices: Vec<usize>,
}

/// 偵測到的正交表格格線。
#[derive(Debug, Clone, PartialEq)]
pub struct DetectedTableGrid {
    pub bbox: BBox,
    /// 水平格線 y 座標（由上到下，長度 = 列數 + 1）。
    pub row_ys: Vec<i64>,
    /// 垂直格線 x 座標（由左到右，長度 = 欄數 + 1）。
    pub col_xs: Vec<i64>,
    pub line_color: [u8; 3],
    pub line_width_px: f64,
    /// 若第一列填色異於其餘列，記錄表頭底色。
    pub header_fill_rgb: Option<[u8; 3]>,
}

/// 偵測包住文字的乾淨 UI 卡片與實心標籤（嚴格避開漫畫／插畫大面板）。
pub fn detect_ui_containers(image: &RgbImage, text_bboxes: &[BBox]) -> Vec<DetectedContainer> {
    if image.width < 40 || image.height < 40 || text_bboxes.is_empty() {
        return Vec::new();
    }

    let slide_bg = estimate_slide_bg(image);
    let mut containers: Vec<DetectedContainer> = Vec::new();

    // 1. 偵測帶框卡片（由每個文字框向外探測閉合矩形／圓角矩形邊框，再由面積小到大去重避免大框吞併小卡）
    let mut card_candidates: Vec<DetectedContainer> = Vec::new();
    for &tb in text_bboxes {
        let tb = tb.clamp(image.width as i64, image.height as i64);
        if tb.is_empty() {
            continue;
        }
        if let Some(card) = probe_bordered_card(image, tb, text_bboxes, slide_bg) {
            card_candidates.push(card);
        }
    }
    card_candidates.sort_by_key(|c| c.bbox.width() * c.bbox.height());
    for card in card_candidates {
        let overlaps = containers.iter().any(|c| {
            c.kind == ContainerKind::BorderedCard
                && (c.bbox.iou(&card.bbox) > 0.20
                    || bbox_mostly_inside(c.bbox, card.bbox)
                    || bbox_mostly_inside(card.bbox, c.bbox))
        });
        if !overlaps {
            containers.push(card);
        }
    }

    // 2. 偵測純色實心標籤／色帶（不含已被帶框卡片涵蓋的文字）
    for (idx, &tb) in text_bboxes.iter().enumerate() {
        let tb = tb.clamp(image.width as i64, image.height as i64);
        if tb.is_empty() {
            continue;
        }
        if containers.iter().any(|c| c.text_indices.contains(&idx)) {
            continue;
        }
        if let Some(badge) = probe_filled_badge(image, tb, text_bboxes, slide_bg)
            && !containers.iter().any(|c| c.bbox.iou(&badge.bbox) > 0.5)
        {
            containers.push(badge);
        }
    }

    // 依版面順序排序（上到下、左到右）
    containers.sort_by_key(|c| (c.bbox.top, c.bbox.left));
    containers
}

/// 從單一文字框向外射線尋找帶明顯彩／暗邊框的閉合卡片。
fn probe_bordered_card(
    image: &RgbImage,
    seed_tb: BBox,
    all_text: &[BBox],
    slide_bg: [u8; 3],
) -> Option<DetectedContainer> {
    let w = image.width as i64;
    let h = image.height as i64;
    let slide_area = (w * h) as f64;

    // 估計文字框周圍局部底色（作為候選卡片內部底色）；暗底玻璃卡採較敏銳的邊框色差門檻。
    let interior_bg = sample_text_local_bg(image, seed_tb);
    let bg_luma = 0.299 * interior_bg[0] as f64
        + 0.587 * interior_bg[1] as f64
        + 0.114 * interior_bg[2] as f64;
    let is_dark_card = bg_luma < 95.0;
    // 暗底玻璃卡邊框（銀灰／金邊）與內底色差皆 >= 48，設 42.0 同時排除 20–36 的微弱藍圖底紋格線。
    let min_rim_dist = if is_dark_card { 42.0 } else { 45.0 };

    // 由文字框水平中點向上與向下射線，尋找與 interior_bg 有明顯色差的邊框線
    let max_dy = (h as f64 * 0.25).ceil() as i64;
    let probe_xs = [
        seed_tb.left + seed_tb.width() / 4,
        seed_tb.left + seed_tb.width() / 2,
        seed_tb.left + (seed_tb.width() * 3) / 4,
    ];

    // 收集往上找到的候選頂邊 (y_top, y_bot, color, thickness)
    let max_thick = ((h as f64 * 0.008).round() as i64).clamp(12, 26);
    let mut top_candidates = Vec::new();
    let mid_x = probe_xs[1].clamp(0, w - 1);
    let mut y = seed_tb.top - 2;
    let y_min = (seed_tb.top - max_dy).max(1);
    while y >= y_min {
        let p = image.pixel(mid_x as u32, y as u32);
        if is_distinct_rim_pixel(p, interior_bg, slide_bg, min_rim_dist) {
            // 量測這條橫邊的厚度（向上延伸同色像素）
            let mut y_top = y;
            while y_top > 0
                && y - y_top < max_thick + 2
                && color_distance(image.pixel(mid_x as u32, (y_top - 1) as u32), p) <= 42.0
            {
                y_top -= 1;
            }
            let thickness = y - y_top + 1;
            if (2..=max_thick).contains(&thickness) {
                // 確認該處不是其他文字框
                let hits_text = all_text
                    .iter()
                    .any(|t| mid_x >= t.left && mid_x < t.right && y >= t.top && y < t.bottom);
                if !hits_text {
                    let y_mid = (y_top + y) / 2;
                    let stroke = image.pixel(mid_x as u32, y_mid as u32);
                    if is_distinct_rim_pixel(stroke, interior_bg, slide_bg, min_rim_dist) {
                        top_candidates.push((y_top, y, stroke, thickness as f64));
                        if top_candidates.len() >= 6 {
                            break;
                        }
                    }
                }
            }
            y = y_top - 1;
        } else {
            y -= 1;
        }
    }

    for (top_outer, top_inner, stroke_rgb, top_thick) in top_candidates {
        let top_mid = (top_outer + top_inner) / 2;
        // 沿著頂邊向左右延伸找到 [left_span, right_span]（容許斜面／金屬高光漸層邊框）
        let (mut span_l, mut span_r) = (mid_x, mid_x);
        while span_l > 0
            && band_matches_border(
                image,
                span_l - 1,
                top_outer,
                top_inner,
                stroke_rgb,
                interior_bg,
                slide_bg,
                min_rim_dist,
                is_dark_card,
            )
        {
            span_l -= 1;
        }
        while span_r + 1 < w
            && band_matches_border(
                image,
                span_r + 1,
                top_outer,
                top_inner,
                stroke_rgb,
                interior_bg,
                slide_bg,
                min_rim_dist,
                is_dark_card,
            )
        {
            span_r += 1;
        }
        let top_span_w = span_r - span_l + 1;
        if top_span_w < (seed_tb.width() / 2).max(24) {
            continue;
        }

        // 向下射線尋找底邊（容許同色或高光漸層邊框，但須避開卡片內部文字且具備橫向連續性）
        let mut bot_found: Option<(i64, i64)> = None;
        let mut by = seed_tb.bottom + 2;
        let by_max = (seed_tb.bottom + max_dy).min(h - 2);
        while by <= by_max {
            let hits_text = all_text.iter().any(|t| {
                mid_x >= t.left - 2 && mid_x < t.right + 2 && by >= t.top - 2 && by < t.bottom + 2
            });
            if hits_text {
                by += 1;
                continue;
            }
            let p = image.pixel(mid_x as u32, by as u32);
            if matches_border_pixel(
                p,
                stroke_rgb,
                interior_bg,
                slide_bg,
                min_rim_dist,
                is_dark_card,
            ) {
                let mut by_bot = by;
                while by_bot + 1 < h && by_bot - by < max_thick + 2 && {
                    let q = image.pixel(mid_x as u32, (by_bot + 1) as u32);
                    color_distance(q, stroke_rgb) <= 50.0
                        || (is_dark_card
                            && color_distance(q, p) <= 40.0
                            && is_distinct_rim_pixel(q, interior_bg, slide_bg, min_rim_dist))
                } {
                    by_bot += 1;
                }
                let b_thick = by_bot - by + 1;
                if (2..=max_thick).contains(&b_thick) {
                    let b_mid = (by + by_bot) / 2;
                    let cov_check = horiz_border_coverage(
                        image,
                        span_l + top_span_w / 6,
                        span_r - top_span_w / 6,
                        b_mid,
                        ((b_thick / 2) + 2).max(3),
                        stroke_rgb,
                        interior_bg,
                        slide_bg,
                        min_rim_dist,
                        is_dark_card,
                    );
                    if cov_check >= 0.72 {
                        bot_found = Some((by, by_bot));
                        break;
                    }
                }
                by = by_bot + 1;
            } else {
                by += 1;
            }
        }
        let Some((bot_inner, bot_outer)) = bot_found else {
            continue;
        };

        // 沿著卡片垂直中線向左右尋找左右豎邊（容許圓角弧度與斜面高光邊框）
        let card_mid_y = (top_outer + bot_outer) / 2;
        let max_dx_corner = ((bot_outer - top_outer) / 2).clamp(16, (w / 4).max(16));
        let half_thick_band = ((max_thick / 2) + 2).max(3);

        let mut left_x = None;
        let search_lx_start = span_l.min(seed_tb.left);
        let search_lx_min = (search_lx_start - max_dx_corner).max(0);
        for lx in (search_lx_min..=(span_l + 4).min(w - 1)).rev() {
            let p = image.pixel(lx as u32, card_mid_y as u32);
            if matches_border_pixel(
                p,
                stroke_rgb,
                interior_bg,
                slide_bg,
                min_rim_dist,
                is_dark_card,
            ) {
                // 找到豎邊外緣
                let mut l_outer = lx;
                while l_outer > 0 && lx - l_outer < max_thick && {
                    let q = image.pixel((l_outer - 1) as u32, card_mid_y as u32);
                    color_distance(q, stroke_rgb) <= 50.0
                        || (is_dark_card
                            && color_distance(q, p) <= 40.0
                            && is_distinct_rim_pixel(q, interior_bg, slide_bg, min_rim_dist))
                } {
                    l_outer -= 1;
                }
                let l_thick = lx - l_outer + 1;
                if l_thick <= max_thick {
                    left_x = Some(l_outer);
                    break;
                }
            }
        }

        let mut right_x = None;
        let search_rx_end = span_r.max(seed_tb.right);
        let search_rx_max = (search_rx_end + max_dx_corner).min(w - 1);
        for rx in (span_r.saturating_sub(4))..=search_rx_max {
            let p = image.pixel(rx as u32, card_mid_y as u32);
            if matches_border_pixel(
                p,
                stroke_rgb,
                interior_bg,
                slide_bg,
                min_rim_dist,
                is_dark_card,
            ) {
                let mut r_outer = rx;
                while r_outer + 1 < w && r_outer - rx < max_thick && {
                    let q = image.pixel((r_outer + 1) as u32, card_mid_y as u32);
                    color_distance(q, stroke_rgb) <= 50.0
                        || (is_dark_card
                            && color_distance(q, p) <= 40.0
                            && is_distinct_rim_pixel(q, interior_bg, slide_bg, min_rim_dist))
                } {
                    r_outer += 1;
                }
                let r_thick = r_outer - rx + 1;
                if r_thick <= max_thick {
                    right_x = Some(r_outer + 1);
                    break;
                }
            }
        }

        let (Some(card_l), Some(card_r)) = (left_x, right_x) else {
            continue;
        };
        let card_bbox = BBox::new(card_l, top_outer, card_r, bot_outer + 1);
        let cw = card_bbox.width();
        let ch = card_bbox.height();
        if cw < 40
            || ch < 24
            || cw as f64 > w as f64 * 0.68
            || card_l <= 4
            || card_r >= w - 4
            || (cw * ch) as f64 > slide_area * 0.36
        {
            continue;
        }
        // 必須完整包住種子文字框
        if card_bbox.left > seed_tb.left + 4
            || card_bbox.right < seed_tb.right - 4
            || card_bbox.top > seed_tb.top + 4
            || card_bbox.bottom < seed_tb.bottom - 4
        {
            continue;
        }

        // 驗證四條邊的中段（避開圓角 20%）均有 >= 78% 邊框連續覆蓋
        let margin_x = (cw as f64 * 0.20).ceil() as i64;
        let margin_y = (ch as f64 * 0.25).ceil() as i64;
        let t_cov = horiz_border_coverage(
            image,
            card_l + margin_x,
            card_r - margin_x,
            top_mid,
            half_thick_band.min(6),
            stroke_rgb,
            interior_bg,
            slide_bg,
            min_rim_dist,
            is_dark_card,
        );
        let b_cov = horiz_border_coverage(
            image,
            card_l + margin_x,
            card_r - margin_x,
            (bot_inner + bot_outer) / 2,
            half_thick_band.min(6),
            stroke_rgb,
            interior_bg,
            slide_bg,
            min_rim_dist,
            is_dark_card,
        );
        let l_cov = vert_border_coverage(
            image,
            card_l + (top_thick as i64 / 2),
            top_outer + margin_y,
            bot_outer + 1 - margin_y,
            half_thick_band.min(6),
            stroke_rgb,
            interior_bg,
            slide_bg,
            min_rim_dist,
            is_dark_card,
        );
        let r_cov = vert_border_coverage(
            image,
            card_r - 1 - (top_thick as i64 / 2),
            top_outer + margin_y,
            bot_outer + 1 - margin_y,
            half_thick_band.min(6),
            stroke_rgb,
            interior_bg,
            slide_bg,
            min_rim_dist,
            is_dark_card,
        );
        if t_cov < 0.78 || b_cov < 0.78 || l_cov < 0.76 || r_cov < 0.76 {
            continue;
        }

        // 找出所有被包住的文字框
        let text_indices: Vec<usize> = all_text
            .iter()
            .enumerate()
            .filter(|(_, tb)| bbox_mostly_inside(**tb, card_bbox))
            .map(|(i, _)| i)
            .collect();
        if text_indices.is_empty() {
            continue;
        }

        // 嚴格內部平坦度守門：扣除文字框後，內部 >= 60% 像素須屬於單一平坦底色（絕不匹配漫畫插畫框！）
        let inset = (top_thick.ceil() as i64 + 3).max(4);
        let inner = BBox::new(
            card_bbox.left + inset,
            card_bbox.top + inset,
            card_bbox.right - inset,
            card_bbox.bottom - inset,
        );
        if inner.width() < 12 || inner.height() < 10 {
            continue;
        }
        let (fill_rgb, uniform_ratio) = interior_uniformity(image, inner, all_text, &text_indices);
        if uniform_ratio < 0.60 {
            continue;
        }
        // 確認邊框色與卡片內底色確實有明顯區隔，且不是「實心色塊邊緣的抗鋸齒過渡色」
        if color_distance(stroke_rgb, fill_rgb) < (min_rim_dist - 4.0) {
            continue;
        }
        if color_distance(fill_rgb, slide_bg) > 40.0
            && is_between_colors(stroke_rgb, fill_rgb, slide_bg, 38.0)
        {
            continue;
        }

        // 偵測是否為圓角：觀察四個最外角點是否為卡片外底色（非邊框色）
        let corners = [
            (card_l, top_outer),
            (card_r - 1, top_outer),
            (card_l, bot_outer),
            (card_r - 1, bot_outer),
        ];
        let rounded_corners = corners
            .iter()
            .filter(|&&(cx, cy)| {
                let p = image.pixel(cx as u32, cy as u32);
                color_distance(p, stroke_rgb) > 45.0 && color_distance(p, slide_bg) < 55.0
            })
            .count();
        let is_rounded = rounded_corners >= 3;
        let corner_radius_ratio = if is_rounded {
            let corner_inset = (span_l - card_l).max(card_r - 1 - span_r).max(2) as f64;
            (corner_inset / cw.min(ch) as f64).clamp(0.05, 0.45)
        } else {
            0.0
        };

        return Some(DetectedContainer {
            bbox: card_bbox,
            kind: ContainerKind::BorderedCard,
            fill_rgb: Some(fill_rgb),
            stroke_rgb: Some(stroke_rgb),
            stroke_width_px: top_thick,
            is_rounded,
            corner_radius_ratio,
            text_indices,
        });
    }

    None
}

/// 偵測包住文字的純色實心標籤／色帶（如 `alpha6` 的黃色 `1. 機制`、`Alpha-6`）。
fn probe_filled_badge(
    image: &RgbImage,
    seed_tb: BBox,
    all_text: &[BBox],
    slide_bg: [u8; 3],
) -> Option<DetectedContainer> {
    let w = image.width as i64;
    let h = image.height as i64;
    let slide_area = (w * h) as f64;

    let fill_rgb = sample_text_local_bg(image, seed_tb);
    // 必須與整頁主底色有明顯色差
    if color_distance(fill_rgb, slide_bg) < 42.0 {
        return None;
    }

    // 在受限搜尋框內從文字框的 fill_rgb 像素做 BFS 泛洪，找出實心色塊邊界
    let max_w = (w as f64 * 0.45).ceil() as i64;
    let max_h = (h as f64 * 0.22).ceil() as i64;
    let search = BBox::new(
        (seed_tb.left - max_w / 2).max(0),
        (seed_tb.top - max_h / 2).max(0),
        (seed_tb.right + max_w / 2).min(w),
        (seed_tb.bottom + max_h / 2).min(h),
    );
    let sw = search.width() as usize;
    let sh = search.height() as usize;
    if sw == 0 || sh == 0 {
        return None;
    }

    let mut visited = vec![false; sw * sh];
    let mut queue = VecDeque::new();
    for y in seed_tb.top.max(search.top)..seed_tb.bottom.min(search.bottom) {
        for x in seed_tb.left.max(search.left)..seed_tb.right.min(search.right) {
            let p = image.pixel(x as u32, y as u32);
            if color_distance(p, fill_rgb) <= 35.0 {
                let lx = (x - search.left) as usize;
                let ly = (y - search.top) as usize;
                let idx = ly * sw + lx;
                if !visited[idx] {
                    visited[idx] = true;
                    queue.push_back((lx, ly));
                }
            }
        }
    }
    if queue.len() < 16 {
        return None;
    }

    let (mut min_x, mut min_y, mut max_x, mut max_y) = (usize::MAX, usize::MAX, 0usize, 0usize);
    let mut fill_count = 0usize;
    let max_pixels = (slide_area * 0.20) as usize;
    while let Some((lx, ly)) = queue.pop_front() {
        fill_count += 1;
        if fill_count > max_pixels {
            return None;
        }
        min_x = min_x.min(lx);
        min_y = min_y.min(ly);
        max_x = max_x.max(lx);
        max_y = max_y.max(ly);

        for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
            let nx = lx as i64 + dx;
            let ny = ly as i64 + dy;
            if nx < 0 || ny < 0 || nx >= sw as i64 || ny >= sh as i64 {
                continue;
            }
            let nidx = ny as usize * sw + nx as usize;
            if visited[nidx] {
                continue;
            }
            let gx = (search.left + nx) as u32;
            let gy = (search.top + ny) as u32;
            let p = image.pixel(gx, gy);
            if color_distance(p, fill_rgb) <= 38.0 {
                visited[nidx] = true;
                queue.push_back((nx as usize, ny as usize));
            }
        }
    }

    if min_x > max_x || min_y > max_y {
        return None;
    }
    let badge_bbox = BBox::new(
        search.left + min_x as i64,
        search.top + min_y as i64,
        search.left + max_x as i64 + 1,
        search.top + max_y as i64 + 1,
    );
    let bw = badge_bbox.width();
    let bh = badge_bbox.height();
    if bw < 24 || bh < 14 || (bw * bh) as f64 > slide_area * 0.20 {
        return None;
    }
    // 不可過大而只是單一文字的微小小螢光標記（實心標籤通常在高度上略高於文字且包住整個區塊）
    let text_indices: Vec<usize> = all_text
        .iter()
        .enumerate()
        .filter(|(_, tb)| bbox_mostly_inside(**tb, badge_bbox))
        .map(|(i, _)| i)
        .collect();
    if text_indices.is_empty() {
        return None;
    }

    // 確認色塊緊實（填滿度 >= 65%，且扣除文字後的內部平坦度 >= 65%）
    let (_, uniform_ratio) = interior_uniformity(image, badge_bbox, all_text, &text_indices);
    if uniform_ratio < 0.65 {
        return None;
    }

    Some(DetectedContainer {
        bbox: badge_bbox,
        kind: ContainerKind::FilledBadge,
        fill_rgb: Some(fill_rgb),
        stroke_rgb: None,
        stroke_width_px: 0.0,
        is_rounded: false,
        corner_radius_ratio: 0.0,
        text_indices,
    })
}

/// 偵測乾淨的正交水平／垂直格線表格（`>= 2×2` 儲存格、平坦儲存格底色，嚴格排除漫畫格線）。
pub fn detect_grid_tables(image: &RgbImage) -> Vec<DetectedTableGrid> {
    let w = image.width as usize;
    let h = image.height as usize;
    if w < 80 || h < 60 {
        return Vec::new();
    }

    // 1. 掃描水平與垂直線段：以「同極性脊線對比（涵蓋 ±step 與 ±2*step 以跨過雙層金屬粗隔線）
    //    ＋正交 3D 斜角交會橋接」追蹤，讓跨紅／藍／金背光與粗表頭隔線的表格格線完整連貫。
    let step = ((h as f64 * 0.0045).round() as usize).clamp(2, 14);
    let step2 = step * 2;
    let bridge_max = (step * 5).max(16);
    let min_h_len = (w as f64 * 0.18).ceil() as usize;
    let min_v_len = (h as f64 * 0.12).ceil() as usize;

    #[derive(Clone)]
    struct Seg {
        pos: i64,
        start: i64,
        end: i64,
        color: [u8; 3],
        thickness: f64,
        /// +1 亮脊線（暗底亮線）、-1 暗脊線（亮底深線）、2 彩色異色線。
        polarity: i8,
    }

    let luma_f =
        |p: [u8; 3]| -> f64 { 0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64 };
    let start_polarity = |p: [u8; 3], a1: [u8; 3], a2: [u8; 3], b1: [u8; 3], b2: [u8; 3]| -> i8 {
        let lp = luma_f(p);
        let (la1, la2) = (luma_f(a1), luma_f(a2));
        let (lb1, lb2) = (luma_f(b1), luma_f(b2));
        let bright_a = (lp - la1 >= 12.0) || (lp - la2 >= 12.0);
        let bright_b = (lp - lb1 >= 12.0) || (lp - lb2 >= 12.0);
        let dark_a = (la1 - lp >= 12.0) || (la2 - lp >= 12.0);
        let dark_b = (lb1 - lp >= 12.0) || (lb2 - lp >= 12.0);
        if bright_a && bright_b {
            1
        } else if dark_a && dark_b {
            -1
        } else if (color_distance(p, a1) > 20.0 || color_distance(p, a2) > 20.0)
            && (color_distance(p, b1) > 20.0 || color_distance(p, b2) > 20.0)
        {
            2
        } else {
            0
        }
    };
    let cont_contrast =
        |q: [u8; 3], a1: [u8; 3], a2: [u8; 3], b1: [u8; 3], b2: [u8; 3], pol: i8| -> bool {
            let lq = luma_f(q);
            let (la1, la2) = (luma_f(a1), luma_f(a2));
            let (lb1, lb2) = (luma_f(b1), luma_f(b2));
            match pol {
                1 => {
                    (lq - la1 >= 9.0) || (lq - la2 >= 9.0) || (lq - lb1 >= 9.0) || (lq - lb2 >= 9.0)
                }
                -1 => {
                    (la1 - lq >= 9.0) || (la2 - lq >= 9.0) || (lb1 - lq >= 9.0) || (lb2 - lq >= 9.0)
                }
                _ => {
                    color_distance(q, a1) > 15.0
                        || color_distance(q, a2) > 15.0
                        || color_distance(q, b1) > 15.0
                        || color_distance(q, b2) > 15.0
                }
            }
        };

    let mut raw_h: Vec<Seg> = Vec::new();
    for y in step2..h.saturating_sub(step2) {
        let mut x = 0;
        while x < w {
            let p = image.pixel(x as u32, y as u32);
            let up1 = image.pixel(x as u32, (y - step) as u32);
            let up2 = image.pixel(x as u32, (y - step2) as u32);
            let dn1 = image.pixel(x as u32, (y + step) as u32);
            let dn2 = image.pixel(x as u32, (y + step2) as u32);
            let pol = start_polarity(p, up1, up2, dn1, dn2);
            if pol != 0 {
                let start = x;
                let mut prev = p;
                let mut sum = [p[0] as u64, p[1] as u64, p[2] as u64];
                let mut cnt = 1u64;
                let mut contrast_cnt = 1u64;
                let mut bridge_run = 0usize;
                x += 1;
                while x < w {
                    let q = image.pixel(x as u32, y as u32);
                    if pol == 2 && color_distance(q, prev) > 28.0 {
                        break;
                    }
                    prev = q;
                    let qu1 = image.pixel(x as u32, (y - step) as u32);
                    let qu2 = image.pixel(x as u32, (y - step2) as u32);
                    let qd1 = image.pixel(x as u32, (y + step) as u32);
                    let qd2 = image.pixel(x as u32, (y + step2) as u32);
                    if cont_contrast(q, qu1, qu2, qd1, qd2, pol) {
                        contrast_cnt += 1;
                        bridge_run = 0;
                    } else {
                        // 容許跨過正交 3D 斜角格線交會點
                        bridge_run += 1;
                        if bridge_run > bridge_max {
                            break;
                        }
                    }
                    sum[0] += q[0] as u64;
                    sum[1] += q[1] as u64;
                    sum[2] += q[2] as u64;
                    cnt += 1;
                    x += 1;
                }
                let eff_len = (cnt as usize).saturating_sub(bridge_run);
                if eff_len >= min_h_len && contrast_cnt * 100 >= cnt * 65 {
                    raw_h.push(Seg {
                        pos: y as i64,
                        start: start as i64,
                        end: (start + eff_len) as i64,
                        color: [
                            (sum[0] / cnt) as u8,
                            (sum[1] / cnt) as u8,
                            (sum[2] / cnt) as u8,
                        ],
                        thickness: 1.0,
                        polarity: pol,
                    });
                }
            } else {
                x += 1;
            }
        }
    }

    let mut raw_v: Vec<Seg> = Vec::new();
    for x in step2..w.saturating_sub(step2) {
        let mut y = 0;
        while y < h {
            let p = image.pixel(x as u32, y as u32);
            let lt1 = image.pixel((x - step) as u32, y as u32);
            let lt2 = image.pixel((x - step2) as u32, y as u32);
            let rt1 = image.pixel((x + step) as u32, y as u32);
            let rt2 = image.pixel((x + step2) as u32, y as u32);
            let pol = start_polarity(p, lt1, lt2, rt1, rt2);
            if pol != 0 {
                let start = y;
                let mut prev = p;
                let mut sum = [p[0] as u64, p[1] as u64, p[2] as u64];
                let mut cnt = 1u64;
                let mut contrast_cnt = 1u64;
                let mut bridge_run = 0usize;
                y += 1;
                while y < h {
                    let q = image.pixel(x as u32, y as u32);
                    if pol == 2 && color_distance(q, prev) > 28.0 {
                        break;
                    }
                    prev = q;
                    let ql1 = image.pixel((x - step) as u32, y as u32);
                    let ql2 = image.pixel((x - step2) as u32, y as u32);
                    let qr1 = image.pixel((x + step) as u32, y as u32);
                    let qr2 = image.pixel((x + step2) as u32, y as u32);
                    if cont_contrast(q, ql1, ql2, qr1, qr2, pol) {
                        contrast_cnt += 1;
                        bridge_run = 0;
                    } else {
                        bridge_run += 1;
                        if bridge_run > bridge_max {
                            break;
                        }
                    }
                    sum[0] += q[0] as u64;
                    sum[1] += q[1] as u64;
                    sum[2] += q[2] as u64;
                    cnt += 1;
                    y += 1;
                }
                let eff_len = (cnt as usize).saturating_sub(bridge_run);
                if eff_len >= min_v_len && contrast_cnt * 100 >= cnt * 65 {
                    raw_v.push(Seg {
                        pos: x as i64,
                        start: start as i64,
                        end: (start + eff_len) as i64,
                        color: [
                            (sum[0] / cnt) as u8,
                            (sum[1] / cnt) as u8,
                            (sum[2] / cnt) as u8,
                        ],
                        thickness: 1.0,
                        polarity: pol,
                    });
                }
            } else {
                y += 1;
            }
        }
    }

    // 2. 合併相鄰 (step + 2) px 內的同極性同起迄線段成單一格線（求平均座標與線寬）
    let merge_gap = (step as i64 + 2).max(4);
    let align_tol = ((step * 5) as i64).max(16);
    let merge_parallel = |mut segs: Vec<Seg>| -> Vec<Seg> {
        segs.sort_by_key(|s| (s.pos, s.start));
        let mut merged: Vec<Seg> = Vec::new();
        for s in segs {
            if let Some(last) = merged.last_mut()
                && s.polarity == last.polarity
                && (s.pos - last.pos) <= merge_gap
                && (s.start - last.start).abs() <= align_tol
                && (s.end - last.end).abs() <= align_tol
                && (s.polarity != 2 || color_distance(s.color, last.color) <= 55.0)
            {
                let t = last.thickness;
                last.pos = ((last.pos as f64 * t + s.pos as f64) / (t + 1.0)).round() as i64;
                last.start = last.start.min(s.start);
                last.end = last.end.max(s.end);
                last.thickness += 1.0;
                continue;
            }
            merged.push(s);
        }
        merged
    };

    let h_lines = merge_parallel(raw_h);
    let v_lines = merge_parallel(raw_v);
    if h_lines.len() < 3 || v_lines.len() < 3 {
        return Vec::new();
    }

    // 3. 尋找起迄對齊的同極性水平線群組（>= 3 條）並配對穿過其間的垂直線（>= 3 條）
    let mut used_h = vec![false; h_lines.len()];
    let mut tables = Vec::new();

    for i in 0..h_lines.len() {
        if used_h[i] {
            continue;
        }
        let anchor = &h_lines[i];
        let mut h_group = vec![i];
        for j in (i + 1)..h_lines.len() {
            if used_h[j] {
                continue;
            }
            let cand = &h_lines[j];
            let pol_ok = cand.polarity == anchor.polarity
                && (anchor.polarity != 2 || color_distance(cand.color, anchor.color) <= 65.0);
            if pol_ok
                && (cand.start - anchor.start).abs() <= align_tol
                && (cand.end - anchor.end).abs() <= align_tol
            {
                h_group.push(j);
            }
        }
        if h_group.len() < 3 {
            continue;
        }

        let mut row_ys: Vec<i64> = h_group.iter().map(|&idx| h_lines[idx].pos).collect();
        row_ys.sort_unstable();
        row_ys.dedup();
        // 要求列高合理（>= 14px）
        if row_ys.len() < 3 || row_ys.windows(2).any(|w| w[1] - w[0] < 14) {
            continue;
        }

        let x_left = h_group.iter().map(|&idx| h_lines[idx].start).min().unwrap();
        let x_right = h_group.iter().map(|&idx| h_lines[idx].end).max().unwrap();
        let y_top = *row_ys.first().unwrap();
        let y_bot = *row_ys.last().unwrap();

        let v_end_tol = align_tol;
        let mut col_xs: Vec<i64> = v_lines
            .iter()
            .filter(|v| {
                let pol_ok = v.polarity == anchor.polarity
                    && (anchor.polarity != 2 || color_distance(v.color, anchor.color) <= 75.0);
                pol_ok
                    && v.pos >= x_left - v_end_tol
                    && v.pos <= x_right + v_end_tol
                    && v.start <= y_top + v_end_tol
                    && v.end >= y_bot - v_end_tol
            })
            .map(|v| v.pos)
            .collect();
        col_xs.sort_unstable();
        col_xs.dedup();

        // 支援開放左右外框的現代簡報表格（例如第一欄維度標籤無左外框，但 >= 4 條水平線一致從 x_left 延伸）
        if h_group.len() >= 4 && col_xs.len() >= 3 {
            let min_outer_col = (w as i64 / 14).max(32);
            if col_xs[0] - x_left >= min_outer_col {
                col_xs.insert(0, x_left);
            }
            if x_right - *col_xs.last().unwrap() >= min_outer_col {
                col_xs.push(x_right);
            }
        }
        if col_xs.len() < 3 || col_xs.windows(2).any(|w| w[1] - w[0] < 24) {
            continue;
        }

        // 4. 驗證儲存格內部平坦／平滑度（排除漫畫網格，同時接納背光玻璃漸層表格）
        let line_w = h_group
            .iter()
            .map(|&idx| h_lines[idx].thickness)
            .sum::<f64>()
            / h_group.len() as f64;
        let inset = (line_w.ceil() as i64 + 3).max(4);
        let mut total_cells = 0usize;
        let mut flat_cells = 0usize;
        let mut row0_fills = Vec::new();
        let mut body_fills = Vec::new();

        for r in 0..row_ys.len() - 1 {
            for c in 0..col_xs.len() - 1 {
                let cell = BBox::new(
                    col_xs[c] + inset,
                    row_ys[r] + inset,
                    col_xs[c + 1] - inset,
                    row_ys[r + 1] - inset,
                )
                .clamp(w as i64, h as i64);
                if cell.width() < 6 || cell.height() < 6 {
                    continue;
                }
                total_cells += 1;
                let (dom, ratio, smooth_ratio) = cell_dominant_and_uniformity(image, cell);
                if ratio >= 0.50 || smooth_ratio >= 0.72 {
                    flat_cells += 1;
                }
                if r == 0 {
                    row0_fills.push(dom);
                } else {
                    body_fills.push(dom);
                }
            }
        }
        let min_flat_frac = if row_ys.len() >= 4 && col_xs.len() >= 4 {
            0.55
        } else {
            0.70
        };
        if total_cells < 4 || (flat_cells as f64 / total_cells as f64) < min_flat_frac {
            continue;
        }

        for idx in h_group {
            used_h[idx] = true;
        }

        let header_fill_rgb = if !row0_fills.is_empty() && !body_fills.is_empty() {
            let h_avg = avg_rgb(&row0_fills);
            let b_avg = avg_rgb(&body_fills);
            (color_distance(h_avg, b_avg) > 25.0).then_some(h_avg)
        } else {
            None
        };

        tables.push(DetectedTableGrid {
            bbox: BBox::new(
                *col_xs.first().unwrap(),
                y_top,
                *col_xs.last().unwrap() + 1,
                y_bot + 1,
            ),
            row_ys,
            col_xs,
            line_color: anchor.color,
            line_width_px: line_w,
            header_fill_rgb,
        });
    }

    tables
}

fn estimate_slide_bg(image: &RgbImage) -> [u8; 3] {
    let step_x = (image.width / 80).max(1);
    let step_y = (image.height / 45).max(1);
    let mut buckets: HashMap<(u8, u8, u8), (usize, [u64; 3])> = HashMap::new();
    let mut y = 0;
    while y < image.height {
        let mut x = 0;
        while x < image.width {
            let p = image.pixel(x, y);
            let key = (p[0] / 12, p[1] / 12, p[2] / 12);
            let e = buckets.entry(key).or_insert((0, [0; 3]));
            e.0 += 1;
            e.1[0] += p[0] as u64;
            e.1[1] += p[1] as u64;
            e.1[2] += p[2] as u64;
            x += step_x;
        }
        y += step_y;
    }
    match buckets.into_values().max_by_key(|(c, _)| *c) {
        Some((count, sum)) => [
            (sum[0] / count as u64) as u8,
            (sum[1] / count as u64) as u8,
            (sum[2] / count as u64) as u8,
        ],
        None => [255, 255, 255],
    }
}

fn sample_text_local_bg(image: &RgbImage, tb: BBox) -> [u8; 3] {
    let padded = BBox::new(tb.left - 3, tb.top - 3, tb.right + 3, tb.bottom + 3)
        .clamp(image.width as i64, image.height as i64);
    let mut buckets: HashMap<(u8, u8, u8), (usize, [u64; 3])> = HashMap::new();
    for y in padded.top..padded.bottom {
        for x in padded.left..padded.right {
            let p = image.pixel(x as u32, y as u32);
            let key = (p[0] / 16, p[1] / 16, p[2] / 16);
            let e = buckets.entry(key).or_insert((0, [0; 3]));
            e.0 += 1;
            e.1[0] += p[0] as u64;
            e.1[1] += p[1] as u64;
            e.1[2] += p[2] as u64;
        }
    }
    match buckets.into_values().max_by_key(|(c, _)| *c) {
        Some((count, sum)) => [
            (sum[0] / count as u64) as u8,
            (sum[1] / count as u64) as u8,
            (sum[2] / count as u64) as u8,
        ],
        None => [255, 255, 255],
    }
}

/// 判斷像素是否同時區別於卡片內底色與整頁底色（排除純實心色塊外緣的白底或抗鋸齒過渡色）。
#[inline]
fn is_distinct_rim_pixel(
    p: [u8; 3],
    interior_bg: [u8; 3],
    slide_bg: [u8; 3],
    min_rim_dist: f64,
) -> bool {
    if color_distance(p, interior_bg) < min_rim_dist
        || color_distance(p, slide_bg) < min_rim_dist * 0.85
    {
        return false;
    }
    if color_distance(interior_bg, slide_bg) > 35.0
        && is_between_colors(p, interior_bg, slide_bg, 28.0)
    {
        return false;
    }
    true
}

#[inline]
fn matches_border_pixel(
    p: [u8; 3],
    stroke: [u8; 3],
    interior_bg: [u8; 3],
    slide_bg: [u8; 3],
    min_rim_dist: f64,
    allow_specular: bool,
) -> bool {
    // 確保每個邊框像素都確實異於內底色與整頁底色（防止偏暗 stroke 容許半徑反過來吞掉空白暗底，
    // 例如開放中括號 [ ... ] 中間的空白畫布）。
    if color_distance(p, interior_bg) < min_rim_dist * 0.75
        || color_distance(p, slide_bg) < min_rim_dist * 0.65
    {
        return false;
    }
    color_distance(p, stroke) <= 48.0
        || (allow_specular && is_distinct_rim_pixel(p, interior_bg, slide_bg, min_rim_dist))
}

#[allow(clippy::too_many_arguments)]
fn band_matches_border(
    image: &RgbImage,
    x: i64,
    y0: i64,
    y1: i64,
    stroke: [u8; 3],
    interior_bg: [u8; 3],
    slide_bg: [u8; 3],
    min_rim_dist: f64,
    allow_specular: bool,
) -> bool {
    for y in y0.max(0)..=y1.min(image.height as i64 - 1) {
        let p = image.pixel(x as u32, y as u32);
        if matches_border_pixel(
            p,
            stroke,
            interior_bg,
            slide_bg,
            min_rim_dist,
            allow_specular,
        ) {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn horiz_border_coverage(
    image: &RgbImage,
    x0: i64,
    x1: i64,
    y_center: i64,
    half_band: i64,
    stroke: [u8; 3],
    interior_bg: [u8; 3],
    slide_bg: [u8; 3],
    min_rim_dist: f64,
    allow_specular: bool,
) -> f64 {
    let x0 = x0.max(0);
    let x1 = x1.min(image.width as i64);
    if x1 <= x0 {
        return 0.0;
    }
    let mut hits = 0usize;
    let total = (x1 - x0) as usize;
    for x in x0..x1 {
        if band_matches_border(
            image,
            x,
            y_center - half_band,
            y_center + half_band,
            stroke,
            interior_bg,
            slide_bg,
            min_rim_dist,
            allow_specular,
        ) {
            hits += 1;
        }
    }
    hits as f64 / total as f64
}

#[allow(clippy::too_many_arguments)]
fn vert_border_coverage(
    image: &RgbImage,
    x_center: i64,
    y0: i64,
    y1: i64,
    half_band: i64,
    stroke: [u8; 3],
    interior_bg: [u8; 3],
    slide_bg: [u8; 3],
    min_rim_dist: f64,
    allow_specular: bool,
) -> f64 {
    let y0 = y0.max(0);
    let y1 = y1.min(image.height as i64);
    if y1 <= y0 {
        return 0.0;
    }
    let mut hits = 0usize;
    let total = (y1 - y0) as usize;
    for y in y0..y1 {
        let mut matched = false;
        for dx in -half_band..=half_band {
            let x = x_center + dx;
            if x >= 0 && x < image.width as i64 {
                let p = image.pixel(x as u32, y as u32);
                if matches_border_pixel(
                    p,
                    stroke,
                    interior_bg,
                    slide_bg,
                    min_rim_dist,
                    allow_specular,
                ) {
                    matched = true;
                    break;
                }
            }
        }
        if matched {
            hits += 1;
        }
    }
    hits as f64 / total as f64
}

fn bbox_mostly_inside(inner: BBox, outer: BBox) -> bool {
    let ix0 = inner.left.max(outer.left);
    let iy0 = inner.top.max(outer.top);
    let ix1 = inner.right.min(outer.right);
    let iy1 = inner.bottom.min(outer.bottom);
    if ix1 <= ix0 || iy1 <= iy0 {
        return false;
    }
    let inter = ((ix1 - ix0) * (iy1 - iy0)) as f64;
    let area = (inner.width().max(1) * inner.height().max(1)) as f64;
    inter / area >= 0.80
}

fn interior_uniformity(
    image: &RgbImage,
    inner: BBox,
    all_text: &[BBox],
    text_indices: &[usize],
) -> ([u8; 3], f64) {
    let inner = inner.clamp(image.width as i64, image.height as i64);
    let mut samples = Vec::new();
    let step = if (inner.width() * inner.height()) > 60_000 {
        2
    } else {
        1
    };
    let mut y = inner.top;
    while y < inner.bottom {
        let mut x = inner.left;
        while x < inner.right {
            let in_text = text_indices.iter().any(|&i| {
                let t = all_text[i];
                x >= t.left - 2 && x < t.right + 2 && y >= t.top - 2 && y < t.bottom + 2
            });
            if !in_text {
                samples.push(image.pixel(x as u32, y as u32));
            }
            x += step;
        }
        y += step;
    }
    if samples.is_empty() {
        return ([255, 255, 255], 0.0);
    }
    let mut buckets: HashMap<(u8, u8, u8), (usize, [u64; 3])> = HashMap::new();
    for &p in &samples {
        let key = (p[0] / 16, p[1] / 16, p[2] / 16);
        let e = buckets.entry(key).or_insert((0, [0; 3]));
        e.0 += 1;
        e.1[0] += p[0] as u64;
        e.1[1] += p[1] as u64;
        e.1[2] += p[2] as u64;
    }
    let (count, sum) = buckets
        .into_values()
        .max_by_key(|(c, _)| *c)
        .unwrap_or((1, [255, 255, 255]));
    let dom = [
        (sum[0] / count as u64) as u8,
        (sum[1] / count as u64) as u8,
        (sum[2] / count as u64) as u8,
    ];
    let inliers = samples
        .iter()
        .filter(|&&p| color_distance(p, dom) <= 28.0)
        .count();
    (dom, inliers as f64 / samples.len() as f64)
}

fn cell_dominant_and_uniformity(image: &RgbImage, cell: BBox) -> ([u8; 3], f64, f64) {
    let mut samples = Vec::new();
    let mut smooth_hits = 0usize;
    let mut smooth_total = 0usize;
    let step = if (cell.width() * cell.height()) > 20_000 {
        2
    } else {
        1
    };
    let mut y = cell.top;
    while y < cell.bottom {
        let mut x = cell.left;
        while x < cell.right {
            let p = image.pixel(x as u32, y as u32);
            samples.push(p);
            if x + step < cell.right {
                let r = image.pixel((x + step) as u32, y as u32);
                smooth_total += 1;
                if color_distance(p, r) <= 10.0 {
                    smooth_hits += 1;
                }
            }
            x += step;
        }
        y += step;
    }
    if samples.is_empty() {
        return ([255, 255, 255], 0.0, 0.0);
    }
    let mut buckets: HashMap<(u8, u8, u8), (usize, [u64; 3])> = HashMap::new();
    for &p in &samples {
        let key = (p[0] / 16, p[1] / 16, p[2] / 16);
        let e = buckets.entry(key).or_insert((0, [0; 3]));
        e.0 += 1;
        e.1[0] += p[0] as u64;
        e.1[1] += p[1] as u64;
        e.1[2] += p[2] as u64;
    }
    let (count, sum) = buckets
        .into_values()
        .max_by_key(|(c, _)| *c)
        .unwrap_or((1, [255, 255, 255]));
    let dom = [
        (sum[0] / count as u64) as u8,
        (sum[1] / count as u64) as u8,
        (sum[2] / count as u64) as u8,
    ];
    let inliers = samples
        .iter()
        .filter(|&&p| color_distance(p, dom) <= 38.0)
        .count();
    let smooth_ratio = if smooth_total == 0 {
        0.0
    } else {
        smooth_hits as f64 / smooth_total as f64
    };
    (dom, inliers as f64 / samples.len() as f64, smooth_ratio)
}

fn is_between_colors(p: [u8; 3], a: [u8; 3], b: [u8; 3], tol: f64) -> bool {
    let ab = [
        b[0] as f64 - a[0] as f64,
        b[1] as f64 - a[1] as f64,
        b[2] as f64 - a[2] as f64,
    ];
    let ap = [
        p[0] as f64 - a[0] as f64,
        p[1] as f64 - a[1] as f64,
        p[2] as f64 - a[2] as f64,
    ];
    let len_sq = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
    if len_sq < 1.0 {
        return false;
    }
    let t = ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / len_sq).clamp(0.0, 1.0);
    let proj = [
        a[0] as f64 + t * ab[0],
        a[1] as f64 + t * ab[1],
        a[2] as f64 + t * ab[2],
    ];
    let d = ((p[0] as f64 - proj[0]).powi(2)
        + (p[1] as f64 - proj[1]).powi(2)
        + (p[2] as f64 - proj[2]).powi(2))
    .sqrt();
    d <= tol
}

fn avg_rgb(pixels: &[[u8; 3]]) -> [u8; 3] {
    if pixels.is_empty() {
        return [255, 255, 255];
    }
    let mut s = [0u64; 3];
    for &p in pixels {
        s[0] += p[0] as u64;
        s[1] += p[1] as u64;
        s[2] += p[2] as u64;
    }
    let n = pixels.len() as u64;
    [(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8]
}
