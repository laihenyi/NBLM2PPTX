//! NB3 雲端拆圖層：逐頁上傳 NB3，最多 3 頁同時進行。
//!
//! - 任一頁 [`LayersError::Fatal`]（金鑰錯等）：不再取新頁，回傳 [`Error::Config`]。
//! - 使用者取消（進度回呼回傳 `false`）：不再取新頁，等進行中的請求結束後回傳
//!   [`Error::Cancelled`]；已收到的回應留在快取，重跑時不重送。
//! - [`LayersError::Failed`] 或 SVG 解析失敗：該頁退回本機流程並記錄原因。

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};

use n2p_cloud::{LayersError, LayersMode, Transport, Usage};
use n2p_core::RgbImage;
use n2p_svgscene::Scene;

use crate::{Error, LayersState, Progress, Result, SceneSlot};

/// 同時進行的請求數。
const WORKERS: usize = 3;

/// 上傳影像的寬（像素）。較寬的頁面等比縮小；較窄的不放大。
pub(crate) const UPLOAD_WIDTH: u32 = 1920;

/// NB3 雲端拆圖層設定：細度與快取、金鑰、精細模式預掃用的文字模型。
#[derive(Clone)]
pub struct CloudLayers {
    pub config: n2p_cloud::LayersConfig,
    pub api_key: String,
    pub text_model: String,
}

impl fmt::Debug for CloudLayers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloudLayers")
            .field("config", &self.config)
            .field("api_key", &"***")
            .field("text_model", &self.text_model)
            .finish()
    }
}

/// 全部頁面的拆解結果。
pub(crate) struct Fetched {
    pub scenes: Vec<SceneSlot>,
    /// 實際收到回應的呼叫用量（含失敗頁）。
    pub usage: Usage,
}

/// 把頁面縮到寬 [`UPLOAD_WIDTH`]（CatmullRom、維持比例）並編成 PNG。
pub(crate) fn upload_png(image: &RgbImage) -> Result<Vec<u8>> {
    let image_error = |e: String| Error::Image(format!("NB3 上傳影像：{e}"));
    if image.width <= UPLOAD_WIDTH {
        return image.to_png().map_err(|e| image_error(e.to_string()));
    }
    let height =
        ((image.height as f64 * UPLOAD_WIDTH as f64 / image.width as f64).round() as u32).max(1);
    let buffer = image::RgbImage::from_raw(image.width, image.height, image.data.clone())
        .ok_or_else(|| image_error("無法建立影像緩衝".into()))?;
    let resized = image::imageops::resize(
        &buffer,
        UPLOAD_WIDTH,
        height,
        image::imageops::FilterType::CatmullRom,
    );
    RgbImage::from_raw(UPLOAD_WIDTH, height, resized.into_raw())
        .and_then(|small| small.to_png())
        .map_err(|e| image_error(e.to_string()))
}

/// 一頁的結果。
enum PageResult {
    Scene {
        scene: Box<Scene>,
        usage: Usage,
        cached: bool,
    },
    Fallback(String, Usage),
    Fatal(String),
}

/// 工作執行緒回報給主執行緒的事件（進度回呼不能跨執行緒呼叫）。
enum Event {
    State(usize, LayersState),
    Finished(usize, PageResult),
}

/// 送出一頁：精細模式先預掃元素清單；SVG 解析失敗也算退回。
fn fetch_page(t: &dyn Transport, layers: &CloudLayers, png: &[u8]) -> PageResult {
    let inventory = match layers.config.mode {
        LayersMode::Standard => None,
        LayersMode::Fine => match n2p_cloud::inventory_elements(
            t,
            &layers.api_key,
            &layers.text_model,
            &layers.config,
            png,
        ) {
            Ok(names) => Some(names),
            Err(LayersError::Fatal(message)) => return PageResult::Fatal(message),
            Err(LayersError::Failed(message, _)) => {
                eprintln!("  ! 元素清單預掃失敗（{message}），這一頁改用標準指令");
                None
            }
        },
    };
    match n2p_cloud::fetch_layers(
        t,
        &layers.api_key,
        &layers.config,
        png,
        inventory.as_deref(),
    ) {
        Ok(result) => match n2p_svgscene::parse(&result.svg) {
            Ok(scene) => PageResult::Scene {
                scene: Box::new(scene),
                usage: result.usage,
                cached: result.from_cache,
            },
            Err(error) => PageResult::Fallback(format!("parse: {error}"), result.usage),
        },
        Err(LayersError::Failed(message, usage)) => PageResult::Fallback(message, usage),
        Err(LayersError::Fatal(message)) => PageResult::Fatal(message),
    }
}

