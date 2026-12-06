//! NotebookLM 水印的定位與修補。
//!
//! 座標是**硬編碼**的，來自 `image_inpainter.py`：
//!
//! ```text
//! r1,r2,c1,c2 = 1536,1598,2627,2863
//! old_width, old_height = 2867,1600
//! ratio = image_width / old_width
//! assert abs(ratio - (image_height / old_height)) < 0.01
//! ```
//!
//! 這是與 NotebookLM 輸出尺寸的耦合點，移植時刻意原樣保留 ——
//! 改成「自動偵測」會讓去水印位置跑掉。

use n2p_core::{BBox, RgbImage};

use crate::diversity::{edge_average_color, edge_diversity};
use crate::inpaint;
use crate::mask::Mask;
use crate::method::InpaintMethod;

/// 基準影像寬度（`fixtures/floyd.pdf` 的 1376 pt × 150 dpi）。
pub const BASE_WIDTH: f64 = 2867.0;
/// 基準影像高度。
pub const BASE_HEIGHT: f64 = 1600.0;
/// 基準影像上的水印框：`left, top, right, bottom`。
pub const BASE_BOX: BBox = BBox {
    left: 2627,
    top: 1536,
    right: 2863,
    bottom: 1598,
};
/// 長寬比容許誤差（Python 的 `assert ... < 0.01`）。
pub const ASPECT_TOLERANCE: f64 = 0.01;
/// 低於此多樣性就直接填色，不做修補（Python 的 `diversity < 0.1`）。
pub const FLAT_BACKGROUND_THRESHOLD: f64 = 0.1;

/// 錯誤型別。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "影像長寬比與 NotebookLM 基準尺寸不符（{width}x{height}）：比例 {ratio:.4}，預期 {expected:.4}"
    )]
    AspectMismatch {
        width: u32,
        height: u32,
        ratio: f64,
        expected: f64,
    },
}

/// 依影像尺寸換算水印框。
///
/// 低邊取 floor、高邊取 ceil，與 Python 版一致。
pub fn watermark_box(width: u32, height: u32) -> Result<BBox, Error> {
    let ratio = width as f64 / BASE_WIDTH;
    let expected = height as f64 / BASE_HEIGHT;
    if (ratio - expected).abs() >= ASPECT_TOLERANCE {
        return Err(Error::AspectMismatch {
            width,
            height,
            ratio,
            expected,
        });
    }
    Ok(BBox::new(
        (BASE_BOX.left as f64 * ratio).floor() as i64,
        (BASE_BOX.top as f64 * ratio).floor() as i64,
        (BASE_BOX.right as f64 * ratio).ceil() as i64,
        (BASE_BOX.bottom as f64 * ratio).ceil() as i64,
    ))
}

/// 對指定矩形做修補，分派邏輯等同 `image_inpainter.inpaint_image`。
pub fn inpaint_region(image: &RgbImage, bbox: BBox, method: InpaintMethod) -> RgbImage {
    let (diversity, fill_color) = edge_diversity(image, bbox, 15);

    if diversity < FLAT_BACKGROUND_THRESHOLD || method == InpaintMethod::Background {
        let mask = Mask::from_bbox(image.width, image.height, bbox);
        let mut out = image.clone();
        for y in 0..image.height {
            for x in 0..image.width {
                if mask.get(x, y) {
                    out.set_pixel(x, y, fill_color);
                }
            }
        }
        return out;
    }

    let mask = Mask::from_bbox(image.width, image.height, bbox);
    match method {
        InpaintMethod::Background => unreachable!("上面已處理"),
        InpaintMethod::BackgroundSmooth => inpaint::manual(image, &mask, fill_color, 100),
        InpaintMethod::EdgeMeanSmooth => {
            let average = edge_average_color(image, bbox);
            inpaint::manual(image, &mask, average, 100)
        }
        InpaintMethod::Onion => inpaint::onion(image, &mask),
        InpaintMethod::Idw => inpaint::idw(image, &mask, 8, 2),
        InpaintMethod::Harmonic => inpaint::harmonic(image, &mask, 500),
        InpaintMethod::NearestNeighbour => inpaint::nearest_neighbour(image, &mask, 30, fill_color),
    }
}

