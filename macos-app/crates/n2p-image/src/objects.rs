//! 平坦底色頁面的獨立物件偵測：找出「與底色不同」的連通區塊。
//!
//! 輸入應是**已擦掉文字**的頁面影像，所以不必再處理文字重疊 —— 文字另成文字框，
//! 物件移動時文字不會跟著動。
//!
//! 只在底色佔頁面大宗（色塊、緩漸層）時有效。攝影或強漸層背景沒有「底色」可言，
//! 回傳空清單，由呼叫端決定要不要改用其他偵測器。

use n2p_core::{BBox, RgbImage};

use crate::mask::Mask;

/// 偵測參數。
#[derive(Debug, Clone, Copy)]
pub struct ObjectOptions {
    /// 與底色任一色版差距超過此值才算「不同」（0–255）。
    pub tolerance: u8,
    /// 底色像素至少要佔頁面的比例；低於此值視為非平坦背景。
    pub min_background_fraction: f64,
    /// 連通區塊面積下限（佔頁面比例）。
    pub min_area_fraction: f64,
    /// 外接框寬高同時超過頁面此比例的區塊視為頁面邊框，不當物件。
    pub max_extent_fraction: f64,
    /// 先做閉運算再膨脹的半徑（像素，依頁面短邊的比例換算後的下限）。
    pub join_radius: u32,
}

impl Default for ObjectOptions {
    fn default() -> Self {
        Self {
            tolerance: 11,
            min_background_fraction: 0.55,
            min_area_fraction: 0.0008,
            max_extent_fraction: 0.82,
            join_radius: 3,
        }
    }
}

/// 一個偵測到的物件。
#[derive(Debug, Clone)]
pub struct DetectedObject {
    /// 外接框（影像座標）。
    pub bbox: BBox,
    /// 物件像素遮罩（影像座標，尺寸同來源影像）。
    pub mask: Mask,
}

/// 估計頁面底色；底色佔比不足時回 `None`。
pub fn flat_background_color(image: &RgbImage, options: &ObjectOptions) -> Option<[u8; 3]> {
    let total = image.pixel_count();
    if total == 0 {
        return None;
    }
    // 5 bit 量化直方圖取眾數，再用該格內像素的平均當底色。
    let mut counts = vec![0u32; 32 * 32 * 32];
    let mut sums = vec![[0u64; 3]; 32 * 32 * 32];
    for pixel in image.data.chunks_exact(3) {
        let key = ((pixel[0] as usize >> 3) << 10)
            | ((pixel[1] as usize >> 3) << 5)
            | (pixel[2] as usize >> 3);
        counts[key] += 1;
        for channel in 0..3 {
            sums[key][channel] += pixel[channel] as u64;
        }
    }
    let (mode, _) = counts.iter().enumerate().max_by_key(|(_, count)| **count)?;
    let n = counts[mode] as u64;
    let color = [
        (sums[mode][0] / n) as u8,
        (sums[mode][1] / n) as u8,
        (sums[mode][2] / n) as u8,
    ];
    let tight_tol = (options.tolerance / 2).max(5);
    let mut near = 0usize;
    let mut core_near = 0usize;
    let mut mad_sum = 0u64;
    for p in image.data.chunks_exact(3) {
        if is_near(p, color, options.tolerance) {
            near += 1;
            if is_near(p, color, tight_tol) {
                core_near += 1;
            }
            mad_sum += p[0].abs_diff(color[0]) as u64
                + p[1].abs_diff(color[1]) as u64
                + p[2].abs_diff(color[2]) as u64;
        }
    }
    if (near as f64 / total as f64) < options.min_background_fraction {
        return None;
    }
    // 漸層／暗角頁面在 tolerance 內會均勻散開，核心窄帶佔比偏低且 MAD 偏高。
    let core_ratio = core_near as f64 / near.max(1) as f64;
    let global_mad = mad_sum as f64 / (near.max(1) as f64 * 3.0);
    if core_ratio < 0.75 || global_mad > 3.5 {
        return None;
    }

    // 4×4 格空間平坦度檢查：排除暗色藍圖格線、漸層暗角與顆粒紋理頁誤走平坦路徑。
    if image.width >= 64 && image.height >= 64 {
        let w = image.width as usize;
        let h = image.height as usize;
        let step = ((w.max(h)) / 800).max(1);
        let mut flat_tiles = 0usize;
        for ty in 0..4usize {
            let y0 = ty * h / 4;
            let y1 = (ty + 1) * h / 4;
            for tx in 0..4usize {
                let x0 = tx * w / 4;
                let x1 = (tx + 1) * w / 4;
                let mut tile_total = 0usize;
                let mut tile_core = 0usize;
                let mut tile_mad_sum = 0u64;
                let mut adj_diff_sum = 0u64;
                let mut adj_pairs = 0usize;
                let mut y = y0;
                while y < y1 {
                    let mut x = x0;
                    while x < x1 {
                        let p = image.pixel(x as u32, y as u32);
                        tile_total += 1;
                        if is_near(&p, color, tight_tol) {
                            tile_core += 1;
                            tile_mad_sum += p[0].abs_diff(color[0]) as u64
                                + p[1].abs_diff(color[1]) as u64
                                + p[2].abs_diff(color[2]) as u64;
                            if x + 1 < x1 {
                                let right = image.pixel((x + 1) as u32, y as u32);
                                adj_diff_sum += p[0].abs_diff(right[0]) as u64
                                    + p[1].abs_diff(right[1]) as u64
                                    + p[2].abs_diff(right[2]) as u64;
                                adj_pairs += 1;
                            }
                        }
                        x += step;
                    }
                    y += step;
                }
                let core_frac = tile_core as f64 / tile_total.max(1) as f64;
                let tile_mad = tile_mad_sum as f64 / (tile_core.max(1) as f64 * 3.0);
                let mean_adj = adj_diff_sum as f64 / (adj_pairs.max(1) as f64 * 3.0);
                if core_frac >= 0.20 && tile_mad <= 3.5 && mean_adj <= 3.5 {
                    flat_tiles += 1;
                }
            }
        }
        if flat_tiles < 10 {
            return None;
        }
    }

    Some(color)
}

