//! NB3 雲端拆圖層：逐頁上傳 NB3，最多 3 頁同時進行。
//!
//! - 任一頁 [`LayersError::Fatal`]（金鑰錯等）：不再取新頁，回傳 [`Error::Config`]。
//!   其他頁進行中的請求可能已計費，讓它們做完並寫入快取，重跑時不重送。
//! - 使用者取消（任何進度回呼，含 [`Progress::Heartbeat`]，回傳 `false`）：不再取新頁，
//!   並終止進行中的請求，回傳 [`Error::Cancelled`]；已收到的回應留在快取，重跑時不重送。
//! - [`LayersError::Failed`] 或 SVG 解析失敗：該頁退回本機流程並記錄原因。

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use crate::spill::{SpillDir, SvgFile};
use crate::{Error, LayersState, Progress, Result, SceneSlot};
use n2p_cloud::{LayersError, LayersMode, Transport, Usage};
use n2p_core::RgbImage;

/// 同時進行的請求數。
const WORKERS: usize = 3;

/// 等待回應時，多久沒有事件就送一次 [`Progress::Heartbeat`]。
const HEARTBEAT: Duration = Duration::from_millis(250);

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
    /// 實際收到回應的 NB3 呼叫用量（含失敗頁）。
    pub usage: Usage,
    /// 精細模式預掃（文字模型）的用量；價目不同，不併入 NB3 費用。
    pub prescan_usage: Usage,
}

/// 中止時告訴使用者已花多少（其他頁的回應已經計費）。沒有任何用量時回傳 `None`。
/// 取消的錯誤：取消前已有計費的回應時附上花費。
pub(crate) fn cancelled_error(spent: Option<String>) -> Error {
    match spent {
        Some(note) => Error::CancelledAfterSpend(note),
        None => Error::Cancelled,
    }
}

pub(crate) fn spend_note(usage: &Usage, prescan: &Usage) -> Option<String> {
    let zero = Usage::default();
    if *usage == zero && *prescan == zero {
        return None;
    }
    let mut note = format!("已收到回應的 NB3 費用約 US${:.4}", usage.cost_usd());
    if *prescan != zero {
        note.push_str(&format!(
            "；預掃 token 輸入 {}、輸出 {}（未計價）",
            prescan.prompt_tokens,
            prescan.image_tokens + prescan.other_tokens
        ));
    }
    Some(note)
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
    /// 解析成功，SVG 已寫進暫存資料夾。
    Scene {
        file: SvgFile,
        usage: Usage,
        cached: bool,
    },
    Fallback(String, Usage),
    Fatal(String),
}

/// 工作執行緒回報給主執行緒的事件（進度回呼不能跨執行緒呼叫）。
enum Event {
    State(usize, LayersState),
    /// 結果與這一頁預掃的用量。
    Finished(usize, PageResult, Usage),
}

/// `stop` 設下後拒絕送出新請求（重試與預掃後的 NB3 請求都會擋下）；
/// `kill` 設下後終止進行中的請求。
struct Stoppable<'a> {
    inner: &'a dyn Transport,
    stop: &'a AtomicBool,
    kill: &'a AtomicBool,
}

impl Transport for Stoppable<'_> {
    fn post(
        &self,
        model: &str,
        api_key: &str,
        body: &serde_json::Value,
        policy: &n2p_cloud::RequestPolicy,
    ) -> std::result::Result<Vec<u8>, n2p_cloud::TransportError> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(n2p_cloud::TransportError::Cancelled);
        }
        self.inner
            .post_cancellable(model, api_key, body, policy, self.kill)
    }

    /// 分段等待（429 之後要等 30 秒）：`stop` 設下後立即返回，重試會被 `post` 擋下。
    fn sleep(&self, duration: std::time::Duration) {
        const SLICE: std::time::Duration = std::time::Duration::from_millis(100);
        let mut left = duration;
        while !left.is_zero() && !self.stop.load(Ordering::SeqCst) {
            let step = left.min(SLICE);
            self.inner.sleep(step);
            left -= step;
        }
    }
}

