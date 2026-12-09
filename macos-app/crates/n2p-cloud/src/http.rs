//! 透過系統 `/usr/bin/curl` 呼叫 Gemini REST API。
//!
//! 安全性設計：
//! - API key 以 curl config（`x-goog-api-key` 標頭）傳遞，絕不放進 URL 查詢參數或命令列引數，
//!   `ps` 看不到金鑰。NB3 的 [`post_once`] 經 stdin（`--config -`）傳入，不落地；
//!   舊的語意精修／局部去字仍用 `0o600` 暫存 config 檔。
//! - 所有暫存檔皆以 RAII `Drop` guard 管理，函式結束或 panic 時立即清除。
//! - 所有錯誤訊息都會移除 `api_key` 字串，防止金鑰外洩。

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::{Error, Result};

const GEMINI_API_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/models";
const MAX_RETRIES: usize = 3;
const CONNECT_TIMEOUT_SECS: &str = "20";
const MAX_TIME_SECS: &str = "180";
/// curl 逾時的結束碼（`CURLE_OPERATION_TIMEDOUT`）。
const CURL_TIMEOUT_EXIT: i32 = 28;
/// 等待 curl 時檢查停止旗標的間隔。
const POLL: Duration = Duration::from_millis(100);

fn curl_command() -> Command {
    #[cfg(target_os = "macos")]
    {
        Command::new("/usr/bin/curl")
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let system_curl = std::env::var_os("SystemRoot")
            .filter(|v| !v.is_empty())
            .map(|root| PathBuf::from(root).join("System32").join("curl.exe"))
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\curl.exe"));
        let mut cmd = if system_curl.is_file() {
            Command::new(system_curl)
        } else {
            Command::new("curl.exe")
        };
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Command::new("curl")
    }
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 具備 `0o600` 權限與 `Drop` 自動清除的暫存檔。
pub(crate) struct PrivateTempFile {
    path: PathBuf,
}

impl PrivateTempFile {
    /// 在系統暫存目錄建立獨佔且權限為 `0o600` 的檔案並寫入內容。
    pub(crate) fn create_with_bytes(prefix: &str, bytes: &[u8]) -> Result<Self> {
        Self::create_in(&std::env::temp_dir(), prefix, bytes)
    }

    /// 在 `dir`（不存在時建立）建立獨佔且權限為 `0o600` 的檔案並寫入內容。
    pub(crate) fn create_in(dir: &Path, prefix: &str, bytes: &[u8]) -> Result<Self> {
        fs::create_dir_all(dir)?;
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);

        for _ in 0..16 {
            let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!("n2p-cloud-{prefix}-{pid}-{nanos}-{seq}.tmp"));
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(&path) {
                Ok(mut file) => {
                    let guard = Self { path };
                    if !bytes.is_empty() {
                        file.write_all(bytes)?;
                    }
                    file.flush()?;
                    return Ok(guard);
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(Error::Io(err)),
            }
        }
        Err(Error::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "無法建立唯一暫存檔",
        )))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PrivateTempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub(crate) fn validate_model_name(model: &str) -> Result<&str> {
    let trimmed = model.trim();
    if trimmed.is_empty()
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(Error::InvalidModelName(trimmed.to_owned()));
    }
    Ok(trimmed)
}

/// 產生 curl `--config` 內容（以標頭傳遞金鑰，避免出現在 URL 與 `ps` 引數中）。
pub(crate) fn format_curl_config(api_key: &str) -> Result<String> {
    if api_key.is_empty() {
        return Err(Error::MissingApiKey);
    }
    if api_key.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
        return Err(Error::InvalidApiKey("不可包含換行或空字元".into()));
    }
    let escaped = escape_curl_quoted(api_key);
    Ok(format!(
        "header = \"x-goog-api-key: {escaped}\"\nheader = \"Content-Type: application/json\"\n"
    ))
}

