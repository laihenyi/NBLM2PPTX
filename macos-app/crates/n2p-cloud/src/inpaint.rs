//! 遮罩合成式生成背景修補（Mask-Composited Generative Background Cleanup）。
//!
//! 透過 Gemini 影像生成模型（預設 `gemini-2.5-flash-image`）移除文字與浮水印，
//! 再透過 [`composite_feathered`] **僅在 `erase_mask` 內部**以平滑羽化權重融回原圖，
//! 確保 100% 未遮罩的插畫與照片像素與原圖逐位元一致。

use image::imageops::FilterType;
use n2p_core::RgbImage;
use n2p_image::Mask;
use n2p_image::composite::{DEFAULT_FEATHER_PX, composite_feathered};
use serde_json::{Value, json};

use crate::b64;
use crate::config::CloudConfig;
use crate::http;
use crate::{Error, Result};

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

#[cfg(test)]
mod tests {
    use super::*;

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
