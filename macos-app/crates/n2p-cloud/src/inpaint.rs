//! 遮罩合成式生成背景修補（Mask-Composited Generative Background Cleanup）。
//!
//! 透過 Gemini 影像生成模型（預設 `gemini-2.5-flash-image`）移除文字與浮水印，
//! 再透過 [`composite_feathered`] **僅在 `erase_mask` 內部**以平滑羽化權重融回原圖，
//! 確保 100% 未遮罩的插畫與照片像素與原圖逐位元一致。

use image::imageops::FilterType;
use n2p_core::RgbImage;
use n2p_image::Mask;
use serde_json::{Value, json};

use crate::b64;
use crate::config::CloudConfig;
use crate::http;
use crate::{Error, Result};

/// 預設遮罩邊緣羽化寬度（像素）。
pub const DEFAULT_FEATHER_PX: u32 = 4;

/// 上傳給生成式修補模型的最大影像寬度（像素）。
const MAX_INPAINT_UPLOAD_WIDTH: u32 = 2048;

/// 呼叫 Gemini 影像模型移除文字與浮水印，再僅於 `erase_mask` 內部以羽化遮罩合成回原圖。
pub fn inpaint_masked_regions_with_gemini(
    original: &RgbImage,
    erase_mask: &Mask,
    config: &CloudConfig,
) -> Result<RgbImage> {
    if original.width != erase_mask.width || original.height != erase_mask.height {
        return Err(Error::DimensionMismatch {
            expected: (original.width, original.height),
            actual: (erase_mask.width, erase_mask.height),
        });
    }
    if erase_mask.is_empty() {
        return Ok(original.clone());
    }

    let api_key = config.validated_api_key()?;
    let request_body = build_inpaint_request_body(original)?;
    let response = http::post_gemini_json(&config.image_model, api_key, &request_body)?;
    let generated = decode_generated_image(&response, original.width, original.height)?;
    Ok(composite_feathered(
        original,
        &generated,
        erase_mask,
        DEFAULT_FEATHER_PX,
    ))
}

/// 建構 Gemini 影像修補 `generateContent` JSON 請求體。
pub fn build_inpaint_request_body(original: &RgbImage) -> Result<Value> {
    let png_bytes = crate::refine::encode_png_max_width(original, MAX_INPAINT_UPLOAD_WIDTH)?;
    let image_b64 = b64::encode(&png_bytes);
    let prompt = "Remove all text, numbers, bullet markers, highlighter strokes behind text, and watermarks from this presentation slide image. \
                  Cleanly reconstruct the underlying background color, gradient, texture, or container surface where the text was removed. \
                  Preserve every illustration, character, photo, icon, panel border, shape, and color outside text areas identically without shifting layout or cropping.";

    Ok(json!({
        "contents": [{
            "role": "user",
            "parts": [
                { "text": prompt },
                {
                    "inlineData": {
                        "mimeType": "image/png",
                        "data": image_b64
                    }
                }
            ]
        }],
        "generationConfig": {
            "responseModalities": ["IMAGE", "TEXT"]
        }
    }))
}

fn decode_generated_image(response: &Value, target_w: u32, target_h: u32) -> Result<RgbImage> {
    let parts = response
        .pointer("/candidates/0/content/parts")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::InvalidResponse("影像回應缺少 candidates[0].content.parts".into()))?;

    let b64_data = parts
        .iter()
        .find_map(|part| {
            part.pointer("/inlineData/data")
                .or_else(|| part.pointer("/inline_data/data"))
                .and_then(Value::as_str)
        })
        .ok_or_else(|| Error::InvalidResponse("Gemini 影像回應未包含 inlineData 圖片".into()))?;

    let raw_bytes = b64::decode(b64_data)?;
    let dynamic = image::load_from_memory(&raw_bytes)
        .map_err(|e| Error::Image(format!("解碼 Gemini 回傳影像失敗：{e}")))?;
    let rgb_buf = dynamic.to_rgb8();
    let resized = if rgb_buf.width() == target_w && rgb_buf.height() == target_h {
        rgb_buf
    } else {
        image::imageops::resize(&rgb_buf, target_w, target_h, FilterType::Lanczos3)
    };
    RgbImage::from_raw(resized.width(), resized.height(), resized.into_raw())
        .map_err(|e| Error::Image(e.to_string()))
}

