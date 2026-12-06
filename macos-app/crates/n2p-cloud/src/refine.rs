//! 神經符號語意校對（Neuro-Symbolic Semantic Refinement）。
//!
//! 結合 Gemini 的上下文語意理解與 Apple Vision 的像素級座標：
//! - Gemini 負責錯字修正、段落語意分群、對齊／直排／螢光筆／粗體片段偵測、遺漏文字補救與表格辨識。
//! - 所有關聯到 Vision `observation_ids` 的區塊，其 `bbox_norm` **強制以 Vision 觀測框的精確聯集錨定**，
//!   避免 VLM 估算座標偏移；只有 Vision 完全漏抓的 `missed_blocks` 才退回 Gemini 的 `box_2d / 1000.0`。

use std::collections::HashSet;

use image::imageops::FilterType;
use n2p_core::RgbImage;
use n2p_vision::Observation;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::b64;
use crate::config::CloudConfig;
use crate::http;
use crate::{Error, Result};

/// 上傳給 Gemini 語意校對的最大影像寬度（像素）。
pub const MAX_UPLOAD_WIDTH: u32 = 1600;

/// 段落對齊方式（與 `n2p-layout` 解耦，方便 Wave 2 橋接）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAlign {
    #[default]
    Auto,
    Left,
    Center,
    Right,
}

/// 文字書寫方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudDirection {
    #[default]
    Horizontal,
    VerticalEa,
}

/// 段落內的螢光筆重點片段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudHighlight {
    pub phrase: String,
    pub color_rgb: [u8; 3],
}

/// 語意校對後的文字區塊。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudBlock {
    pub kind: String,
    pub observation_ids: Vec<usize>,
    pub text: String,
    pub lines: Vec<String>,
    /// 正規化邊界框 `(x, y, width, height)`，原點左上、y 向下，值域 `0.0..=1.0`。
    pub bbox_norm: (f64, f64, f64, f64),
    pub align: CloudAlign,
    pub direction: CloudDirection,
    pub bold: Option<bool>,
    pub bold_phrases: Vec<String>,
    pub highlights: Vec<CloudHighlight>,
    pub color_rgb: Option<[u8; 3]>,
    pub bullet: Option<char>,
}

/// 語意偵測到的結構化表格。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudTable {
    /// 正規化邊界框 `(x, y, width, height)`，原點左上、y 向下，值域 `0.0..=1.0`。
    pub bbox_norm: (f64, f64, f64, f64),
    pub rows: Vec<Vec<String>>,
    pub header_fill_rgb: Option<[u8; 3]>,
}

/// 單頁 Gemini 語意校對結果。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CloudPageRefinement {
    pub blocks: Vec<CloudBlock>,
    pub tables: Vec<CloudTable>,
}

/// 解析十六進位色彩字串（支援 `#RRGGBB`、`RRGGBB`、`#RGB`、`RGB`）。
pub fn parse_hex_color(raw: &str) -> Option<[u8; 3]> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some([r, g, b])
        }
        3 => {
            let bytes = hex.as_bytes();
            let r = u8::from_str_radix(std::str::from_utf8(&bytes[0..1]).ok()?, 16).ok()?;
            let g = u8::from_str_radix(std::str::from_utf8(&bytes[1..2]).ok()?, 16).ok()?;
            let b = u8::from_str_radix(std::str::from_utf8(&bytes[2..3]).ok()?, 16).ok()?;
            Some([r * 17, g * 17, b * 17])
        }
        _ => None,
    }
}

/// 使用 Gemini 對單頁投影片與 Vision OCR 觀測結果執行語意校對與座標錨定。
pub fn refine_page_with_gemini(
    image: &RgbImage,
    observations: &[Observation],
    config: &CloudConfig,
) -> Result<CloudPageRefinement> {
    let api_key = config.validated_api_key()?;
    let request_body = build_refine_request_body(image, observations)?;
    let response = http::post_gemini_json(&config.text_model, api_key, &request_body)?;
    let text = extract_response_text(&response)?;
    parse_and_anchor_refinement(&text, observations)
}

