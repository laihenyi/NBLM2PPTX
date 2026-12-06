//! 全解析度物件邊界精修（Edge-Snapping Refinement）：
//! 把 MobileSAM 256×144 低解析度上採樣後的波浪毛邊、柔光溢色與局部凹洞，
//! 在原圖高解析度（如 4300×2400）下精準貼齊真實邊界。
//!
//! 三段式管線：
//! 1. **細尾／格線毛刺修剪**：以形態學開運算移除伸出主體之外的細長背景殘尾；
//! 2. **直邊框／圓角銘牌精準貼邊**：當四條直邊皆存在高連續性全解析度梯度邊界時，
//!    鎖定至 1px 精確外框並依外圍底色雕刻 4 個真實圓角（完全消除外溢粉紅光暈與邊緣凹咬）；
//! 3. **窄帶邊緣導引最短路徑貼合**：針對弧形／不規則物件（拱門、文氏環、雕鑿、燈塔等），
//!    於邊界窄帶執行多源桶排 Dijkstra，讓外圍光暈自動褪去並精準鎖定在 1px 強梯度輪廓上。

use std::collections::{HashMap, VecDeque};

use n2p_core::{BBox, RgbImage};

use crate::mask::Mask;
use crate::textmask::color_distance;

/// 對單一粗糙物件遮罩執行全解析度邊界精修，回傳精修後的 `(BBox, Mask)`。
pub fn refine_object_mask(
    image: &RgbImage,
    coarse_mask: &Mask,
    bbox: BBox,
) -> Option<(BBox, Mask)> {
    let bbox = bbox.clamp(image.width as i64, image.height as i64);
    if bbox.width() < 12 || bbox.height() < 12 {
        return None;
    }

    let pad = 16i64;
    let win = BBox::new(
        bbox.left - pad,
        bbox.top - pad,
        bbox.right + pad,
        bbox.bottom + pad,
    )
    .clamp(image.width as i64, image.height as i64);
    let lw = win.width() as usize;
    let lh = win.height() as usize;
    if lw < 12 || lh < 12 {
        return None;
    }

    let mut local = vec![false; lw * lh];
    let mut initial_count = 0usize;
    for y in 0..lh {
        let gy = (win.top + y as i64) as u32;
        for x in 0..lw {
            let gx = (win.left + x as i64) as u32;
            if coarse_mask.get(gx, gy) {
                local[y * lw + x] = true;
                initial_count += 1;
            }
        }
    }
    if initial_count < 32 {
        return None;
    }

    // 階段 1：修剪伸出主體外緣的細長背景格線殘尾
    prune_spurs(&mut local, lw, lh, bbox.width().min(bbox.height()) as usize);

    // 階段 2：若物件為邊界明確的矩形／圓角帶框區塊，直接貼齊 1px 真實外框並雕刻四圓角
    let refined_local = if let Some(snapped) = try_snap_framed_box(image, win, &local, lw, lh) {
        snapped
    } else {
        // 階段 3：弧形／不規則物件改採全解析度窄帶邊緣導引最短路徑貼合
        refine_organic_boundary(image, win, &local, lw, lh)
    };

    let mut out_mask = Mask::new(image.width, image.height);
    for y in 0..lh {
        let gy = (win.top + y as i64) as u32;
        for x in 0..lw {
            if refined_local[y * lw + x] {
                out_mask.set((win.left + x as i64) as u32, gy, true);
            }
        }
    }
    let out_bbox = out_mask.bbox()?;
    Some((out_bbox, out_mask))
}

