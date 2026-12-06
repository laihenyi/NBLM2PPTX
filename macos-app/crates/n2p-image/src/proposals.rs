//! 前景顯著性候選框產生器：在暗色漸層、藍圖格線或微紋理背景上快速定位獨立物件，
//! 供 MobileSAM 以 Bounding-Box Prompt 精準分割，避免單點格點漏切或把相鄰物件併成一塊。

use std::collections::VecDeque;

use n2p_core::{BBox, RgbImage};

use crate::mask::Mask;
use crate::textmask::color_distance;

/// 從（已擦字的）投影片影像產生前景物件候選框（原圖座標）。
///
/// 流程：
/// 1. 降採樣至寬度 `<= 384` px 加速運算；
/// 2. 以 `8×6` 格網眾數＋3×3 中值平滑估計平滑漸層底色；
/// 3. 結合與局部底色的色差、彩度增量與 Sobel 邊緣強度建立顯著性遮罩（忽略 `exclude` 區）；
/// 4. 去雜點與形態學修整後取連通區塊，對過寬／過大區塊依投影波谷自動切分（拆開並列柱體／拱門）。
pub fn propose_foreground_boxes(image: &RgbImage, exclude: Option<&Mask>) -> Vec<BBox> {
    let (w, h) = (image.width as usize, image.height as usize);
    if w < 32 || h < 32 {
        return Vec::new();
    }

    let dw = w.min(384);
    let dh = ((h as f64 * dw as f64 / w as f64).round() as usize).max(1);
    let sx = w as f64 / dw as f64;
    let sy = h as f64 / dh as f64;

    // 1. 區域平均降採樣（同步過濾高頻 1px 藍圖細線雜訊）
    let mut small = vec![[0u8; 3]; dw * dh];
    let mut small_excl = vec![false; dw * dh];
    for y in 0..dh {
        let oy0 = ((y as f64 * sy).floor() as usize).min(h - 1);
        let oy1 = (((y + 1) as f64 * sy).ceil() as usize).clamp(oy0 + 1, h);
        let step_y = ((oy1 - oy0) / 3).max(1);
        for x in 0..dw {
            let ox0 = ((x as f64 * sx).floor() as usize).min(w - 1);
            let ox1 = (((x + 1) as f64 * sx).ceil() as usize).clamp(ox0 + 1, w);
            let step_x = ((ox1 - ox0) / 3).max(1);
            let mut sum = [0u64; 3];
            let mut cnt = 0u64;
            let mut excl_cnt = 0u64;
            let mut oy = oy0;
            while oy < oy1 {
                let mut ox = ox0;
                while ox < ox1 {
                    let p = image.pixel(ox as u32, oy as u32);
                    sum[0] += p[0] as u64;
                    sum[1] += p[1] as u64;
                    sum[2] += p[2] as u64;
                    cnt += 1;
                    if let Some(mask) = exclude
                        && (ox as u32) < mask.width
                        && (oy as u32) < mask.height
                        && mask.get(ox as u32, oy as u32)
                    {
                        excl_cnt += 1;
                    }
                    ox += step_x;
                }
                oy += step_y;
            }
            let idx = y * dw + x;
            let denom = cnt.max(1);
            small[idx] = [
                (sum[0] / denom) as u8,
                (sum[1] / denom) as u8,
                (sum[2] / denom) as u8,
            ];
            small_excl[idx] = excl_cnt * 2 > denom;
        }
    }

    // 先計算低解析度亮度與 Sobel 梯度，同時供背景錨定與顯著性計算使用
    let luma: Vec<f64> = small
        .iter()
        .map(|p| 0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64)
        .collect();
    let mut grad = vec![0.0f64; dw * dh];
    for y in 1..dh.saturating_sub(1) {
        for x in 1..dw.saturating_sub(1) {
            let gx_val = -luma[(y - 1) * dw + (x - 1)] + luma[(y - 1) * dw + (x + 1)]
                - 2.0 * luma[y * dw + (x - 1)]
                + 2.0 * luma[y * dw + (x + 1)]
                - luma[(y + 1) * dw + (x - 1)]
                + luma[(y + 1) * dw + (x + 1)];
            let gy_val = -luma[(y - 1) * dw + (x - 1)]
                - 2.0 * luma[(y - 1) * dw + x]
                - luma[(y - 1) * dw + (x + 1)]
                + luma[(y + 1) * dw + (x - 1)]
                + 2.0 * luma[(y + 1) * dw + x]
                + luma[(y + 1) * dw + (x + 1)];
            grad[y * dw + x] = (gx_val * gx_val + gy_val * gy_val).sqrt() / 4.0;
        }
    }

    // 2. 先從外緣＋低梯度像素估計全域畫布主色，再於 8×6 網格中僅採樣「靠近主色且低梯度」的像素，
    //    既能貼合暗角／線性漸層，也絕不會被大片亮色插畫／柱體綁架成背景。
    let mut bins = vec![0u32; 16 * 16 * 16];
    let mut bin_sums = vec![[0u64; 3]; 16 * 16 * 16];
    let mut best_global_key = 0usize;
    let mut best_global_cnt = 0u32;
    let border_x = (dw / 10).max(2);
    let border_y = (dh / 10).max(2);
    for y in 0..dh {
        for x in 0..dw {
            let idx = y * dw + x;
            if small_excl[idx] || grad[idx] > 10.0 {
                continue;
            }
            let on_border =
                x < border_x || x + border_x >= dw || y < border_y || y + border_y >= dh;
            let weight = if on_border { 3u32 } else { 1u32 };
            let p = small[idx];
            let key =
                ((p[0] as usize >> 4) << 8) | ((p[1] as usize >> 4) << 4) | (p[2] as usize >> 4);
            bins[key] += weight;
            bin_sums[key][0] += p[0] as u64 * weight as u64;
            bin_sums[key][1] += p[1] as u64 * weight as u64;
            bin_sums[key][2] += p[2] as u64 * weight as u64;
            if bins[key] > best_global_cnt {
                best_global_cnt = bins[key];
                best_global_key = key;
            }
        }
    }
    let global_bg = if best_global_cnt > 0 {
        let n = best_global_cnt as u64;
        [
            (bin_sums[best_global_key][0] / n) as u8,
            (bin_sums[best_global_key][1] / n) as u8,
            (bin_sums[best_global_key][2] / n) as u8,
        ]
    } else {
        small[0]
    };

    const GX: usize = 8;
    const GY: usize = 6;
    let mut grid: [Option<[u8; 3]>; GX * GY] = [None; GX * GY];

    for gy in 0..GY {
        let y0 = gy * dh / GY;
        let y1 = ((gy + 1) * dh / GY).max(y0 + 1).min(dh);
        for gx in 0..GX {
            let x0 = gx * dw / GX;
            let x1 = ((gx + 1) * dw / GX).max(x0 + 1).min(dw);
            let cell_pixels = (x1 - x0) * (y1 - y0);
            let mut sum = [0u64; 3];
            let mut cnt = 0usize;
            for y in y0..y1 {
                for x in x0..x1 {
                    let idx = y * dw + x;
                    if small_excl[idx] || grad[idx] > 12.0 {
                        continue;
                    }
                    let p = small[idx];
                    if color_distance(p, global_bg) <= 48.0 {
                        sum[0] += p[0] as u64;
                        sum[1] += p[1] as u64;
                        sum[2] += p[2] as u64;
                        cnt += 1;
                    }
                }
            }
            if cnt * 10 >= cell_pixels {
                let n = cnt as u64;
                grid[gy * GX + gx] =
                    Some([(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]);
            }
        }
    }

    // 把被大型物件佔滿而留空的格子從鄰近有效畫布格平滑擴散補齊
    for _ in 0..6 {
        let prev = grid;
        let mut any_none = false;
        for gy in 0..GY {
            for gx in 0..GX {
                if prev[gy * GX + gx].is_some() {
                    continue;
                }
                any_none = true;
                let mut sum = [0u64; 3];
                let mut cnt = 0u64;
                for dy in -1i32..=1 {
                    let ny = gy as i32 + dy;
                    if ny < 0 || ny >= GY as i32 {
                        continue;
                    }
                    for dx in -1i32..=1 {
                        let nx = gx as i32 + dx;
                        if nx < 0 || nx >= GX as i32 {
                            continue;
                        }
                        if let Some(c) = prev[ny as usize * GX + nx as usize] {
                            sum[0] += c[0] as u64;
                            sum[1] += c[1] as u64;
                            sum[2] += c[2] as u64;
                            cnt += 1;
                        }
                    }
                }
                if let Some(r) = sum[0].checked_div(cnt) {
                    grid[gy * GX + gx] = Some([
                        r as u8,
                        sum[1].checked_div(cnt).unwrap_or(0) as u8,
                        sum[2].checked_div(cnt).unwrap_or(0) as u8,
                    ]);
                }
            }
        }
        if !any_none {
            break;
        }
    }
    let smooth_grid: [[u8; 3]; GX * GY] = std::array::from_fn(|i| grid[i].unwrap_or(global_bg));

    let bg_at = |x: usize, y: usize| -> [u8; 3] {
        let fx = ((x as f64 + 0.5) / dw as f64 * GX as f64 - 0.5).clamp(0.0, (GX - 1) as f64);
        let fy = ((y as f64 + 0.5) / dh as f64 * GY as f64 - 0.5).clamp(0.0, (GY - 1) as f64);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(GX - 1);
        let y1 = (y0 + 1).min(GY - 1);
        let wx = fx - x0 as f64;
        let wy = fy - y0 as f64;
        let c00 = smooth_grid[y0 * GX + x0];
        let c10 = smooth_grid[y0 * GX + x1];
        let c01 = smooth_grid[y1 * GX + x0];
        let c11 = smooth_grid[y1 * GX + x1];
        let mut out = [0u8; 3];
        for ch in 0..3 {
            let top = c00[ch] as f64 * (1.0 - wx) + c10[ch] as f64 * wx;
            let bot = c01[ch] as f64 * (1.0 - wx) + c11[ch] as f64 * wx;
            out[ch] = (top * (1.0 - wy) + bot * wy).round().clamp(0.0, 255.0) as u8;
        }
        out
    };

    // 判斷整頁是否屬於「全幅實景／複雜攝影場景」（無大片均勻畫布底色，如木造房間／階梯實景）。
    let mut valid_px = 0usize;
    let mut canvas_px = 0usize;
    for i in 0..dw * dh {
        if small_excl[i] {
            continue;
        }
        valid_px += 1;
        if color_distance(small[i], global_bg) <= 42.0 && grad[i] <= 14.0 {
            canvas_px += 1;
        }
    }
    let canvas_frac = canvas_px as f64 / valid_px.max(1) as f64;
    let is_complex_photo_scene = canvas_frac < 0.35;

    // 3. 顯著性遮罩：一般簡報頁採色差／彩度／邊緣；全幅實景頁僅提議高彩度獨立焦點（例如紅燈籠），
    //    避免把木紋、樑柱與地板光影全切成候選框。
    let mut fg = vec![false; dw * dh];
    for y in 0..dh {
        for x in 0..dw {
            let idx = y * dw + x;
            if small_excl[idx] {
                continue;
            }
            let p = small[idx];
            let bg = bg_at(x, y);
            let dist = color_distance(p, bg);
            let p_chroma = p[0].max(p[1]).max(p[2]) as i32 - p[0].min(p[1]).min(p[2]) as i32;
            let bg_chroma = bg[0].max(bg[1]).max(bg[2]) as i32 - bg[0].min(bg[1]).min(bg[2]) as i32;
            let chroma_boost = (p_chroma - bg_chroma).max(0);
            fg[idx] = if is_complex_photo_scene {
                dist > 48.0 && chroma_boost > 36
            } else {
                dist > 26.0 || chroma_boost > 22 || grad[idx] > 38.0
            };
        }
    }

    // 4. 輕度去雜點（保留 >=4/9 鄰居，保住細環同時去孤點）＋膨脹 2 ＋侵蝕 1
    let despeckled = despeckle(&fg, dw, dh, 4);
    let cleaned = erode(&dilate(&despeckled, dw, dh, 2), dw, dh, 1);

    // 5. 連通元件萃取 + 波谷切分
    let page = (dw * dh) as f64;
    let min_area = (page * 0.0012).max(24.0) as usize;
    let max_area = (page * 0.65) as usize;

    let mut visited = vec![false; dw * dh];
    let mut small_boxes: Vec<(usize, usize, usize, usize, usize)> = Vec::new();
    let mut queue = VecDeque::new();

    for sy_i in 0..dh {
        for sx_i in 0..dw {
            let start = sy_i * dw + sx_i;
            if !cleaned[start] || visited[start] {
                continue;
            }
            visited[start] = true;
            queue.push_back((sx_i, sy_i));
            let mut pixels = Vec::new();
            let (mut min_x, mut min_y, mut max_x, mut max_y) = (sx_i, sy_i, sx_i, sy_i);
            while let Some((cx, cy)) = queue.pop_front() {
                pixels.push((cx, cy));
                min_x = min_x.min(cx);
                min_y = min_y.min(cy);
                max_x = max_x.max(cx);
                max_y = max_y.max(cy);
                for dy in -1i32..=1 {
                    let ny = cy as i32 + dy;
                    if ny < 0 || ny >= dh as i32 {
                        continue;
                    }
                    for dx in -1i32..=1 {
                        let nx = cx as i32 + dx;
                        if nx < 0 || nx >= dw as i32 {
                            continue;
                        }
                        let (nxu, nyu) = (nx as usize, ny as usize);
                        let nidx = nyu * dw + nxu;
                        if cleaned[nidx] && !visited[nidx] {
                            visited[nidx] = true;
                            queue.push_back((nxu, nyu));
                        }
                    }
                }
            }

            let area = pixels.len();
            if area < min_area || area > max_area {
                continue;
            }
            let bw = max_x - min_x + 1;
            let bh = max_y - min_y + 1;
            let thin_strip = (bw as f64 > dw as f64 * 0.80 && bh as f64 <= dh as f64 * 0.05)
                || (bh as f64 > dh as f64 * 0.80 && bw as f64 <= dw as f64 * 0.05);
            if thin_strip {
                continue;
            }

            split_component_valleys(
                &pixels,
                min_x,
                min_y,
                max_x,
                max_y,
                dw,
                dh,
                min_area,
                2,
                &mut small_boxes,
            );
        }
    }

    // 6. 映射回原圖座標並去重（最多 24 個候選框，避免推論過久）
    small_boxes.sort_by_key(|b| std::cmp::Reverse(b.4));
    let pad_x = (w as f64 * 0.012).round() as i64;
    let pad_y = (h as f64 * 0.012).round() as i64;
    let mut result: Vec<BBox> = Vec::new();
    let max_proposals = if is_complex_photo_scene { 6 } else { 24 };
    for (x0, y0, x1, y1, _) in small_boxes {
        let bbox = BBox::new(
            ((x0 as f64 * sx).floor() as i64 - pad_x).max(0),
            ((y0 as f64 * sy).floor() as i64 - pad_y).max(0),
            (((x1 + 1) as f64 * sx).ceil() as i64 + pad_x).min(w as i64),
            (((y1 + 1) as f64 * sy).ceil() as i64 + pad_y).min(h as i64),
        );
        if bbox.is_empty() {
            continue;
        }
        if !result.iter().any(|existing| existing.iou(&bbox) > 0.82) {
            result.push(bbox);
            if result.len() >= max_proposals {
                break;
            }
        }
    }
    result
}

/// 若連通塊偏寬或面積較大，透過平滑水平／垂直投影的深波谷把並列物件切開（如三座拱門、三根羅馬柱）。
#[allow(clippy::too_many_arguments)]
fn split_component_valleys(
    pixels: &[(usize, usize)],
    min_x: usize,
    min_y: usize,
    max_x: usize,
    max_y: usize,
    dw: usize,
    dh: usize,
    min_area: usize,
    depth: usize,
    out: &mut Vec<(usize, usize, usize, usize, usize)>,
) {
    let bw = max_x - min_x + 1;
    let bh = max_y - min_y + 1;
    let page = (dw * dh) as f64;
    let area = pixels.len();
    if area < min_area {
        return;
    }

    if depth > 0 && (bw as f64 > dw as f64 * 0.34 || area as f64 > page * 0.11) {
        let mut col_sum = vec![0.0f64; bw];
        for &(x, _) in pixels {
            col_sum[x - min_x] += 1.0;
        }
        if let Some(split_rel) = find_deepest_valley(&col_sum, 0.28) {
            let split_x = min_x + split_rel;
            let mut left_px = Vec::new();
            let mut right_px = Vec::new();
            for &pt in pixels {
                if pt.0 < split_x {
                    left_px.push(pt);
                } else if pt.0 > split_x {
                    right_px.push(pt);
                }
            }
            if left_px.len() >= min_area && right_px.len() >= min_area {
                let (lx0, ly0, lx1, ly1) = tight_bounds(&left_px);
                let (rx0, ry0, rx1, ry1) = tight_bounds(&right_px);
                split_component_valleys(
                    &left_px,
                    lx0,
                    ly0,
                    lx1,
                    ly1,
                    dw,
                    dh,
                    min_area,
                    depth - 1,
                    out,
                );
                split_component_valleys(
                    &right_px,
                    rx0,
                    ry0,
                    rx1,
                    ry1,
                    dw,
                    dh,
                    min_area,
                    depth - 1,
                    out,
                );
                return;
            }
        }
    }

    if depth > 0 && (bh as f64 > dh as f64 * 0.44 || area as f64 > page * 0.14) {
        let mut row_sum = vec![0.0f64; bh];
        for &(_, y) in pixels {
            row_sum[y - min_y] += 1.0;
        }
        if let Some(split_rel) = find_deepest_valley(&row_sum, 0.28) {
            let split_y = min_y + split_rel;
            let mut top_px = Vec::new();
            let mut bot_px = Vec::new();
            for &pt in pixels {
                if pt.1 < split_y {
                    top_px.push(pt);
                } else if pt.1 > split_y {
                    bot_px.push(pt);
                }
            }
            if top_px.len() >= min_area && bot_px.len() >= min_area {
                let (tx0, ty0, tx1, ty1) = tight_bounds(&top_px);
                let (bx0, by0, bx1, by1) = tight_bounds(&bot_px);
                split_component_valleys(
                    &top_px,
                    tx0,
                    ty0,
                    tx1,
                    ty1,
                    dw,
                    dh,
                    min_area,
                    depth - 1,
                    out,
                );
                split_component_valleys(
                    &bot_px,
                    bx0,
                    by0,
                    bx1,
                    by1,
                    dw,
                    dh,
                    min_area,
                    depth - 1,
                    out,
                );
                return;
            }
        }
    }

    out.push((min_x, min_y, max_x, max_y, area));
}

/// 在一維投影曲線中尋找內部最深波谷：距離兩端至少 18%，且谷值小於左右兩側峰值較小者的 `ratio`。
fn find_deepest_valley(profile: &[f64], ratio: f64) -> Option<usize> {
    let n = profile.len();
    if n < 16 {
        return None;
    }
    let mut smooth = vec![0.0f64; n];
    for (i, slot) in smooth.iter_mut().enumerate() {
        let mut acc = 0.0;
        let mut wsum = 0.0;
        for (d, w) in [(-2i32, 1.0), (-1, 2.0), (0, 3.0), (1, 2.0), (2, 1.0)] {
            let j = i as i32 + d;
            if j >= 0 && (j as usize) < n {
                acc += profile[j as usize] * w;
                wsum += w;
            }
        }
        *slot = acc / wsum;
    }

    let margin = ((n as f64 * 0.18).ceil() as usize).max(4);
    if margin * 2 >= n {
        return None;
    }

    let mut left_max = vec![0.0f64; n];
    let mut cur = 0.0f64;
    for i in 0..n {
        cur = cur.max(smooth[i]);
        left_max[i] = cur;
    }
    let mut right_max = vec![0.0f64; n];
    cur = 0.0;
    for i in (0..n).rev() {
        cur = cur.max(smooth[i]);
        right_max[i] = cur;
    }

    let mut best_score = f64::INFINITY;
    let mut best_run: Option<(usize, usize)> = None;
    let mut i = margin;
    while i < n - margin {
        let peak = left_max[i].min(right_max[i]);
        if peak < 6.0 {
            i += 1;
            continue;
        }
        let rel = smooth[i] / peak;
        if rel < ratio {
            // 若谷底是平坦低區，取整個谷底平臺的中點切開，不貼偏某一側。
            let mut end = i;
            let mut min_rel = rel;
            while end + 1 < n - margin {
                let p_next = left_max[end + 1].min(right_max[end + 1]);
                if p_next < 6.0 {
                    break;
                }
                let r_next = smooth[end + 1] / p_next;
                if (r_next - min_rel).abs() <= 0.03 {
                    min_rel = min_rel.min(r_next);
                    end += 1;
                } else {
                    break;
                }
            }
            if min_rel < best_score {
                best_score = min_rel;
                best_run = Some((i, end));
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
    best_run.map(|(s, e)| (s + e) / 2)
}

fn tight_bounds(pixels: &[(usize, usize)]) -> (usize, usize, usize, usize) {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
    for &(x, y) in pixels {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    (x0, y0, x1, y1)
}

fn despeckle(src: &[bool], w: usize, h: usize, min_neighbors: usize) -> Vec<bool> {
    let mut out = vec![false; src.len()];
    for y in 0..h {
        for x in 0..w {
            if !src[y * w + x] {
                continue;
            }
            let mut count = 0usize;
            for dy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for dx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    if src[dy * w + dx] {
                        count += 1;
                    }
                }
            }
            out[y * w + x] = count >= min_neighbors;
        }
    }
    out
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

    #[test]
    fn valley_splitter_separates_three_connected_pillars_on_shared_pedestal() {
        let mut img = RgbImage {
            width: 384,
            height: 216,
            data: vec![0; 384 * 216 * 3],
        };
        // 暗色漸層底
        for y in 0..216u32 {
            for x in 0..384u32 {
                let v = (18 + (x / 20)) as u8;
                img.set_pixel(x, y, [v, v + 6, v + 14]);
            }
        }
        // 三根高柱子 + 共用窄底座（連成單一連通元件）
        for &(x0, x1) in &[(40, 100), (160, 220), (280, 340)] {
            for y in 40..170u32 {
                for x in x0..x1 {
                    img.set_pixel(x, y, [215, 185, 110]);
                }
            }
        }
        for y in 164..176u32 {
            for x in 36..344u32 {
                img.set_pixel(x, y, [175, 145, 90]);
            }
        }

        let boxes = propose_foreground_boxes(&img, None);
        assert_eq!(
            boxes.len(),
            3,
            "共用底座的三根柱子應依波谷切成 3 個獨立候選框，實際：{boxes:?}"
        );
    }
}