/// 建構 Gemini `generateContent` JSON 請求體（含等比縮圖 PNG、索引化 Vision 觀測清單與嚴格 `responseSchema`）。
pub fn build_refine_request_body(image: &RgbImage, observations: &[Observation]) -> Result<Value> {
    let png_bytes = encode_png_max_width(image, MAX_UPLOAD_WIDTH)?;
    let image_b64 = b64::encode(&png_bytes);

    let indexed_obs: Vec<Value> = observations
        .iter()
        .enumerate()
        .map(|(id, obs)| {
            let (x, y, w, h) = obs.bbox_norm;
            json!({
                "id": id,
                "text": obs.text,
                "bbox_norm": [
                    round4(x),
                    round4(y),
                    round4(w),
                    round4(h)
                ]
            })
        })
        .collect();
    let obs_json = serde_json::to_string(&indexed_obs)?;

    let prompt = format!(
        "You are a precision OCR proofreader and slide layout analyzer for Traditional Chinese, Simplified Chinese, Japanese, and English presentation slides.\n\
         Analyze the slide image together with the indexed Apple Vision OCR observations below (coordinates are normalized top-left [x, y, width, height] in 0..1).\n\n\
         Tasks:\n\
         1. Proofread OCR typos in visual context: fix CJK homoglyph/shape errors (e.g., `际友` -> `隊友`), restore em-dash attribution prefixes (`——`), and preserve exact original meaning and Traditional/Simplified script shown in the slide.\n\
         2. Group observation IDs into coherent semantic blocks (`kind`: `title`, `paragraph_title`, `text`, or `footer`). Do NOT merge separate columns, separate cards, or right-aligned attribution lines into unrelated body paragraphs. Keep each line inside `lines` matching the visual line breaks.\n\
         3. For each block, report `align` (`auto`, `left`, `center`, `right`), `direction` (`horizontal` or `vertical_ea` for vertical East Asian text), `bullet` (single bullet char like `•` or null), `bold` (whether the whole block is bold), `bold_phrases` (specific bold substrings inside a non-bold block), `highlights` (`phrase` + `hex_color` like `#FFF176` for highlighted text spans), and `color_hex` (dominant text color like `#1A1A1A`).\n\
         4. Report `missed_blocks` ONLY for real visible text that Apple Vision completely missed (such as vertical manga speech bubbles or stylized callouts), using `box_2d: [ymin, xmin, ymax, xmax]` scaled 0..1000.\n\
         5. Report any structured `tables` with `box_2d: [ymin, xmin, ymax, xmax]` (0..1000), 2D `rows` of cell strings, and optional `header_fill_hex`.\n\n\
         Vision observations:\n{obs_json}"
    );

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
            "temperature": 0.1,
            "responseMimeType": "application/json",
            "responseSchema": refine_response_schema()
        }
    }))
}