/// 以形態學開運算定位核心本體，移除伸出核心之外的細長低面積殘尾（例如背景格線被捲進遮罩）。
fn prune_spurs(local: &mut [bool], lw: usize, lh: usize, min_dim: usize) {
    let local_count = local.iter().filter(|&&b| b).count();
    let r_open = ((min_dim as f64 * 0.035).round() as usize).clamp(3, 14);
    let core = dilate(&erode(local, lw, lh, r_open), lw, lh, r_open);
    let core_count = core.iter().filter(|&&b| b).count();
    if core_count * 100 < local_count * 62 {
        return;
    }

    let Some((cx0, cy0, cx1, cy1)) = mask_bounds(&core, lw, lh) else {
        return;
    };
    let keep_zone = dilate(&core, lw, lh, r_open + 4);
    let mut visited = vec![false; lw * lh];
    let mut queue = VecDeque::new();
    let max_spur_area = (local_count / 14).max(16);
    let ext_thresh = r_open * 2;

    for sy in 0..lh {
        for sx in 0..lw {
            let sidx = sy * lw + sx;
            if !local[sidx] || keep_zone[sidx] || visited[sidx] {
                continue;
            }
            visited[sidx] = true;
            queue.push_back((sx, sy));
            let mut coords = Vec::new();
            let (mut x0, mut y0, mut x1, mut y1) = (sx, sy, sx, sy);
            while let Some((cx, cy)) = queue.pop_front() {
                coords.push((cx, cy));
                x0 = x0.min(cx);
                y0 = y0.min(cy);
                x1 = x1.max(cx);
                y1 = y1.max(cy);
                for dy in -1i32..=1 {
                    let ny = cy as i32 + dy;
                    if ny < 0 || ny >= lh as i32 {
                        continue;
                    }
                    for dx in -1i32..=1 {
                        let nx = cx as i32 + dx;
                        if nx < 0 || nx >= lw as i32 {
                            continue;
                        }
                        let (nxu, nyu) = (nx as usize, ny as usize);
                        let nidx = nyu * lw + nxu;
                        if local[nidx] && !keep_zone[nidx] && !visited[nidx] {
                            visited[nidx] = true;
                            queue.push_back((nxu, nyu));
                        }
                    }
                }
            }
            let protrudes = x0 + ext_thresh < cx0
                || x1 > cx1 + ext_thresh
                || y0 + ext_thresh < cy0
                || y1 > cy1 + ext_thresh;
            if protrudes && coords.len() <= max_spur_area {
                for (px, py) in coords {
                    local[py * lw + px] = false;
                }
            }
        }
    }
}

