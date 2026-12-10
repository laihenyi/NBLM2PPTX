//! 雲端引擎設定與設定檔路徑。金鑰的儲存見 [`crate::keystore`]。

use std::fmt;
use std::path::PathBuf;

use crate::{Consent, Error, Result};

/// 預設語意校對模型。
pub const DEFAULT_TEXT_MODEL: &str = "gemini-3.5-flash-lite";
/// 預設生成式去字修補模型。
pub const DEFAULT_IMAGE_MODEL: &str = "gemini-2.5-flash-image";

const APP_SUPPORT_SUBDIR: &str = "com.yikai.nblm2pptx";
const CONFIG_FILE_NAME: &str = "cloud.json";

/// Gemini 雲端極致模式設定（語意精修、局部去字）。必須持有 [`Consent`] 才能建立。
///
/// [`fmt::Debug`] 會自動把 `api_key` 遮蔽為 `"***"`，避免金鑰外洩到日誌或錯誤訊息。
#[derive(Clone, PartialEq, Eq)]
pub struct CloudConfig {
    pub api_key: String,
    pub text_model: String,
    pub image_model: String,
    pub use_generative_inpaint: bool,
    _consent: Consent,
}

impl CloudConfig {
    /// 以指定的 API key 建立預設設定。
    pub fn new(api_key: impl Into<String>, consent: Consent) -> Self {
        Self {
            api_key: api_key.into(),
            text_model: DEFAULT_TEXT_MODEL.to_owned(),
            image_model: DEFAULT_IMAGE_MODEL.to_owned(),
            use_generative_inpaint: false,
            _consent: consent,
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

pub(crate) fn validate_key_str(raw: &str) -> Result<&str> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_spec() {
        let cfg = CloudConfig::new("", crate::consent::test_consent());
        assert_eq!(cfg.text_model, "gemini-3.5-flash-lite");
        assert_eq!(cfg.image_model, "gemini-2.5-flash-image");
        assert!(!cfg.use_generative_inpaint);
        assert!(cfg.api_key.is_empty());
    }

    #[test]
    fn debug_redacts_api_key() {
        let secret = "AIzaSySUPER_SECRET_KEY_1234567890";
        let cfg = CloudConfig::new(secret, crate::consent::test_consent());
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
    fn rejects_empty_or_newline_api_key() {
        let cfg_empty = CloudConfig::new("   ", crate::consent::test_consent());
        assert!(matches!(
            cfg_empty.validated_api_key(),
            Err(Error::MissingApiKey)
        ));

        let cfg_nl = CloudConfig::new(
            "AIzaKey\nInjected-Header: evil",
            crate::consent::test_consent(),
        );
        assert!(matches!(
            cfg_nl.validated_api_key(),
            Err(Error::InvalidApiKey(_))
        ));
    }
}
