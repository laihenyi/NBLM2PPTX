//! NB3（`gemini-nano-banana-3`）`SVG_LAYERING` 用戶端：把一頁投影片拆成 SVG 圖層。
//!
//! - **快取**：原始回應先寫入快取再解析。已收到（已計費）的頁面重跑時不重送，
//!   即使那次回應沒有 SVG。
//! - **重試**：逾時、5xx、連線錯誤、回應缺 SVG 重試 1 次；429 等 30 秒後重試 1 次；
//!   其他 4xx（金鑰錯、模型不存在）回傳 [`LayersError::Fatal`]，中止整份轉換。
//! - **計費**：[`Usage::cost_usd`] 只計入實際收到回應的呼叫；逾時的呼叫可能另有計費，無法得知。

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use crate::Consent;
use crate::b64;

/// NB3 模型名稱。
pub const NB3_MODEL: &str = "gemini-nano-banana-3";

/// 「標準」細度的通用指令（里程碑 0 定稿的 `standard_v1`）。
const STANDARD_PROMPT: &str = include_str!("prompts/layers_standard.txt");

/// 「精細」細度最多點名幾個元素。
const MAX_FINE_ELEMENTS: usize = 30;

/// 429 之後等多久再重試。
const RATE_LIMIT_WAIT: Duration = Duration::from_secs(30);

/// 一個請求最多送幾次（第 1 次 + 重試 1 次）。
const MAX_ATTEMPTS: u32 = 2;

/// 拆解細度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayersMode {
    /// 通用指令。
    Standard,
    /// 先用文字模型列出元素清單，再逐一點名。
    Fine,
}

/// NB3 拆圖層設定（與 [`crate::CloudConfig`] 分開）。必須持有 [`Consent`] 才能建立。
#[derive(Debug, Clone)]
pub struct LayersConfig {
    pub mode: LayersMode,
    /// 回應快取資料夾（見 [`default_cache_dir`]）。
    pub cache_dir: PathBuf,
    consent: Consent,
}

impl LayersConfig {
    pub fn new(mode: LayersMode, cache_dir: PathBuf, consent: Consent) -> Self {
        Self {
            mode,
            cache_dir,
            consent,
        }
    }

    /// 建立 [`CurlTransport`] 用的憑證。
    pub fn consent(&self) -> &Consent {
        &self.consent
    }
}

/// 單次請求的逾時。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestPolicy {
    pub connect_timeout_secs: u32,
    pub max_time_secs: u32,
}

/// NB3 實測一頁 90–330 秒，總逾時取 600 秒。
pub const NB3_POLICY: RequestPolicy = RequestPolicy {
    connect_timeout_secs: 20,
    max_time_secs: 600,
};

/// 元素清單預掃（文字模型）的逾時。
const INVENTORY_POLICY: RequestPolicy = RequestPolicy {
    connect_timeout_secs: 20,
    max_time_secs: 120,
};

/// 傳輸層錯誤。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    /// 超過 [`RequestPolicy`] 的逾時（curl 結束碼 28）。
    Timeout,
    /// 非 2xx 的 HTTP 狀態與錯誤訊息。
    Status(u16, String),
    /// 其他錯誤（無法執行 curl、連線失敗、讀檔失敗）。
    Io(String),
    /// 呼叫端已停止送出（取消，或其他頁發生無法繼續的錯誤）；不重試。
    Cancelled,
}

/// 送出 `generateContent` 請求的方式。測試以替身注入；計畫二可換成 NSURLSession。
pub trait Transport: Sync {
    /// 送出一次請求，回傳 2xx 的原始回應位元組。
    fn post(
        &self,
        model: &str,
        api_key: &str,
        body: &Value,
        policy: &RequestPolicy,
    ) -> Result<Vec<u8>, TransportError>;

    /// 同 [`Transport::post`]，但 `stop` 設下後不再送出，且終止進行中的請求。
    /// 預設實作只在送出前檢查一次；能中途終止的傳輸（[`CurlTransport`]）會覆寫。
    fn post_cancellable(
        &self,
        model: &str,
        api_key: &str,
        body: &Value,
        policy: &RequestPolicy,
        stop: &AtomicBool,
    ) -> Result<Vec<u8>, TransportError> {
        if stop.load(Ordering::SeqCst) {
            return Err(TransportError::Cancelled);
        }
        self.post(model, api_key, body, policy)
    }

    /// 重試前的等待。測試替身覆寫成不真的等。
    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// 透過系統 curl 送出請求（金鑰經 stdin 傳給 curl，不出現在命令列）。必須持有 [`Consent`]。
pub struct CurlTransport {
    _consent: Consent,
    /// 請求與回應暫存檔（頁面影像、回傳圖層）放這裡；NB3 用快取的 `spill/`，
    /// 強制結束時留下的檔案由快取清理一併刪除。
    temp_dir: PathBuf,
}

impl CurlTransport {
    pub fn new(consent: &Consent, temp_dir: impl Into<PathBuf>) -> Self {
        Self {
            _consent: consent.clone(),
            temp_dir: temp_dir.into(),
        }
    }
}

impl Transport for CurlTransport {
    fn post(
        &self,
        model: &str,
        api_key: &str,
        body: &Value,
        policy: &RequestPolicy,
    ) -> Result<Vec<u8>, TransportError> {
        crate::http::post_once(model, api_key, body, policy, None, &self.temp_dir)
    }