#[inline]
fn is_near(pixel: &[u8], color: [u8; 3], tolerance: u8) -> bool {
    (0..3).all(|c| pixel[c].abs_diff(color[c]) <= tolerance)
}

/// 在平坦底色頁面上找獨立物件。底色不平坦時回傳空清單。
pub fn find_flat_background_objects(
    image: &RgbImage,
    options: &ObjectOptions,
) -> Vec<DetectedObject> {
    let Some(background) = flat_background_color(image, options) else {
        return Vec::new();
    };
    let (w, h) = (image.width as usize, image.height as usize);

    let mut different: Vec<bool> = image
        .data
        .chunks_exact(3)
        .map(|p| !is_near(p, background, options.tolerance))
        .collect();

    // 先閉運算把斷裂的細線接起來，再膨脹一圈把鄰近零件（羅盤的齒輪與外環）併成一件。
    let radius = options.join_radius.max(1) as usize;
    different = erode(&dilate(&different, w, h, radius), w, h, radius);
    let joined = dilate(&different, w, h, radius + 1);

    let page_area = (w * h) as f64;
    let min_area = (page_area * options.min_area_fraction).max(16.0);
    let mut visited = vec![false; w * h];
    let mut objects = Vec::new();
    let mut stack = Vec::new();

    for start in 0..w * h {
        if !joined[start] || visited[start] {
            continue;
        }
        let mut members = Vec::new();
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (usize::MAX, usize::MAX, 0, 0);
        stack.push(start);
        visited[start] = true;
        while let Some(index) = stack.pop() {
            members.push(index);
            let (x, y) = (index % w, index / w);
            // 外接框只算真正不同於底色的像素，不含為併件而膨脹出來的邊。
            if different[index] {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let neighbour = ny as usize * w + nx as usize;
                    if joined[neighbour] && !visited[neighbour] {
                        visited[neighbour] = true;
                        stack.push(neighbour);
                    }
                }
            }
        }

        let area = members.iter().filter(|i| different[**i]).count() as f64;
        if area < min_area || min_x == usize::MAX {
            continue;
        }
        let (box_w, box_h) = ((max_x - min_x + 1) as f64, (max_y - min_y + 1) as f64);
        if box_w >= w as f64 * options.max_extent_fraction
            && box_h >= h as f64 * options.max_extent_fraction
        {
            continue;
        }
        // 拒絕巨型半頁／全頁稀疏背景塊（如格線與光暈連成一片的偽物件）
        if area > page_area * 0.42
            || (box_w > w as f64 * 0.75 && box_h > h as f64 * 0.75 && area / (box_w * box_h) < 0.70)
        {
            continue;
        }
        // 略過貼在頁緣的極細 JPEG 壓縮邊條雜訊
        let thin_h_edge =
            box_w >= w as f64 * 0.80 && box_h <= h as f64 * 0.025 && (min_y <= 3 || max_y + 4 >= h);
        let thin_v_edge =
            box_h >= h as f64 * 0.80 && box_w <= w as f64 * 0.025 && (min_x <= 3 || max_x + 4 >= w);
        if thin_h_edge || thin_v_edge {
            continue;
        }

        // 遮罩只收「真的與底色不同」的像素，並填滿完全被物件封閉的內部孔洞
        // （例如黑色畫框內與底色同亮的白色窗格、紅框內的白色手掌等）。
        let mut mask = Mask::new(image.width, image.height);
        for index in members {
            if different[index] {
                mask.set((index % w) as u32, (index / w) as u32, true);
            }
        }
        fill_interior_holes(&mut mask, min_x, min_y, max_x, max_y);
        objects.push(DetectedObject {
            bbox: BBox::new(
                min_x as i64,
                min_y as i64,
                max_x as i64 + 1,
                max_y as i64 + 1,
            ),
            mask,
        });
    }
    objects
}

