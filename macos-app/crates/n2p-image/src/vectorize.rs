//! 透明去背前景切圖（含邊緣反混色去毛邊）與純 Rust `vtracer` 向量化（SVG）。

use std::collections::HashMap;
use std::io::Cursor;

use image::{ImageEncoder, Rgba, RgbaImage, codecs::png::PngEncoder};
use n2p_core::{BBox, RgbImage};

use crate::mask::Mask;
use crate::textmask::color_distance;

/// 最大可向量化像素面積（僅對中小尺寸扁平圖示／標籤向量化，避免 3D 漸層卡片被 posterize 甚至破洞）。
const MAX_SVG_PIXELS: usize = 120_000;

/// 依 `mask` 裁切 `bbox` 內的前景物件並做邊緣色彩反混色（Alpha Unmixing），
/// 回傳 `(rgba_png_bytes, image::RgbaImage)`。
///
/// 原理：遮罩邊緣像素通常是前景色 `F` 與背景色 `B` 的線性混色 `C = α·F + (1-α)·B`。
/// 若直接輸出原 RGB 搭配半透明或硬邊 alpha，搬移物件到異色底時會出現一圈白邊／彩邊；
/// 反解 `α` 並還原 `F = (C - (1-α)·B) / α` 可大幅消除毛邊。
pub fn rgba_cutout_unmixed(
    image: &RgbImage,
    mask: &Mask,
    bbox: BBox,
    bg_hint: Option<[u8; 3]>,
) -> (Vec<u8>, RgbaImage) {
    let bbox = bbox.clamp(image.width as i64, image.height as i64);
    let w = bbox.width().max(0) as u32;
    let h = bbox.height().max(0) as u32;
    if w == 0 || h == 0 {
        let empty = RgbaImage::new(1, 1);
        let png = encode_rgba_png(&empty);
        return (png, empty);
    }

    let global_bg = bg_hint.unwrap_or_else(|| estimate_cutout_bg(image, mask, bbox));
    let tile_bgs = if bg_hint.is_some() {
        None
    } else {
        Some(estimate_cutout_bg_grid(image, mask, bbox, global_bg))
    };

    // 先分類每個像素：深內部（距離非遮罩像素 >= 2px）vs 2px 邊界反混色帶
    let wu = w as usize;
    let hu = h as usize;
    let mut local_mask = vec![false; wu * hu];
    for y in 0..hu {
        for x in 0..wu {
            local_mask[y * wu + x] =
                mask.get((bbox.left + x as i64) as u32, (bbox.top + y as i64) as u32);
        }
    }
    let mut is_interior = vec![false; wu * hu];
    for y in 0..hu {
        for x in 0..wu {
            let idx = y * wu + x;
            if !local_mask[idx] {
                continue;
            }
            if x >= 2 && x + 2 < wu && y >= 2 && y + 2 < hu {
                let mut all_in = true;
                'r2: for dy in -2i64..=2 {
                    for dx in -2i64..=2 {
                        if dx.abs() + dy.abs() > 3 {
                            continue;
                        }
                        if !local_mask[(y as i64 + dy) as usize * wu + (x as i64 + dx) as usize] {
                            all_in = false;
                            break 'r2;
                        }
                    }
                }
                is_interior[idx] = all_in;
            }
        }
    }

    let mut rgba = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 0]));
    for y in 0..hu {
        for x in 0..wu {
            let idx = y * wu + x;
            if !local_mask[idx] {
                continue;
            }
            let px = image.pixel((bbox.left + x as i64) as u32, (bbox.top + y as i64) as u32);
            if is_interior[idx] {
                rgba.put_pixel(x as u32, y as u32, Rgba([px[0], px[1], px[2], 255]));
                continue;
            }

            let bg = match &tile_bgs {
                Some(grid) => {
                    let tx = (x * 4 / wu.max(1)).min(3);
                    let ty = (y * 4 / hu.max(1)).min(3);
                    grid[ty * 4 + tx]
                }
                None => global_bg,
            };
            let bg_f = [bg[0] as f64, bg[1] as f64, bg[2] as f64];

            // 邊界像素：搜尋 3px 內最近的深內部像素估算純前景色 F
            let mut best_fg: Option<[u8; 3]> = None;
            let mut best_d2 = i64::MAX;
            for dy in -3i64..=3 {
                for dx in -3i64..=3 {
                    let nx = x as i64 + dx;
                    let ny = y as i64 + dy;
                    if nx < 0 || ny < 0 || nx >= wu as i64 || ny >= hu as i64 {
                        continue;
                    }
                    let nidx = ny as usize * wu + nx as usize;
                    if is_interior[nidx] {
                        let d2 = dx * dx + dy * dy;
                        if d2 < best_d2 {
                            best_d2 = d2;
                            best_fg =
                                Some(image.pixel((bbox.left + nx) as u32, (bbox.top + ny) as u32));
                        }
                    }
                }
            }

            let Some(fg) = best_fg else {
                // 細線（沒有 4-連通內部像素）：依與底色距離給出柔和不透明度
                let d_bg = color_distance(px, bg);
                let alpha = (d_bg / 45.0).clamp(0.0, 1.0);
                if alpha <= 0.08 {
                    continue;
                }
                rgba.put_pixel(
                    x as u32,
                    y as u32,
                    Rgba([px[0], px[1], px[2], (alpha * 255.0).round() as u8]),
                );
                continue;
            };

            let c_f = [px[0] as f64, px[1] as f64, px[2] as f64];
            let f_f = [fg[0] as f64, fg[1] as f64, fg[2] as f64];
            let fb = [f_f[0] - bg_f[0], f_f[1] - bg_f[1], f_f[2] - bg_f[2]];
            let cb = [c_f[0] - bg_f[0], c_f[1] - bg_f[1], c_f[2] - bg_f[2]];
            let fb_len_sq = fb[0] * fb[0] + fb[1] * fb[1] + fb[2] * fb[2];
            if fb_len_sq < 25.0 {
                // 前景本身就跟背景幾乎同色，直接保留原色不透明
                rgba.put_pixel(x as u32, y as u32, Rgba([px[0], px[1], px[2], 255]));
                continue;
            }
            let alpha =
                ((cb[0] * fb[0] + cb[1] * fb[1] + cb[2] * fb[2]) / fb_len_sq).clamp(0.0, 1.0);
            if alpha <= 0.08 {
                continue;
            }
            let unmix = |c: f64, b: f64| -> u8 {
                ((c - (1.0 - alpha) * b) / alpha).round().clamp(0.0, 255.0) as u8
            };
            let ur = unmix(c_f[0], bg_f[0]);
            let ug = unmix(c_f[1], bg_f[1]);
            let ub = unmix(c_f[2], bg_f[2]);
            let ua = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            rgba.put_pixel(x as u32, y as u32, Rgba([ur, ug, ub, ua]));
        }
    }

    let png = encode_rgba_png(&rgba);
    (png, rgba)
}