    fn post_cancellable(
        &self,
        model: &str,
        api_key: &str,
        body: &Value,
        policy: &RequestPolicy,
        stop: &AtomicBool,
    ) -> Result<Vec<u8>, TransportError> {
        crate::http::post_once(model, api_key, body, policy, Some(stop), &self.temp_dir)
    }
}

/// 一次回應的 token 用量。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Usage {
    pub prompt_tokens: u64,
    /// 輸出影像（含 SVG）的 token。
    pub image_tokens: u64,
    /// 其餘輸出 token（文字 + 思考）。
    pub other_tokens: u64,
}

impl Usage {
    /// 依 NB3 價目換算美元：輸入 US$1.5／百萬、影像輸出 US$30／百萬、其他輸出 US$7.5／百萬。
    pub fn cost_usd(&self) -> f64 {
        self.prompt_tokens as f64 * 1.5e-6
            + self.image_tokens as f64 * 30e-6
            + self.other_tokens as f64 * 7.5e-6
    }
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.prompt_tokens += other.prompt_tokens;
        self.image_tokens += other.image_tokens;
        self.other_tokens += other.other_tokens;
    }
}

/// 一頁的拆解結果。
#[derive(Debug, Clone)]
pub struct LayersResult {
    pub svg: String,
    /// 這次實際收到回應的呼叫用量；命中快取時為 0。
    pub usage: Usage,
    pub from_cache: bool,
    /// 送出幾次請求（命中快取為 0）。
    pub attempts: u32,
}

/// 拆解失敗。
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum LayersError {
    /// 中止整份轉換（金鑰錯、權限不足、模型不存在）。
    #[error("{0}")]
    Fatal(String),
    /// 這一頁退回本機流程；附上已收到回應的用量（仍會計費）。
    #[error("{0}")]
    Failed(String, Usage),
}

/// 組出 `SVG_LAYERING` 請求：頁面 PNG + 指令。
pub fn build_layers_body(png: &[u8], prompt: &str) -> Value {
    json!({
        "contents": [{
            "role": "user",
            "parts": [
                {"inlineData": {"mimeType": "image/png", "data": b64::encode(png)}},
                {"text": prompt}
            ]
        }],
        "generationConfig": {
            "responseModalities": ["TEXT", "IMAGE"],
            "imageConfig": {"task": "SVG_LAYERING"}
        }
    })
}

/// 依 `inlineData.mimeType == "image/svg+xml"` 找出 SVG（不依 part 索引）。
pub fn extract_svg(resp: &Value) -> Option<String> {
    response_parts(resp)
        .filter_map(|part| part.get("inlineData"))
        .filter(|data| data.get("mimeType").and_then(Value::as_str) == Some("image/svg+xml"))
        .filter_map(|data| data.get("data").and_then(Value::as_str))
        .find_map(|encoded| String::from_utf8(b64::decode(encoded).ok()?).ok())
}

/// 所有候選回應的 parts。
fn response_parts(resp: &Value) -> impl Iterator<Item = &Value> {
    resp.get("candidates")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c.pointer("/content/parts").and_then(Value::as_array))
        .flatten()
}