/// 送出一頁：精細模式先預掃元素清單；SVG 解析失敗也算退回。解析成功的 SVG 寫進 `spill`，
/// 解析出的場景直接丟棄（組頁時才再載入）。`stop` 設下後不再送出新請求，
/// `kill` 設下後終止進行中的請求。回傳結果與預掃用量。
fn fetch_page(
    t: &dyn Transport,
    stop: &AtomicBool,
    kill: &AtomicBool,
    layers: &CloudLayers,
    page: (usize, &[u8]),
    spill: &SpillDir,
) -> (PageResult, Usage) {
    let (index, png) = page;
    let t = &Stoppable {
        inner: t,
        stop,
        kill,
    };
    let mut prescan = Usage::default();
    let inventory = match layers.config.mode {
        LayersMode::Standard => None,
        LayersMode::Fine => match n2p_cloud::inventory_elements(
            t,
            &layers.api_key,
            &layers.text_model,
            &layers.config,
            png,
        ) {
            Ok(inventory) => {
                prescan = inventory.usage;
                Some(inventory.names)
            }
            Err(LayersError::Fatal(message)) => return (PageResult::Fatal(message), prescan),
            Err(LayersError::Failed(message, usage)) => {
                prescan = usage;
                if stop.load(Ordering::SeqCst) {
                    return (PageResult::Fallback(message, Usage::default()), prescan);
                }
                eprintln!("  ! 元素清單預掃失敗（{message}），這一頁改用標準指令");
                None
            }
        },
    };
    let result = match n2p_cloud::fetch_layers(
        t,
        &layers.api_key,
        &layers.config,
        png,
        inventory.as_deref(),
    ) {
        Ok(result) => match crate::parse_scene(&result.svg) {
            Ok(scene) => {
                drop(scene);
                match spill.write(index, &result.svg) {
                    Ok(file) => PageResult::Scene {
                        file,
                        usage: result.usage,
                        cached: result.from_cache,
                    },
                    Err(e) => PageResult::Fallback(format!("暫存 SVG：{e}"), result.usage),
                }
            }
            Err(reason) => PageResult::Fallback(reason, result.usage),
        },
        Err(LayersError::Failed(message, usage)) => PageResult::Fallback(message, usage),
        Err(LayersError::Fatal(message)) => PageResult::Fatal(message),
    };
    (result, prescan)
}