/// 逐頁送 NB3。`skip[i]` 有值的頁不送出，直接記為退回（例如補白成 16:9 的頁）。
pub(crate) fn fetch_scenes(
    t: &dyn Transport,
    layers: &CloudLayers,
    images: &[RgbImage],
    skip: &[Option<String>],
    progress: &mut dyn FnMut(Progress) -> bool,
) -> Result<Fetched> {
    let total = images.len();
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let fatal: Mutex<Option<String>> = Mutex::new(None);
    let mut scenes: Vec<SceneSlot> = vec![None; total];
    let mut usage = Usage::default();
    let mut cancelled = false;

    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel::<Event>();
        for _ in 0..WORKERS.min(total) {
            let tx = tx.clone();
            let (next, stop, fatal) = (&next, &stop, &fatal);
            scope.spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= total {
                        break;
                    }
                    if let Some(reason) = &skip[i] {
                        let _ = tx.send(Event::Finished(
                            i,
                            PageResult::Fallback(reason.clone(), Usage::default()),
                        ));
                        continue;
                    }
                    let _ = tx.send(Event::State(i, LayersState::Uploading));
                    let result = match upload_png(&images[i]) {
                        Ok(png) => {
                            let _ = tx.send(Event::State(i, LayersState::Waiting));
                            fetch_page(t, layers, &png)
                        }
                        Err(error) => PageResult::Fallback(error.to_string(), Usage::default()),
                    };
                    if let PageResult::Fatal(message) = &result {
                        stop.store(true, Ordering::SeqCst);
                        fatal
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get_or_insert_with(|| message.clone());
                    }
                    let _ = tx.send(Event::Finished(i, result));
                }
            });
        }
        drop(tx);

        // 主執行緒：轉發進度、收集結果，直到所有工作執行緒結束。
        for event in rx {
            let (page, state) = match event {
                Event::State(page, state) => (page, state),
                Event::Finished(page, result) => match result {
                    PageResult::Scene {
                        scene,
                        usage: page_usage,
                        cached,
                    } => {
                        usage += page_usage;
                        scenes[page] = Some(Ok(*scene));
                        let state = if cached {
                            LayersState::Cached
                        } else {
                            LayersState::Done
                        };
                        (page, state)
                    }
                    PageResult::Fallback(reason, page_usage) => {
                        usage += page_usage;
                        scenes[page] = Some(Err(reason));
                        (page, LayersState::Fallback)
                    }
                    PageResult::Fatal(_) => continue,
                },
            };
            if !cancelled && !progress(Progress::Layers { page, total, state }) {
                cancelled = true;
                stop.store(true, Ordering::SeqCst);
            }
        }
    });

    if let Some(message) = fatal.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(Error::Config(format!("NB3 雲端拆圖層：{message}")));
    }
    if cancelled {
        return Err(Error::Cancelled);
    }
    Ok(Fetched { scenes, usage })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use n2p_cloud::{RequestPolicy, TransportError};
    use serde_json::{Value, json};
    use std::path::PathBuf;
    use std::time::Duration;

    /// 依請求內容決定回應的傳輸替身；記錄呼叫數、同時進行數的最大值與上傳的 PNG 寬。
    type Responder =
        Box<dyn Fn(&str, &Value) -> std::result::Result<Vec<u8>, TransportError> + Sync>;

    pub(crate) struct FakeTransport {
        respond: Responder,
        delay: Duration,
        pub calls: AtomicUsize,
        in_flight: AtomicUsize,
        pub max_in_flight: AtomicUsize,
        pub png_widths: Mutex<Vec<u32>>,
        pub prompts: Mutex<Vec<String>>,
    }

    impl FakeTransport {
        pub(crate) fn new(
            respond: impl Fn(&str, &Value) -> std::result::Result<Vec<u8>, TransportError>
            + Sync
            + 'static,
        ) -> Self {
            Self {
                respond: Box::new(respond),
                delay: Duration::ZERO,
                calls: AtomicUsize::new(0),
                in_flight: AtomicUsize::new(0),
                max_in_flight: AtomicUsize::new(0),
                png_widths: Mutex::new(Vec::new()),
                prompts: Mutex::new(Vec::new()),
            }
        }

        fn with_delay(mut self, delay: Duration) -> Self {
            self.delay = delay;
            self
        }

        pub(crate) fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl Transport for FakeTransport {
        fn post(
            &self,
            model: &str,
            _api_key: &str,
            body: &Value,
            _policy: &RequestPolicy,
        ) -> std::result::Result<Vec<u8>, TransportError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(now, Ordering::SeqCst);
            if let Some(data) = body
                .pointer("/contents/0/parts/0/inlineData/data")
                .and_then(Value::as_str)
            {
                let png = n2p_core::b64::decode(data).unwrap();
                let width = RgbImage::from_png_bytes(&png).unwrap().width;
                self.png_widths.lock().unwrap().push(width);
            }
            if let Some(text) = body
                .pointer("/contents/0/parts/1/text")
                .and_then(Value::as_str)
            {
                self.prompts.lock().unwrap().push(text.to_owned());
            }
            std::thread::sleep(self.delay);
            let result = (self.respond)(model, body);
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            result
        }

        fn sleep(&self, _duration: Duration) {}
    }

    pub(crate) fn background_only_svg() -> String {
        let png = RgbImage::filled(4, 4, [200, 200, 200]).to_png().unwrap();
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><image x="0" y="0" width="100" height="100" href="data:image/png;base64,{}"/></svg>"#,
            n2p_core::b64::encode(&png)
        )
    }

    /// NB3 回應：`svg` 為 `None` 時只有 PNG。用量：prompt 100、image 1000、其他 50。
    pub(crate) fn nb3_response(svg: Option<&str>) -> Vec<u8> {
        let mut parts = vec![json!({"inlineData": {"mimeType": "image/png", "data": "AA=="}})];
        if let Some(svg) = svg {
            parts.push(json!({"inlineData": {
                "mimeType": "image/svg+xml",
                "data": n2p_core::b64::encode(svg.as_bytes())
            }}));
        }
        serde_json::to_vec(&json!({
            "candidates": [{"content": {"parts": parts}}],
            "usageMetadata": {
                "promptTokenCount": 100,
                "candidatesTokenCount": 1050,
                "candidatesTokensDetails": [{"modality": "IMAGE", "tokenCount": 1000}]
            }
        }))
        .unwrap()
    }

    pub(crate) fn cloud_layers(name: &str, mode: LayersMode) -> CloudLayers {
        let dir: PathBuf = std::env::temp_dir().join(format!(
            "n2p-pipeline-layers-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        CloudLayers {
            config: n2p_cloud::LayersConfig {
                mode,
                cache_dir: dir,
            },
            api_key: "AQ.fake-key".into(),
            text_model: "gemini-3.5-flash-lite".into(),
        }
    }

    /// 每頁顏色不同，避免快取鍵相同。
    fn pages(n: usize) -> Vec<RgbImage> {
        (0..n)
            .map(|i| RgbImage::filled(16, 9, [i as u8 * 20, 10, 10]))
            .collect()
    }

    #[test]
    fn upload_png_is_1920_wide() {
        let wide = RgbImage::filled(3000, 1688, [1, 2, 3]);
        let png = upload_png(&wide).unwrap();
        let decoded = RgbImage::from_png_bytes(&png).unwrap();
        assert_eq!((decoded.width, decoded.height), (1920, 1080));

        let narrow = RgbImage::filled(1376, 768, [1, 2, 3]);
        let decoded = RgbImage::from_png_bytes(&upload_png(&narrow).unwrap()).unwrap();
        assert_eq!(
            (decoded.width, decoded.height),
            (1376, 768),
            "較窄的頁不放大"
        );
    }

    #[test]
    fn pages_are_fetched_at_most_three_at_a_time() {
        let svg = background_only_svg();
        let t = FakeTransport::new(move |_, _| Ok(nb3_response(Some(&svg))))
            .with_delay(Duration::from_millis(40));
        let layers = cloud_layers("three", LayersMode::Standard);
        let images = pages(7);
        let fetched = fetch_scenes(&t, &layers, &images, &vec![None; 7], &mut |_| true).unwrap();
        assert_eq!(t.calls(), 7);
        assert_eq!(t.max_in_flight.load(Ordering::SeqCst), 3);
        assert!(fetched.scenes.iter().all(|s| matches!(s, Some(Ok(_)))));
        assert_eq!(fetched.usage.image_tokens, 7 * 1000);
    }

    #[test]
    fn skipped_pages_are_not_sent() {
        let svg = background_only_svg();
        let t = FakeTransport::new(move |_, _| Ok(nb3_response(Some(&svg))));
        let layers = cloud_layers("skip", LayersMode::Standard);
        let skip = vec![Some("widescreen".to_owned()), None];
        let fetched = fetch_scenes(&t, &layers, &pages(2), &skip, &mut |_| true).unwrap();
        assert_eq!(t.calls(), 1);
        assert!(matches!(&fetched.scenes[0], Some(Err(r)) if r == "widescreen"));
        assert!(matches!(fetched.scenes[1], Some(Ok(_))));
    }

    #[test]
    fn cancel_stops_fetching_new_pages() {
        let svg = background_only_svg();
        let t = FakeTransport::new(move |_, _| Ok(nb3_response(Some(&svg))))
            .with_delay(Duration::from_millis(40));
        let layers = cloud_layers("cancel", LayersMode::Standard);
        let mut seen = Vec::new();
        let result = fetch_scenes(&t, &layers, &pages(9), &vec![None; 9], &mut |p| {
            seen.push(p);
            false
        });
        assert!(
            matches!(result, Err(Error::Cancelled)),
            "{:?}",
            result.err()
        );
        assert!(t.calls() <= 3, "取消後不再取新頁：{}", t.calls());
        assert!(matches!(
            seen[0],
            Progress::Layers {
                state: LayersState::Uploading,
                total: 9,
                ..
            }
        ));
    }

    #[test]
    fn fatal_stops_other_pages() {
        let t = FakeTransport::new(|_, _| Err(TransportError::Status(403, "denied".into())))
            .with_delay(Duration::from_millis(20));
        let layers = cloud_layers("fatal", LayersMode::Standard);
        let result = fetch_scenes(&t, &layers, &pages(9), &vec![None; 9], &mut |_| true);
        let Err(Error::Config(msg)) = result else {
            panic!("應為 Config 錯誤")
        };
        assert!(msg.contains("403"), "{msg}");
        assert!(t.calls() <= 3, "Fatal 後不再取新頁：{}", t.calls());
    }

    #[test]
    fn page_states_end_in_done_cached_or_fallback() {
        let svg = background_only_svg();
        let t = FakeTransport::new(move |_, _| Ok(nb3_response(Some(&svg))));
        let layers = cloud_layers("states", LayersMode::Standard);
        let images = pages(1);
        let mut seen = Vec::new();
        fetch_scenes(&t, &layers, &images, &[None], &mut |p| {
            seen.push(p);
            true
        })
        .unwrap();
        let states: Vec<LayersState> = seen
            .iter()
            .filter_map(|p| match p {
                Progress::Layers { state, .. } => Some(*state),
                _ => None,
            })
            .collect();
        assert_eq!(
            states,
            vec![
                LayersState::Uploading,
                LayersState::Waiting,
                LayersState::Done
            ]
        );
        // 第二次命中快取
        seen.clear();
        fetch_scenes(&t, &layers, &images, &[None], &mut |p| {
            seen.push(p);
            true
        })
        .unwrap();
        assert!(seen.contains(&Progress::Layers {
            page: 0,
            total: 1,
            state: LayersState::Cached
        }));
        assert_eq!(t.calls(), 1);
    }

    #[test]
    fn fine_mode_names_inventory_elements_in_the_prompt() {
        let svg = background_only_svg();
        let t = FakeTransport::new(move |model, _| {
            if model == n2p_cloud::NB3_MODEL {
                Ok(nb3_response(Some(&svg)))
            } else {
                Ok(
                    serde_json::to_vec(&json!({"candidates": [{"content": {"parts": [
                        {"text": "[{\"name\":\"teacher\",\"position\":\"center\"}]"}
                    ]}}]}))
                    .unwrap(),
                )
            }
        });
        let layers = cloud_layers("fine", LayersMode::Fine);
        fetch_scenes(&t, &layers, &pages(1), &[None], &mut |_| true).unwrap();
        assert_eq!(t.calls(), 2);
        let prompts = t.prompts.lock().unwrap();
        assert!(
            prompts.iter().any(|p| p.contains("- teacher (center)")),
            "{prompts:?}"
        );
    }

    #[test]
    fn debug_hides_api_key() {
        let layers = cloud_layers("debug", LayersMode::Standard);
        let text = format!("{layers:?}");
        assert!(!text.contains("AQ.fake-key"), "{text}");
    }
}