/// 讀出 `usageMetadata`。
pub fn parse_usage(resp: &Value) -> Usage {
    let meta = resp.get("usageMetadata");
    let count = |field: &str| {
        meta.and_then(|m| m.get(field))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    let image_tokens = meta
        .and_then(|m| m.get("candidatesTokensDetails"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|d| d.get("modality").and_then(Value::as_str) == Some("IMAGE"))
        .filter_map(|d| d.get("tokenCount").and_then(Value::as_u64))
        .sum();
    Usage {
        prompt_tokens: count("promptTokenCount"),
        image_tokens,
        other_tokens: count("candidatesTokenCount").saturating_sub(image_tokens)
            + count("thoughtsTokenCount"),
    }
}

/// 依細度組出指令；「精細」在通用指令後逐一點名元素（最多 30 個）。
pub fn layers_prompt(mode: LayersMode, inventory: Option<&[String]>) -> String {
    let mut prompt = STANDARD_PROMPT.to_owned();
    if mode == LayersMode::Fine
        && let Some(names) = inventory.filter(|n| !n.is_empty())
    {
        prompt.push_str("\nCreate exactly one separate layer for each of these elements:");
        for name in names.iter().take(MAX_FINE_ELEMENTS) {
            prompt.push_str("\n- ");
            prompt.push_str(name);
        }
    }
    prompt
}

/// 拆解一頁。先查快取；未命中才送出，原始回應先寫入快取再解析。
pub fn fetch_layers(
    t: &dyn Transport,
    api_key: &str,
    cfg: &LayersConfig,
    png: &[u8],
    inventory: Option<&[String]>,
) -> Result<LayersResult, LayersError> {
    let prompt = layers_prompt(cfg.mode, inventory);
    let body = build_layers_body(png, &prompt);
    let cache = Cache::new(&cfg.cache_dir);
    let key = Cache::key(NB3_MODEL, &prompt, png);
    let sent = send_cached(
        t,
        api_key,
        NB3_MODEL,
        &body,
        &NB3_POLICY,
        &cache,
        &key,
        extract_svg,
        "回應沒有 SVG",
    )?;
    Ok(LayersResult {
        svg: sent.value,
        usage: sent.usage,
        from_cache: sent.attempts == 0,
        attempts: sent.attempts,
    })
}

/// [`send_cached`] 的結果。
struct Sent<T> {
    value: T,
    /// 這次實際收到回應的用量（命中快取為 0）。
    usage: Usage,
    /// 送出次數（命中快取為 0）。
    attempts: u32,
}

/// 先查快取；未命中就送出（最多 [`MAX_ATTEMPTS`] 次），收到的原始回應先寫入快取再以 `parse` 解析。
///
/// 快取中的回應解析失敗時直接回傳 `Failed`：那次呼叫已經計費，不重送。
#[allow(clippy::too_many_arguments)]
fn send_cached<T>(
    t: &dyn Transport,
    api_key: &str,
    model: &str,
    body: &Value,
    policy: &RequestPolicy,
    cache: &Cache,
    key: &str,
    parse: impl Fn(&Value) -> Option<T>,
    missing: &str,
) -> Result<Sent<T>, LayersError> {
    let redact = |text: String| crate::http::redact_secret(&text, api_key);
    if let Some(resp) = cache.get(key) {
        return match parse(&resp) {
            Some(value) => Ok(Sent {
                value,
                usage: Usage::default(),
                attempts: 0,
            }),
            None => Err(LayersError::Failed(
                format!("快取中的回應無法使用（{missing}）；已收到回應的呼叫不重送"),
                Usage::default(),
            )),
        };
    }

    let mut usage = Usage::default();
    let mut attempts = 0;
    loop {
        attempts += 1;
        let mut wait = Duration::ZERO;
        let reason = match t.post(model, api_key, body, policy) {
            Ok(raw) => {
                if let Err(error) = cache.put(key, &raw) {
                    eprintln!("  ! 無法寫入雲端快取（{error}）；重跑時這一頁會重送");
                }
                match serde_json::from_slice::<Value>(&raw) {
                    Ok(resp) => {
                        usage += parse_usage(&resp);
                        if let Some(value) = parse(&resp) {
                            return Ok(Sent {
                                value,
                                usage,
                                attempts,
                            });
                        }
                        missing.to_owned()
                    }
                    Err(error) => format!("回應不是有效的 JSON：{error}"),
                }
            }
            Err(TransportError::Timeout) => format!("逾時（超過 {} 秒）", policy.max_time_secs),
            Err(TransportError::Status(429, message)) => {
                wait = RATE_LIMIT_WAIT;
                format!("HTTP 429：{message}")
            }
            Err(TransportError::Status(status, message))
                if (400..500).contains(&status) && status != 408 =>
            {
                return Err(LayersError::Fatal(redact(format!(
                    "Gemini 拒絕請求（HTTP {status}）：{message}"
                ))));
            }
            Err(TransportError::Status(status, message)) => format!("HTTP {status}：{message}"),
            Err(TransportError::Io(message)) => message,
            Err(TransportError::Cancelled) => {
                return Err(LayersError::Failed("已停止送出".into(), usage));
            }
        };
        if attempts >= MAX_ATTEMPTS {
            return Err(LayersError::Failed(
                redact(format!("{model} 送出 {attempts} 次仍失敗：{reason}")),
                usage,
            ));
        }
        if !wait.is_zero() {
            t.sleep(wait);
        }
    }
}

/// 預掃結果：元素清單與這次呼叫的用量（文字模型價目不同，`Usage::cost_usd` 不適用）。
#[derive(Debug, Clone, PartialEq)]
pub struct Inventory {
    /// 「名稱 (位置)」。
    pub names: Vec<String>,
    /// 實際收到回應的用量；命中快取時為 0。
    pub usage: Usage,
}

/// 「精細」模式的元素清單預掃：文字模型回傳 JSON 元素清單（「名稱（位置）」）。
///
/// 回應同樣快取：重跑時清單不變，NB3 的快取鍵（含清單）才會命中。
pub fn inventory_elements(
    t: &dyn Transport,
    api_key: &str,
    text_model: &str,
    cfg: &LayersConfig,
    png: &[u8],
) -> Result<Inventory, LayersError> {
    let body = json!({
        "contents": [{
            "role": "user",
            "parts": [
                {"inlineData": {"mimeType": "image/png", "data": b64::encode(png)}},
                {"text": INVENTORY_PROMPT}
            ]
        }],
        "generationConfig": {
            "responseMimeType": "application/json",
            "responseSchema": {
                "type": "ARRAY",
                "items": {
                    "type": "OBJECT",
                    "properties": {
                        "name": {"type": "STRING"},
                        "position": {"type": "STRING"}
                    },
                    "required": ["name", "position"]
                }
            }
        }
    });
    let cache = Cache::new(&cfg.cache_dir);
    let key = Cache::key(text_model, INVENTORY_PROMPT, png);
    let sent = send_cached(
        t,
        api_key,
        text_model,
        &body,
        &INVENTORY_POLICY,
        &cache,
        &key,
        parse_inventory,
        "回應沒有元素清單",
    )?;
    Ok(Inventory {
        names: sent.value,
        usage: sent.usage,
    })
}

/// 預掃指令：列出每個應該獨立成圖層的元素（不含文字）。
const INVENTORY_PROMPT: &str = "List every distinct visible element on this slide that should \
become its own layer: each person, character, animal, object, icon, illustration panel, speech \
bubble, card, arrow and decorative element. Do not list text. For each element give a short name \
and its rough position on the slide, such as \"top left\" or \"center\".";

/// 解析預掃回應：文字 part 串接後是 `[{name, position}]`，轉成「名稱 (位置)」。
fn parse_inventory(resp: &Value) -> Option<Vec<String>> {
    let text: String = response_parts(resp)
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect();
    let items: Vec<Value> = serde_json::from_str(text.trim()).ok()?;
    let names = items
        .iter()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.trim();
            let position = item
                .get("position")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            match (name.is_empty(), position.is_empty()) {
                (true, _) => None,
                (false, true) => Some(name.to_owned()),
                (false, false) => Some(format!("{name} ({position})")),
            }
        })
        .collect();
    Some(names)
}

