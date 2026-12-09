//! # n2p-cloud
//!
//! 選配 BYOK（Bring Your Own Key）Gemini 雲端極致模式引擎：
//!
//! - [`config`]：API key 本機儲存（`0o600`）與自動遮蔽 `Debug` 設定
//! - [`b64`]：純 Rust Base64 編解碼（零額外依賴）
//! - [`refine`]：神經符號語意校對（Gemini 語意分群／錯字修正 + Apple Vision 像素級座標錨定）
//! - [`inpaint`]：遮罩合成式生成修補（僅在擦除遮罩內羽化融合，未遮罩像素逐位元保留原圖）
//! - [`layers`]：NB3 `SVG_LAYERING` 用戶端（快取、單次重試、計費）
//!
//! 所有 HTTP 請求皆透過系統 `/usr/bin/curl` 與 `0o600` 暫存設定檔傳遞 `x-goog-api-key`
//! 標頭（絕不出現在命令列參數或 URL 中），且零 C 依賴。

pub use n2p_core::b64;
pub mod config;
mod http;
pub mod inpaint;
pub mod keystore;
pub mod layers;
pub mod refine;

pub use config::{CloudConfig, DEFAULT_IMAGE_MODEL, DEFAULT_TEXT_MODEL, config_path};
pub use inpaint::inpaint_masked_regions_with_gemini;
#[cfg(target_os = "macos")]
pub use keystore::KeychainStore;
pub use keystore::{
    FileStore, KEYCHAIN_ACCOUNT, KEYCHAIN_SERVICE, SecretStore, clear_saved_key, load_saved_key,
    migrate_legacy, save_key,
};
pub use layers::{
    Cache, CurlTransport, Inventory, LayersConfig, LayersError, LayersMode, LayersResult,
    NB3_MODEL, NB3_POLICY, RequestPolicy, SPILL_SUBDIR, Transport, TransportError, Usage,
    default_cache_dir, fetch_layers, inventory_elements,
};
pub use n2p_image::composite::{DEFAULT_FEATHER_PX, composite_feathered};
pub use refine::{
    CloudAlign, CloudBlock, CloudDirection, CloudHighlight, CloudPageRefinement, CloudTable,
    parse_and_anchor_refinement, parse_hex_color, refine_page_with_gemini,
};

/// `n2p-cloud` 錯誤型別。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("尚未設定 Gemini API key")]
    MissingApiKey,

    #[error("Gemini API key 格式不合法：{0}")]
    InvalidApiKey(String),

    #[error("模型名稱不合法：{0}")]
    InvalidModelName(String),

    #[error("無法判斷設定檔儲存路徑（找不到 HOME 環境變數）")]
    ConfigPathUnavailable,

    #[error("I/O 失敗：{0}")]
    Io(#[from] std::io::Error),

    #[error("JSON 解析或序列化失敗：{0}")]
    Json(#[from] serde_json::Error),

    #[error("Base64 解碼失敗：{0}")]
    Base64(String),

    #[error("影像處理失敗：{0}")]
    Image(String),

    #[error("執行 /usr/bin/curl 失敗：{0}")]
    CurlExec(String),

    #[error("Gemini API 回傳 HTTP {status}：{message}")]
    HttpStatus { status: u16, message: String },

    #[error("Gemini 回應格式不符合預期：{0}")]
    InvalidResponse(String),

    #[error("鑰匙圈操作失敗：{0}")]
    Keychain(String),

    #[error("影像與遮罩尺寸不符：預期 {expected:?}，實際 {actual:?}")]
    DimensionMismatch {
        expected: (u32, u32),
        actual: (u32, u32),
    },
}

impl From<n2p_core::b64::Base64Error> for Error {
    fn from(error: n2p_core::b64::Base64Error) -> Self {
        Error::Base64(error.0)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
