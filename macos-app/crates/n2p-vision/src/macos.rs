//! macOS Vision framework 的實際呼叫。
//!
//! 走 `VNImageRequestHandler initWithData:options:` —— 直接餵 PNG bytes，
//! 省掉 CGImage 的整條管線（也因此不需要 objc2-core-graphics）。

use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSError, NSRange, NSString};
use objc2_vision::{
    VNImageRequestHandler, VNRecognizeTextRequest, VNRecognizedText, VNRecognizedTextObservation,
    VNRequest, VNRequestTextRecognitionLevel,
};

use crate::{Error, Observation, Result, VisionConfig};

pub fn recognize_png(png: &[u8], config: &VisionConfig) -> Result<Vec<Observation>> {
    let request = VNRecognizeTextRequest::new();
    request.setRecognitionLevel(if config.accurate {
        VNRequestTextRecognitionLevel::Accurate
    } else {
        VNRequestTextRecognitionLevel::Fast
    });
    request.setUsesLanguageCorrection(config.language_correction);
    request.setMinimumTextHeight(config.minimum_text_height);

    let languages: Vec<Retained<NSString>> = config
        .languages
        .iter()
        .map(|language| NSString::from_str(language))
        .collect();
    if !languages.is_empty() {
        request.setRecognitionLanguages(&NSArray::from_retained_slice(&languages));
    }

    let data = NSData::with_bytes(png);
    let options = NSDictionary::new();
    // SAFETY: `initWithData:options:` 只讀取我們持有的 data 與 options，且兩者存活到呼叫結束。
    let handler = VNImageRequestHandler::initWithData_options(
        VNImageRequestHandler::alloc(),
        &data,
        &options,
    );

    let requests: Retained<NSArray<VNRequest>> = {
        let upstream: &VNRequest = &request;
        NSArray::from_slice(&[upstream])
    };

    handler
        .performRequests_error(&requests)
        .map_err(|error: Retained<NSError>| Error::Vision(error.to_string()))?;

    let results = request
        .results()
        .ok_or_else(|| Error::Vision("Vision 沒有回傳結果".into()))?;

    let mut observations = Vec::with_capacity(results.len());
    for index in 0..results.len() {
        let observation: Retained<VNRecognizedTextObservation> = results.objectAtIndex(index);
        let candidates = observation.topCandidates(1);
        if candidates.is_empty() {
            continue;
        }
        let best = candidates.objectAtIndex(0);
        let text = best.string().to_string();
        let confidence = best.confidence();
        let rect = unsafe { observation.boundingBox() };

        // Vision 的原點在左下、y 向上；轉成左上、y 向下。
        let bbox_norm = cg_rect_to_top_left(
            rect.origin.x,
            rect.origin.y,
            rect.size.width,
            rect.size.height,
        );
        let char_boxes_norm = extract_char_boxes(&best, &text, bbox_norm);

        observations.push(Observation {
            text,
            confidence,
            bbox_norm,
            char_boxes_norm,
        });
    }

    Ok(observations)
}

#[inline]
fn cg_rect_to_top_left(x: f64, y: f64, w: f64, h: f64) -> (f64, f64, f64, f64) {
    let x = x.clamp(0.0, 1.0);
    let y_top = (1.0 - (y + h)).clamp(0.0, 1.0);
    let w = w.max(0.0).min(1.0 - x);
    let h = h.max(0.0).min(1.0 - y_top);
    (x, y_top, w, h)
}

/// 查詢每個字元的正規化邊界框；空白或 Vision 回傳失敗時在鄰居與整行框之間線性內插。
fn extract_char_boxes(
    best: &VNRecognizedText,
    text: &str,
    obs_bbox: (f64, f64, f64, f64),
) -> Vec<(char, (f64, f64, f64, f64))> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }

    let mut raw: Vec<Option<(f64, f64, f64, f64)>> = Vec::with_capacity(chars.len());
    let mut utf16_offset = 0usize;
    for &ch in &chars {
        let len = ch.len_utf16();
        let box_opt = if ch.is_whitespace() {
            None
        } else {
            let range = NSRange {
                location: utf16_offset,
                length: len,
            };
            // SAFETY: `range` 以 `ch.len_utf16()` 追蹤 UTF-16 偏移，保證落在 `best.string()` 範圍內。
            match unsafe { best.boundingBoxForRange_error(range) } {
                Ok(rect_obs) => {
                    let r = unsafe { rect_obs.boundingBox() };
                    if r.size.width > 1e-6 && r.size.height > 1e-6 {
                        Some(cg_rect_to_top_left(
                            r.origin.x,
                            r.origin.y,
                            r.size.width,
                            r.size.height,
                        ))
                    } else {
                        None
                    }
                }
                Err(_) => None,
            }
        };
        raw.push(box_opt);
        utf16_offset += len;
    }

    interpolate_missing_char_boxes(&chars, &raw, obs_bbox)
}

/// 將缺失的字元框線性內插填滿（支援水平與垂直文字）。
pub(crate) fn interpolate_missing_char_boxes(
    chars: &[char],
    raw: &[Option<(f64, f64, f64, f64)>],
    obs_bbox: (f64, f64, f64, f64),
) -> Vec<(char, (f64, f64, f64, f64))> {
    let n = chars.len();
    if n == 0 {
        return Vec::new();
    }
    let (ox, oy, ow, oh) = obs_bbox;
    let is_vertical = oh > ow * 1.6 && n >= 2;

    let mut result = vec![(0.0, 0.0, 0.0, 0.0); n];
    let mut i = 0;
    while i < n {
        if let Some(b) = raw[i] {
            result[i] = b;
            i += 1;
            continue;
        }
        // 找到一段連續缺失的區間 [i, j)
        let start = i;
        while i < n && raw[i].is_none() {
            i += 1;
        }
        let end = i;
        let count = (end - start) as f64;
        let prev = if start > 0 { raw[start - 1] } else { None };
        let next = if end < n { raw[end] } else { None };

        if is_vertical {
            let y0 = prev.map_or(oy, |b| b.1 + b.3);
            let y1 = next.map_or(oy + oh, |b| b.1);
            let span = (y1 - y0).max(0.0);
            let step = span / count;
            let (x_ref, w_ref) = match (prev, next) {
                (Some(p), Some(nx)) => ((p.0 + nx.0) * 0.5, (p.2 + nx.2) * 0.5),
                (Some(p), None) => (p.0, p.2),
                (None, Some(nx)) => (nx.0, nx.2),
                (None, None) => (ox, ow),
            };
            for k in 0..(end - start) {
                result[start + k] = (x_ref, y0 + step * k as f64, w_ref, step.max(1e-6));
            }
        } else {
            let x0 = prev.map_or(ox, |b| b.0 + b.2);
            let x1 = next.map_or(ox + ow, |b| b.0);
            let span = (x1 - x0).max(0.0);
            let step = span / count;
            let (y_ref, h_ref) = match (prev, next) {
                (Some(p), Some(nx)) => ((p.1 + nx.1) * 0.5, (p.3 + nx.3) * 0.5),
                (Some(p), None) => (p.1, p.3),
                (None, Some(nx)) => (nx.1, nx.3),
                (None, None) => (oy, oh),
            };
            for k in 0..(end - start) {
                result[start + k] = (x0 + step * k as f64, y_ref, step.max(1e-6), h_ref);
            }
        }
    }

    chars.iter().copied().zip(result).collect()
}