/// 快取資料夾底下放組頁用 SVG 暫存的子資料夾名稱。
pub const SPILL_SUBDIR: &str = "spill";

/// 刪除 `dir` 底下修改時間不晚於 `cutoff` 的子資料夾。`dir` 不存在時回傳 0。
/// 清掉 `spill/` 裡過期的項目：每次轉換的場景資料夾，以及請求／回應暫存檔
/// （強制結束時留下的）。
fn purge_spill(dir: &std::path::Path, cutoff: SystemTime) -> io::Result<usize> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        let metadata = entry.metadata()?;
        if metadata.modified()? > cutoff {
            continue;
        }
        if metadata.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
        removed += 1;
    }
    Ok(removed)
}

/// 回應快取：每個鍵一個 `{key}.json`。
#[derive(Debug, Clone)]
pub struct Cache {
    dir: PathBuf,
}

impl Cache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// 快取鍵：模型、指令、PNG 以 0x00 分隔後取 FNV-1a 64 位元，十六進位。
    pub fn key(model: &str, prompt: &str, png: &[u8]) -> String {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let fields: [&[u8]; 3] = [model.as_bytes(), prompt.as_bytes(), png];
        for (i, field) in fields.iter().enumerate() {
            if i > 0 {
                hash = fnv1a(hash, &[0]);
            }
            hash = fnv1a(hash, field);
        }
        format!("{hash:016x}")
    }

    /// 快取鍵只接受十六進位字元，避免拼出資料夾以外的路徑。
    fn path(&self, key: &str) -> Option<PathBuf> {
        (!key.is_empty() && key.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| self.dir.join(format!("{key}.json")))
    }

    /// 讀取快取；檔案不完整（解析失敗）時刪除並視為未命中。
    pub fn get(&self, key: &str) -> Option<Value> {
        let path = self.path(key)?;
        let bytes = fs::read(&path).ok()?;
        match serde_json::from_slice(&bytes) {
            Ok(value) => Some(value),
            Err(_) => {
                let _ = fs::remove_file(&path);
                None
            }
        }
    }

    /// 寫入快取：先寫 `{key}.json.tmp` 再改名，中斷時不留下寫一半的 `{key}.json`。
    pub fn put(&self, key: &str, raw: &[u8]) -> io::Result<()> {
        let path = self
            .path(key)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "快取鍵不合法"))?;
        fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join(format!("{key}.json.tmp"));
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            // 回應含使用者的頁面內容：只有本人可讀
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(raw)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, &path)
    }

    /// 刪除修改時間早於 `age` 之前的快取檔，以及 [`SPILL_SUBDIR`] 底下同樣過期的暫存資料夾
    ///（App 被強制結束時殘留），回傳刪除的數量（一個資料夾計 1）。
    pub fn purge_older_than(&self, age: Duration) -> io::Result<usize> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        let cutoff = SystemTime::now()
            .checked_sub(age)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let mut removed = 0;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !(name.ends_with(".json") || name.ends_with(".json.tmp")) {
                continue;
            }
            let modified = entry.metadata()?.modified()?;
            if modified <= cutoff {
                fs::remove_file(entry.path())?;
                removed += 1;
            }
        }
        Ok(removed + purge_spill(&self.dir.join(SPILL_SUBDIR), cutoff)?)
    }
}

fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// 預設快取資料夾。macOS：`$HOME/Library/Caches/n2p/nb3`（App Store 版的 HOME 在沙盒容器內）；
/// Windows：`%LOCALAPPDATA%\n2p\cache\nb3`。
pub fn default_cache_dir() -> Option<PathBuf> {
    let non_empty = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    #[cfg(target_os = "windows")]
    {
        non_empty("LOCALAPPDATA").map(|d| PathBuf::from(d).join("n2p").join("cache").join("nb3"))
    }
    #[cfg(target_os = "macos")]
    {
        non_empty("HOME").map(|h| PathBuf::from(h).join("Library/Caches/n2p/nb3"))
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        non_empty("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| non_empty("HOME").map(|h| PathBuf::from(h).join(".cache")))
            .map(|d| d.join("n2p").join("nb3"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, Ordering};

    const KEY: &str = "AQ.test-secret-key-123";

    struct FakeTransport {
        responses: Mutex<VecDeque<Result<Vec<u8>, TransportError>>>,
        calls: AtomicU32,
        sleeps: Mutex<Vec<Duration>>,
        models: Mutex<Vec<String>>,
    }

    impl FakeTransport {
        fn new(responses: Vec<Result<Vec<u8>, TransportError>>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
                calls: AtomicU32::new(0),
                sleeps: Mutex::new(Vec::new()),
                models: Mutex::new(Vec::new()),
            }
        }
        fn calls(&self) -> u32 {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl Transport for FakeTransport {
        fn post(
            &self,
            model: &str,
            _api_key: &str,
            _body: &Value,
            _policy: &RequestPolicy,
        ) -> Result<Vec<u8>, TransportError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.models.lock().unwrap().push(model.to_owned());
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .expect("FakeTransport 回應用完")
        }
        fn sleep(&self, duration: Duration) {
            self.sleeps.lock().unwrap().push(duration);
        }
    }

    #[test]
    fn default_post_cancellable_refuses_after_stop() {
        let t = FakeTransport::new(Vec::new());
        let stop = std::sync::atomic::AtomicBool::new(true);
        let result = t.post_cancellable("m", "k", &serde_json::json!({}), &NB3_POLICY, &stop);
        assert_eq!(result, Err(TransportError::Cancelled));
        assert_eq!(t.calls(), 0);
    }

    fn inline(mime: &str, data: &[u8]) -> Value {
        json!({"inlineData": {"mimeType": mime, "data": b64::encode(data)}})
    }

    /// 回應的 parts：`svg_at` 指定 SVG 放在第幾個 part；`None` 表示只有 PNG。
    fn response(svg_at: Option<usize>, parts_len: usize) -> Vec<u8> {
        let mut parts: Vec<Value> = (0..parts_len)
            .map(|i| json!({"toolCall": {"toolType": "MEDIA_PROCESSING", "id": format!("c{i}")}}))
            .collect();
        parts.push(inline("image/png", b"png-bytes"));
        if let Some(i) = svg_at {
            parts.insert(i, inline("image/svg+xml", b"<svg id=\"ok\"/>"));
        }
        serde_json::to_vec(&json!({
            "candidates": [{"content": {"parts": parts, "role": "model"}, "finishReason": "STOP"}],
            "usageMetadata": {
                "promptTokenCount": 1000,
                "candidatesTokenCount": 2000,
                "candidatesTokensDetails": [{"modality": "IMAGE", "tokenCount": 1680}],
                "thoughtsTokenCount": 100
            }
        }))
        .unwrap()
    }

    fn ok_svg() -> Result<Vec<u8>, TransportError> {
        Ok(response(Some(2), 4))
    }

    fn no_svg() -> Result<Vec<u8>, TransportError> {
        Ok(response(None, 4))
    }

    fn temp_cfg(name: &str, mode: LayersMode) -> LayersConfig {
        let dir = std::env::temp_dir().join(format!(
            "n2p-layers-test-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        LayersConfig::new(mode, dir, crate::consent::test_consent())
    }

    #[test]
    fn extract_svg_finds_part_by_mime_not_index() {
        for (at, len) in [(2, 4), (4, 4)] {
            let resp: Value = serde_json::from_slice(&response(Some(at), len)).unwrap();
            assert_eq!(
                extract_svg(&resp).as_deref(),
                Some("<svg id=\"ok\"/>"),
                "SVG 在 part {at}"
            );
        }
        let resp: Value = serde_json::from_slice(&response(None, 4)).unwrap();
        assert_eq!(extract_svg(&resp), None);
    }

    #[test]
    fn missing_svg_retries_once_then_fails() {
        let t = FakeTransport::new(vec![no_svg(), no_svg()]);
        let cfg = temp_cfg("missing", LayersMode::Standard);
        let err = fetch_layers(&t, KEY, &cfg, b"page-a", None).unwrap_err();
        assert!(matches!(err, LayersError::Failed(..)), "{err:?}");
        assert_eq!(t.calls(), 2);
        // 兩次都收到回應，都會計費
        let LayersError::Failed(_, usage) = err else {
            unreachable!()
        };
        assert_eq!(usage.image_tokens, 2 * 1680);
    }

    #[test]
    fn timeout_retries_once_then_succeeds() {
        let t = FakeTransport::new(vec![Err(TransportError::Timeout), ok_svg()]);
        let cfg = temp_cfg("timeout", LayersMode::Standard);
        let r = fetch_layers(&t, KEY, &cfg, b"page-b", None).unwrap();
        assert_eq!(r.attempts, 2);
        assert!(!r.from_cache);
        assert_eq!(r.svg, "<svg id=\"ok\"/>");
        assert_eq!(t.models.lock().unwrap()[0], NB3_MODEL);
    }

    #[test]
    fn cancelled_transport_is_not_retried() {
        let t = FakeTransport::new(vec![Err(TransportError::Cancelled), ok_svg()]);
        let cfg = temp_cfg("cancelled", LayersMode::Standard);
        let err = fetch_layers(&t, KEY, &cfg, b"page-cancel", None).unwrap_err();
        assert!(matches!(err, LayersError::Failed(..)), "{err:?}");
        assert_eq!(t.calls(), 1);
    }

    #[test]
    fn auth_error_is_fatal_without_retry() {
        let t = FakeTransport::new(vec![Err(TransportError::Status(
            403,
            "permission denied".into(),
        ))]);
        let cfg = temp_cfg("auth", LayersMode::Standard);
        let err = fetch_layers(&t, KEY, &cfg, b"page-c", None).unwrap_err();
        assert!(matches!(err, LayersError::Fatal(_)), "{err:?}");
        assert_eq!(t.calls(), 1);
    }

    #[test]
    fn rate_limit_waits_then_retries_once() {
        let t = FakeTransport::new(vec![
            Err(TransportError::Status(429, "quota".into())),
            ok_svg(),
        ]);
        let cfg = temp_cfg("rate", LayersMode::Standard);
        let r = fetch_layers(&t, KEY, &cfg, b"page-d", None).unwrap();
        assert_eq!(r.attempts, 2);
        assert_eq!(*t.sleeps.lock().unwrap(), vec![Duration::from_secs(30)]);

        // 連續兩次 429：不再等第三次
        let t = FakeTransport::new(vec![
            Err(TransportError::Status(429, "quota".into())),
            Err(TransportError::Status(429, "quota".into())),
        ]);
        let err = fetch_layers(&t, KEY, &cfg, b"page-d2", None).unwrap_err();
        assert!(matches!(err, LayersError::Failed(..)), "{err:?}");
        assert_eq!(t.calls(), 2);
    }

    #[test]
    fn server_error_retries_once_without_waiting() {
        let t = FakeTransport::new(vec![
            Err(TransportError::Status(503, "unavailable".into())),
            ok_svg(),
        ]);
        let cfg = temp_cfg("5xx", LayersMode::Standard);
        let r = fetch_layers(&t, KEY, &cfg, b"page-e", None).unwrap();
        assert_eq!(r.attempts, 2);
        assert!(t.sleeps.lock().unwrap().is_empty());
    }

    #[test]
    fn cache_hit_skips_network() {
        let t = FakeTransport::new(vec![ok_svg()]);
        let cfg = temp_cfg("hit", LayersMode::Standard);
        let first = fetch_layers(&t, KEY, &cfg, b"page-f", None).unwrap();
        assert!(!first.from_cache);
        let second = fetch_layers(&t, KEY, &cfg, b"page-f", None).unwrap();
        assert_eq!(t.calls(), 1);
        assert!(second.from_cache);
        assert_eq!(second.attempts, 0);
        assert_eq!(second.usage, Usage::default(), "命中快取不再計費");
        assert_eq!(second.svg, first.svg);
    }

    #[test]
    fn raw_response_is_cached_before_parsing() {
        let t = FakeTransport::new(vec![no_svg(), no_svg()]);
        let cfg = temp_cfg("raw", LayersMode::Standard);
        assert!(fetch_layers(&t, KEY, &cfg, b"page-g", None).is_err());
        assert_eq!(t.calls(), 2);
        // 已計費的回應不重送：第二次直接失敗
        let err = fetch_layers(&t, KEY, &cfg, b"page-g", None).unwrap_err();
        assert!(matches!(err, LayersError::Failed(..)), "{err:?}");
        assert_eq!(t.calls(), 2);
    }

    #[test]
    fn truncated_cache_entry_is_a_miss() {
        let cfg = temp_cfg("trunc", LayersMode::Standard);
        let cache = Cache::new(&cfg.cache_dir);
        let key = Cache::key(
            NB3_MODEL,
            &layers_prompt(LayersMode::Standard, None),
            b"page-h",
        );
        let full = response(Some(2), 4);
        cache.put(&key, &full[..full.len() / 2]).unwrap();
        assert!(cache.get(&key).is_none());
        assert!(
            !cfg.cache_dir.join(format!("{key}.json")).exists(),
            "寫一半的快取檔要刪除"
        );

        let t = FakeTransport::new(vec![ok_svg()]);
        let r = fetch_layers(&t, KEY, &cfg, b"page-h", None).unwrap();
        assert!(!r.from_cache);
        assert_eq!(t.calls(), 1);
    }

    #[test]
    fn put_leaves_no_temp_file() {
        let cfg = temp_cfg("tmp", LayersMode::Standard);
        let cache = Cache::new(&cfg.cache_dir);
        cache.put("00ff", b"{}").unwrap();
        let names: Vec<String> = fs::read_dir(&cfg.cache_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["00ff.json".to_owned()]);
    }

    #[test]
    fn cache_key_separates_fields_and_is_hex() {
        let a = Cache::key("m", "ab", b"c");
        let b = Cache::key("m", "a", b"bc");
        assert_ne!(a, b, "欄位之間要有分隔，避免串接後相同");
        assert_eq!(a.len(), 16);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        // FNV-1a 64 位元的空輸入（兩個分隔位元組）可手算驗證
        assert_eq!(Cache::key("", "", b""), fnv_reference(&[0, 0]));
    }

    fn fnv_reference(bytes: &[u8]) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{h:016x}")
    }

    #[test]
    fn purge_removes_only_old_entries() {
        let cfg = temp_cfg("purge", LayersMode::Standard);
        let cache = Cache::new(&cfg.cache_dir);
        cache.put("0001", b"{}").unwrap();
        assert_eq!(
            cache.purge_older_than(Duration::from_secs(3600)).unwrap(),
            0
        );
        assert_eq!(cache.purge_older_than(Duration::ZERO).unwrap(), 1);
        assert!(cache.get("0001").is_none());
        // 資料夾不存在也不算錯
        let missing = Cache::new(cfg.cache_dir.join("nope"));
        assert_eq!(missing.purge_older_than(Duration::ZERO).unwrap(), 0);
    }

    /// App 被強制結束時，組頁用的 SVG 暫存資料夾會殘留；7 天清理也要刪掉它。
    #[test]
    fn purge_also_removes_stale_spill_folders() {
        let cfg = temp_cfg("purge-spill", LayersMode::Standard);
        let folder = cfg.cache_dir.join("spill").join("n2p-nb3-x");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("p0.svg"), "<svg/>").unwrap();
        let cache = Cache::new(&cfg.cache_dir);
        assert_eq!(
            cache.purge_older_than(Duration::from_secs(3600)).unwrap(),
            0
        );
        assert!(folder.exists());
        assert_eq!(cache.purge_older_than(Duration::ZERO).unwrap(), 1);
        assert!(!folder.exists());
    }

    /// 強制結束時留下的請求／回應暫存檔（頁面影像、回傳圖層）也要能清掉。
    #[test]
    fn purge_also_removes_leftover_request_files() {
        let cfg = temp_cfg("purge-req", LayersMode::Standard);
        let spill = cfg.cache_dir.join(SPILL_SUBDIR);
        fs::create_dir_all(&spill).unwrap();
        let leftover = spill.join("n2p-cloud-req-1-2-3.tmp");
        fs::write(&leftover, b"page").unwrap();
        let cache = Cache::new(&cfg.cache_dir);
        assert_eq!(
            cache.purge_older_than(Duration::from_secs(3600)).unwrap(),
            0
        );
        assert_eq!(cache.purge_older_than(Duration::ZERO).unwrap(), 1);
        assert!(!leftover.exists());
    }

    #[test]
    fn usage_cost_matches_formula() {
        let resp: Value = serde_json::from_slice(&response(Some(2), 4)).unwrap();
        let usage = parse_usage(&resp);
        assert_eq!(
            usage,
            Usage {
                prompt_tokens: 1000,
                image_tokens: 1680,
                other_tokens: 2000 - 1680 + 100,
            }
        );
        assert!((usage.cost_usd() - (0.0015 + 0.0504 + 0.003150)).abs() < 1e-9);
    }

    #[test]
    fn fatal_error_message_redacts_key() {
        let t = FakeTransport::new(vec![Err(TransportError::Status(
            400,
            format!("API key not valid: {KEY}"),
        ))]);
        let cfg = temp_cfg("redact", LayersMode::Standard);
        let err = fetch_layers(&t, KEY, &cfg, b"page-i", None).unwrap_err();
        let LayersError::Fatal(msg) = err else {
            panic!("應為 Fatal")
        };
        assert!(!msg.contains(KEY), "{msg}");
        assert!(msg.contains("***"), "{msg}");
        assert!(msg.contains("400"), "{msg}");
    }

    #[test]
    fn default_text_model_is_flash_lite() {
        assert_eq!(crate::DEFAULT_TEXT_MODEL, "gemini-3.5-flash-lite");
    }

    #[test]
    fn request_body_asks_for_svg_layering() {
        let body = build_layers_body(b"png", "prompt");
        assert_eq!(
            body.pointer("/generationConfig/imageConfig/task"),
            Some(&json!("SVG_LAYERING"))
        );
        assert_eq!(
            body.pointer("/generationConfig/responseModalities"),
            Some(&json!(["TEXT", "IMAGE"]))
        );
        assert_eq!(
            body.pointer("/contents/0/parts/0/inlineData/mimeType"),
            Some(&json!("image/png"))
        );
        assert_eq!(
            body.pointer("/contents/0/parts/0/inlineData/data"),
            Some(&json!(b64::encode(b"png")))
        );
        assert_eq!(
            body.pointer("/contents/0/parts/1/text"),
            Some(&json!("prompt"))
        );
    }

    #[test]
    fn fine_prompt_names_at_most_thirty_elements() {
        assert_eq!(layers_prompt(LayersMode::Standard, None), STANDARD_PROMPT);
        let names: Vec<String> = (1..=40).map(|i| format!("item {i}")).collect();
        let p = layers_prompt(LayersMode::Fine, Some(&names));
        assert!(p.starts_with(STANDARD_PROMPT));
        assert!(p.contains(
            "\nCreate exactly one separate layer for each of these elements:\n- item 1\n- item 2\n"
        ));
        assert!(p.contains("- item 30"));
        assert!(!p.contains("- item 31"));
        // 標準模式忽略清單
        assert_eq!(
            layers_prompt(LayersMode::Standard, Some(&names)),
            STANDARD_PROMPT
        );
    }

    /// 真實連線（不計費）：無效金鑰應得到 4xx → Fatal，且訊息不含金鑰。
    /// 執行：`cargo test -p n2p-cloud live_invalid_key -- --ignored`
    #[test]
    #[ignore = "需要網路"]
    fn live_invalid_key_is_fatal() {
        let fake = "AQ.invalid-key-for-n2p-test";
        let cfg = temp_cfg("live", LayersMode::Standard);
        let transport = CurlTransport::new(cfg.consent(), cfg.cache_dir.join(SPILL_SUBDIR));
        let err = fetch_layers(&transport, fake, &cfg, b"not-a-png", None).unwrap_err();
        let LayersError::Fatal(msg) = err else {
            panic!("應為 Fatal：{err:?}")
        };
        assert!(!msg.contains(fake), "{msg}");
        eprintln!("{msg}");
    }

    fn inventory_response(text: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "candidates": [{"content": {"parts": [{"text": text}], "role": "model"}}],
            "usageMetadata": {"promptTokenCount": 10, "candidatesTokenCount": 5}
        }))
        .unwrap()
    }

    #[test]
    fn inventory_lists_named_elements_and_is_cached() {
        let t = FakeTransport::new(vec![Ok(inventory_response(
            r#"[{"name":"teacher","position":"bottom right"},{"name":"potted plant","position":"center"}]"#,
        ))]);
        let cfg = temp_cfg("inv", LayersMode::Fine);
        let inv = inventory_elements(&t, KEY, "gemini-3.5-flash-lite", &cfg, b"page-j").unwrap();
        assert_eq!(
            inv.names,
            vec!["teacher (bottom right)", "potted plant (center)"]
        );
        assert_eq!(
            inv.usage,
            Usage {
                prompt_tokens: 10,
                image_tokens: 0,
                other_tokens: 5
            }
        );
        assert_eq!(t.models.lock().unwrap()[0], "gemini-3.5-flash-lite");
        // 重跑時清單不變，NB3 的快取鍵才會命中；快取不計用量
        let again = inventory_elements(&t, KEY, "gemini-3.5-flash-lite", &cfg, b"page-j").unwrap();
        assert_eq!(again.names, inv.names);
        assert_eq!(again.usage, Usage::default());
        assert_eq!(t.calls(), 1);
    }

    #[test]
    fn inventory_without_json_retries_once_then_fails() {
        let t = FakeTransport::new(vec![
            Ok(inventory_response("not json")),
            Ok(inventory_response("still not json")),
        ]);
        let cfg = temp_cfg("inv-bad", LayersMode::Fine);
        let err =
            inventory_elements(&t, KEY, "gemini-3.5-flash-lite", &cfg, b"page-k").unwrap_err();
        assert!(matches!(err, LayersError::Failed(..)), "{err:?}");
        assert_eq!(t.calls(), 2);
    }
}