/// 僅在 `mask` 內部將 `generated` 以平滑羽化權重融合進 `original`。
///
/// - 遮罩外像素（`!mask.get(x, y)`）：alpha = `0.0`，**100% 與 `original` 逐位元相同**。
/// - 遮罩內距離邊界 `>= feather_px + 1` 的深層像素：alpha = `1.0`，**完全等於 `generated`**。
/// - 遮罩內邊界帶（距離 `1..=feather_px`）：沿精確歐氏距離以 smoothstep 從 `0.0` 平滑過渡到 `1.0`。
pub fn composite_feathered(
    original: &RgbImage,
    generated: &RgbImage,
    mask: &Mask,
    feather_px: u32,
) -> RgbImage {
    let width = original.width;
    let height = original.height;
    if width == 0 || height == 0 || mask.is_empty() {
        return original.clone();
    }

    let aligned_generated;
    let gen_ref = if generated.width == width && generated.height == height {
        generated
    } else {
        aligned_generated = resize_rgb_exact(generated, width, height);
        &aligned_generated
    };

    let mut out = original.clone();

    if feather_px == 0 {
        let mw = mask.width.min(width);
        let mh = mask.height.min(height);
        for y in 0..mh {
            for x in 0..mw {
                if mask.get(x, y) {
                    out.set_pixel(x, y, gen_ref.pixel(x, y));
                }
            }
        }
        return out;
    }

    let dist_sq = euclidean_distance_sq_to_outside(mask, width, height);
    let ramp = feather_px as f32 + 1.0;
    let ramp_sq = ramp * ramp;

    for y in 0..height {
        let row_offset = (y as usize) * (width as usize);
        for x in 0..width {
            let in_mask = x < mask.width && y < mask.height && mask.get(x, y);
            if !in_mask {
                // 遮罩外保留原圖像素，不進行任何浮點運算以確保逐位元一致。
                continue;
            }
            let d2 = dist_sq[row_offset + (x as usize)];
            if d2 >= ramp_sq {
                out.set_pixel(x, y, gen_ref.pixel(x, y));
                continue;
            }
            let t = (d2.sqrt() / ramp).clamp(0.0, 1.0);
            let alpha = t * t * (3.0 - 2.0 * t);
            let inv = 1.0 - alpha;
            let orig_px = original.pixel(x, y);
            let gen_px = gen_ref.pixel(x, y);
            let blended = [
                blend_channel(orig_px[0], gen_px[0], inv, alpha),
                blend_channel(orig_px[1], gen_px[1], inv, alpha),
                blend_channel(orig_px[2], gen_px[2], inv, alpha),
            ];
            out.set_pixel(x, y, blended);
        }
    }

    out
}

#[inline]
fn blend_channel(orig: u8, gen_val: u8, inv_alpha: f32, alpha: f32) -> u8 {
    let v = (orig as f32) * inv_alpha + (gen_val as f32) * alpha;
    v.round().clamp(0.0, 255.0) as u8
}

fn resize_rgb_exact(src: &RgbImage, target_w: u32, target_h: u32) -> RgbImage {
    let Some(buf) = image::RgbImage::from_raw(src.width, src.height, src.data.clone()) else {
        return RgbImage::new(target_w, target_h);
    };
    let resized = image::imageops::resize(&buf, target_w, target_h, FilterType::Lanczos3);
    RgbImage::from_raw(resized.width(), resized.height(), resized.into_raw())
        .unwrap_or_else(|_| RgbImage::new(target_w, target_h))
}

/// Felzenszwalb & Huttenlocher `O(W * H)` 精確二維平方歐氏距離變換：
/// 計算每個遮罩內像素到最近「遮罩外像素」的平方歐氏距離。
fn euclidean_distance_sq_to_outside(mask: &Mask, width: u32, height: u32) -> Vec<f32> {
    const INF: f32 = 1.0e20;
    let w = width as usize;
    let h = height as usize;
    let mut grid = vec![0.0f32; w * h];

    let mut has_outside = false;
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let in_mask =
                (x as u32) < mask.width && (y as u32) < mask.height && mask.get(x as u32, y as u32);
            if in_mask {
                grid[row + x] = INF;
            } else {
                has_outside = true;
            }
        }
    }

    if !has_outside {
        return grid;
    }

    let max_dim = w.max(h);
    let mut f = vec![0.0f32; max_dim];
    let mut d = vec![0.0f32; max_dim];
    let mut v = vec![0usize; max_dim];
    let mut z = vec![0.0f32; max_dim + 1];

    // 先沿垂直方向（各欄）計算 1D 距離變換
    for x in 0..w {
        for y in 0..h {
            f[y] = grid[y * w + x];
        }
        edt_1d(&f[..h], &mut d[..h], &mut v[..h], &mut z[..=h]);
        for y in 0..h {
            grid[y * w + x] = d[y];
        }
    }

    // 再沿水平方向（各列）計算 1D 距離變換
    for y in 0..h {
        let row = y * w;
        f[..w].copy_from_slice(&grid[row..row + w]);
        edt_1d(&f[..w], &mut d[..w], &mut v[..w], &mut z[..=w]);
        grid[row..row + w].copy_from_slice(&d[..w]);
    }

    grid
}

