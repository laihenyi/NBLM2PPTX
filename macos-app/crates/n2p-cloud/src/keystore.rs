//! 金鑰儲存：macOS 存鑰匙圈，其他平台存 `0o600` 檔案。
//!
//! 舊版把金鑰存在設定檔（[`crate::config_path`]）。macOS 第一次讀取時搬進鑰匙圈，
//! 寫入成功才刪除舊檔；搬移失敗時保留舊檔並繼續使用它。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::config::{config_path, validate_key_str};
use crate::{Error, Result};

/// App 存金鑰的鑰匙圈服務名稱。
pub const KEYCHAIN_SERVICE: &str = "com.yikai.nblm2pptx.gemini";
/// 鑰匙圈項目的帳號名稱（固定）。
pub const KEYCHAIN_ACCOUNT: &str = "api-key";

/// 一把金鑰的存放處。
pub trait SecretStore {
    /// 讀取金鑰；沒有存過時回傳 `Ok(None)`。
    fn get(&self) -> Result<Option<String>>;
    /// 存入金鑰（去掉前後空白；空白或含換行時回傳錯誤）。
    fn set(&self, key: &str) -> Result<()>;
    /// 刪除金鑰；項目不存在也回傳 `Ok`。
    fn delete(&self) -> Result<()>;
}

/// 存在 JSON 設定檔的金鑰（Unix 權限 `0o600`，先寫暫存檔再原子改名）。
pub struct FileStore {
    path: PathBuf,
}

impl FileStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

#[derive(Serialize, Deserialize)]
struct StoredCloudConfig {
    gemini_api_key: String,
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

impl SecretStore for FileStore {
    /// 檔案不存在、格式損毀或金鑰為空時回傳 `Ok(None)`。
    fn get(&self) -> Result<Option<String>> {
        let Ok(content) = fs::read_to_string(&self.path) else {
            return Ok(None);
        };
        let Ok(stored) = serde_json::from_str::<StoredCloudConfig>(&content) else {
            return Ok(None);
        };
        let trimmed = stored.gemini_api_key.trim();
        Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
    }

    fn set(&self, key: &str) -> Result<()> {
        let validated = validate_key_str(key)?;
        let mut payload = serde_json::to_string_pretty(&StoredCloudConfig {
            gemini_api_key: validated.to_owned(),
        })?;
        payload.push('\n');
        write_private_atomic(&self.path, payload.as_bytes())
    }

    fn delete(&self) -> Result<()> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(Error::Io(err)),
        }
    }
}