/// 逐頁送 NB3。`skip[i]` 有值的頁不送出，直接記為退回（例如補白成 16:9 的頁）。
/// 解析成功的頁寫進 `spill`，結果只帶檔案位置。
pub(crate) fn fetch_scenes(
    t: &dyn Transport,
    layers: &CloudLayers,
    images: &[RgbImage],
    skip: &[Option<String>],
    spill: &SpillDir,
    progress: &mut dyn FnMut(Progress) -> bool,
) -> Result<Fetched> {
    let total = images.len();
    let next = AtomicUsize::new(0);
    // stop：不再送出新請求（取消或某頁 Fatal）；kill：終止進行中的請求（只有取消）
    let stop = AtomicBool::new(false);
    let kill = AtomicBool::new(false);
    let fatal: Mutex<Option<String>> = Mutex::new(None);
    let mut scenes: Vec<SceneSlot> = vec![None; total];
    let mut usage = Usage::default();
    let mut prescan_usage = Usage::default();
    let mut cancelled = false;

    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel::<Event>();
        for _ in 0..WORKERS.min(total) {
            let tx = tx.clone();
            let (next, stop, kill, fatal) = (&next, &stop, &kill, &fatal);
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
                            Usage::default(),
                        ));
                        continue;
                    }
                    let _ = tx.send(Event::State(i, LayersState::Uploading));
                    let (result, prescan) = match upload_png(&images[i]) {
                        Ok(png) => {
                            let _ = tx.send(Event::State(i, LayersState::Waiting));
                            fetch_page(t, stop, kill, layers, (i, &png), spill)
                        }
                        Err(error) => (
                            PageResult::Fallback(error.to_string(), Usage::default()),
                            Usage::default(),
                        ),
                    };
                    if let PageResult::Fatal(message) = &result {
                        // 只停止送出新請求；其他頁進行中的請求可能已計費，讓它們做完
                        stop.store(true, Ordering::SeqCst);
                        fatal
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get_or_insert_with(|| message.clone());
                    }
                    let _ = tx.send(Event::Finished(i, result, prescan));
                }
            });
        }
        drop(tx);

        // 主執行緒：轉發進度、收集結果，直到所有工作執行緒結束。
        // 一段時間沒有事件就送心跳，讓使用者在等待回應時也能取消。
        let cancel = |cancelled: &mut bool| {
            *cancelled = true;
            stop.store(true, Ordering::SeqCst);
            kill.store(true, Ordering::SeqCst);
        };
        loop {
            let event = match rx.recv_timeout(HEARTBEAT) {
                Ok(event) => event,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if !cancelled && !progress(Progress::Heartbeat) {
                        cancel(&mut cancelled);
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            let (page, state) = match event {
                Event::State(page, state) => (page, state),
                Event::Finished(page, result, prescan) => {
                    prescan_usage += prescan;
                    match result {
                        PageResult::Scene {
                            file,
                            usage: page_usage,
                            cached,
                        } => {
                            usage += page_usage;
                            scenes[page] = Some(Ok(file));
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
                    }
                }
            };
            if !cancelled && !progress(Progress::Layers { page, total, state }) {
                cancel(&mut cancelled);
            }
        }
    });

    let spent = spend_note(&usage, &prescan_usage);
    if let Some(message) = fatal.into_inner().unwrap_or_else(|e| e.into_inner()) {
        let message = match spent {
            Some(note) => format!("{message}（{note}）"),
            None => message,
        };
        return Err(Error::Config(format!("NB3 雲端拆圖層：{message}")));
    }
    if cancelled {
        return Err(cancelled_error(spent));
    }
    Ok(Fetched {
        scenes,
        usage,
        prescan_usage,
    })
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
        // 同意紀錄放在快取資料夾旁邊，不混進快取的 .json 計數
        let consent = n2p_cloud::ConsentRecord::at(dir.with_extension("consent.json"))
            .grant()
            .unwrap();
        CloudLayers {
            config: n2p_cloud::LayersConfig::new(mode, dir, consent),
            api_key: "AQ.fake-key".into(),
            text_model: "gemini-3.5-flash-lite".into(),
        }
    }

    /// 測試用暫存資料夾（語句結束即刪除）。
    fn spill() -> SpillDir {
        SpillDir::create_in(&std::env::temp_dir().join("n2p-pipeline-test-spill")).unwrap()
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
        let fetched = fetch_scenes(&t, &layers, &images, &vec![None; 7], &spill(), &mut |_| {
            true
        })
        .unwrap();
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
        let fetched = fetch_scenes(&t, &layers, &pages(2), &skip, &spill(), &mut |_| true).unwrap();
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
        let result = fetch_scenes(&t, &layers, &pages(9), &vec![None; 9], &spill(), &mut |p| {
            seen.push(p);
            false
        });
        // 進行中的頁已收到回應（已計費）：取消結果帶著花費
        assert!(
            result.as_ref().is_err_and(Error::is_cancelled),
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
        let result = fetch_scenes(
            &t,
            &layers,
            &pages(9),
            &vec![None; 9],
            &spill(),
            &mut |_| true,
        );
        let Err(Error::Config(msg)) = result else {
            panic!("應為 Config 錯誤")
        };
        assert!(msg.contains("403"), "{msg}");
        assert!(t.calls() <= 3, "Fatal 後不再取新頁：{}", t.calls());
    }

    /// Fatal 中止時，已收到回應的用量仍要讓使用者知道（其他頁已經計費）。
    #[test]
    fn fatal_error_reports_spend_so_far() {
        let svg = background_only_svg();
        let first = AtomicUsize::new(0);
        let t = FakeTransport::new(move |_, _| {
            if first.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(nb3_response(Some(&svg)))
            } else {
                Err(TransportError::Status(403, "denied".into()))
            }
        });
        let layers = cloud_layers("fatal-spend", LayersMode::Standard);
        let result = fetch_scenes(&t, &layers, &pages(2), &[None, None], &spill(), &mut |_| {
            true
        });
        let Err(Error::Config(msg)) = result else {
            panic!("應為 Config 錯誤")
        };
        // nb3_response 的用量：100×1.5e-6 + 1000×30e-6 + 50×7.5e-6 = US$0.0305
        assert!(msg.contains("US$0.0305"), "{msg}");
    }

    #[test]
    fn page_states_end_in_done_cached_or_fallback() {
        let svg = background_only_svg();
        let t = FakeTransport::new(move |_, _| Ok(nb3_response(Some(&svg))));
        let layers = cloud_layers("states", LayersMode::Standard);
        let images = pages(1);
        let mut seen = Vec::new();
        fetch_scenes(&t, &layers, &images, &[None], &spill(), &mut |p| {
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
        fetch_scenes(&t, &layers, &images, &[None], &spill(), &mut |p| {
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
        fetch_scenes(&t, &layers, &pages(1), &[None], &spill(), &mut |_| true).unwrap();
        assert_eq!(t.calls(), 2);
        let prompts = t.prompts.lock().unwrap();
        assert!(
            prompts.iter().any(|p| p.contains("- teacher (center)")),
            "{prompts:?}"
        );
    }

    /// 解析成功的頁寫進暫存資料夾，組頁時才載入。
    #[test]
    fn fetched_pages_are_kept_on_disk() {
        let svg = background_only_svg();
        let t = FakeTransport::new(move |_, _| Ok(nb3_response(Some(&svg))));
        let layers = cloud_layers("kept-on-disk", LayersMode::Standard);
        let spill = SpillDir::create_in(&layers.config.cache_dir.join("spill")).unwrap();
        let fetched =
            fetch_scenes(&t, &layers, &pages(2), &[None, None], &spill, &mut |_| true).unwrap();
        for slot in &fetched.scenes {
            let Some(Ok(file)) = slot else {
                panic!("應為暫存檔：{slot:?}")
            };
            assert!(file.path().exists());
            assert!(file.path().starts_with(spill.path()));
        }
    }

    /// 等待回應時可被終止的傳輸替身：`post_cancellable` 每 10 ms 檢查終止旗標。
    struct BlockingTransport {
        killed: AtomicUsize,
    }

    impl Transport for BlockingTransport {
        fn post(
            &self,
            _model: &str,
            _api_key: &str,
            _body: &Value,
            _policy: &RequestPolicy,
        ) -> std::result::Result<Vec<u8>, TransportError> {
            panic!("應呼叫 post_cancellable，才能在等待時終止請求")
        }

        fn post_cancellable(
            &self,
            _model: &str,
            _api_key: &str,
            _body: &Value,
            _policy: &RequestPolicy,
            stop: &AtomicBool,
        ) -> std::result::Result<Vec<u8>, TransportError> {
            let started = std::time::Instant::now();
            while started.elapsed() < Duration::from_secs(30) {
                if stop.load(Ordering::SeqCst) {
                    self.killed.fetch_add(1, Ordering::SeqCst);
                    return Err(TransportError::Cancelled);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("等了 30 秒仍未被終止")
        }

        fn sleep(&self, _duration: Duration) {}
    }

    /// 三個工作執行緒都在等回應時按取消：數秒內結束，且三個請求都被終止。
    #[test]
    fn cancel_while_every_worker_waits_returns_promptly() {
        let t = BlockingTransport {
            killed: AtomicUsize::new(0),
        };
        let layers = cloud_layers("cancel-waiting", LayersMode::Standard);
        let started = std::time::Instant::now();
        let result = fetch_scenes(
            &t,
            &layers,
            &pages(3),
            &[None, None, None],
            &spill(),
            &mut |p| p != Progress::Heartbeat,
        );
        assert!(
            matches!(result, Err(Error::Cancelled)),
            "{:?}",
            result.err()
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(t.killed.load(Ordering::SeqCst), 3);
    }

    /// 一律回 429 的傳輸；`sleep` 用預設的真實等待（30 秒）。
    struct RateLimited;

    impl Transport for RateLimited {
        fn post(
            &self,
            _model: &str,
            _api_key: &str,
            _body: &Value,
            _policy: &RequestPolicy,
        ) -> std::result::Result<Vec<u8>, TransportError> {
            Err(TransportError::Status(429, "quota".into()))
        }
    }

    /// 429 之後的 30 秒等待也要能取消，不必等滿。
    #[test]
    fn cancel_during_rate_limit_wait_returns_promptly() {
        let layers = cloud_layers("cancel-429", LayersMode::Standard);
        let started = std::time::Instant::now();
        let result = fetch_scenes(
            &RateLimited,
            &layers,
            &pages(1),
            &[None],
            &spill(),
            &mut |p| p != Progress::Heartbeat || started.elapsed() < Duration::from_millis(300),
        );
        assert!(
            matches!(result, Err(Error::Cancelled)),
            "{:?}",
            result.err()
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
    }

    /// 已收到（已計費）的回應之後才取消：取消結果要帶著花費。
    #[test]
    fn cancel_after_a_billed_page_reports_the_spend() {
        let svg = background_only_svg();
        let t = FakeTransport::new(move |_, _| Ok(nb3_response(Some(&svg))));
        let layers = cloud_layers("cancel-spend", LayersMode::Standard);
        let result = fetch_scenes(&t, &layers, &pages(1), &[None], &spill(), &mut |p| {
            !matches!(
                p,
                Progress::Layers {
                    state: LayersState::Done,
                    ..
                }
            )
        });
        let Err(error) = result else {
            panic!("應取消")
        };
        assert!(error.is_cancelled(), "{error}");
        assert!(
            error.spend_note().is_some_and(|n| n.contains("US$")),
            "{error}"
        );
    }

    #[test]
    fn heartbeats_are_sent_while_waiting() {
        let svg = background_only_svg();
        let t = FakeTransport::new(move |_, _| Ok(nb3_response(Some(&svg))))
            .with_delay(Duration::from_millis(600));
        let layers = cloud_layers("heartbeat", LayersMode::Standard);
        let mut beats = 0;
        let result = fetch_scenes(&t, &layers, &pages(1), &[None], &spill(), &mut |p| {
            if p == Progress::Heartbeat {
                beats += 1;
            }
            true
        });
        assert!(result.is_ok(), "{:?}", result.err());
        assert!(beats >= 1, "等待 600 ms 應至少收到 1 次心跳");
    }

    /// 第一個請求等第二個也送出後才回 401；第二個 300 ms 後成功，期間檢查終止旗標。
    struct FatalThenSlow {
        calls: AtomicUsize,
        killed: AtomicUsize,
        svg: String,
    }

    impl Transport for FatalThenSlow {
        fn post(
            &self,
            _model: &str,
            _api_key: &str,
            _body: &Value,
            _policy: &RequestPolicy,
        ) -> std::result::Result<Vec<u8>, TransportError> {
            panic!("應呼叫 post_cancellable")
        }

        fn post_cancellable(
            &self,
            _model: &str,
            _api_key: &str,
            _body: &Value,
            _policy: &RequestPolicy,
            stop: &AtomicBool,
        ) -> std::result::Result<Vec<u8>, TransportError> {
            let started = std::time::Instant::now();
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                while self.calls.load(Ordering::SeqCst) < 2
                    && started.elapsed() < Duration::from_secs(5)
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                return Err(TransportError::Status(401, "API key not valid".into()));
            }
            while started.elapsed() < Duration::from_millis(300) {
                if stop.load(Ordering::SeqCst) {
                    self.killed.fetch_add(1, Ordering::SeqCst);
                    return Err(TransportError::Cancelled);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(nb3_response(Some(&self.svg)))
        }

        fn sleep(&self, _duration: Duration) {}
    }

    /// 某頁金鑰錯誤時，其他頁進行中的請求可能已計費：讓它做完並寫入快取，不終止。
    #[test]
    fn fatal_error_lets_in_flight_requests_finish() {
        let t = FatalThenSlow {
            calls: AtomicUsize::new(0),
            killed: AtomicUsize::new(0),
            svg: background_only_svg(),
        };
        let layers = cloud_layers("fatal-in-flight", LayersMode::Standard);
        let result = fetch_scenes(&t, &layers, &pages(2), &[None, None], &spill(), &mut |_| {
            true
        });
        let Err(Error::Config(msg)) = result else {
            panic!("應為 Config 錯誤")
        };
        assert!(msg.contains("401"), "{msg}");
        assert_eq!(
            t.killed.load(Ordering::SeqCst),
            0,
            "Fatal 不應終止其他頁的請求"
        );
        let cached = std::fs::read_dir(&layers.config.cache_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
            .count();
        assert_eq!(cached, 1, "第 2 頁的回應應已寫入快取");
    }

    /// 取消後不再送出新的計費請求：逾時的頁不重試。
    #[test]
    fn cancel_blocks_the_retry_of_an_in_flight_page() {
        let t = FakeTransport::new(|_, _| Err(TransportError::Timeout))
            .with_delay(Duration::from_millis(100));
        let layers = cloud_layers("cancel-retry", LayersMode::Standard);
        let result = fetch_scenes(&t, &layers, &pages(1), &[None], &spill(), &mut |_| false);
        assert!(
            matches!(result, Err(Error::Cancelled)),
            "{:?}",
            result.err()
        );
        assert!(t.calls() <= 1, "取消後仍重試：{} 次", t.calls());
    }

    /// 取消後不再送出新的計費請求：精細模式預掃完成後不送 NB3。
    #[test]
    fn cancel_blocks_the_nb3_request_after_prescan() {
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
        })
        .with_delay(Duration::from_millis(100));
        let layers = cloud_layers("cancel-prescan", LayersMode::Fine);
        let result = fetch_scenes(&t, &layers, &pages(1), &[None], &spill(), &mut |_| false);
        assert!(
            matches!(result, Err(Error::Cancelled)),
            "{:?}",
            result.err()
        );
        assert!(t.calls() <= 1, "取消後仍送出 NB3：{} 次", t.calls());
    }

    /// 預掃（文字模型）的用量另外記，不併入 NB3 費用。
    #[test]
    fn prescan_usage_is_kept_apart_from_nb3_cost() {
        let svg = background_only_svg();
        let t = FakeTransport::new(move |model, _| {
            if model == n2p_cloud::NB3_MODEL {
                Ok(nb3_response(Some(&svg)))
            } else {
                Ok(serde_json::to_vec(&json!({
                    "candidates": [{"content": {"parts": [
                        {"text": "[{\"name\":\"teacher\",\"position\":\"center\"}]"}
                    ]}}],
                    "usageMetadata": {"promptTokenCount": 10, "candidatesTokenCount": 5}
                }))
                .unwrap())
            }
        });
        let layers = cloud_layers("prescan-usage", LayersMode::Fine);
        let fetched =
            fetch_scenes(&t, &layers, &pages(1), &[None], &spill(), &mut |_| true).unwrap();
        assert_eq!(
            fetched.prescan_usage,
            Usage {
                prompt_tokens: 10,
                image_tokens: 0,
                other_tokens: 5
            }
        );
        assert_eq!(
            fetched.usage,
            Usage {
                prompt_tokens: 100,
                image_tokens: 1000,
                other_tokens: 50
            }
        );
    }

    #[test]
    fn debug_hides_api_key() {
        let layers = cloud_layers("debug", LayersMode::Standard);
        let text = format!("{layers:?}");
        assert!(!text.contains("AQ.fake-key"), "{text}");
    }
}