/// 偵測清晰矩形／圓角帶框區塊並貼齊至 1px 真實外框（回傳 `None` 表示非矩形區塊）。
fn try_snap_framed_box(
    image: &RgbImage,
    win: BBox,
    local: &[bool],
    lw: usize,
    lh: usize,
) -> Option<Vec<bool>> {
    let total_local = local.iter().filter(|&&b| b).count();
    let (bx0, by0, bx1, by1) = mask_bounds(local, lw, lh)?;
    let bw = bx1 - bx0 + 1;
    let bh = by1 - by0 + 1;
    if bw < 32 || bh < 24 {
        return None;
    }

    // 用行列覆蓋率找到核心矩形支撐，天然忽略外溢柔光與單側細尾
    let mut row_counts = vec![0usize; lh];
    let mut col_counts = vec![0usize; lw];
    for y in by0..=by1 {
        let mut rc = 0usize;
        for x in bx0..=bx1 {
            if local[y * lw + x] {
                rc += 1;
                col_counts[x] += 1;
            }
        }
        row_counts[y] = rc;
    }
    let max_row = row_counts.iter().copied().max().unwrap_or(0).max(1);
    let max_col = col_counts.iter().copied().max().unwrap_or(0).max(1);

    let cy0 = (by0..=by1).find(|&y| row_counts[y] * 100 >= max_row * 62)?;
    let cy1 = (by0..=by1)
        .rev()
        .find(|&y| row_counts[y] * 100 >= max_row * 62)?;
    let cx0 = (bx0..=bx1).find(|&x| col_counts[x] * 100 >= max_col * 62)?;
    let cx1 = (bx0..=bx1)
        .rev()
        .find(|&x| col_counts[x] * 100 >= max_col * 62)?;
    if cx1 <= cx0 + 28 || cy1 <= cy0 + 20 {
        return None;
    }

    let cw = cx1 - cx0 + 1;
    let ch = cy1 - cy0 + 1;
    let margin_x = (cw / 8).max(4);
    let margin_y = (ch / 8).max(4);
    if cx0 + margin_x >= cx1.saturating_sub(margin_x)
        || cy0 + margin_y >= cy1.saturating_sub(margin_y)
    {
        return None;
    }

    let search_ry = (ch / 7).clamp(6, 36);
    let search_rx = (cw / 7).clamp(6, 36);

    let px_at = |x: usize, y: usize| -> [u8; 3] {
        let gx = (win.left + x as i64).clamp(0, image.width as i64 - 1) as u32;
        let gy = (win.top + y as i64).clamp(0, image.height as i64 - 1) as u32;
        image.pixel(gx, gy)
    };

    let horiz_line_stats = |y: usize, x_start: usize, x_end: usize| -> (f64, f64) {
        if y < 2 || y + 2 >= lh || x_end <= x_start {
            return (0.0, 0.0);
        }
        let mut hits = 0usize;
        let mut sum = 0.0f64;
        let total = x_end - x_start;
        for x in x_start..x_end {
            let d = color_distance(px_at(x, y - 1), px_at(x, y + 1));
            if d >= 15.0 {
                hits += 1;
            }
            sum += d;
        }
        (hits as f64 / total as f64, sum / total as f64)
    };

    let vert_line_stats = |x: usize, y_start: usize, y_end: usize| -> (f64, f64) {
        if x < 2 || x + 2 >= lw || y_end <= y_start {
            return (0.0, 0.0);
        }
        let mut hits = 0usize;
        let mut sum = 0.0f64;
        let total = y_end - y_start;
        for y in y_start..y_end {
            let d = color_distance(px_at(x - 1, y), px_at(x + 1, y));
            if d >= 15.0 {
                hits += 1;
            }
            sum += d;
        }
        (hits as f64 / total as f64, sum / total as f64)
    };

    let x_span_l = cx0 + margin_x;
    let x_span_r = cx1 - margin_x;
    let y_span_t = cy0 + margin_y;
    let y_span_b = cy1 - margin_y;

    let snap_horiz = |center: usize, outward_step: i32| -> Option<(usize, f64)> {
        let lo = center.saturating_sub(search_ry).max(2);
        let hi = (center + search_ry).min(lh.saturating_sub(3));
        let mut best_y = None;
        let mut best_score = 0.0f64;
        let mut best_cov = 0.0f64;
        for y in lo..=hi {
            let (cov, mean) = horiz_line_stats(y, x_span_l, x_span_r);
            if cov >= 0.72 {
                let score = cov * mean;
                if score > best_score {
                    best_score = score;
                    best_y = Some(y);
                    best_cov = cov;
                }
            }
        }
        let mut edge = best_y?;
        // 往外側推進至最後一條「仍偏向框線色、尚未踏入外底色」的像素，精準停在 1px 真實外緣
        for _ in 0..8 {
            let next_i = edge as i32 + outward_step;
            let in_i = edge as i32 - outward_step * 2;
            let out_i = next_i + outward_step * 4;
            if next_i < 2
                || next_i >= lh as i32 - 2
                || in_i < 0
                || in_i >= lh as i32
                || out_i < 0
                || out_i >= lh as i32
            {
                break;
            }
            let next = next_i as usize;
            let (cov, _) = horiz_line_stats(next, x_span_l, x_span_r);
            let mut closer_to_in = 0usize;
            let total = (x_span_r - x_span_l).max(1);
            for x in x_span_l..x_span_r {
                let p = px_at(x, next);
                let pin = px_at(x, in_i as usize);
                let pout = px_at(x, out_i as usize);
                if color_distance(p, pin) < color_distance(p, pout) {
                    closer_to_in += 1;
                }
            }
            if cov >= 0.55 && closer_to_in * 100 >= total * 60 {
                edge = next;
            } else {
                break;
            }
        }
        Some((edge, best_cov))
    };

    let snap_vert = |center: usize, outward_step: i32| -> Option<(usize, f64)> {
        let lo = center.saturating_sub(search_rx).max(2);
        let hi = (center + search_rx).min(lw.saturating_sub(3));
        let mut best_x = None;
        let mut best_score = 0.0f64;
        let mut best_cov = 0.0f64;
        for x in lo..=hi {
            let (cov, mean) = vert_line_stats(x, y_span_t, y_span_b);
            if cov >= 0.72 {
                let score = cov * mean;
                if score > best_score {
                    best_score = score;
                    best_x = Some(x);
                    best_cov = cov;
                }
            }
        }
        let mut edge = best_x?;
        for _ in 0..8 {
            let next_i = edge as i32 + outward_step;
            let in_i = edge as i32 - outward_step * 2;
            let out_i = next_i + outward_step * 4;
            if next_i < 2
                || next_i >= lw as i32 - 2
                || in_i < 0
                || in_i >= lw as i32
                || out_i < 0
                || out_i >= lw as i32
            {
                break;
            }
            let next = next_i as usize;
            let (cov, _) = vert_line_stats(next, y_span_t, y_span_b);
            let mut closer_to_in = 0usize;
            let total = (y_span_b - y_span_t).max(1);
            for y in y_span_t..y_span_b {
                let p = px_at(next, y);
                let pin = px_at(in_i as usize, y);
                let pout = px_at(out_i as usize, y);
                if color_distance(p, pin) < color_distance(p, pout) {
                    closer_to_in += 1;
                }
            }
            if cov >= 0.55 && closer_to_in * 100 >= total * 60 {
                edge = next;
            } else {
                break;
            }
        }
        Some((edge, best_cov))
    };

    let (y_top, t_cov) = snap_horiz(cy0, -1)?;
    let (y_bot, b_cov) = snap_horiz(cy1, 1)?;
    let (x_left, l_cov) = snap_vert(cx0, -1)?;
    let (x_right, r_cov) = snap_vert(cx1, 1)?;

    if t_cov < 0.72
        || b_cov < 0.72
        || l_cov < 0.72
        || r_cov < 0.72
        || x_right <= x_left + 20
        || y_bot <= y_top + 16
    {
        return None;
    }

    // 確認此矩形確實與 SAM 遮罩高度吻合（排除文氏環等中空形狀或不規則插畫）
    let box_w = x_right - x_left + 1;
    let box_h = y_bot - y_top + 1;
    let box_area = box_w * box_h;
    let mut inside_true = 0usize;
    for y in y_top..=y_bot {
        for x in x_left..=x_right {
            if local[y * lw + x] {
                inside_true += 1;
            }
        }
    }
    if (inside_true as f64 / box_area as f64) < 0.78
        || (inside_true as f64 / total_local.max(1) as f64) < 0.76
    {
        return None;
    }

    // 填實整個精準矩形（修補 SAM 凹洞、清空外溢光暈），再精細雕刻四個圓角外部像素
    let mut out = vec![false; lw * lh];
    for y in y_top..=y_bot {
        for x in x_left..=x_right {
            out[y * lw + x] = true;
        }
    }

    let rc = (box_w.min(box_h) / 4).clamp(4, 36);
    let corners = [
        (x_left, y_top, 1i32, 1i32),
        (x_right, y_top, -1, 1),
        (x_left, y_bot, 1, -1),
        (x_right, y_bot, -1, -1),
    ];
    for (cx, cy, sx_dir, sy_dir) in corners {
        // 取樣該角外側 3..8px 的真實背景色
        let mut bg_sum = [0u64; 3];
        let mut bg_cnt = 0u64;
        for step in 3i32..=8 {
            for &(ox, oy) in &[
                (cx as i32 - sx_dir * step, cy as i32),
                (cx as i32, cy as i32 - sy_dir * step),
                (cx as i32 - sx_dir * step, cy as i32 - sy_dir * step),
            ] {
                if ox >= 0 && oy >= 0 && (ox as usize) < lw && (oy as usize) < lh {
                    let p = px_at(ox as usize, oy as usize);
                    bg_sum[0] += p[0] as u64;
                    bg_sum[1] += p[1] as u64;
                    bg_sum[2] += p[2] as u64;
                    bg_cnt += 1;
                }
            }
        }
        let Some(r_avg) = bg_sum[0].checked_div(bg_cnt) else {
            continue;
        };
        let corner_bg = [
            r_avg as u8,
            bg_sum[1].checked_div(bg_cnt).unwrap_or(0) as u8,
            bg_sum[2].checked_div(bg_cnt).unwrap_or(0) as u8,
        ];

        // 若角落頂點本身已遠離背景色，表示是直角框，不必雕圓角
        if color_distance(px_at(cx, cy), corner_bg) > 28.0 {
            continue;
        }

        let mut visited = vec![false; rc * rc];
        let mut queue = VecDeque::new();
        visited[0] = true;
        queue.push_back((0usize, 0usize));
        while let Some((dx, dy)) = queue.pop_front() {
            let px_x = (cx as i32 + sx_dir * dx as i32) as usize;
            let px_y = (cy as i32 + sy_dir * dy as i32) as usize;
            if px_x < x_left || px_x > x_right || px_y < y_top || px_y > y_bot {
                continue;
            }
            let p = px_at(px_x, px_y);
            if color_distance(p, corner_bg) > 28.0 {
                continue;
            }
            // 不跨過強梯度邊框線
            let g_x = if px_x > 0 && px_x + 1 < lw {
                color_distance(px_at(px_x - 1, px_y), px_at(px_x + 1, px_y))
            } else {
                0.0
            };
            let g_y = if px_y > 0 && px_y + 1 < lh {
                color_distance(px_at(px_x, px_y - 1), px_at(px_x, px_y + 1))
            } else {
                0.0
            };
            if g_x.max(g_y) >= 26.0 && (dx + dy) > 1 {
                continue;
            }
            out[px_y * lw + px_x] = false;
            for &(ddx, ddy) in &[(-1i32, 0), (1, 0), (0, -1), (0, 1)] {
                let nx = dx as i32 + ddx;
                let ny = dy as i32 + ddy;
                if nx >= 0 && ny >= 0 && (nx as usize) < rc && (ny as usize) < rc {
                    let (nxu, nyu) = (nx as usize, ny as usize);
                    if !visited[nyu * rc + nxu] {
                        visited[nyu * rc + nxu] = true;
                        queue.push_back((nxu, nyu));
                    }
                }
            }
        }
    }

    Some(out)
}