/// 以 `0o600` 原子寫入：在同一資料夾先建立暫存檔，寫完再改名覆蓋，檔案全程不會對外可讀。
/// 上層資料夾不存在時先建立。
pub(crate) fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or(Error::ConfigPathUnavailable)?;
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let pid = std::process::id();
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{name}.{pid}.{seq}.tmp"));

    let write_result = (|| -> Result<()> {
        let mut file = create_private_file(&tmp_path)?;
        file.write_all(bytes)?;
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

/// macOS 鑰匙圈中的金鑰（帳號固定為 [`KEYCHAIN_ACCOUNT`]）。
#[cfg(target_os = "macos")]
pub struct KeychainStore {
    service: String,
}

#[cfg(target_os = "macos")]
impl KeychainStore {
    /// App 使用的服務 [`KEYCHAIN_SERVICE`]。
    pub fn app() -> Self {
        Self::with_service(KEYCHAIN_SERVICE)
    }

    /// 其他服務名稱（手動測試用）。
    pub fn with_service(service: &str) -> Self {
        Self {
            service: service.to_owned(),
        }
    }
}

/// `errSecItemNotFound`：鑰匙圈沒有這個項目。
#[cfg(target_os = "macos")]
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

/// 只含 OSStatus 與系統說明，不含金鑰。
#[cfg(target_os = "macos")]
fn keychain_error(error: security_framework::base::Error) -> Error {
    Error::Keychain(format!(
        "OSStatus {}：{}",
        error.code(),
        error.message().unwrap_or_default()
    ))
}

#[cfg(target_os = "macos")]
impl SecretStore for KeychainStore {
    fn get(&self) -> Result<Option<String>> {
        use security_framework::passwords::get_generic_password;
        match get_generic_password(&self.service, KEYCHAIN_ACCOUNT) {
            Ok(bytes) => {
                let text = String::from_utf8(bytes)
                    .map_err(|_| Error::Keychain("鑰匙圈中的金鑰不是 UTF-8 文字".into()))?;
                let trimmed = text.trim();
                Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
            }
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(keychain_error(error)),
        }
    }

    fn set(&self, key: &str) -> Result<()> {
        use security_framework::passwords::set_generic_password;
        let validated = validate_key_str(key)?;
        set_generic_password(&self.service, KEYCHAIN_ACCOUNT, validated.as_bytes())
            .map_err(keychain_error)
    }

    fn delete(&self) -> Result<()> {
        use security_framework::passwords::delete_generic_password;
        match delete_generic_password(&self.service, KEYCHAIN_ACCOUNT) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            Err(error) => Err(keychain_error(error)),
        }
    }
}

/// 把 `legacy` 的金鑰搬到 `target`：寫入成功才刪除舊的。
/// 有搬移時回傳 `Ok(true)`；舊的沒有金鑰時回傳 `Ok(false)`；寫入失敗時回傳錯誤並保留舊的。
pub fn migrate_legacy(legacy: &dyn SecretStore, target: &dyn SecretStore) -> Result<bool> {
    let Some(key) = legacy.get()? else {
        return Ok(false);
    };
    if target.get()?.is_some() {
        // 鑰匙圈已有金鑰（上次搬移後刪舊檔失敗，之後又存了新的）：舊檔已過時，不覆寫
        legacy.delete()?;
        return Ok(false);
    }
    target.set(&key)?;
    legacy.delete()?;
    Ok(true)
}

/// 先把 `legacy` 的金鑰搬進 `target`，再讀取 `target`。搬移失敗時在 stderr 警告：
/// `target` 已有金鑰就用它（較新），否則沿用舊檔的金鑰，下次啟動再搬。
#[cfg(any(target_os = "macos", test))]
pub(crate) fn load_from(legacy: &dyn SecretStore, target: &dyn SecretStore) -> Option<String> {
    if let Err(error) = migrate_legacy(legacy, target) {
        eprintln!("  ! 無法把金鑰搬進鑰匙圈，暫時沿用舊設定檔：{error}");
        return target
            .get()
            .ok()
            .flatten()
            .or_else(|| legacy.get().ok().flatten());
    }
    match target.get() {
        Ok(key) => key,
        Err(error) => {
            eprintln!("  ! 無法讀取已儲存的金鑰：{error}");
            None
        }
    }
}

/// 刪除每一份金鑰；全部都試過，回報第一個錯誤。
#[cfg(any(target_os = "macos", test))]
pub(crate) fn clear_all(stores: &[&dyn SecretStore]) -> Result<()> {
    let mut first = None;
    for store in stores {
        if let Err(error) = store.delete() {
            first.get_or_insert(error);
        }
    }
    first.map_or(Ok(()), Err)
}

/// App 使用的金鑰存放處：macOS 是鑰匙圈，其他平台是設定檔。
#[cfg(target_os = "macos")]
fn app_store() -> Result<KeychainStore> {
    Ok(KeychainStore::app())
}

#[cfg(not(target_os = "macos"))]
fn app_store() -> Result<FileStore> {
    Ok(FileStore::new(
        config_path().ok_or(Error::ConfigPathUnavailable)?,
    ))
}

/// 讀取已儲存的 Gemini API key；沒有存過或讀取失敗時回傳 `None`。
///
/// macOS 先把舊設定檔的金鑰搬進鑰匙圈；搬移失敗時在 stderr 警告，並回傳舊檔裡的金鑰。
pub fn load_saved_key() -> Option<String> {
    #[cfg(target_os = "macos")]
    if let Some(path) = config_path() {
        return load_from(&FileStore::new(path), &KeychainStore::app());
    }
    match app_store().and_then(|store| store.get()) {
        Ok(key) => key,
        Err(error) => {
            eprintln!("  ! 無法讀取已儲存的金鑰：{error}");
            None
        }
    }
}

/// 儲存 Gemini API key（macOS 鑰匙圈；其他平台 `0o600` 設定檔）。
pub fn save_key(key: &str) -> Result<()> {
    app_store()?.set(key)
}

/// 刪除已儲存的 Gemini API key（沒有存過也視為成功）。macOS 也刪掉沒搬成功的舊設定檔。
pub fn clear_saved_key() -> Result<()> {
    #[cfg(target_os = "macos")]
    if let Some(path) = config_path() {
        return clear_all(&[&KeychainStore::app(), &FileStore::new(path)]);
    }
    app_store()?.delete()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// 記憶體中的金鑰（測試用，不碰真實鑰匙圈）。
    #[derive(Default)]
    struct MemStore(RefCell<Option<String>>);

    impl SecretStore for MemStore {
        fn get(&self) -> Result<Option<String>> {
            Ok(self.0.borrow().clone())
        }
        fn set(&self, key: &str) -> Result<()> {
            *self.0.borrow_mut() = Some(key.to_owned());
            Ok(())
        }
        fn delete(&self) -> Result<()> {
            *self.0.borrow_mut() = None;
            Ok(())
        }
    }

    /// 一律寫入失敗的儲存（模擬鑰匙圈拒絕）。
    struct FailStore;

    impl SecretStore for FailStore {
        fn get(&self) -> Result<Option<String>> {
            Ok(None)
        }
        fn set(&self, _key: &str) -> Result<()> {
            Err(Error::Keychain("OSStatus -25293：測試".into()))
        }
        fn delete(&self) -> Result<()> {
            Ok(())
        }
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "n2p-keystore-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        dir.join("com.yikai.nblm2pptx").join("cloud.json")
    }

    #[test]
    fn file_store_roundtrip_is_private() {
        let path = temp_path("roundtrip");
        let store = FileStore::new(&path);
        assert_eq!(store.get().unwrap(), None);
        store.delete().unwrap();
        store.set("  AIzaTestKey_ABC123  ").unwrap();
        assert_eq!(store.get().unwrap().as_deref(), Some("AIzaTestKey_ABC123"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        store.delete().unwrap();
        assert!(!path.exists());
        assert_eq!(store.get().unwrap(), None);
        store.delete().unwrap();
    }

    /// 讀得到金鑰、但刪不掉（模擬舊檔刪除失敗）。
    struct UndeletableStore(String);

    impl SecretStore for UndeletableStore {
        fn get(&self) -> Result<Option<String>> {
            Ok(Some(self.0.clone()))
        }
        fn set(&self, _key: &str) -> Result<()> {
            Ok(())
        }
        fn delete(&self) -> Result<()> {
            Err(Error::Io(std::io::Error::other("測試：無法刪除")))
        }
    }

    #[test]
    fn migration_keeps_a_newer_key_already_in_the_keychain() {
        let path = temp_path("migrate-newer");
        let legacy = FileStore::new(&path);
        legacy.set("AQ.old-key").unwrap();
        let target = MemStore::default();
        target.set("AQ.new-key").unwrap();
        assert!(!migrate_legacy(&legacy, &target).unwrap());
        assert_eq!(target.get().unwrap().as_deref(), Some("AQ.new-key"));
        assert!(!path.exists(), "舊檔的金鑰已過時，應刪掉");
    }

    #[test]
    fn load_prefers_the_keychain_when_the_legacy_file_cannot_be_removed() {
        let legacy = UndeletableStore("AQ.old-key".into());
        let target = MemStore::default();
        target.set("AQ.new-key").unwrap();
        assert_eq!(load_from(&legacy, &target).as_deref(), Some("AQ.new-key"));
    }

    #[test]
    fn load_falls_back_to_the_legacy_key_when_the_keychain_refuses() {
        let path = temp_path("load-fallback");
        let legacy = FileStore::new(&path);
        legacy.set("AQ.legacy-key").unwrap();
        assert_eq!(
            load_from(&legacy, &FailStore).as_deref(),
            Some("AQ.legacy-key")
        );
        assert!(path.exists(), "搬移失敗時保留舊檔，下次再試");
    }

    #[test]
    fn clearing_removes_every_copy() {
        let path = temp_path("clear-all");
        let legacy = FileStore::new(&path);
        legacy.set("AQ.legacy-key").unwrap();
        let keychain = MemStore::default();
        keychain.set("AQ.new-key").unwrap();
        clear_all(&[&keychain as &dyn SecretStore, &legacy]).unwrap();
        assert_eq!(keychain.get().unwrap(), None);
        assert!(!path.exists());
    }

    #[test]
    fn migration_moves_the_key_and_removes_the_file() {
        let path = temp_path("migrate");
        let legacy = FileStore::new(&path);
        legacy.set("AQ.legacy-key").unwrap();
        let target = MemStore::default();
        assert!(migrate_legacy(&legacy, &target).unwrap());
        assert_eq!(target.get().unwrap().as_deref(), Some("AQ.legacy-key"));
        assert!(!path.exists());
    }

    #[test]
    fn failed_migration_keeps_the_legacy_file() {
        let path = temp_path("migrate-fail");
        let legacy = FileStore::new(&path);
        legacy.set("AQ.legacy-key").unwrap();
        assert!(migrate_legacy(&legacy, &FailStore).is_err());
        assert_eq!(legacy.get().unwrap().as_deref(), Some("AQ.legacy-key"));
    }

    #[test]
    fn nothing_to_migrate() {
        let legacy = FileStore::new(temp_path("migrate-none"));
        let target = MemStore::default();
        assert!(!migrate_legacy(&legacy, &target).unwrap());
        assert_eq!(target.get().unwrap(), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "寫入真實鑰匙圈，只手動執行"]
    fn keychain_roundtrip() {
        let store = KeychainStore::with_service("com.yikai.nblm2pptx.gemini.test");
        store.set("AQ.keychain-roundtrip-test").unwrap();
        assert_eq!(
            store.get().unwrap().as_deref(),
            Some("AQ.keychain-roundtrip-test")
        );
        store.delete().unwrap();
        assert_eq!(store.get().unwrap(), None);
        store.delete().unwrap();
    }
}