/// 一維平方歐氏距離變換（下包絡拋物線演算法）。
fn edt_1d(f: &[f32], d: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;

    for q in 1..n {
        let fq = f[q];
        if fq >= 1.0e19 {
            continue;
        }
        let qf = q as f32;
        let mut s;
        loop {
            let r = v[k];
            let rf = r as f32;
            let fr = f[r];
            if fr >= 1.0e19 {
                if k == 0 {
                    v[0] = q;
                    z[0] = f32::NEG_INFINITY;
                    z[1] = f32::INFINITY;
                    break;
                }
                k -= 1;
                continue;
            }
            s = ((fq + qf * qf) - (fr + rf * rf)) / (2.0 * (qf - rf));
            if s <= z[k] {
                if k == 0 {
                    v[0] = q;
                    z[0] = f32::NEG_INFINITY;
                    z[1] = f32::INFINITY;
                    break;
                }
                k -= 1;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f32::INFINITY;
                break;
            }
        }
    }

    let mut cur = 0usize;
    for (q, dst) in d.iter_mut().enumerate() {
        let qf = q as f32;
        while z[cur + 1] < qf {
            cur += 1;
        }
        let r = v[cur];
        let fr = f[r];
        if fr >= 1.0e19 {
            *dst = 1.0e20;
        } else {
            let diff = qf - (r as f32);
            *dst = diff * diff + fr;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use n2p_core::BBox;

    #[test]
    fn composite_feathered_preserves_outside_blends_boundary_and_uses_generated_deep_inside() {
        let w = 40u32;
        let h = 40u32;

        // 建立帶紋理的原圖，驗證遮罩外逐位元一致（不是只測單色）。
        let mut original = RgbImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                original.set_pixel(x, y, [(x * 5) as u8, (y * 6) as u8, ((x + y) * 3) as u8]);
            }
        }
        let generated = RgbImage::filled(w, h, [250, 240, 230]);

        // 遮罩：[10, 30) x [10, 30)
        let mask = Mask::from_bbox(w, h, BBox::new(10, 10, 30, 30));
        let out = composite_feathered(&original, &generated, &mask, 4);

        // 1. 遮罩外 100% 與原圖逐位元相同
        for y in 0..h {
            for x in 0..w {
                if !mask.get(x, y) {
                    assert_eq!(
                        out.pixel(x, y),
                        original.pixel(x, y),
                        "outside pixel ({x}, {y}) must be bit-identical to original"
                    );
                }
            }
        }

        // 2. 遮罩深層內部（距離邊界 >= feather_px + 1 = 5，例如 14..26 x 14..26）完全等於 generated
        for y in 14..26 {
            for x in 14..26 {
                assert_eq!(
                    out.pixel(x, y),
                    generated.pixel(x, y),
                    "deep interior pixel ({x}, {y}) must equal generated"
                );
            }
        }

        // 3. 邊界漸層帶（y = 20，x = 9 為遮罩外 d=0，x = 10..=13 為羽化帶 d=1..=4，x = 14 為滿權重 d=5）
        let mut prev_r = 0u8;
        for (idx, x) in (9..=14).enumerate() {
            let r = out.pixel(x, 20)[0];
            if idx > 0 {
                assert!(
                    r > prev_r,
                    "feather ramp should increase strictly across boundary at x={x}: prev={prev_r}, cur={r}"
                );
            }
            prev_r = r;
        }
        assert_eq!(out.pixel(9, 20), original.pixel(9, 20));
        assert_eq!(out.pixel(14, 20), generated.pixel(14, 20));
    }

    #[test]
    fn composite_feathered_mask_touching_image_border_does_not_fade_at_edge() {
        let original = RgbImage::filled(20, 20, [10, 20, 30]);
        let generated = RgbImage::filled(20, 20, [220, 230, 240]);
        // 遮罩緊貼左上角 (0, 0)..(12, 12)
        let mask = Mask::from_bbox(20, 20, BBox::new(0, 0, 12, 12));
        let out = composite_feathered(&original, &generated, &mask, 4);

        // (0, 0) 距離最近的遮罩外像素 (12, 0) / (0, 12) 為 12 >= 5，不應在畫布邊緣誤羽化
        assert_eq!(out.pixel(0, 0), generated.pixel(0, 0));
        // 遮罩外仍與原圖逐位元一致
        assert_eq!(out.pixel(12, 0), original.pixel(12, 0));
        assert_eq!(out.pixel(19, 19), original.pixel(19, 19));
    }

    #[test]
    fn composite_feathered_zero_feather_is_hard_mask() {
        let original = RgbImage::filled(10, 10, [10, 20, 30]);
        let generated = RgbImage::filled(10, 10, [200, 210, 220]);
        let mask = Mask::from_bbox(10, 10, BBox::new(3, 3, 7, 7));

        let out = composite_feathered(&original, &generated, &mask, 0);
        for y in 0..10 {
            for x in 0..10 {
                let expected = if mask.get(x, y) {
                    [200, 210, 220]
                } else {
                    [10, 20, 30]
                };
                assert_eq!(out.pixel(x, y), expected);
            }
        }
    }

    #[test]
    fn decode_generated_image_resizes_to_original_dimensions() {
        let small = RgbImage::filled(20, 10, [12, 34, 56]);
        let png = small.to_png().unwrap();
        let response = json!({
            "candidates": [{
                "content": {
                    "parts": [{
                        "inlineData": {
                            "mimeType": "image/png",
                            "data": b64::encode(&png)
                        }
                    }]
                }
            }]
        });

        let decoded = decode_generated_image(&response, 40, 20).unwrap();
        assert_eq!(decoded.width, 40);
        assert_eq!(decoded.height, 20);
        assert_eq!(decoded.pixel(20, 10), [12, 34, 56]);
    }
}