/// 以 4-連通外部泛洪填滿物件外接框內完全被前景封閉的孔洞（如窗格、眼白等）。
fn fill_interior_holes(mask: &mut Mask, min_x: usize, min_y: usize, max_x: usize, max_y: usize) {
    let lw = max_x - min_x + 1;
    let lh = max_y - min_y + 1;
    let gw = lw + 2;
    let gh = lh + 2;
    let mut exterior = vec![false; gw * gh];
    let mut queue = std::collections::VecDeque::new();
    exterior[0] = true;
    queue.push_back((0usize, 0usize));

    while let Some((gx, gy)) = queue.pop_front() {
        for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
            let nx = gx as i64 + dx;
            let ny = gy as i64 + dy;
            if nx < 0 || ny < 0 || nx >= gw as i64 || ny >= gh as i64 {
                continue;
            }
            let (nxu, nyu) = (nx as usize, ny as usize);
            let nidx = nyu * gw + nxu;
            if exterior[nidx] {
                continue;
            }
            let is_solid = if nxu >= 1 && nxu <= lw && nyu >= 1 && nyu <= lh {
                mask.get((min_x + nxu - 1) as u32, (min_y + nyu - 1) as u32)
            } else {
                false
            };
            if !is_solid {
                exterior[nidx] = true;
                queue.push_back((nxu, nyu));
            }
        }
    }

    for ly in 0..lh {
        for lx in 0..lw {
            if !exterior[(ly + 1) * gw + (lx + 1)] {
                mask.set((min_x + lx) as u32, (min_y + ly) as u32, true);
            }
        }
    }
}

/// 方形核膨脹（可分離，O(n·r)）。
fn dilate(source: &[bool], w: usize, h: usize, radius: usize) -> Vec<bool> {
    sweep(source, w, h, radius, true)
}

/// 方形核侵蝕。
fn erode(source: &[bool], w: usize, h: usize, radius: usize) -> Vec<bool> {
    sweep(source, w, h, radius, false)
}

