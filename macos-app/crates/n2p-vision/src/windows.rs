//! Windows 10/11 原生裝置端 OCR（`Windows.Media.Ocr` WinRT API）。
//!
//! - 完全離線、不需 API key，呼叫 Windows 內建 OCR 語言套件。
//! - 自動處理 `OcrEngine::MaxImageDimension()`（通常為 4096 px；225 DPI 的 16:9 投影片為 4300 px），
//!   超過上限時等比例縮放後辨識，再將結果正規化回 `[0.0, 1.0]`，零座標偏移。

use windows::Globalization::Language;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode, SoftwareBitmap,
};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::{
    DataWriter, IOutputStream, IRandomAccessStream, InMemoryRandomAccessStream,
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::{HSTRING, Interface};

use crate::{Error, Observation, Result, VisionConfig, assemble_word_observations};

/// 針對 `config.languages` 展開可能的 Windows BCP-47 語言標籤（優先 CJK，因 CJK 引擎可同時辨識英文）。
fn candidate_language_tags(languages: &[String]) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    let mut push_unique = |tag: &str| {
        if !tags
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(tag))
        {
            tags.push(tag.to_owned());
        }
    };

    for lang in languages {
        let lower = lang.to_ascii_lowercase();
        if lower.starts_with("zh-hant") || lower == "zh-tw" || lower == "zh-hk" {
            for t in ["zh-Hant-TW", "zh-TW", "zh-Hant-HK", "zh-Hant"] {
                push_unique(t);
            }
        } else if lower.starts_with("zh-hans") || lower == "zh-cn" || lower == "zh" {
            for t in ["zh-Hans-CN", "zh-CN", "zh-Hans"] {
                push_unique(t);
            }
        } else if lower.starts_with("ja") {
            for t in ["ja-JP", "ja"] {
                push_unique(t);
            }
        } else if lower.starts_with("en") {
            for t in ["en-US", "en"] {
                push_unique(t);
            }
        } else if !lang.trim().is_empty() {
            push_unique(lang.trim());
        }
    }

    for fallback in [
        "zh-Hant-TW",
        "zh-TW",
        "zh-Hans-CN",
        "zh-CN",
        "ja-JP",
        "en-US",
    ] {
        push_unique(fallback);
    }
    tags
}

fn create_ocr_engine(config: &VisionConfig) -> Result<OcrEngine> {
    let available = OcrEngine::AvailableRecognizerLanguages()
        .map_err(|e| Error::Vision(format!("無法查詢 Windows OCR 語言清單：{e}")))?;

    let mut installed: Vec<(String, Language)> = Vec::new();
    let count = available.Size().unwrap_or(0);
    for i in 0..count {
        if let Ok(lang) = available.GetAt(i)
            && let Ok(tag) = lang.LanguageTag()
        {
            installed.push((tag.to_string_lossy(), lang));
        }
    }

    // 1. 優先比對設定語言對應的已安裝 OCR 引擎（確保中文簡報不會被英文引擎忽略中文字）
    for wanted in candidate_language_tags(&config.languages) {
        let wanted_lower = wanted.to_ascii_lowercase();
        let wanted_prefix = wanted_lower.split('-').next().unwrap_or(&wanted_lower);
        if let Some((_, lang)) = installed.iter().find(|(tag, _)| {
            let t = tag.to_ascii_lowercase();
            t == wanted_lower || t.starts_with(&format!("{wanted_lower}-"))
        }) && let Ok(engine) = OcrEngine::TryCreateFromLanguage(lang)
        {
            return Ok(engine);
        }
        // 寬鬆前綴比對（如 zh-Hant 對 zh-Hant-TW）
        if wanted_prefix == "zh"
            && let Some((_, lang)) = installed.iter().find(|(tag, _)| {
                let t = tag.to_ascii_lowercase();
                (wanted_lower.contains("hant")
                    || wanted_lower.contains("tw")
                    || wanted_lower.contains("hk"))
                    && (t.contains("hant") || t.contains("tw") || t.contains("hk"))
            })
            && let Ok(engine) = OcrEngine::TryCreateFromLanguage(lang)
        {
            return Ok(engine);
        }
    }

    // 2. 退回使用者系統設定檔語言
    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        return Ok(engine);
    }

    // 3. 嘗試任何已安裝的辨識語言
    for (_, lang) in &installed {
        if let Ok(engine) = OcrEngine::TryCreateFromLanguage(lang) {
            return Ok(engine);
        }
    }

    // 4. 最後直接嘗試建立常見語言物件
    for tag in ["zh-Hant-TW", "en-US"] {
        if let Ok(lang) = Language::CreateLanguage(&HSTRING::from(tag))
            && let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang)
        {
            return Ok(engine);
        }
    }

    Err(Error::Vision(
        "Windows 尚未安裝任何 OCR 語言套件，請至「設定 → 時間與語言 → 語言與地區」安裝繁體中文或英文語言功能"
            .into(),
    ))
}