fn refine_response_schema() -> Value {
    let highlight_schema = json!({
        "type": "OBJECT",
        "properties": {
            "phrase": { "type": "STRING" },
            "hex_color": { "type": "STRING" }
        },
        "required": ["phrase", "hex_color"]
    });

    json!({
        "type": "OBJECT",
        "properties": {
            "blocks": {
                "type": "ARRAY",
                "items": {
                    "type": "OBJECT",
                    "properties": {
                        "kind": {
                            "type": "STRING",
                            "enum": ["title", "paragraph_title", "text", "footer"]
                        },
                        "observation_ids": {
                            "type": "ARRAY",
                            "items": { "type": "INTEGER" }
                        },
                        "text": { "type": "STRING" },
                        "lines": {
                            "type": "ARRAY",
                            "items": { "type": "STRING" }
                        },
                        "align": {
                            "type": "STRING",
                            "enum": ["auto", "left", "center", "right"]
                        },
                        "direction": {
                            "type": "STRING",
                            "enum": ["horizontal", "vertical_ea"]
                        },
                        "bold": { "type": "BOOLEAN", "nullable": true },
                        "bold_phrases": {
                            "type": "ARRAY",
                            "items": { "type": "STRING" }
                        },
                        "highlights": {
                            "type": "ARRAY",
                            "items": highlight_schema
                        },
                        "color_hex": { "type": "STRING", "nullable": true },
                        "bullet": { "type": "STRING", "nullable": true }
                    },
                    "required": ["kind", "observation_ids", "text", "lines", "align", "direction"]
                }
            },
            "missed_blocks": {
                "type": "ARRAY",
                "items": {
                    "type": "OBJECT",
                    "properties": {
                        "kind": {
                            "type": "STRING",
                            "enum": ["title", "paragraph_title", "text", "footer"]
                        },
                        "box_2d": {
                            "type": "ARRAY",
                            "items": { "type": "NUMBER" }
                        },
                        "text": { "type": "STRING" },
                        "lines": {
                            "type": "ARRAY",
                            "items": { "type": "STRING" }
                        },
                        "align": {
                            "type": "STRING",
                            "enum": ["auto", "left", "center", "right"]
                        },
                        "direction": {
                            "type": "STRING",
                            "enum": ["horizontal", "vertical_ea"]
                        },
                        "bold": { "type": "BOOLEAN", "nullable": true },
                        "bold_phrases": {
                            "type": "ARRAY",
                            "items": { "type": "STRING" }
                        },
                        "highlights": {
                            "type": "ARRAY",
                            "items": {
                                "type": "OBJECT",
                                "properties": {
                                    "phrase": { "type": "STRING" },
                                    "hex_color": { "type": "STRING" }
                                },
                                "required": ["phrase", "hex_color"]
                            }
                        },
                        "color_hex": { "type": "STRING", "nullable": true },
                        "bullet": { "type": "STRING", "nullable": true }
                    },
                    "required": ["kind", "box_2d", "text", "lines", "align", "direction"]
                }
            },
            "tables": {
                "type": "ARRAY",
                "items": {
                    "type": "OBJECT",
                    "properties": {
                        "box_2d": {
                            "type": "ARRAY",
                            "items": { "type": "NUMBER" }
                        },
                        "rows": {
                            "type": "ARRAY",
                            "items": {
                                "type": "ARRAY",
                                "items": { "type": "STRING" }
                            }
                        },
                        "header_fill_hex": { "type": "STRING", "nullable": true }
                    },
                    "required": ["box_2d", "rows"]
                }
            }
        },
        "required": ["blocks", "missed_blocks", "tables"]
    })
}

#[derive(Debug, Deserialize)]
struct RawRefinementPayload {
    #[serde(default)]
    blocks: Vec<RawBlock>,
    #[serde(default)]
    missed_blocks: Vec<RawBlock>,
    #[serde(default)]
    tables: Vec<RawTable>,
}

#[derive(Debug, Deserialize)]
struct RawHighlight {
    #[serde(default)]
    phrase: String,
    #[serde(default, alias = "color", alias = "color_hex")]
    hex_color: String,
}

