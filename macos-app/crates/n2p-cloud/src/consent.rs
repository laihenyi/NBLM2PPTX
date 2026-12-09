//! 雲端功能的同意憑證。
//!
//! 可連網的型別（[`crate::CloudConfig`]、[`crate::LayersConfig`]、[`crate::CurlTransport`]）
//! 都要持有一份 [`Consent`] 才能建立。憑證只有兩個來源：
//! - [`ConsentRecord`]：使用者在 App 的同意畫面按下「同意並啟用」後寫入的紀錄；
//! - `Consent::from_command_line_flag`（只在 `cli` feature 下）：使用者在指令列明確下了 `--cloud-*` 旗標。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// 同意紀錄的標記。改了資料傳送說明的內容時換新版本，舊的同意就不再有效。
pub const CONSENT_MARKER: &str = "n2p-cloud-consent-v1";

/// 同意紀錄的檔名（放在 [`crate::config_path`] 同一個資料夾）。
const CONSENT_FILE_NAME: &str = "cloud-consent.json";

/// 使用者同意把頁面影像送到 Google 的憑證。外部程式無法自行建立。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consent(());

#[cfg(feature = "cli")]
impl Consent {
    /// 使用者在指令列明確下了 `--cloud-*` 旗標，視同同意。只有命令列程式啟用 `cli` feature。
    pub fn from_command_line_flag() -> Self {
        Self(())
    }
}

/// 測試用憑證。
#[cfg(test)]
pub(crate) fn test_consent() -> Consent {
    Consent(())
}

#[derive(Serialize, Deserialize)]
struct StoredConsent {
    marker: String,
    #[serde(default)]
    granted_at: u64,
}

/// App 的同意紀錄（JSON，Unix 權限 `0o600`）。
pub struct ConsentRecord {
    path: PathBuf,
}

impl ConsentRecord {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// 與 [`crate::config_path`] 同資料夾的 `cloud-consent.json`。
    pub fn default_location() -> Option<Self> {
        let config = crate::config_path()?;
        Some(Self::at(config.parent()?.join(CONSENT_FILE_NAME)))
    }

    /// 紀錄存在且標記等於 [`CONSENT_MARKER`] 時回傳憑證。
    pub fn load(&self) -> Option<Consent> {
        let content = std::fs::read_to_string(&self.path).ok()?;
        let stored: StoredConsent = serde_json::from_str(&content).ok()?;
        (stored.marker == CONSENT_MARKER).then_some(Consent(()))
    }

    /// 寫入同意紀錄並回傳憑證。
    pub fn grant(&self) -> Result<Consent> {
        let granted_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut payload = serde_json::to_string_pretty(&StoredConsent {
            marker: CONSENT_MARKER.to_owned(),
            granted_at,
        })?;
        payload.push('\n');
        crate::keystore::write_private_atomic(&self.path, payload.as_bytes())?;
        Ok(Consent(()))
    }

    /// 刪除同意紀錄；不存在也回傳 `Ok`。
    pub fn revoke(&self) -> Result<()> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Error::Io(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_record(name: &str) -> ConsentRecord {
        ConsentRecord::at(
            std::env::temp_dir()
                .join(format!(
                    "n2p-consent-{name}-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ))
                .join("cloud-consent.json"),
        )
    }

    #[test]
    fn no_record_means_no_consent() {
        assert_eq!(temp_record("none").load(), None);
    }

    #[test]
    fn grant_then_load_then_revoke() {
        let record = temp_record("grant");
        let consent = record.grant().unwrap();
        assert_eq!(record.load(), Some(consent));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&record.path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        record.revoke().unwrap();
        assert_eq!(record.load(), None);
        record.revoke().unwrap();
    }

    #[test]
    fn record_without_the_marker_is_not_consent() {
        for content in [r#"{"marker":"other"}"#, "not json"] {
            let record = temp_record("marker");
            std::fs::create_dir_all(record.path.parent().unwrap()).unwrap();
            std::fs::write(&record.path, content).unwrap();
            assert_eq!(record.load(), None, "{content}");
        }
    }
}