/// 就地修補一個矩形區域，只動 `bbox` 之內的像素。
///
/// 與 [`inpaint_region`] 的差別是**不做整張影像的複製**：內部只裁出
/// `bbox` 加 padding 的小區塊來處理再貼回。對「一頁有數十個文字區塊要擦除」
/// 的情境，這決定了成本是「區塊面積」還是「整頁面積」。
pub fn inpaint_bbox_in_place(image: &mut RgbImage, bbox: BBox, method: InpaintMethod) {
    let padded = BBox::new(bbox.left - 2, bbox.top - 2, bbox.right + 2, bbox.bottom + 2)
        .clamp(image.width as i64, image.height as i64);
    if padded.is_empty() {
        return;
    }
    let crop = image.crop(padded);
    let local = BBox::new(
        bbox.left - padded.left,
        bbox.top - padded.top,
        bbox.right - padded.left,
        bbox.bottom - padded.top,
    );
    let cleaned = inpaint_region(&crop, local, method);
    for y in 0..crop.height {
        for x in 0..crop.width {
            image.set_pixel(
                padded.left as u32 + x,
                padded.top as u32 + y,
                cleaned.pixel(x, y),
            );
        }
    }
}

/// 依遮罩就地修補（只動遮罩為真的像素）。
///
/// 與 [`inpaint_bbox_in_place`] 的差別：這裡的遮罩是**逐像素**的，不是整個矩形。
/// 用途是「只移除文字筆畫」—— 同一區域裡的彩色圖示、外框光暈因為不符遮罩條件，
/// 一個像素都不會被動到。
pub fn inpaint_mask_in_place(image: &mut RgbImage, mask: &Mask, method: InpaintMethod) {
    let Some(bbox) = mask.bbox() else {
        return;
    };
    // 裁剪範圍要比遮罩大一圈，否則「非遮罩像素」仍全是文字周圍的光暈／反鋸齒，
    // 取來的主色會是白色（CH7 第 5 頁的深色背景上留下一條白帶）。
    let pad = (bbox.height() / 3).max(6);
    let padded = BBox::new(
        bbox.left - pad,
        bbox.top - pad,
        bbox.right + pad,
        bbox.bottom + pad,
    )
    .clamp(image.width as i64, image.height as i64);
    let crop = image.crop(padded);
    let mut local = Mask::new(crop.width, crop.height);
    for y in 0..crop.height {
        for x in 0..crop.width {
            if mask.get(padded.left as u32 + x, padded.top as u32 + y) {
                local.set(x, y, true);
            }
        }
    }
    // 填充色只從**遮罩外環**取樣。
    //
    // 不能用「裁剪區內遮罩以外的像素」：文字帶大片光暈時，光暈會佔滿整個裁剪區，
    // 取樣結果仍是白色 → 在深色背景上留下一條白帶（CH7 第 5 頁實測）。
    let inner = BBox::new(
        bbox.left - padded.left,
        bbox.top - padded.top,
        bbox.right - padded.left,
        bbox.bottom - padded.top,
    );
    let background = ring_dominant_color(&crop, inner, &local);
    // 迭代次數要隨遮罩面積放大：固定 100 次只能擴散約 100 px，
    // 大片光暈的中央仍會停留在我填充色上。
    let iterations = ((bbox.width().max(bbox.height()) / 2).clamp(100, 400)) as usize;
    let cleaned = match method {
        InpaintMethod::Onion => inpaint::onion(&crop, &local),
        InpaintMethod::Harmonic => inpaint::harmonic(&crop, &local, 500),
        InpaintMethod::Idw => inpaint::idw(&crop, &local, 8, 2),
        InpaintMethod::EdgeMeanSmooth => {
            let average = edge_average_color(&crop, padded_bbox_of(&local));
            inpaint::manual(&crop, &local, average, iterations)
        }
        InpaintMethod::NearestNeighbour => {
            inpaint::nearest_neighbour(&crop, &local, iterations, background)
        }
        _ => inpaint::manual(&crop, &local, background, iterations),
    };
    for y in 0..crop.height {
        for x in 0..crop.width {
            if local.get(x, y) {
                image.set_pixel(
                    padded.left as u32 + x,
                    padded.top as u32 + y,
                    cleaned.pixel(x, y),
                );
            }
        }
    }
}

fn padded_bbox_of(mask: &Mask) -> BBox {
    mask.bbox().unwrap_or(BBox::new(0, 0, 0, 0))
}