#[derive(Debug, Deserialize)]
struct RawBlock {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    observation_ids: Vec<usize>,
    #[serde(default)]
    box_2d: Option<[f64; 4]>,
    #[serde(default)]
    text: String,
    #[serde(default)]
    lines: Vec<String>,
    #[serde(default)]
    align: Option<String>,
    #[serde(default)]
    direction: Option<String>,
    #[serde(default)]
    bold: Option<bool>,
    #[serde(default)]
    bold_phrases: Vec<String>,
    #[serde(default)]
    highlights: Vec<RawHighlight>,
    #[serde(default, alias = "color", alias = "text_color")]
    color_hex: Option<String>,
    #[serde(default)]
    bullet: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawTable {
    #[serde(default)]
    box_2d: Option<[f64; 4]>,
    #[serde(default)]
    observation_ids: Vec<usize>,
    #[serde(default)]
    rows: Vec<Vec<String>>,
    #[serde(default, alias = "header_fill", alias = "header_color")]
    header_fill_hex: Option<String>,
}

/// 解析 Gemini 回傳的 JSON，並將每個含有有效 `observation_ids` 的區塊強制錨定至
/// Vision 的像素級精確聯集座標；只有沒有有效 `observation_ids`（例如 `missed_blocks`）
/// 的區塊才使用 Gemini 的 `box_2d / 1000.0`。
pub fn parse_and_anchor_refinement(
    json_str: &str,
    observations: &[Observation],
) -> Result<CloudPageRefinement> {
    let cleaned = strip_markdown_json_fence(json_str);
    let raw: RawRefinementPayload = serde_json::from_str(cleaned)?;

    let mut blocks = Vec::with_capacity(raw.blocks.len() + raw.missed_blocks.len());
    for raw_block in raw.blocks {
        if let Some(block) = convert_raw_block(raw_block, observations, false) {
            blocks.push(block);
        }
    }
    for raw_missed in raw.missed_blocks {
        if let Some(block) = convert_raw_block(raw_missed, observations, true) {
            blocks.push(block);
        }
    }

    let mut tables = Vec::with_capacity(raw.tables.len());
    for raw_table in raw.tables {
        if raw_table.rows.is_empty() {
            continue;
        }
        let bbox_norm = raw_table
            .box_2d
            .and_then(box_2d_to_norm)
            .or_else(|| union_observation_bboxes(&raw_table.observation_ids, observations));
        let Some(bbox_norm) = bbox_norm else {
            continue;
        };
        let header_fill_rgb = raw_table
            .header_fill_hex
            .as_deref()
            .and_then(parse_hex_color);
        tables.push(CloudTable {
            bbox_norm,
            rows: raw_table.rows,
            header_fill_rgb,
        });
    }

    Ok(CloudPageRefinement { blocks, tables })
}

fn convert_raw_block(
    raw: RawBlock,
    observations: &[Observation],
    force_missed: bool,
) -> Option<CloudBlock> {
    let valid_ids = if force_missed {
        Vec::new()
    } else {
        dedup_valid_ids(&raw.observation_ids, observations.len())
    };

    // 座標錨定：只要有有效 observation_ids，一律以 Vision 觀測聯集覆蓋 Gemini box_2d。
    let bbox_norm = if !valid_ids.is_empty() {
        union_observation_bboxes(&valid_ids, observations)?
    } else {
        raw.box_2d.and_then(box_2d_to_norm)?
    };

    let (text, lines) = normalize_text_and_lines(raw.text, raw.lines);
    if text.trim().is_empty() {
        return None;
    }

    let kind = normalize_kind(&raw.kind);
    let align = parse_align(raw.align.as_deref());
    let direction = parse_direction(raw.direction.as_deref());
    let bold_phrases = raw
        .bold_phrases
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let highlights = raw
        .highlights
        .into_iter()
        .filter_map(|h| {
            let phrase = h.phrase.trim().to_owned();
            if phrase.is_empty() {
                return None;
            }
            let color_rgb = parse_hex_color(&h.hex_color)?;
            Some(CloudHighlight { phrase, color_rgb })
        })
        .collect();
    let color_rgb = raw.color_hex.as_deref().and_then(parse_hex_color);
    let bullet = raw
        .bullet
        .as_deref()
        .and_then(|s| s.chars().find(|c| !c.is_whitespace()));

    Some(CloudBlock {
        kind,
        observation_ids: valid_ids,
        text,
        lines,
        bbox_norm,
        align,
        direction,
        bold: raw.bold,
        bold_phrases,
        highlights,
        color_rgb,
        bullet,
    })
}

fn dedup_valid_ids(ids: &[usize], obs_len: usize) -> Vec<usize> {
    let mut seen = HashSet::with_capacity(ids.len());
    let mut out = Vec::with_capacity(ids.len());
    for &id in ids {
        if id < obs_len && seen.insert(id) {
            out.push(id);
        }
    }
    out
}

fn union_observation_bboxes(
    ids: &[usize],
    observations: &[Observation],
) -> Option<(f64, f64, f64, f64)> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut count = 0usize;

    for &id in ids {
        let Some(obs) = observations.get(id) else {
            continue;
        };
        let (x, y, w, h) = obs.bbox_norm;
        if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) {
            continue;
        }
        let x0 = x.clamp(0.0, 1.0);
        let y0 = y.clamp(0.0, 1.0);
        let x1 = (x + w.max(0.0)).clamp(0.0, 1.0);
        let y1 = (y + h.max(0.0)).clamp(0.0, 1.0);
        min_x = min_x.min(x0);
        min_y = min_y.min(y0);
        max_x = max_x.max(x1);
        max_y = max_y.max(y1);
        count += 1;
    }

    if count == 0 {
        None
    } else {
        Some((
            min_x,
            min_y,
            (max_x - min_x).max(0.0),
            (max_y - min_y).max(0.0),
        ))
    }
}