/// 透過純 Rust `vtracer` 將圖示／扁平圖形 RGBA 切圖轉成乾淨的 SVG bytes。
///
/// 會在以下情況回傳 `None`（交回點陣嵌入）：
/// * 尺寸為空或像素總數超過 `500_000`
/// * 不透明像素過少（`< 16`）
/// * 色彩多樣性屬於自然照片／複雜漸層（4-bit 量化色數過高且前 16 主色覆蓋率偏低）
pub fn trace_rgba_to_svg(rgba: &RgbaImage) -> Option<Vec<u8>> {
    let w = rgba.width() as usize;
    let h = rgba.height() as usize;
    if w == 0 || h == 0 || w.saturating_mul(h) > MAX_SVG_PIXELS {
        return None;
    }

    // 色彩多樣性守門：同時檢查 4-bit 細分桶數（擋掉多色漸層／3D 材質插畫）與 3-bit 粗分主色集中度
    // （容許小尺寸 JPEG 圖示的邊緣抗鋸齒雜訊）。
    let mut opaque_count = 0usize;
    let mut buckets_3bit: HashMap<(u8, u8, u8), usize> = HashMap::new();
    let mut buckets_4bit: std::collections::HashSet<(u8, u8, u8)> =
        std::collections::HashSet::new();
    for px in rgba.pixels() {
        if px[3] < 128 {
            continue;
        }
        opaque_count += 1;
        *buckets_3bit
            .entry((px[0] >> 5, px[1] >> 5, px[2] >> 5))
            .or_insert(0) += 1;
        buckets_4bit.insert((px[0] >> 4, px[1] >> 4, px[2] >> 4));
    }
    if opaque_count < 16 || buckets_4bit.len() > 220 {
        return None;
    }

    let unique_buckets = buckets_3bit.len();
    if unique_buckets > 48 {
        let mut counts: Vec<usize> = buckets_3bit.into_values().collect();
        counts.sort_unstable_by(|a, b| b.cmp(a));
        let top12: usize = counts.iter().take(12).sum();
        let top12_ratio = top12 as f64 / opaque_count as f64;
        if top12_ratio < 0.72 {
            return None;
        }
    }

    // 二值化 alpha 送入 vtracer（vtracer 僅對 a==0 做透明去背，半透明邊緣會產生雜點路徑）
    let mut pixels = Vec::with_capacity(w * h * 4);
    for px in rgba.pixels() {
        if px[3] < 128 {
            pixels.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            pixels.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
    }

    let color_image = vtracer::ColorImage {
        pixels,
        width: w,
        height: h,
    };
    let mut config = vtracer::Config::from_preset(vtracer::Preset::Poster);
    config.filter_speckle = 4;
    config.color_precision = 6;
    config.layer_difference = 16;

    let svg = vtracer::convert(color_image, config).ok()?;
    let text = svg.to_string();
    if !text.contains("<svg") || !text.contains("<path") {
        return None;
    }
    Some(text.into_bytes())
}

/// 在 `bbox` 外擴 12px 內建立 `4×4` 區域外圍背景色網格，讓漸層／暗角底上的邊緣反混色更準確。
fn estimate_cutout_bg_grid(
    image: &RgbImage,
    mask: &Mask,
    bbox: BBox,
    fallback: [u8; 3],
) -> [[u8; 3]; 16] {
    let outer = BBox::new(
        bbox.left - 12,
        bbox.top - 12,
        bbox.right + 12,
        bbox.bottom + 12,
    )
    .clamp(image.width as i64, image.height as i64);
    let ow = outer.width().max(1);
    let oh = outer.height().max(1);
    type BucketMap = HashMap<(u8, u8, u8), (usize, [u64; 3])>;
    let mut grids: [BucketMap; 16] = std::array::from_fn(|_| HashMap::new());

    for y in outer.top..outer.bottom {
        let ty = (((y - outer.top) * 4) / oh).clamp(0, 3) as usize;
        for x in outer.left..outer.right {
            if mask.get(x as u32, y as u32) {
                continue;
            }
            let tx = (((x - outer.left) * 4) / ow).clamp(0, 3) as usize;
            let p = image.pixel(x as u32, y as u32);
            let key = (p[0] / 12, p[1] / 12, p[2] / 12);
            let e = grids[ty * 4 + tx].entry(key).or_insert((0, [0; 3]));
            e.0 += 1;
            e.1[0] += p[0] as u64;
            e.1[1] += p[1] as u64;
            e.1[2] += p[2] as u64;
        }
    }

    std::array::from_fn(|i| match grids[i].values().max_by_key(|(c, _)| *c) {
        Some(&(count, sum)) if count >= 8 => [
            (sum[0] / count as u64) as u8,
            (sum[1] / count as u64) as u8,
            (sum[2] / count as u64) as u8,
        ],
        _ => fallback,
    })
}

fn estimate_cutout_bg(image: &RgbImage, mask: &Mask, bbox: BBox) -> [u8; 3] {
    let outer = BBox::new(bbox.left - 4, bbox.top - 4, bbox.right + 4, bbox.bottom + 4)
        .clamp(image.width as i64, image.height as i64);
    let mut buckets: HashMap<(u8, u8, u8), (usize, [u64; 3])> = HashMap::new();
    for y in outer.top..outer.bottom {
        for x in outer.left..outer.right {
            if mask.get(x as u32, y as u32) {
                continue;
            }
            let p = image.pixel(x as u32, y as u32);
            let key = (p[0] / 12, p[1] / 12, p[2] / 12);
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

fn encode_rgba_png(rgba: &RgbaImage) -> Vec<u8> {
    let mut bytes = Vec::new();
    let encoder = PngEncoder::new(Cursor::new(&mut bytes));
    let _ = encoder.write_image(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
        image::ExtendedColorType::Rgba8,
    );
    bytes
}