/// 只取「內框以外」那一圈的像素主色；若遮罩外接框已涵蓋整張圖（例如跨頁聯集），
/// 退而取整張圖中未遮罩的像素主色，絕不在暗色投影片上回傳硬編碼純白 `[255, 255, 255]`。
fn ring_dominant_color(image: &RgbImage, inner: BBox, local_mask: &Mask) -> [u8; 3] {
    let mut buckets: std::collections::HashMap<[u8; 3], (usize, [u64; 3])> =
        std::collections::HashMap::new();
    for y in 0..image.height {
        for x in 0..image.width {
            let (px, py) = (x as i64, y as i64);
            let inside =
                px >= inner.left && px < inner.right && py >= inner.top && py < inner.bottom;
            if inside {
                continue;
            }
            let pixel = image.pixel(x, y);
            let key = [pixel[0] & 0xF0, pixel[1] & 0xF0, pixel[2] & 0xF0];
            let entry = buckets.entry(key).or_insert((0, [0; 3]));
            entry.0 += 1;
            entry.1[0] += pixel[0] as u64;
            entry.1[1] += pixel[1] as u64;
            entry.1[2] += pixel[2] as u64;
        }
    }
    if buckets.is_empty() {
        for y in 0..image.height {
            for x in 0..image.width {
                if local_mask.get(x, y) {
                    continue;
                }
                let pixel = image.pixel(x, y);
                let key = [pixel[0] & 0xF0, pixel[1] & 0xF0, pixel[2] & 0xF0];
                let entry = buckets.entry(key).or_insert((0, [0; 3]));
                entry.0 += 1;
                entry.1[0] += pixel[0] as u64;
                entry.1[1] += pixel[1] as u64;
                entry.1[2] += pixel[2] as u64;
            }
        }
    }
    match buckets.into_values().max_by_key(|(count, _)| *count) {
        Some((count, sums)) => [
            (sums[0] / count as u64) as u8,
            (sums[1] / count as u64) as u8,
            (sums[2] / count as u64) as u8,
        ],
        None => [255, 255, 255],
    }
}

/// 去除 NotebookLM 水印。
pub fn inpaint_watermark(image: &RgbImage, method: InpaintMethod) -> Result<RgbImage, Error> {
    let bbox = watermark_box(image.width, image.height)?;
    Ok(inpaint_region(image, bbox, method))
}