fn escape_curl_quoted(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn redact_secret(text: &str, api_key: &str) -> String {
    if api_key.is_empty() {
        text.to_owned()
    } else {
        text.replace(api_key, "***")
    }
}

fn is_retryable_status(status: u16) -> bool {
    status == 429 || (500..=599).contains(&status)
}

/// 向 Gemini `generateContent` 端點發送 POST JSON 請求，遇 HTTP 429 / 5xx 自動指數退避重試（最多 3 次）。
pub(crate) fn post_gemini_json(model: &str, api_key: &str, body: &Value) -> Result<Value> {
    let model = validate_model_name(model)?;
    let url = format!("{GEMINI_API_BASE}/{model}:generateContent");
    let curl_cfg_text = format_curl_config(api_key)?;
    let body_bytes = serde_json::to_vec(body)?;

    // 所有暫存檔由 RAII guard 管理，結束時立刻刪除。
    let cfg_file = PrivateTempFile::create_with_bytes("cfg", curl_cfg_text.as_bytes())?;
    let req_file = PrivateTempFile::create_with_bytes("req", &body_bytes)?;
    let resp_file = PrivateTempFile::create_with_bytes("resp", &[])?;

    retry_with_backoff(MAX_RETRIES, std::thread::sleep, || {
        execute_once(
            &url,
            cfg_file.path(),
            req_file.path(),
            resp_file.path(),
            api_key,
        )
    })
}

/// 送出一次請求（不重試），逾時依 `policy`。重試策略由呼叫端決定。
///
/// 金鑰經 stdin 傳給 curl（`--config -`），不寫進任何檔案。`stop` 設下時終止 curl，
/// 回傳 [`TransportError::Cancelled`](crate::layers::TransportError::Cancelled)。
pub(crate) fn post_once(
    model: &str,
    api_key: &str,
    body: &Value,
    policy: &crate::layers::RequestPolicy,
    stop: Option<&AtomicBool>,
    temp_dir: &Path,
) -> std::result::Result<Vec<u8>, crate::layers::TransportError> {
    use crate::layers::TransportError;
    let io = |error: Error| TransportError::Io(redact_secret(&error.to_string(), api_key));
    let model = validate_model_name(model).map_err(io)?;
    let url = format!("{GEMINI_API_BASE}/{model}:generateContent");
    let cfg_text = format_curl_config(api_key).map_err(io)?;
    let body_bytes = serde_json::to_vec(body).map_err(|e| io(Error::Json(e)))?;
    let req_file = PrivateTempFile::create_in(temp_dir, "req", &body_bytes).map_err(io)?;
    let resp_file = PrivateTempFile::create_in(temp_dir, "resp", &[]).map_err(io)?;
    if stop.is_some_and(|s| s.load(Ordering::SeqCst)) {
        return Err(TransportError::Cancelled);
    }

    let mut child = curl_command()
        .args(curl_args(policy, req_file.path(), resp_file.path(), &url))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| TransportError::Io(redact_secret(&format!("無法執行 curl：{e}"), api_key)))?;
    // 寫完設定立刻關閉 stdin，curl 讀到結尾才會送出請求
    if let Some(mut stdin) = child.stdin.take()
        && let Err(e) = stdin.write_all(cfg_text.as_bytes())
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(TransportError::Io(redact_secret(
            &format!("無法把設定傳給 curl：{e}"),
            api_key,
        )));
    }
    // stdout 只有 `-w` 的狀態碼、stderr 只有錯誤訊息，等待期間不讀也不會塞滿管線
    let status = match wait_or_kill(&mut child, stop, POLL) {
        Ok(Some(status)) => status,
        Ok(None) => return Err(TransportError::Cancelled),
        Err(e) => {
            return Err(TransportError::Io(redact_secret(
                &format!("等待 curl 失敗：{e}"),
                api_key,
            )));
        }
    };
    let mut stdout = String::new();
    let mut stderr = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut stdout);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_string(&mut stderr);
    }
    let http_status: u16 = stdout.trim().parse().unwrap_or(0);

    match classify(status.success(), status.code(), http_status) {
        CurlOutcome::Body => fs::read(resp_file.path()).map_err(|e| io(Error::Io(e))),
        CurlOutcome::Timeout => Err(TransportError::Timeout),
        CurlOutcome::CurlFailed => Err(TransportError::Io(format!(
            "curl 結束碼 {:?}：{}",
            status.code(),
            redact_secret(stderr.trim(), api_key)
        ))),
        CurlOutcome::HttpError => {
            let resp_bytes = fs::read(resp_file.path()).unwrap_or_default();
            Err(TransportError::Status(
                http_status,
                extract_error_message(&resp_bytes, api_key),
            ))
        }
    }
}