/// 弧形／不規則物件的窄帶全解析度邊緣導引精修（多源桶排 Dijkstra）：
/// 在 `±band_r` 的不確定帶內，讓背景波前輕鬆吞掉低梯度柔光並停在 1px 強梯度物體輪廓上。
fn refine_organic_boundary(
    image: &RgbImage,
    win: BBox,
    local: &[bool],
    lw: usize,
    lh: usize,
) -> Vec<bool> {
    let n = lw * lh;
    let local_count = local.iter().filter(|&&b| b).count();
    let min_dim = mask_bounds(local, lw, lh)
        .map(|(x0, y0, x1, y1)| (x1 - x0 + 1).min(y1 - y0 + 1))
        .unwrap_or(lw.min(lh));
    let mut band_r = ((image.width as f64 * 0.004).round() as usize)
        .max((min_dim as f64 * 0.09).round() as usize)
        .clamp(6, 18);
    let mut fg_seeds = erode(local, lw, lh, band_r);
    if fg_seeds.iter().filter(|&&b| b).count() * 100 < local_count * 40 {
        band_r = (band_r / 2).max(3);
        fg_seeds = erode(local, lw, lh, band_r);
        if fg_seeds.iter().filter(|&&b| b).count() < 16 {
            return local.to_vec();
        }
    }

    let bg_dilate_r = (band_r / 2).max(2);
    let outer_zone = dilate(local, lw, lh, bg_dilate_r);
    let bg_outer: Vec<bool> = outer_zone.iter().map(|&b| !b).collect();

    // 預先讀出局部 RGB 與 Sobel/中心梯度
    let mut rgb = Vec::with_capacity(n);
    for y in 0..lh {
        let gy = (win.top + y as i64).clamp(0, image.height as i64 - 1) as u32;
        for x in 0..lw {
            let gx = (win.left + x as i64).clamp(0, image.width as i64 - 1) as u32;
            rgb.push(image.pixel(gx, gy));
        }
    }
    let mut grad = vec![0.0f64; n];
    for y in 1..lh.saturating_sub(1) {
        for x in 1..lw.saturating_sub(1) {
            let idx = y * lw + x;
            let gx = color_distance(rgb[idx - 1], rgb[idx + 1]);
            let gy = color_distance(rgb[idx - lw], rgb[idx + lw]);
            grad[idx] = (gx * gx + gy * gy).sqrt() * 0.5;
        }
    }

    // 建立 4×4 局部外圍背景色網格（取樣遮罩外圍 14px 內的 bg_outer 像素）
    type BucketMap = HashMap<(u8, u8, u8), (usize, [u64; 3])>;
    let near_outer = dilate(local, lw, lh, 14);
    let mut tile_buckets: [BucketMap; 16] = std::array::from_fn(|_| HashMap::new());
    let mut global_buckets: BucketMap = HashMap::new();
    for y in 0..lh {
        let ty = (y * 4 / lh.max(1)).min(3);
        for x in 0..lw {
            let idx = y * lw + x;
            if !bg_outer[idx] || !near_outer[idx] {
                continue;
            }
            let tx = (x * 4 / lw.max(1)).min(3);
            let p = rgb[idx];
            let key = (p[0] / 12, p[1] / 12, p[2] / 12);
            for map in [&mut tile_buckets[ty * 4 + tx], &mut global_buckets] {
                let e = map.entry(key).or_insert((0, [0; 3]));
                e.0 += 1;
                e.1[0] += p[0] as u64;
                e.1[1] += p[1] as u64;
                e.1[2] += p[2] as u64;
            }
        }
    }
    let mode_of = |map: &HashMap<(u8, u8, u8), (usize, [u64; 3])>| -> Option<[u8; 3]> {
        let &(cnt, sum) = map.values().max_by_key(|(c, _)| *c)?;
        if cnt < 4 {
            return None;
        }
        let d = cnt as u64;
        Some([(sum[0] / d) as u8, (sum[1] / d) as u8, (sum[2] / d) as u8])
    };
    let global_bg = mode_of(&global_buckets).unwrap_or([0, 0, 0]);
    let tile_bg: [[u8; 3]; 16] =
        std::array::from_fn(|i| mode_of(&tile_buckets[i]).unwrap_or(global_bg));

    // 從 bg_outer 向內找出「與局部底色極接近且低梯度」的連通外緣柔光／底色溢入區，作為弱背景種子
    let mut soft_bg = vec![false; n];
    let mut halo_q = VecDeque::new();
    for (i, &is_outer) in bg_outer.iter().enumerate() {
        if is_outer {
            halo_q.push_back(i);
        }
    }
    while let Some(idx) = halo_q.pop_front() {
        let (x, y) = (idx % lw, idx / lw);
        for &(dx, dy) in &[(-1i32, 0), (1, 0), (0, -1), (0, 1)] {
            let nx = x as i32 + dx;
            let ny = y as i32 + dy;
            if nx < 0 || ny < 0 || nx >= lw as i32 || ny >= lh as i32 {
                continue;
            }
            let nidx = ny as usize * lw + nx as usize;
            if bg_outer[nidx] || fg_seeds[nidx] || soft_bg[nidx] {
                continue;
            }
            let tx = (nx as usize * 4 / lw.max(1)).min(3);
            let ty = (ny as usize * 4 / lh.max(1)).min(3);
            if color_distance(rgb[nidx], tile_bg[ty * 4 + tx]) <= 28.0 && grad[nidx] < 12.0 {
                soft_bg[nidx] = true;
                halo_q.push_back(nidx);
            }
        }
    }

    // 多源桶排 Dijkstra（只展開未確定帶）：0 = BG, 1 = FG, 255 = 未定
    const MAX_COST: usize = 2048;
    let mut dist = vec![u16::MAX; n];
    let mut label = vec![255u8; n];
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); MAX_COST + 1];

    // 只把「緊鄰未定帶」的種子放入佇列，避免掃描整個核心內部
    let is_border_of_band = |idx: usize| -> bool {
        let (x, y) = (idx % lw, idx / lw);
        for &(dx, dy) in &[(-1i32, 0), (1, 0), (0, -1), (0, 1)] {
            let nx = x as i32 + dx;
            let ny = y as i32 + dy;
            if nx >= 0 && ny >= 0 && nx < lw as i32 && ny < lh as i32 {
                let nidx = ny as usize * lw + nx as usize;
                if !fg_seeds[nidx] && !bg_outer[nidx] {
                    return true;
                }
            }
        }
        false
    };

    for i in 0..n {
        if fg_seeds[i] {
            dist[i] = 0;
            label[i] = 1;
            if is_border_of_band(i) {
                buckets[0].push(i);
            }
        } else if bg_outer[i] {
            dist[i] = 0;
            label[i] = 0;
            if is_border_of_band(i) {
                buckets[0].push(i);
            }
        } else if soft_bg[i] {
            dist[i] = 8;
            label[i] = 0;
            buckets[8].push(i);
        }
    }

    for cur_cost in 0..=MAX_COST {
        while let Some(idx) = buckets[cur_cost].pop() {
            if cur_cost as u16 > dist[idx] {
                continue;
            }
            let cur_lbl = label[idx];
            let p = rgb[idx];
            let (x, y) = (idx % lw, idx / lw);
            for &(dx, dy) in &[(-1i32, 0), (1, 0), (0, -1), (0, 1)] {
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx < 0 || ny < 0 || nx >= lw as i32 || ny >= lh as i32 {
                    continue;
                }
                let nidx = ny as usize * lw + nx as usize;
                if fg_seeds[nidx] || bg_outer[nidx] {
                    continue;
                }
                let step_cost =
                    1 + (0.45 * color_distance(p, rgb[nidx]) + 0.85 * grad[nidx]).round() as usize;
                let next_cost = (cur_cost + step_cost).min(MAX_COST);
                if (next_cost as u16) < dist[nidx] {
                    dist[nidx] = next_cost as u16;
                    label[nidx] = cur_lbl;
                    buckets[next_cost].push(nidx);
                }
            }
        }
    }

    let mut out: Vec<bool> = (0..n)
        .map(|i| match label[i] {
            1 => true,
            0 => false,
            _ => local[i],
        })
        .collect();

    // 單次 3×3 多數決平滑 1px 階梯毛邊（只在未定窄帶執行）
    let snapshot = out.clone();
    for y in 1..lh.saturating_sub(1) {
        for x in 1..lw.saturating_sub(1) {
            let idx = y * lw + x;
            if fg_seeds[idx] || bg_outer[idx] {
                continue;
            }
            let mut cnt = 0usize;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if snapshot[(y as i32 + dy) as usize * lw + (x as i32 + dx) as usize] {
                        cnt += 1;
                    }
                }
            }
            out[idx] = cnt >= 5;
        }
    }

    // 填補極小的內部針孔（<= 48px）
    fill_small_pinholes(&mut out, lw, lh, 48);
    out
}