/// 筆畫感知智慧去水印：只在 `watermark_box` 內萃取 NotebookLM 標誌與文字筆畫，
/// 刻意避開從左緣／上緣穿入水印框的連續投影片外框／裝飾線（例如 `demo-after.png` 右下角
/// 的灰色科技邊框），並以色彩護欄或原演算法只修補水印筆畫。
pub fn inpaint_watermark_smart(image: &RgbImage, method: InpaintMethod) -> Result<RgbImage, Error> {
    let wbox =
        watermark_box(image.width, image.height)?.clamp(image.width as i64, image.height as i64);
    if wbox.is_empty() {
        return Ok(image.clone());
    }

    let w = wbox.width() as usize;
    let h = wbox.height() as usize;

    // 1. 從水印框外環（上側與左側 4..=16px，不含水印本體）取樣真實投影片底色，
    //    避免 NotebookLM 自身的灰底膠囊佔滿框內而被誤當成背景色。
    let mut buckets: std::collections::HashMap<(u8, u8, u8), (usize, [u64; 3])> =
        std::collections::HashMap::new();
    let ring = BBox::new(
        wbox.left - 16,
        wbox.top - 16,
        (wbox.right + 4).min(image.width as i64),
        (wbox.bottom + 4).min(image.height as i64),
    )
    .clamp(image.width as i64, image.height as i64);
    let mut ring_total = 0usize;
    for y in ring.top..ring.bottom {
        for x in ring.left..ring.right {
            let inside = x >= wbox.left && x < wbox.right && y >= wbox.top && y < wbox.bottom;
            if inside {
                continue;
            }
            let p = image.pixel(x as u32, y as u32);
            let key = (p[0] / 12, p[1] / 12, p[2] / 12);
            let e = buckets.entry(key).or_insert((0, [0; 3]));
            e.0 += 1;
            e.1[0] += p[0] as u64;
            e.1[1] += p[1] as u64;
            e.1[2] += p[2] as u64;
            ring_total += 1;
        }
    }
    let (dom_count, dom_sum) = buckets
        .into_values()
        .max_by_key(|(c, _)| *c)
        .unwrap_or((1, [255, 255, 255]));
    let ref_bg = [
        (dom_sum[0] / dom_count as u64) as u8,
        (dom_sum[1] / dom_count as u64) as u8,
        (dom_sum[2] / dom_count as u64) as u8,
    ];
    let bg_ratio = dom_count as f64 / ring_total.max(1) as f64;

    // 2. 偵測從水印框外緣（左緣／上緣）延續進來的「細邊框線」：
    //    只保護相對於上下（或左右）鄰列有明顯跳變的細線，避免把整片淺灰外底當成邊框線！
    let probe = 16i64;
    let mut left_out_avg: Vec<[u8; 3]> = vec![ref_bg; h];
    let mut protected_row: Vec<Option<[u8; 3]>> = vec![None; h];
    if wbox.left >= 4 {
        let x0 = (wbox.left - probe).max(0);
        let x1 = wbox.left;
        let span = (x1 - x0) as usize;
        for (ly, slot) in left_out_avg.iter_mut().enumerate() {
            let gy = (wbox.top + ly as i64) as u32;
            let pxs: Vec<[u8; 3]> = (x0..x1).map(|gx| image.pixel(gx as u32, gy)).collect();
            *slot = avg_rgb(&pxs);
        }
        // 找出橫向一致且與上下 6px 背景明顯不同的細邊框線列
        for ly in 0..h {
            let gy = (wbox.top + ly as i64) as u32;
            let avg = left_out_avg[ly];
            let consistent = (x0..x1)
                .filter(|&gx| {
                    crate::textmask::color_distance(image.pixel(gx as u32, gy), avg) <= 28.0
                })
                .count();
            if consistent * 10 < span * 7 {
                continue;
            }
            let up_bg = left_out_avg[ly.saturating_sub(6)];
            let dn_bg = left_out_avg[(ly + 6).min(h - 1)];
            let is_thin_line = crate::textmask::color_distance(avg, up_bg) > 18.0
                && crate::textmask::color_distance(avg, dn_bg) > 18.0;
            // 也保護兩片不同底色交界處的明顯分隔線（例如上白下灰的邊界線）
            let is_step_border = crate::textmask::color_distance(avg, up_bg) > 25.0
                && crate::textmask::color_distance(avg, ref_bg) > 22.0
                && ly + 4 < h
                && crate::textmask::color_distance(avg, left_out_avg[ly + 4]) > 14.0;
            if is_thin_line || is_step_border {
                protected_row[ly] = Some(avg);
            }
        }
    }

    let mut top_out_avg: Vec<[u8; 3]> = vec![ref_bg; w];
    let mut protected_col: Vec<Option<[u8; 3]>> = vec![None; w];
    if wbox.top >= 4 {
        let y0 = (wbox.top - probe).max(0);
        let y1 = wbox.top;
        let span = (y1 - y0) as usize;
        for (lx, slot) in top_out_avg.iter_mut().enumerate() {
            let gx = (wbox.left + lx as i64) as u32;
            let pxs: Vec<[u8; 3]> = (y0..y1).map(|gy| image.pixel(gx, gy as u32)).collect();
            *slot = avg_rgb(&pxs);
        }
        for lx in 0..w {
            let gx = (wbox.left + lx as i64) as u32;
            let avg = top_out_avg[lx];
            let consistent = (y0..y1)
                .filter(|&gy| {
                    crate::textmask::color_distance(image.pixel(gx, gy as u32), avg) <= 28.0
                })
                .count();
            if consistent * 10 < span * 7 {
                continue;
            }
            let lt_bg = top_out_avg[lx.saturating_sub(6)];
            let rt_bg = top_out_avg[(lx + 6).min(w - 1)];
            if crate::textmask::color_distance(avg, lt_bg) > 18.0
                && crate::textmask::color_distance(avg, rt_bg) > 18.0
            {
                protected_col[lx] = Some(avg);
            }
        }
    }

    // 3. 只保護「從左緣／上緣連續延伸進來」的邊框線像素（遇到 > 3px 斷口就停止），
    //    避免與左邊框剛好同高（同一 y 列）的水印文字切片被誤判成邊框而殘留！
    let mut is_protected = vec![false; w * h];
    for (ly, row_lc) in protected_row.iter().enumerate() {
        let Some(lc) = *row_lc else {
            continue;
        };
        let mut gap = 0usize;
        for lx in 0..w {
            let mut matched = false;
            for dy in -1i64..=1 {
                let ny = ly as i64 + dy;
                if ny >= 0 && (ny as usize) < h {
                    let p = image.pixel((wbox.left + lx as i64) as u32, (wbox.top + ny) as u32);
                    if crate::textmask::color_distance(p, lc) <= 34.0 {
                        is_protected[ny as usize * w + lx] = true;
                        matched = true;
                    }
                }
            }
            if matched {
                gap = 0;
            } else {
                gap += 1;
                if gap > 3 {
                    break;
                }
            }
        }
    }
    for (lx, col_lc) in protected_col.iter().enumerate() {
        let Some(lc) = *col_lc else {
            continue;
        };
        let mut gap = 0usize;
        for ly in 0..h {
            let mut matched = false;
            for dx in -1i64..=1 {
                let nx = lx as i64 + dx;
                if nx >= 0 && (nx as usize) < w {
                    let p = image.pixel((wbox.left + nx) as u32, (wbox.top + ly as i64) as u32);
                    if crate::textmask::color_distance(p, lc) <= 34.0 {
                        is_protected[ly * w + nx as usize] = true;
                        matched = true;
                    }
                }
            }
            if matched {
                gap = 0;
            } else {
                gap += 1;
                if gap > 3 {
                    break;
                }
            }
        }
    }

    // 4. 逐列估計局部背景色，只萃取非受保護區域內的水印筆畫
    let mut fg = vec![false; w * h];
    for ly in 0..h {
        let gy = (wbox.top + ly as i64) as u32;
        let row_bg = if protected_row[ly].is_some() {
            ref_bg
        } else if wbox.left >= 4
            && crate::textmask::color_distance(left_out_avg[ly], ref_bg) <= 45.0
        {
            left_out_avg[ly]
        } else {
            ref_bg
        };

        for lx in 0..w {
            let idx = ly * w + lx;
            if is_protected[idx] {
                continue;
            }
            let gx = (wbox.left + lx as i64) as u32;
            let p = image.pixel(gx, gy);
            if crate::textmask::color_distance(p, row_bg) > 22.0 {
                fg[idx] = true;
            }
        }
    }

    // 4. 逐列追蹤從上緣（ly == 0）進入的細框架線（含 45° 斜切角）與從左緣進入的細橫線：
    //    只要該列連通橫段仍屬於細線（寬度 <= max(18, w / 8)）就持續保護；
    //    一旦接觸到寬大的水印膠囊／文字區塊立即停止，絕不把水印本體誤當邊框保護起來。
    let max_frame_run_w = (w / 8).max(18);
    let mut top_trace = vec![false; w * h];
    for lx in 0..w {
        if fg[lx] {
            top_trace[lx] = true;
        }
    }
    for ly in 0..h {
        // 找出本列已標記為 top_trace 的區段，並往左右擴張到同一 fg 橫段（僅限細橫段）
        let mut lx = 0;
        while lx < w {
            if !fg[ly * w + lx] {
                lx += 1;
                continue;
            }
            let start = lx;
            let mut touches_trace = false;
            while lx < w && fg[ly * w + lx] {
                if top_trace[ly * w + lx] {
                    touches_trace = true;
                }
                lx += 1;
            }
            let end = lx;
            let run_w = end - start;
            if touches_trace && run_w <= max_frame_run_w {
                for x in start..end {
                    let idx = ly * w + x;
                    fg[idx] = false;
                    is_protected[idx] = true;
                    // 傳遞到下一列的 3 鄰域（支援垂直與斜切外框線）
                    if ly + 1 < h {
                        for dx in -1i64..=1 {
                            let nx = x as i64 + dx;
                            if nx >= 0 && (nx as usize) < w && fg[(ly + 1) * w + nx as usize] {
                                top_trace[(ly + 1) * w + nx as usize] = true;
                            }
                        }
                    }
                }
            }
        }
    }

    // 同理：追蹤從左緣（lx == 0）進入的細橫向邊框線（每欄厚度 <= max(12, h / 5)）
    let max_left_run_h = (h / 5).max(12);
    let mut left_trace = vec![false; w * h];
    for ly in 0..h {
        if fg[ly * w] {
            left_trace[ly * w] = true;
        }
    }
    for lx in 0..w {
        let mut ly = 0;
        while ly < h {
            if !fg[ly * w + lx] {
                ly += 1;
                continue;
            }
            let start = ly;
            let mut touches_trace = false;
            while ly < h && fg[ly * w + lx] {
                if left_trace[ly * w + lx] {
                    touches_trace = true;
                }
                ly += 1;
            }
            let end = ly;
            let run_h = end - start;
            if touches_trace && run_h <= max_left_run_h {
                for y in start..end {
                    let idx = y * w + lx;
                    fg[idx] = false;
                    is_protected[idx] = true;
                    if lx + 1 < w {
                        for dy in -1i64..=1 {
                            let ny = y as i64 + dy;
                            if ny >= 0 && (ny as usize) < h && fg[ny as usize * w + (lx + 1)] {
                                left_trace[ny as usize * w + (lx + 1)] = true;
                            }
                        }
                    }
                }
            }
        }
    }

    // 5. 輕微膨脹水印筆畫（2px）以吃掉字緣抗鋸齒，但絕不覆蓋受保護的邊框線像素
    let mut wm_mask = Mask::new(image.width, image.height);
    let dilate_r = 2i64;
    for ly in 0..h {
        for lx in 0..w {
            if !fg[ly * w + lx] {
                continue;
            }
            for dy in -dilate_r..=dilate_r {
                for dx in -dilate_r..=dilate_r {
                    let nx = lx as i64 + dx;
                    let ny = ly as i64 + dy;
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let nidx = ny as usize * w + nx as usize;
                    if !is_protected[nidx] {
                        wm_mask.set((wbox.left + nx) as u32, (wbox.top + ny) as u32, true);
                    }
                }
            }
        }
    }

    if wm_mask.is_empty() {
        return Ok(image.clone());
    }

    // 6. 平坦底色用色彩護欄修補（杜絕受保護邊框線被拉進來滲色），紋理底色走指定 method
    let mut out = image.clone();
    let (diversity, _) = edge_diversity(image, wbox, 15);
    if bg_ratio >= 0.55 || diversity < 0.25 {
        inpaint::inpaint_mask_color_guarded(&mut out, &wm_mask, ref_bg, 38);
    } else {
        inpaint_mask_in_place(&mut out, &wm_mask, method);
    }
    Ok(out)
}

