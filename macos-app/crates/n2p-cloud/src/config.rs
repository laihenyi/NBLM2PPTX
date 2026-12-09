//! 雲端引擎設定與 API key 本機安全儲存（`0o600`）。

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// 預設語意校對模型。
pub const DEFAULT_TEXT_MODEL: &str = "gemini-3.5-flash-lite";
/// 預設生成式去字修補模型。
pub const DEFAULT_IMAGE_MODEL: &str = "gemini-2.5-flash-image";

const APP_SUPPORT_SUBDIR: &str = "com.yikai.nblm2pptx";
const CONFIG_FILE_NAME: &str = "cloud.json";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Gemini 雲端極致模式設定。
///
/// [`fmt::Debug`] 會自動把 `api_key` 遮蔽為 `"***"`，避免金鑰外洩到日誌或錯誤訊息。
#[derive(Clone, PartialEq, Eq)]
pub struct CloudConfig {
    pub api_key: String,
    pub text_model: String,
    pub image_model: String,
    pub use_generative_inpaint: bool,
}

impl Default for CloudConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            text_model: DEFAULT_TEXT_MODEL.to_owned(),
            image_model: DEFAULT_IMAGE_MODEL.to_owned(),
            use_generative_inpaint: false,
        }
    }
}

impl CloudConfig {
    /// 以指定的 API key 建立預設設定。
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            ..Self::default()
        }
    }

    /// 檢查並回傳去除前後空白的 API key。
    pub(crate) fn validated_api_key(&self) -> Result<&str> {
        validate_key_str(&self.api_key)
    }
}

impl fmt::Debug for CloudConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloudConfig")
            .field("api_key", &"***")
            .field("text_model", &self.text_model)
            .field("image_model", &self.image_model)
            .field("use_generative_inpaint", &self.use_generative_inpaint)
            .finish()
    }
}

#[derive(Serialize, Deserialize)]
struct StoredCloudConfig {
    gemini_api_key: String,
}

fn validate_key_str(raw: &str) -> Result<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::MissingApiKey);
    }
    if trimmed.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
        return Err(Error::InvalidApiKey("不可包含換行或空字元".into()));
    }
    Ok(trimmed)
}

/// 預設設定檔路徑：
/// - macOS：`~/Library/Application Support/com.yikai.nblm2pptx/cloud.json`
/// - Windows：`%APPDATA%\NBLM2PPTX\cloud.json`
/// - 其他 Unix：`$XDG_CONFIG_HOME/com.yikai.nblm2pptx/cloud.json`
pub fn config_path() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME")?;
        if home.is_empty() {
            return None;
        }
        return Some(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(APP_SUPPORT_SUBDIR)
                .join(CONFIG_FILE_NAME),
        );
    }
    if cfg!(target_os = "windows") {
        let base = std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("LOCALAPPDATA")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            })
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .filter(|v| !v.is_empty())
                    .map(|p| PathBuf::from(p).join("AppData").join("Roaming"))
            })?;
        return Some(base.join("NBLM2PPTX").join(CONFIG_FILE_NAME));
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|p| PathBuf::from(p).join(".config"))
        })?;
    Some(base.join(APP_SUPPORT_SUBDIR).join(CONFIG_FILE_NAME))
}

/// 讀取已儲存的 Gemini API key；找不到、格式損毀或為空時回傳 `None`。
pub fn load_saved_key() -> Option<String> {
    let path = config_path()?;
    load_saved_key_at(&path)
}

/// 將 Gemini API key 儲存至本機設定檔（Unix 權限 `0o600`）。
pub fn save_key(key: &str) -> Result<()> {
    let path = config_path().ok_or(Error::ConfigPathUnavailable)?;
    save_key_at(&path, key)
}

/// 清除已儲存的 Gemini API key 設定檔（檔案不存在時亦視為成功）。
pub fn clear_saved_key() -> Result<()> {
    let path = config_path().ok_or(Error::ConfigPathUnavailable)?;
    clear_saved_key_at(&path)
}

fn load_saved_key_at(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    let stored: StoredCloudConfig = serde_json::from_str(&content).ok()?;
    let trimmed = stored.gemini_api_key.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn save_key_at(path: &Path, key: &str) -> Result<()> {
    let validated = validate_key_str(key)?;
    let parent = path.parent().ok_or(Error::ConfigPathUnavailable)?;
    fs::create_dir_all(parent)?;

    let payload = serde_json::to_string_pretty(&StoredCloudConfig {
        gemini_api_key: validated.to_owned(),
    })?;

    // 在同一目錄先以 0o600 建立暫存檔，寫完再原子覆蓋，確保檔案全程不會對外可讀。
    let pid = std::process::id();
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".cloud.{pid}.{seq}.tmp"));

    let write_result = (|| -> Result<()> {
        let mut file = create_private_file(&tmp_path)?;
        file.write_all(payload.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        set_mode_0600(&tmp_path)?;
        fs::rename(&tmp_path, path)?;
        set_mode_0600(path)?;
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_result
}

fn clear_saved_key_at(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(Error::Io(err)),
    }
}

fn create_private_file(path: &Path) -> std::io::Result<fs::File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

fn set_mode_0600(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_spec() {
        let cfg = CloudConfig::default();
        assert_eq!(cfg.text_model, "gemini-3.5-flash-lite");
        assert_eq!(cfg.image_model, "gemini-2.5-flash-image");
        assert!(!cfg.use_generative_inpaint);
        assert!(cfg.api_key.is_empty());
    }

    #[test]
    fn debug_redacts_api_key() {
        let secret = "AIzaSySUPER_SECRET_KEY_1234567890";
        let cfg = CloudConfig::new(secret);
        let formatted = format!("{cfg:?}");
        assert!(
            !formatted.contains(secret),
            "Debug output must never contain raw api_key: {formatted}"
        );
        assert!(
            !formatted.contains("SUPER_SECRET"),
            "Debug output leaked partial api_key: {formatted}"
        );
        assert!(
            formatted.contains("***"),
            "Debug output should contain redaction marker: {formatted}"
        );
        assert!(formatted.contains("gemini-3.5-flash-lite"));
        assert!(formatted.contains("gemini-2.5-flash-image"));
    }

    #[test]
    fn save_load_clear_key_roundtrip_and_mode_0600() {
        let dir =
            std::env::temp_dir().join(format!("n2p-cloud-config-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("com.yikai.nblm2pptx").join("cloud.json");

        assert_eq!(load_saved_key_at(&path), None);
        clear_saved_key_at(&path).unwrap();

        save_key_at(&path, "  AIzaTestKey_ABC123  ").unwrap();
        assert_eq!(
            load_saved_key_at(&path).as_deref(),
            Some("AIzaTestKey_ABC123")
        );

        let raw = fs::read_to_string(&path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["gemini_api_key"], "AIzaTestKey_ABC123");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "cloud.json must have Unix mode 0o600");
        }

        clear_saved_key_at(&path).unwrap();
        assert!(!path.exists());
        assert_eq!(load_saved_key_at(&path), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_empty_or_newline_api_key() {
        let cfg_empty = CloudConfig::new("   ");
        assert!(matches!(
            cfg_empty.validated_api_key(),
            Err(Error::MissingApiKey)
        ));

        let cfg_nl = CloudConfig::new("AIzaKey\nInjected-Header: evil");
        assert!(matches!(
            cfg_nl.validated_api_key(),
            Err(Error::InvalidApiKey(_))
        ));
    }
}