fn fill_small_pinholes(mask: &mut [bool], lw: usize, lh: usize, max_hole: usize) {
    let mut visited = vec![false; lw * lh];
    let mut queue = VecDeque::new();
    for sy in 0..lh {
        for sx in 0..lw {
            let sidx = sy * lw + sx;
            if mask[sidx] || visited[sidx] {
                continue;
            }
            visited[sidx] = true;
            queue.push_back((sx, sy));
            let mut coords = Vec::new();
            let mut touches_edge = false;
            while let Some((cx, cy)) = queue.pop_front() {
                if cx == 0 || cy == 0 || cx + 1 == lw || cy + 1 == lh {
                    touches_edge = true;
                }
                coords.push((cx, cy));
                for &(dx, dy) in &[(-1i32, 0), (1, 0), (0, -1), (0, 1)] {
                    let nx = cx as i32 + dx;
                    let ny = cy as i32 + dy;
                    if nx >= 0 && ny >= 0 && (nx as usize) < lw && (ny as usize) < lh {
                        let (nxu, nyu) = (nx as usize, ny as usize);
                        let nidx = nyu * lw + nxu;
                        if !mask[nidx] && !visited[nidx] {
                            visited[nidx] = true;
                            queue.push_back((nxu, nyu));
                        }
                    }
                }
            }
            if !touches_edge && coords.len() <= max_hole {
                for (px, py) in coords {
                    mask[py * lw + px] = true;
                }
            }
        }
    }
}