/// Gemini `box_2d: [ymin, xmin, ymax, xmax]`（0..1000）→ 正規化 `(x, y, w, h)`（0..1）。
fn box_2d_to_norm(box_2d: [f64; 4]) -> Option<(f64, f64, f64, f64)> {
    let [ymin, xmin, ymax, xmax] = box_2d;
    if !(ymin.is_finite() && xmin.is_finite() && ymax.is_finite() && xmax.is_finite()) {
        return None;
    }
    let y0 = (ymin / 1000.0).clamp(0.0, 1.0);
    let x0 = (xmin / 1000.0).clamp(0.0, 1.0);
    let y1 = (ymax / 1000.0).clamp(0.0, 1.0);
    let x1 = (xmax / 1000.0).clamp(0.0, 1.0);
    let (x_min, x_max) = if x0 <= x1 { (x0, x1) } else { (x1, x0) };
    let (y_min, y_max) = if y0 <= y1 { (y0, y1) } else { (y1, y0) };
    let w = x_max - x_min;
    let h = y_max - y_min;
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    Some((x_min, y_min, w, h))
}

fn normalize_text_and_lines(text: String, lines: Vec<String>) -> (String, Vec<String>) {
    let clean_lines: Vec<String> = lines.into_iter().filter(|l| !l.trim().is_empty()).collect();
    if !text.trim().is_empty() && !clean_lines.is_empty() {
        (text, clean_lines)
    } else if !text.trim().is_empty() {
        let split: Vec<String> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(ToOwned::to_owned)
            .collect();
        (text, split)
    } else if !clean_lines.is_empty() {
        let joined = clean_lines.join("\n");
        (joined, clean_lines)
    } else {
        (String::new(), Vec::new())
    }
}

fn normalize_kind(kind: &str) -> String {
    match kind.trim().to_ascii_lowercase().as_str() {
        "title" => "title".to_owned(),
        "paragraph_title" | "subtitle" | "heading" => "paragraph_title".to_owned(),
        "footer" => "footer".to_owned(),
        _ => "text".to_owned(),
    }
}

fn parse_align(raw: Option<&str>) -> CloudAlign {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("left") => CloudAlign::Left,
        Some("center") | Some("ctr") => CloudAlign::Center,
        Some("right") => CloudAlign::Right,
        _ => CloudAlign::Auto,
    }
}

fn parse_direction(raw: Option<&str>) -> CloudDirection {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("vertical_ea") | Some("vertical") | Some("eavert") => CloudDirection::VerticalEa,
        _ => CloudDirection::Horizontal,
    }
}

fn strip_markdown_json_fence(input: &str) -> &str {
    let trimmed = input.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest.split_once('\n').map(|(_, body)| body).unwrap_or(rest);
        after_lang
            .trim_end()
            .strip_suffix("```")
            .map(str::trim)
            .unwrap_or(trimmed)
    } else {
        trimmed
    }
}

fn extract_response_text(response: &Value) -> Result<String> {
    let parts = response
        .pointer("/candidates/0/content/parts")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::InvalidResponse("回應缺少 candidates[0].content.parts".into()))?;

    let mut combined = String::new();
    for part in parts {
        if let Some(text) = part.get("text").and_then(Value::as_str) {
            combined.push_str(text);
        }
    }
    if combined.trim().is_empty() {
        return Err(Error::InvalidResponse("Gemini 回應未包含文字內容".into()));
    }
    Ok(combined)
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