pub(crate) fn recognize_png(png: &[u8], config: &VisionConfig) -> Result<Vec<Observation>> {
    // 確保目前背景執行緒已初始化 WinRT（若該執行緒已是 STA 則忽略 RPC_E_CHANGED_MODE）。
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };

    let stream = InMemoryRandomAccessStream::new()
        .map_err(|e| Error::Vision(format!("建立記憶體串流失敗：{e}")))?;
    let output_stream: IOutputStream = stream
        .cast()
        .map_err(|e| Error::Vision(format!("轉換輸出串流失敗：{e}")))?;
    let writer = DataWriter::CreateDataWriter(&output_stream)
        .map_err(|e| Error::Vision(format!("建立 DataWriter 失敗：{e}")))?;
    writer
        .WriteBytes(png)
        .map_err(|e| Error::Vision(format!("寫入影像位元組失敗：{e}")))?;
    writer
        .StoreAsync()
        .and_then(|op| op.get())
        .map_err(|e| Error::Vision(format!("儲存影像串流失敗：{e}")))?;
    writer
        .FlushAsync()
        .and_then(|op| op.get())
        .map_err(|e| Error::Vision(format!("刷新影像串流失敗：{e}")))?;
    let _ = writer.DetachStream();
    stream
        .Seek(0)
        .map_err(|e| Error::Vision(format!("重設串流位置失敗：{e}")))?;

    let input_stream: IRandomAccessStream = stream
        .cast()
        .map_err(|e| Error::Vision(format!("轉換輸入串流失敗：{e}")))?;
    let decoder = BitmapDecoder::CreateAsync(&input_stream)
        .and_then(|op| op.get())
        .map_err(|e| Error::Vision(format!("解碼 PNG 失敗：{e}")))?;

    let orig_w = decoder
        .PixelWidth()
        .map_err(|e| Error::Vision(format!("讀取影像寬度失敗：{e}")))?;
    let orig_h = decoder
        .PixelHeight()
        .map_err(|e| Error::Vision(format!("讀取影像高度失敗：{e}")))?;
    if orig_w == 0 || orig_h == 0 {
        return Ok(Vec::new());
    }

    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(4096).max(64);
    let (eval_w, eval_h, bitmap) = if orig_w > max_dim || orig_h > max_dim {
        let scale = (max_dim as f64 / orig_w as f64).min(max_dim as f64 / orig_h as f64);
        let scaled_w = ((orig_w as f64 * scale).floor() as u32).clamp(1, max_dim);
        let scaled_h = ((orig_h as f64 * scale).floor() as u32).clamp(1, max_dim);
        let transform = BitmapTransform::new()
            .map_err(|e| Error::Vision(format!("建立 BitmapTransform 失敗：{e}")))?;
        transform
            .SetScaledWidth(scaled_w)
            .map_err(|e| Error::Vision(format!("設定縮放寬度失敗：{e}")))?;
        transform
            .SetScaledHeight(scaled_h)
            .map_err(|e| Error::Vision(format!("設定縮放高度失敗：{e}")))?;
        transform
            .SetInterpolationMode(BitmapInterpolationMode::Linear)
            .map_err(|e| Error::Vision(format!("設定縮放插值模式失敗：{e}")))?;
        let bmp = decoder
            .GetSoftwareBitmapTransformedAsync(
                BitmapPixelFormat::Bgra8,
                BitmapAlphaMode::Premultiplied,
                &transform,
                ExifOrientationMode::IgnoreExifOrientation,
                ColorManagementMode::DoNotColorManage,
            )
            .and_then(|op| op.get())
            .map_err(|e| Error::Vision(format!("縮放影像失敗：{e}")))?;
        (scaled_w, scaled_h, bmp)
    } else {
        let raw_bmp = decoder
            .GetSoftwareBitmapAsync()
            .and_then(|op| op.get())
            .map_err(|e| Error::Vision(format!("建立 SoftwareBitmap 失敗：{e}")))?;
        let bmp = if raw_bmp.BitmapPixelFormat().ok() == Some(BitmapPixelFormat::Bgra8) {
            raw_bmp
        } else {
            SoftwareBitmap::Convert(&raw_bmp, BitmapPixelFormat::Bgra8)
                .map_err(|e| Error::Vision(format!("轉換 SoftwareBitmap 格式失敗：{e}")))?
        };
        (orig_w, orig_h, bmp)
    };

    let engine = create_ocr_engine(config)?;
    let ocr_result = engine
        .RecognizeAsync(&bitmap)
        .and_then(|op| op.get())
        .map_err(|e| Error::Vision(format!("Windows OCR 辨識失敗：{e}")))?;

    let lines = ocr_result
        .Lines()
        .map_err(|e| Error::Vision(format!("讀取 OCR 文字行失敗：{e}")))?;
    let line_count = lines.Size().unwrap_or(0);
    let mut observations = Vec::new();
    let img_w = eval_w as f64;
    let img_h = eval_h as f64;

    for i in 0..line_count {
        let Ok(line) = lines.GetAt(i) else {
            continue;
        };
        let Ok(words) = line.Words() else {
            continue;
        };
        let word_count = words.Size().unwrap_or(0);
        let mut word_boxes: Vec<(String, (f64, f64, f64, f64))> =
            Vec::with_capacity(word_count as usize);
        for j in 0..word_count {
            let Ok(word) = words.GetAt(j) else {
                continue;
            };
            let text = word.Text().map(|s| s.to_string_lossy()).unwrap_or_default();
            if text.is_empty() {
                continue;
            }
            let Ok(rect) = word.BoundingRect() else {
                continue;
            };
            word_boxes.push((
                text,
                (
                    rect.X as f64,
                    rect.Y as f64,
                    rect.Width as f64,
                    rect.Height as f64,
                ),
            ));
        }

        let assembled = assemble_word_observations(&word_boxes, img_w, img_h);
        for obs in assembled {
            if obs.bbox_norm.3 < config.minimum_text_height as f64 {
                continue;
            }
            observations.push(obs);
        }
    }

    Ok(observations)
}