fn mask_bounds(mask: &[bool], lw: usize, lh: usize) -> Option<(usize, usize, usize, usize)> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
    let mut any = false;
    for y in 0..lh {
        for x in 0..lw {
            if mask[y * lw + x] {
                any = true;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    any.then_some((x0, y0, x1, y1))
}

fn dilate(src: &[bool], w: usize, h: usize, radius: usize) -> Vec<bool> {
    sweep(src, w, h, radius, true)
}

fn erode(src: &[bool], w: usize, h: usize, radius: usize) -> Vec<bool> {
    sweep(src, w, h, radius, false)
}

fn sweep(src: &[bool], w: usize, h: usize, radius: usize, grow: bool) -> Vec<bool> {
    let pass = |input: &[bool], horizontal: bool| -> Vec<bool> {
        let (outer, inner) = if horizontal { (h, w) } else { (w, h) };
        let mut out = vec![!grow; input.len()];
        for o in 0..outer {
            for i in 0..inner {
                let lo = i.saturating_sub(radius);
                let hi = (i + radius).min(inner - 1);
                let idx = |k: usize| if horizontal { o * w + k } else { k * w + o };
                out[idx(i)] = if grow {
                    (lo..=hi).any(|k| input[idx(k)])
                } else {
                    (lo..=hi).all(|k| input[idx(k)])
                };
            }
        }
        out
    };
    let h_pass = pass(src, true);
    pass(&h_pass, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dark_canvas(w: u32, h: u32) -> RgbImage {
        let mut img = RgbImage {
            width: w,
            height: h,
            data: vec![0; (w * h * 3) as usize],
        };
        for y in 0..h {
            for x in 0..w {
                img.set_pixel(x, y, [18, 26, 34]);
            }
        }
        img
    }

    #[test]
    fn framed_box_with_glow_and_dent_snaps_to_exact_rectangle() {
        let mut img = dark_canvas(400, 260);
        // 精準金屬帶框區塊 [60..340, 60..200]
        for y in 60..200u32 {
            for x in 60..340u32 {
                let on_rim = !(65..335).contains(&x) || !(65..195).contains(&y);
                let color = if on_rim {
                    [175, 110, 105]
                } else {
                    [74, 48, 52]
                };
                img.set_pixel(x, y, color);
            }
        }
        // 上緣外溢柔和粉紅光暈（模擬 SAM 捲入的柔光）
        for y in 36..60u32 {
            let t = (y - 36) as f64 / 24.0;
            for x in 80..260u32 {
                let r = (18.0 + 48.0 * t) as u8;
                let g = (26.0 + 28.0 * t) as u8;
                let b = (34.0 + 24.0 * t) as u8;
                img.set_pixel(x, y, [r, g, b]);
            }
        }

        // 粗糙 SAM 遮罩：上方多捲進 22px 粉紅光暈，右側中段凹咬掉一塊
        let mut coarse = Mask::new(400, 260);
        for y in 60..200u32 {
            for x in 60..340u32 {
                if x >= 315 && (120..160).contains(&y) {
                    continue;
                }
                coarse.set(x, y, true);
            }
        }
        for y in 38..60u32 {
            for x in 85..250u32 {
                coarse.set(x, y, true);
            }
        }

        let bbox = coarse.bbox().unwrap();
        let (refined_bbox, refined_mask) =
            refine_object_mask(&img, &coarse, bbox).expect("應成功精修矩形帶框區塊");

        assert!(
            (refined_bbox.top - 60).abs() <= 2,
            "上緣應貼齊金屬框 y=60，實際 {}",
            refined_bbox.top
        );
        assert!(
            (refined_bbox.bottom - 200).abs() <= 2,
            "下緣應貼齊金屬框 y=200，實際 {}",
            refined_bbox.bottom
        );
        assert!(
            (refined_bbox.left - 60).abs() <= 2 && (refined_bbox.right - 340).abs() <= 2,
            "左右緣應貼齊 [60, 340]，實際 [{}, {}]",
            refined_bbox.left,
            refined_bbox.right
        );
        // 上方光暈應完全清除，右側凹洞應完全補實
        assert!(!refined_mask.get(150, 48), "上方外溢光暈應被清除");
        assert!(refined_mask.get(325, 140), "右側凹洞應被補實");
    }

    #[test]
    fn blurry_circle_mask_snaps_to_sharp_circle_edge() {
        let mut img = dark_canvas(240, 240);
        let (cx, cy, r_true) = (120.0f64, 120.0f64, 56.0f64);
        for y in 0..240u32 {
            for x in 0..240u32 {
                let d = ((x as f64 - cx).powi(2) + (y as f64 - cy).powi(2)).sqrt();
                if d <= r_true {
                    img.set_pixel(x, y, [210, 175, 95]);
                } else if d <= r_true + 12.0 {
                    let t = 1.0 - (d - r_true) / 12.0;
                    img.set_pixel(
                        x,
                        y,
                        [
                            (18.0 + 18.0 * t) as u8,
                            (26.0 + 14.0 * t) as u8,
                            (34.0 + 8.0 * t) as u8,
                        ],
                    );
                }
            }
        }
        // SAM 粗糙遮罩比真實圓多腫出 10px
        let mut coarse = Mask::new(240, 240);
        for y in 0..240u32 {
            for x in 0..240u32 {
                let d = ((x as f64 - cx).powi(2) + (y as f64 - cy).powi(2)).sqrt();
                if d <= r_true + 10.0 {
                    coarse.set(x, y, true);
                }
            }
        }

        let bbox = coarse.bbox().unwrap();
        let (_, refined) = refine_object_mask(&img, &coarse, bbox).expect("應成功精修圓形邊界");
        let true_area = std::f64::consts::PI * r_true * r_true;
        let refined_area = refined.count() as f64;
        let err_ratio = (refined_area - true_area).abs() / true_area;
        assert!(
            err_ratio < 0.06,
            "精修後圓面積應貼近真實圓（誤差 < 6%），實際 refined={refined_area}, true={true_area:.0}, err={err_ratio:.3}"
        );
    }
}