/// curl 結束後的分類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CurlOutcome {
    /// 2xx，回應本體完整。
    Body,
    /// 超過 `--connect-timeout` 或 `--max-time`（即使已收到標頭）。
    Timeout,
    /// curl 本身失敗（連線、傳輸中斷、寫檔失敗等）。
    CurlFailed,
    /// curl 正常結束，但 HTTP 狀態不是 2xx。
    HttpError,
}

/// 依 curl 結束狀態與 `-w %{http_code}` 分類。curl 失敗時不看 HTTP 狀態：
/// 收到 200 標頭後才逾時，回應本體不完整，必須當成逾時。
fn classify(exit_ok: bool, exit_code: Option<i32>, http_status: u16) -> CurlOutcome {
    if !exit_ok {
        return if exit_code == Some(CURL_TIMEOUT_EXIT) {
            CurlOutcome::Timeout
        } else {
            CurlOutcome::CurlFailed
        };
    }
    if (200..300).contains(&http_status) {
        CurlOutcome::Body
    } else {
        CurlOutcome::HttpError
    }
}

/// NB3 請求的 curl 參數。設定（含金鑰）一律經 stdin 傳入（`--config -`）。
/// 舊的語意精修／生成式修補（僅 CLI）的 curl 參數：金鑰在 `cfg_path` 設定檔裡。
fn legacy_curl_args(cfg_path: &Path, req: &Path, resp: &Path, url: &str) -> Vec<OsString> {
    let mut data = OsString::from("@");
    data.push(req);
    vec![
        // 第一個參數：不讀使用者的 ~/.curlrc（trace／verbose 會把金鑰標頭寫進檔案）
        "-q".into(),
        "--silent".into(),
        "--show-error".into(),
        "--connect-timeout".into(),
        CONNECT_TIMEOUT_SECS.into(),
        "--max-time".into(),
        MAX_TIME_SECS.into(),
        "--config".into(),
        cfg_path.into(),
        "-X".into(),
        "POST".into(),
        "--data-binary".into(),
        data,
        "-o".into(),
        resp.into(),
        "-w".into(),
        "%{http_code}".into(),
        url.into(),
    ]
}

fn curl_args(
    policy: &crate::layers::RequestPolicy,
    req: &Path,
    resp: &Path,
    url: &str,
) -> Vec<OsString> {
    let mut data = OsString::from("@");
    data.push(req);
    vec![
        // 第一個參數：不讀使用者的 ~/.curlrc（trace／verbose 會把金鑰標頭寫進檔案）
        "-q".into(),
        "--silent".into(),
        "--show-error".into(),
        "--connect-timeout".into(),
        policy.connect_timeout_secs.to_string().into(),
        "--max-time".into(),
        policy.max_time_secs.to_string().into(),
        "--config".into(),
        "-".into(),
        "-X".into(),
        "POST".into(),
        "--data-binary".into(),
        data,
        "-o".into(),
        resp.into(),
        "-w".into(),
        "%{http_code}".into(),
        url.into(),
    ]
}

/// 等子行程結束；`stop` 設下時終止並回收它，回傳 `None`。
fn wait_or_kill(
    child: &mut Child,
    stop: Option<&AtomicBool>,
    poll: Duration,
) -> std::io::Result<Option<ExitStatus>> {
    let Some(stop) = stop else {
        return child.wait().map(Some);
    };
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if stop.load(Ordering::SeqCst) {
            let _ = child.kill();
            child.wait()?;
            return Ok(None);
        }
        std::thread::sleep(poll);
    }
}

fn execute_once(
    url: &str,
    cfg_path: &Path,
    req_path: &Path,
    resp_path: &Path,
    api_key: &str,
) -> Result<Value> {
    let mut cmd = curl_command();
    cmd.args(legacy_curl_args(cfg_path, req_path, resp_path, url));

    let output = cmd
        .output()
        .map_err(|e| Error::CurlExec(redact_secret(&e.to_string(), api_key)))?;

    let status_text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let http_status: u16 = status_text.parse().unwrap_or(0);

    if !output.status.success() && http_status == 0 {
        let stderr = redact_secret(String::from_utf8_lossy(&output.stderr).trim(), api_key);
        return Err(Error::CurlExec(format!(
            "curl 結束碼 {:?}：{}",
            output.status.code(),
            stderr
        )));
    }

    let resp_bytes = fs::read(resp_path)?;
    if !(200..300).contains(&http_status) {
        let snippet = extract_error_message(&resp_bytes, api_key);
        return Err(Error::HttpStatus {
            status: http_status,
            message: snippet,
        });
    }

    serde_json::from_slice(&resp_bytes).map_err(Error::Json)
}