pub(crate) fn encode_png_max_width(image: &RgbImage, max_width: u32) -> Result<Vec<u8>> {
    if image.width <= max_width || image.width == 0 || image.height == 0 {
        return image.to_png().map_err(|e| Error::Image(e.to_string()));
    }
    let scale = (max_width as f64) / (image.width as f64);
    let new_h = ((image.height as f64) * scale).round().max(1.0) as u32;
    let src = image::RgbImage::from_raw(image.width, image.height, image.data.clone())
        .ok_or_else(|| Error::Image("無法建立來源影像緩衝".into()))?;
    let resized = image::imageops::resize(&src, max_width, new_h, FilterType::Triangle);
    let rgb = RgbImage::from_raw(resized.width(), resized.height(), resized.into_raw())
        .map_err(|e| Error::Image(e.to_string()))?;
    rgb.to_png().map_err(|e| Error::Image(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(text: &str, bbox_norm: (f64, f64, f64, f64)) -> Observation {
        Observation {
            text: text.to_owned(),
            confidence: 0.95,
            bbox_norm,
            char_boxes_norm: Vec::new(),
        }
    }

    #[test]
    fn hex_color_parsing_cases() {
        assert_eq!(parse_hex_color("#FF8800"), Some([255, 136, 0]));
        assert_eq!(parse_hex_color("ff8800"), Some([255, 136, 0]));
        assert_eq!(parse_hex_color("  #0a1B2c "), Some([0x0a, 0x1b, 0x2c]));
        assert_eq!(parse_hex_color("#f80"), Some([255, 136, 0]));
        assert_eq!(parse_hex_color("0fA"), Some([0, 255, 170]));
        assert_eq!(parse_hex_color("#12345"), None);
        assert_eq!(parse_hex_color("#GGGGGG"), None);
        assert_eq!(parse_hex_color(""), None);
    }

    #[test]
    fn vision_coordinate_anchoring_overrides_coarse_gemini_box_and_missed_uses_box_2d() {
        let observations = vec![
            obs("信任你的际友", (0.10, 0.20, 0.30, 0.05)),
            obs("一起完成任務", (0.12, 0.26, 0.35, 0.05)),
            obs("邦古大師", (0.60, 0.34, 0.18, 0.04)),
        ];

        // 刻意在 block 0 上放一個偏差很大的 box_2d，驗證會被 Vision 聯集覆蓋。
        let gemini_json = r##"```json
        {
          "blocks": [
            {
              "kind": "text",
              "observation_ids": [0, 1, 99, 0],
              "box_2d": [500, 500, 900, 900],
              "text": "信任你的隊友\n一起完成任務",
              "lines": ["信任你的隊友", "一起完成任務"],
              "align": "left",
              "direction": "horizontal",
              "bold": false,
              "bold_phrases": ["隊友"],
              "highlights": [
                {"phrase": "隊友", "hex_color": "#FFF176"},
                {"phrase": "壞色碼", "hex_color": "not-a-color"}
              ],
              "color_hex": "#222222",
              "bullet": "•"
            },
            {
              "kind": "text",
              "observation_ids": [2],
              "text": "—— 邦古大師",
              "lines": ["—— 邦古大師"],
              "align": "right",
              "direction": "horizontal",
              "bold": true,
              "bold_phrases": [],
              "highlights": [],
              "color_hex": "#444444",
              "bullet": null
            }
          ],
          "missed_blocks": [
            {
              "kind": "text",
              "box_2d": [150, 820, 450, 880],
              "text": "弱點在腹部！",
              "lines": ["弱點在腹部！"],
              "align": "center",
              "direction": "vertical_ea",
              "bold": true,
              "bold_phrases": [],
              "highlights": [],
              "color_hex": "#111111",
              "bullet": null
            }
          ],
          "tables": [
            {
              "box_2d": [600, 100, 850, 900],
              "rows": [
                ["項目", "說明"],
                ["速度", "極快"]
              ],
              "header_fill_hex": "#E3F2FD"
            }
          ]
        }
        ```"##;

        let parsed = parse_and_anchor_refinement(gemini_json, &observations).unwrap();
        assert_eq!(parsed.blocks.len(), 3);

        // Block 0: anchored to exact union of obs[0] (0.10..0.40, 0.20..0.25) and obs[1] (0.12..0.47, 0.26..0.31)
        let b0 = &parsed.blocks[0];
        assert_eq!(b0.observation_ids, vec![0, 1]);
        assert_eq!(b0.text, "信任你的隊友\n一起完成任務");
        assert!((b0.bbox_norm.0 - 0.10).abs() < 1e-9);
        assert!((b0.bbox_norm.1 - 0.20).abs() < 1e-9);
        assert!((b0.bbox_norm.2 - 0.37).abs() < 1e-9);
        assert!((b0.bbox_norm.3 - 0.11).abs() < 1e-9);
        assert_eq!(b0.align, CloudAlign::Left);
        assert_eq!(b0.direction, CloudDirection::Horizontal);
        assert_eq!(b0.bold, Some(false));
        assert_eq!(b0.bold_phrases, vec!["隊友"]);
        assert_eq!(
            b0.highlights,
            vec![CloudHighlight {
                phrase: "隊友".into(),
                color_rgb: [0xFF, 0xF1, 0x76]
            }]
        );
        assert_eq!(b0.color_rgb, Some([0x22, 0x22, 0x22]));
        assert_eq!(b0.bullet, Some('•'));

        // Block 1: attribution anchored to obs[2]
        let b1 = &parsed.blocks[1];
        assert_eq!(b1.observation_ids, vec![2]);
        assert_eq!(b1.text, "—— 邦古大師");
        assert_eq!(b1.align, CloudAlign::Right);
        assert!((b1.bbox_norm.0 - 0.60).abs() < 1e-9);
        assert!((b1.bbox_norm.1 - 0.34).abs() < 1e-9);
        assert!((b1.bbox_norm.2 - 0.18).abs() < 1e-9);
        assert!((b1.bbox_norm.3 - 0.04).abs() < 1e-9);

        // Block 2 (missed_block): uses Gemini box_2d / 1000.0 => (x=0.82, y=0.15, w=0.06, h=0.30)
        let b2 = &parsed.blocks[2];
        assert!(b2.observation_ids.is_empty());
        assert_eq!(b2.text, "弱點在腹部！");
        assert_eq!(b2.direction, CloudDirection::VerticalEa);
        assert_eq!(b2.align, CloudAlign::Center);
        assert!((b2.bbox_norm.0 - 0.82).abs() < 1e-9);
        assert!((b2.bbox_norm.1 - 0.15).abs() < 1e-9);
        assert!((b2.bbox_norm.2 - 0.06).abs() < 1e-9);
        assert!((b2.bbox_norm.3 - 0.30).abs() < 1e-9);

        // Table: box_2d [600, 100, 850, 900] => (x=0.10, y=0.60, w=0.80, h=0.25)
        assert_eq!(parsed.tables.len(), 1);
        let tbl = &parsed.tables[0];
        assert!((tbl.bbox_norm.0 - 0.10).abs() < 1e-9);
        assert!((tbl.bbox_norm.1 - 0.60).abs() < 1e-9);
        assert!((tbl.bbox_norm.2 - 0.80).abs() < 1e-9);
        assert!((tbl.bbox_norm.3 - 0.25).abs() < 1e-9);
        assert_eq!(tbl.rows.len(), 2);
        assert_eq!(tbl.header_fill_rgb, Some([0xE3, 0xF2, 0xFD]));
    }

    #[test]
    fn request_builder_downscales_wide_image_and_sets_json_schema() {
        let img = RgbImage::filled(2400, 1200, [240, 240, 240]);
        let observations = vec![obs("測試標題", (0.1, 0.1, 0.5, 0.1))];
        let body = build_refine_request_body(&img, &observations).unwrap();

        assert_eq!(
            body.pointer("/generationConfig/responseMimeType")
                .and_then(Value::as_str),
            Some("application/json")
        );
        assert!(body.pointer("/generationConfig/responseSchema").is_some());

        let b64_png = body
            .pointer("/contents/0/parts/1/inlineData/data")
            .and_then(Value::as_str)
            .unwrap();
        let decoded_png = b64::decode(b64_png).unwrap();
        let decoded_img = RgbImage::from_png_bytes(&decoded_png).unwrap();
        assert_eq!(decoded_img.width, MAX_UPLOAD_WIDTH);
        assert_eq!(decoded_img.height, 800);
    }
}