fn sweep(source: &[bool], w: usize, h: usize, radius: usize, grow: bool) -> Vec<bool> {
    let pass = |input: &[bool], horizontal: bool| -> Vec<bool> {
        let (outer, inner) = if horizontal { (h, w) } else { (w, h) };
        let mut out = vec![!grow; input.len()];
        for o in 0..outer {
            for i in 0..inner {
                let lo = i.saturating_sub(radius);
                let hi = (i + radius).min(inner - 1);
                let index = |k: usize| if horizontal { o * w + k } else { k * w + o };
                let hit = if grow {
                    (lo..=hi).any(|k| input[index(k)])
                } else {
                    // 視窗在邊界處被截斷，所以貼邊的物件不會被侵蝕吃掉。
                    (lo..=hi).all(|k| input[index(k)])
                };
                out[index(i)] = hit;
            }
        }
        out
    };
    let horizontal = pass(source, true);
    pass(&horizontal, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(width: u32, height: u32, color: [u8; 3]) -> RgbImage {
        let mut image = RgbImage {
            width,
            height,
            data: vec![0; (width * height * 3) as usize],
        };
        for y in 0..height {
            for x in 0..width {
                image.set_pixel(x, y, color);
            }
        }
        image
    }

    fn fill(image: &mut RgbImage, bbox: BBox, color: [u8; 3]) {
        for y in bbox.top..bbox.bottom {
            for x in bbox.left..bbox.right {
                image.set_pixel(x as u32, y as u32, color);
            }
        }
    }

    #[test]
    fn two_separate_squares_become_two_objects() {
        let mut image = canvas(400, 300, [250, 240, 210]);
        fill(&mut image, BBox::new(40, 40, 120, 120), [180, 90, 40]);
        fill(&mut image, BBox::new(250, 150, 350, 250), [30, 60, 160]);
        let objects = find_flat_background_objects(&image, &ObjectOptions::default());
        assert_eq!(objects.len(), 2);
        let mut boxes: Vec<_> = objects.iter().map(|o| o.bbox).collect();
        boxes.sort_by_key(|b| b.left);
        assert_eq!(boxes[0], BBox::new(40, 40, 120, 120));
        assert_eq!(boxes[1], BBox::new(250, 150, 350, 250));
    }

    #[test]
    fn mask_excludes_background_pixels() {
        let mut image = canvas(200, 200, [250, 240, 210]);
        fill(&mut image, BBox::new(50, 50, 100, 100), [10, 10, 10]);
        let objects = find_flat_background_objects(&image, &ObjectOptions::default());
        assert_eq!(objects.len(), 1);
        assert_eq!(objects[0].mask.count(), 50 * 50);
        assert!(!objects[0].mask.get(10, 10));
    }

    #[test]
    fn textured_background_yields_nothing() {
        let mut image = canvas(200, 200, [0, 0, 0]);
        for y in 0..200u32 {
            for x in 0..200u32 {
                let v = ((x * 7 + y * 13) % 256) as u8;
                image.set_pixel(x, y, [v, 255 - v, v / 2]);
            }
        }
        assert!(find_flat_background_objects(&image, &ObjectOptions::default()).is_empty());
    }

    #[test]
    fn page_border_and_specks_are_ignored() {
        let mut image = canvas(400, 300, [250, 240, 210]);
        // 頁面邊框（外框線）
        for t in 0..4 {
            fill(&mut image, BBox::new(5 + t, 5, 6 + t, 295), [100, 60, 30]);
            fill(
                &mut image,
                BBox::new(394 - t, 5, 395 - t, 295),
                [100, 60, 30],
            );
            fill(&mut image, BBox::new(5, 5 + t, 395, 6 + t), [100, 60, 30]);
            fill(
                &mut image,
                BBox::new(5, 294 - t, 395, 295 - t),
                [100, 60, 30],
            );
        }
        // 極小雜點
        fill(&mut image, BBox::new(200, 150, 203, 153), [0, 0, 0]);
        assert!(find_flat_background_objects(&image, &ObjectOptions::default()).is_empty());
    }

    #[test]
    fn nearby_parts_merge_into_one_object() {
        let mut image = canvas(400, 300, [250, 240, 210]);
        fill(&mut image, BBox::new(100, 100, 140, 140), [180, 90, 40]);
        fill(&mut image, BBox::new(144, 100, 184, 140), [180, 90, 40]);
        let objects = find_flat_background_objects(&image, &ObjectOptions::default());
        assert_eq!(objects.len(), 1);
    }

    #[test]
    fn dark_blueprint_vignette_is_not_flat() {
        // 模擬暗灰藍漸層底 + 細微藍圖格線：不得誤判成平坦底色。
        let mut image = canvas(400, 240, [20, 28, 36]);
        for y in 0..240u32 {
            for x in 0..400u32 {
                let dx = (x as f64 - 200.0) / 200.0;
                let dy = (y as f64 - 120.0) / 120.0;
                let vig = (1.0 - (dx * dx + dy * dy).sqrt().min(1.0)) * 22.0;
                let grid = if x % 24 == 0 || y % 24 == 0 {
                    12.0
                } else {
                    0.0
                };
                let r = (14.0 + vig + grid).clamp(0.0, 255.0) as u8;
                let g = (22.0 + vig + grid).clamp(0.0, 255.0) as u8;
                let b = (30.0 + vig + grid).clamp(0.0, 255.0) as u8;
                image.set_pixel(x, y, [r, g, b]);
            }
        }
        assert!(flat_background_color(&image, &ObjectOptions::default()).is_none());
    }
}