fn extract_error_message(resp_bytes: &[u8], api_key: &str) -> String {
    if let Ok(val) = serde_json::from_slice::<Value>(resp_bytes) {
        if let Some(msg) = val.pointer("/error/message").and_then(Value::as_str) {
            return redact_secret(msg, api_key);
        }
    }
    let raw = String::from_utf8_lossy(resp_bytes);
    let trimmed = raw.trim();
    let truncated: String = trimmed.chars().take(400).collect();
    redact_secret(&truncated, api_key)
}

fn retry_with_backoff<T, F, S>(max_retries: usize, mut sleep_fn: S, mut op: F) -> Result<T>
where
    F: FnMut() -> Result<T>,
    S: FnMut(Duration),
{
    let mut attempt = 0usize;
    loop {
        match op() {
            Ok(val) => return Ok(val),
            Err(Error::HttpStatus { status, message })
                if is_retryable_status(status) && attempt < max_retries =>
            {
                let _ = message;
                let backoff = Duration::from_secs(1u64 << attempt);
                sleep_fn(backoff);
                attempt += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn stop_flag_kills_a_running_child() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;
        let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let setter = {
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                stop.store(true, Ordering::SeqCst);
            })
        };
        let started = std::time::Instant::now();
        let status = wait_or_kill(&mut child, Some(&stop), POLL).unwrap();
        setter.join().unwrap();
        assert!(status.is_none(), "應回報被終止");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(child.try_wait().unwrap().is_some(), "子行程應已回收");
    }

    #[cfg(unix)]
    #[test]
    fn finished_child_returns_its_status() {
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        let status = wait_or_kill(&mut child, None, POLL).unwrap();
        assert!(status.is_some_and(|s| s.success()));
    }

    #[test]
    fn timeout_after_headers_is_a_timeout() {
        assert_eq!(classify(false, Some(28), 200), CurlOutcome::Timeout);
        assert_eq!(classify(false, Some(28), 0), CurlOutcome::Timeout);
    }

    #[test]
    fn exit_codes_are_classified() {
        assert_eq!(classify(true, Some(0), 200), CurlOutcome::Body);
        assert_eq!(classify(true, Some(0), 429), CurlOutcome::HttpError);
        assert_eq!(classify(false, Some(7), 0), CurlOutcome::CurlFailed);
        assert_eq!(classify(false, Some(56), 200), CurlOutcome::CurlFailed);
    }

    /// 不讀使用者的 `~/.curlrc`：裡面的 trace／verbose 會把金鑰標頭寫進檔案。
    /// `-q` 必須是第一個參數才有效。
    #[test]
    fn curl_ignores_the_users_curlrc() {
        let policy = crate::layers::RequestPolicy {
            connect_timeout_secs: 20,
            max_time_secs: 600,
        };
        let nb3 = curl_args(
            &policy,
            Path::new("/tmp/req"),
            Path::new("/tmp/resp"),
            "https://example.invalid/m:generateContent",
        );
        assert_eq!(nb3[0], "-q");
        let legacy = legacy_curl_args(
            Path::new("/tmp/cfg"),
            Path::new("/tmp/req"),
            Path::new("/tmp/resp"),
            "https://example.invalid/m:generateContent",
        );
        assert_eq!(legacy[0], "-q");
    }

    #[test]
    fn the_key_never_appears_in_curl_arguments() {
        let policy = crate::layers::RequestPolicy {
            connect_timeout_secs: 20,
            max_time_secs: 600,
        };
        let args = curl_args(
            &policy,
            Path::new("/tmp/req"),
            Path::new("/tmp/resp"),
            "https://example.invalid/m:generateContent",
        );
        let args: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            args.windows(2).any(|w| w[0] == "--config" && w[1] == "-"),
            "{args:?}"
        );
        assert!(
            !args.iter().any(|a| a.contains("x-goog-api-key")),
            "{args:?}"
        );
    }

    #[test]
    fn curl_config_passes_header_and_escapes_quotes() {
        let cfg = format_curl_config(r#"key\"with\slash"#).unwrap();
        assert!(cfg.contains("header = \"x-goog-api-key: key\\\\\\\"with\\\\slash\""));
        assert!(cfg.contains("header = \"Content-Type: application/json\""));
    }

    #[test]
    fn temp_file_can_live_in_a_given_dir() {
        let dir = std::env::temp_dir()
            .join(format!("n2p-http-create-in-{}", std::process::id()))
            .join("spill");
        let _ = fs::remove_dir_all(&dir);
        let file = PrivateTempFile::create_in(&dir, "req", b"body").unwrap();
        assert_eq!(file.path().parent(), Some(dir.as_path()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(file.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let path = file.path().to_path_buf();
        drop(file);
        assert!(!path.exists());
    }

    #[test]
    fn temp_file_is_0600_and_deleted_on_drop() {
        let path_copy: PathBuf;
        {
            let tmp = PrivateTempFile::create_with_bytes("sec", b"secret-content").unwrap();
            path_copy = tmp.path().to_path_buf();
            assert!(path_copy.exists());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&path_copy).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }
        }
        assert!(
            !path_copy.exists(),
            "RAII guard must remove temp file on drop"
        );
    }

    #[test]
    fn retry_with_backoff_retries_429_and_5xx_then_succeeds() {
        let mut sleeps = Vec::new();
        let mut calls = 0usize;
        let res = retry_with_backoff(
            3,
            |d| sleeps.push(d),
            || {
                calls += 1;
                match calls {
                    1 => Err(Error::HttpStatus {
                        status: 429,
                        message: "rate limited".into(),
                    }),
                    2 => Err(Error::HttpStatus {
                        status: 503,
                        message: "unavailable".into(),
                    }),
                    _ => Ok("ok"),
                }
            },
        );
        assert_eq!(res.unwrap(), "ok");
        assert_eq!(calls, 3);
        assert_eq!(sleeps, vec![Duration::from_secs(1), Duration::from_secs(2)]);
    }

    #[test]
    fn retry_does_not_retry_400_and_stops_after_max_retries() {
        let mut sleeps = Vec::new();
        let mut calls = 0usize;
        let err = retry_with_backoff(
            3,
            |d| sleeps.push(d),
            || {
                calls += 1;
                Err::<(), _>(Error::HttpStatus {
                    status: 400,
                    message: "bad request".into(),
                })
            },
        )
        .unwrap_err();
        assert!(matches!(err, Error::HttpStatus { status: 400, .. }));
        assert_eq!(calls, 1);
        assert!(sleeps.is_empty());

        let mut sleeps_500 = Vec::new();
        let mut calls_500 = 0usize;
        let err = retry_with_backoff(
            3,
            |d| sleeps_500.push(d),
            || {
                calls_500 += 1;
                Err::<(), _>(Error::HttpStatus {
                    status: 500,
                    message: "internal".into(),
                })
            },
        )
        .unwrap_err();
        assert!(matches!(err, Error::HttpStatus { status: 500, .. }));
        assert_eq!(calls_500, 4);
        assert_eq!(
            sleeps_500,
            vec![
                Duration::from_secs(1),
                Duration::from_secs(2),
                Duration::from_secs(4),
            ]
        );
    }

    #[test]
    fn model_name_validation_blocks_url_injection() {
        assert!(validate_model_name("gemini-2.5-flash").is_ok());
        assert!(validate_model_name("gemini-2.5-flash-image").is_ok());
        assert!(validate_model_name("gemini-2.5-flash?key=leak").is_err());
        assert!(validate_model_name("../other").is_err());
        assert!(validate_model_name("").is_err());
    }

    #[test]
    fn error_extraction_redacts_api_key() {
        let secret = "AIzaSecretToken999";
        let payload = format!(r#"{{"error": {{"message": "bad key {secret}"}}}}"#);
        let msg = extract_error_message(payload.as_bytes(), secret);
        assert!(!msg.contains(secret));
        assert!(msg.contains("***"));
    }
}