fn avg_rgb(pixels: &[[u8; 3]]) -> [u8; 3] {
    if pixels.is_empty() {
        return [0, 0, 0];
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_matches_python_hardcoded_values() {
        // 2867x1600 是 Python 版的基準，換算結果必須與硬編碼的數字完全相同
        let bbox = watermark_box(2867, 1600).unwrap();
        assert_eq!(
            (bbox.left, bbox.top, bbox.right, bbox.bottom),
            (2627, 1536, 2863, 1598)
        );
    }

    #[test]
    fn box_scales_with_dpi() {
        // 200 dpi：2867*200/150 ≈ 3823、1600*200/150 ≈ 2134
        let bbox = watermark_box(3823, 2134).unwrap();
        let ratio = 3823.0 / BASE_WIDTH;
        assert_eq!(bbox.left, (2627.0f64 * ratio).floor() as i64);
        assert_eq!(bbox.right, (2863.0f64 * ratio).ceil() as i64);
        assert!(bbox.right <= 3823, "右邊界不可超出影像");
    }

    #[test]
    fn aspect_mismatch_is_rejected() {
        let error = watermark_box(1000, 1000).unwrap_err();
        assert!(matches!(error, Error::AspectMismatch { .. }));
        // 1% 以內可接受
        assert!(watermark_box(2867, 1610).is_ok());
    }

    #[test]
    fn flat_background_takes_the_fast_path() {
        // 完全純色 → 多樣性 0 → 直接填色，不需修補
        let img = RgbImage::filled(2867, 1600, [240, 240, 240]);
        let out = inpaint_watermark(&img, InpaintMethod::Onion).unwrap();
        assert_eq!(out, img);
    }
}
