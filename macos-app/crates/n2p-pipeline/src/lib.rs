//! 串接整條流程。
//!
//! ```text
//! PDF ──n2p-pdf──▶ 頁面影像 ──n2p-image──▶ 去水印
//!                        │
//!                        ├──n2p-vision──┐
//!                        └──n2p-mineru──┴──▶ 版面模型 ──n2p-build──▶ PPTX
//! ```
//!
//! 每一步的產物都留在工作目錄，方便中斷後重跑與除錯（與 Python 版一致）。

#[cfg(feature = "cloud")]
mod cloud_bridge;
#[cfg(feature = "cloud")]
mod cloud_layers;
mod spill;

#[cfg(feature = "cloud")]
pub use cloud_layers::CloudLayers;

use std::path::{Path, PathBuf};

use n2p_build::{BuildOptions, PageInput};
use n2p_core::RgbImage;
use n2p_image::InpaintMethod;
use n2p_layout::{LayoutPage, LayoutProvider};
use n2p_mineru::MineruDocument;
use n2p_vision::{VisionConfig, VisionDocument};

/// 錯誤型別。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("PDF 處理失敗：{0}")]
    Pdf(#[from] n2p_pdf::Error),

    #[error("影像處理失敗：{0}")]
    Image(String),

    #[error("版面解析失敗：{0}")]
    Layout(String),

    #[error("PPTX 產生失敗：{0}")]
    Build(#[from] n2p_build::Error),

    #[error("OOXML 操作失敗：{0}")]
    Ooxml(#[from] n2p_ooxml::Error),

    #[error("版面模型錯誤：{0}")]
    LayoutModel(#[from] n2p_layout::Error),

    #[error("I/O 失敗：{0}")]
    Io(#[from] std::io::Error),

    #[error("設定錯誤：{0}")]
    Config(String),

    #[error("已取消")]
    Cancelled,

    /// 取消時已有收到回應（已計費）的 NB3 呼叫；內容是花費說明。
    #[error("已取消；{0}")]
    CancelledAfterSpend(String),
}

impl Error {
    /// 使用者取消（不論取消前有沒有花費）。
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Error::Cancelled | Error::CancelledAfterSpend(_))
    }

    /// 取消前已發生的 NB3 花費說明。
    pub fn spend_note(&self) -> Option<&str> {
        match self {
            Error::CancelledAfterSpend(note) => Some(note),
            _ => None,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// 版面來源。
#[derive(Debug, Clone)]
pub enum LayoutSource {
    /// 不用版面資訊：每頁就是一張滿版圖片。
    None,
    /// macOS Vision OCR。
    Vision(VisionConfig),
    /// MinerU／Paddle JSON。
    Mineru(PathBuf),
    /// 平台支援時用 Vision，否則退回 `None`。
    Auto,
}

/// 轉換選項。
#[derive(Debug, Clone)]
pub struct ConvertOptions {
    pub dpi: f64,
    pub inpaint: bool,
    pub inpaint_method: InpaintMethod,
    /// 是否把頁面調整成 16:9。
    pub widescreen: bool,
    pub layout: LayoutSource,
    pub build: BuildOptions,
    /// 只處理指定頁（1 起算）。
    pub pages: Option<Vec<usize>>,
    /// 中間產物目錄；`None` 表示不落檔。
    pub work_dir: Option<PathBuf>,
    /// 選配 Gemini 雲端語意精修與生成式背景修補設定（僅啟用 `cloud` feature 時可用）。
    #[cfg(feature = "cloud")]
    pub cloud: Option<n2p_cloud::CloudConfig>,
    /// NB3 圖層場景目錄（開發用）：第 N 頁讀 `p{N}.svg`。只在 `build.extract_objects` 為真時生效。
    pub nb3_svg_dir: Option<PathBuf>,
    /// NB3 雲端拆圖層（需同時開 `build.extract_objects`；不能與 `nb3_svg_dir` 並用）。
    #[cfg(feature = "cloud")]
    pub cloud_layers: Option<CloudLayers>,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        Self {
            dpi: 225.0,
            inpaint: true,
            inpaint_method: InpaintMethod::default(),
            widescreen: false,
            layout: LayoutSource::Auto,
            build: BuildOptions::default(),
            pages: None,
            work_dir: None,
            #[cfg(feature = "cloud")]
            cloud: None,
            nb3_svg_dir: None,
            #[cfg(feature = "cloud")]
            cloud_layers: None,
        }
    }
}

/// 轉換結果。
#[derive(Debug, Clone)]
pub struct ConvertReport {
    pub pages: usize,
    pub slide_size: n2p_ooxml::SlideSize,
    pub layout_name: String,
    pub text_boxes: usize,
    pub pictures: usize,
    pub watermarks_removed: usize,
    pub output_bytes: u64,
    /// 有用 NB3 圖層場景時的統計。
    pub nb3: Option<Nb3Summary>,
}

/// NB3 圖層模式的統計。頁碼 1 起算。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Nb3Summary {
    /// 用 NB3 場景產生的頁。
    pub nb3_pages: Vec<usize>,
    /// 退回本機流程的頁與原因。
    pub fallbacks: Vec<(usize, String)>,
    pub prompt_tokens: u64,
    pub image_tokens: u64,
    pub other_tokens: u64,
    pub cost_usd: f64,
    /// 精細模式預掃（文字模型）的 token；價目不同，未計入 `cost_usd`。
    pub prescan_input_tokens: u64,
    pub prescan_output_tokens: u64,
}

/// 轉換進度。頁序皆為 0 起算的「第幾個處理中的頁面」，`total` 是本次處理的頁數。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// 點陣化與去水印。
    Render { page: usize, total: usize },
    /// 版面辨識（一次處理全部頁面）。
    Layout,
    /// 產生投影片（擦字、切物件）。
    Build { page: usize, total: usize },
    /// 寫出 PPTX。
    Save,
    /// NB3 雲端拆圖層（在版面辨識之前，最多 3 頁同時進行）。
    Layers {
        page: usize,
        total: usize,
        state: LayersState,
    },
    /// 等待雲端回應期間每 250 ms 一次；回呼回傳 `false` 即取消，進行中的請求會被終止。
    Heartbeat,
}

/// 一頁 NB3 拆圖層的狀態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayersState {
    /// 縮圖、編碼、開始上傳。
    Uploading,
    /// 已送出，等待 NB3 回應。
    Waiting,
    /// 命中快取，沒有送出。
    Cached,
    /// 收到圖層。
    Done,
    /// 失敗，這一頁改用本機流程。
    Fallback,
}

/// 一頁的 NB3 場景檔：`None` 表示沒有要求 NB3；`Some(Err)` 是退回本機的原因。
/// 場景到組頁時才載入（[`n2p_build::SceneSource`]），記憶體只留一頁。
type SceneSlot = Option<std::result::Result<spill::SvgFile, String>>;

/// 補白成 16:9 的頁：NB3 場景座標對應原頁面，不能直接套用。
const WIDENED_REASON: &str = "widescreen: 頁面補白成 16:9 後，場景座標對不上";

/// 雲端快取保留天數（設計文件 §6.2）。
#[cfg(feature = "cloud")]
pub const CACHE_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// PDF 的總頁數（轉換前預估費用用；不點陣化）。
pub fn page_count(pdf: &Path) -> Result<usize> {
    Ok(n2p_pdf::PdfDoc::open(pdf)?.page_count())
}

/// 把 PDF 轉成 PPTX。
pub fn convert(
    pdf_path: &Path,
    out_path: &Path,
    options: &ConvertOptions,
) -> Result<ConvertReport> {
    convert_with_progress(pdf_path, out_path, options, &mut |_| true)
}

/// 同 [`convert`]，並在每個階段回報進度。回呼回傳 `false` 時盡快中止，
/// 回傳 [`Error::Cancelled`]，不會寫出輸出檔。
pub fn convert_with_progress(
    pdf_path: &Path,
    out_path: &Path,
    options: &ConvertOptions,
    progress: &mut dyn FnMut(Progress) -> bool,
) -> Result<ConvertReport> {
    // 只有要求 NB3 時才建立會連網的傳輸（需要同意憑證）；其他情況用離線傳輸。
    #[cfg(feature = "cloud")]
    return match &options.cloud_layers {
        Some(layers) => convert_with_transport(
            pdf_path,
            out_path,
            options,
            progress,
            &n2p_cloud::CurlTransport::new(
                layers.config.consent(),
                layers.config.cache_dir.join(n2p_cloud::SPILL_SUBDIR),
            ),
        ),
        None => convert_with_transport(pdf_path, out_path, options, progress, &Offline),
    };
    #[cfg(not(feature = "cloud"))]
    convert_with_transport(pdf_path, out_path, options, progress)
}

/// [`convert_with_progress`] 的本體；`transport` 是 NB3 請求的測試接縫。
/// 沒有要求 NB3 時的傳輸：任何請求都拒絕。
#[cfg(feature = "cloud")]
struct Offline;

#[cfg(feature = "cloud")]
impl n2p_cloud::Transport for Offline {
    fn post(
        &self,
        _model: &str,
        _api_key: &str,
        _body: &serde_json::Value,
        _policy: &n2p_cloud::RequestPolicy,
    ) -> std::result::Result<Vec<u8>, n2p_cloud::TransportError> {
        Err(n2p_cloud::TransportError::Io("未啟用雲端".into()))
    }
}

/// NB3 金鑰：去頭尾空白後不能是空的，也不能含任何空白或控制字元。
#[cfg(feature = "cloud")]
fn layers_key_ok(key: &str) -> bool {
    let key = key.trim();
    !key.is_empty() && !key.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub(crate) fn convert_with_transport(
    pdf_path: &Path,
    out_path: &Path,
    options: &ConvertOptions,
    progress: &mut dyn FnMut(Progress) -> bool,
    #[cfg(feature = "cloud")] transport: &dyn n2p_cloud::Transport,
) -> Result<ConvertReport> {
    #[cfg(feature = "cloud")]
    if let Some(layers) = &options.cloud_layers {
        if !layers_key_ok(&layers.api_key) {
            return Err(Error::Config("NB3 金鑰是空的或格式不對".into()));
        }
        if !options.build.extract_objects {
            return Err(Error::Config(
                "雲端拆圖層需要同時開啟物件擷取（--extract-objects）".into(),
            ));
        }
        if options.nb3_svg_dir.is_some() {
            return Err(Error::Config(
                "雲端拆圖層不能與 NB3 場景目錄同時使用".into(),
            ));
        }
        // NB3 頁先擦掉原圖文字再放 SVG 文字框；不擦字會疊出兩層字。
        if options.build.text_mode != n2p_build::TextMode::Erase
            || !options.build.erase_background_regions
        {
            return Err(Error::Config(
                "雲端拆圖層需要擦除式文字（--text-mode erase）並擦除背景文字".into(),
            ));
        }
        if let Err(error) =
            n2p_cloud::Cache::new(&layers.config.cache_dir).purge_older_than(CACHE_MAX_AGE)
        {
            eprintln!("  ! 無法清除過期的雲端快取：{error}");
        }
    }
    if options.dpi <= 0.0 {
        return Err(Error::Config(format!(
            "DPI 必須大於 0，實際 {}",
            options.dpi
        )));
    }

    let doc = n2p_pdf::PdfDoc::open(pdf_path)?;
    let total = doc.page_count();
    if total == 0 {
        return Err(Error::Config("PDF 沒有任何頁面".into()));
    }

    // ── 1. 點陣化 + 去水印 ────────────────────────────────────────────────
    let selected: Vec<usize> = match &options.pages {
        Some(pages) => {
            let mut kept: Vec<usize> = pages
                .iter()
                .copied()
                .filter(|p| *p >= 1 && *p <= total)
                .collect();
            // 重複的頁碼只轉一次（NB3 也只送一次）
            kept.sort_unstable();
            kept.dedup();
            if kept.is_empty() {
                return Err(Error::Config(format!("指定的頁碼都不在 1..={total} 之內")));
            }
            kept
        }
        None => (1..=total).collect(),
    };

    if let Some(dir) = &options.work_dir {
        std::fs::create_dir_all(dir)?;
    }

    let mut images: Vec<RgbImage> = Vec::with_capacity(selected.len());
    let mut page_sizes_pt: Vec<(f64, f64)> = Vec::with_capacity(selected.len());
    let mut watermarks_removed = 0usize;
    // 補白成 16:9 的頁：NB3 場景座標對應原頁面，不能直接套用。
    let mut widened: Vec<bool> = Vec::with_capacity(selected.len());

    for (slot, page_num) in selected.iter().enumerate() {
        if !progress(Progress::Render {
            page: slot,
            total: selected.len(),
        }) {
            return Err(Error::Cancelled);
        }
        let index = page_num - 1;
        let mut image = doc.render_rgb(index, options.dpi)?;
        let size_pt = doc.page_size_pt(index)?;

        if options.inpaint {
            match n2p_image::inpaint_watermark_smart(&image, options.inpaint_method) {
                Ok(cleaned) => {
                    image = cleaned;
                    watermarks_removed += 1;
                }
                // 尺寸不符合 NotebookLM 基準時略過去水印，而不是讓整個轉換失敗
                Err(n2p_image::watermark::Error::AspectMismatch { .. }) => {}
            }
        }

        widened.push(options.widescreen && !n2p_image::is_widescreen(&image));
        let (image, size_pt) = if options.widescreen {
            widen_to_16x9(image, size_pt)
        } else {
            (image, size_pt)
        };

        if let Some(dir) = &options.work_dir {
            let path = dir.join(format!("page_{page_num:04}.png"));
            image.save(&path).map_err(|e| Error::Image(e.to_string()))?;
        }

        page_sizes_pt.push(size_pt);
        images.push(image);
    }

    // ── 1.5 NB3 雲端拆圖層（版面辨識之前：金鑰錯誤時不必先等 Vision）──────────
    // 各頁 SVG 暫存在快取資料夾底下，存活到組頁結束；失敗與取消時由 Drop 刪除。
    #[cfg(feature = "cloud")]
    let spill = match &options.cloud_layers {
        Some(layers) => Some(spill::SpillDir::create_in(
            &layers.config.cache_dir.join(n2p_cloud::SPILL_SUBDIR),
        )?),
        None => None,
    };
    #[cfg(feature = "cloud")]
    let cloud_fetched = match (&options.cloud_layers, &spill) {
        (Some(layers), Some(spill)) => {
            let skip: Vec<Option<String>> = widened
                .iter()
                .map(|w| w.then(|| WIDENED_REASON.to_owned()))
                .collect();
            Some(cloud_layers::fetch_scenes(
                transport, layers, &images, &skip, spill, progress,
            )?)
        }
        _ => None,
    };

    // 之後取消時要回報 NB3 已發生的花費
    #[cfg(feature = "cloud")]
    let spent = cloud_fetched
        .as_ref()
        .and_then(|f| cloud_layers::spend_note(&f.usage, &f.prescan_usage));
    #[cfg(feature = "cloud")]
    let cancelled = || cloud_layers::cancelled_error(spent.clone());
    #[cfg(not(feature = "cloud"))]
    let cancelled = || Error::Cancelled;

    // ── 2. 版面 ───────────────────────────────────────────────────────────
    if !progress(Progress::Layout) {
        return Err(cancelled());
    }
    let (layout_name, layouts) =
        resolve_layout(options, &images, &page_sizes_pt, &selected, total)?;

    // ── 3. 產生簡報 ───────────────────────────────────────────────────────
    let nb3_dir = options
        .nb3_svg_dir
        .as_deref()
        .filter(|_| options.build.extract_objects);
    #[allow(unused_mut)]
    let mut scenes: Vec<SceneSlot> = selected
        .iter()
        .zip(&widened)
        .map(|(page_num, widened)| {
            let scene = load_scene(nb3_dir?, *page_num)?;
            Some(if *widened {
                Err(WIDENED_REASON.to_owned())
            } else {
                scene
            })
        })
        .collect();
    #[allow(unused_mut)]
    let mut nb3_active = nb3_dir.is_some();
    #[allow(unused_mut)]
    let mut usage = Nb3Summary::default();
    #[cfg(feature = "cloud")]
    if let Some(fetched) = cloud_fetched {
        scenes = fetched.scenes;
        nb3_active = true;
        usage.prompt_tokens = fetched.usage.prompt_tokens;
        usage.image_tokens = fetched.usage.image_tokens;
        usage.other_tokens = fetched.usage.other_tokens;
        usage.cost_usd = fetched.usage.cost_usd();
        usage.prescan_input_tokens = fetched.prescan_usage.prompt_tokens;
        usage.prescan_output_tokens =
            fetched.prescan_usage.image_tokens + fetched.prescan_usage.other_tokens;
    }
    let inputs: Vec<PageInput<'_>> = layouts
        .iter()
        .zip(images.iter())
        .zip(&scenes)
        .map(|((layout, image), scene)| PageInput {
            layout,
            image,
            scene: scene
                .as_ref()
                .and_then(|s| s.as_ref().ok())
                .map(|file| file as &dyn n2p_build::SceneSource),
        })
        .collect();

    let total_pages = inputs.len();
    let (deck, report) = build_with_optional_cloud(options, &inputs, &mut |page| {
        progress(Progress::Build {
            page,
            total: total_pages,
        })
    })
    .map_err(|e| match e {
        n2p_build::Error::Cancelled => cancelled(),
        other => Error::Build(other),
    })?;
    if !progress(Progress::Save) {
        return Err(cancelled());
    }
    deck.save(out_path)?;

    Ok(ConvertReport {
        pages: images.len(),
        slide_size: report.slide_size,
        layout_name,
        text_boxes: report.pages.iter().map(|p| p.text_boxes).sum(),
        pictures: report.pages.iter().map(|p| p.pictures).sum(),
        watermarks_removed,
        output_bytes: std::fs::metadata(out_path).map(|m| m.len()).unwrap_or(0),
        nb3: nb3_active.then(|| Nb3Summary {
            prompt_tokens: usage.prompt_tokens,
            image_tokens: usage.image_tokens,
            other_tokens: usage.other_tokens,
            cost_usd: usage.cost_usd,
            prescan_input_tokens: usage.prescan_input_tokens,
            prescan_output_tokens: usage.prescan_output_tokens,
            ..nb3_summary(&selected, &scenes, &report.pages)
        }),
    })
}

/// 找 `dir/p{page}.svg`。檔案不存在時回傳 `None`（該頁走本機流程）；解析留到組頁時。
fn load_scene(dir: &Path, page: usize) -> SceneSlot {
    let path = dir.join(format!("p{page}.svg"));
    match std::fs::metadata(&path) {
        Ok(_) => Some(Ok(spill::SvgFile::new(path))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(Err(format!("read: {e}"))),
    }
}

/// 解析 NB3 SVG。解析器 panic 時轉成該頁退回本機，不中止整份轉換
///（回應已寫入快取，重跑會讀到同一份）。
pub(crate) fn parse_scene(text: &str) -> std::result::Result<n2p_svgscene::Scene, String> {
    match std::panic::catch_unwind(|| n2p_svgscene::parse(text)) {
        Ok(Ok(scene)) => Ok(scene),
        Ok(Err(error)) => Err(format!("parse: {error}")),
        Err(_) => Err("parse: SVG 解析器內部錯誤".to_owned()),
    }
}

fn nb3_summary(
    selected: &[usize],
    scenes: &[SceneSlot],
    pages: &[n2p_build::PageReport],
) -> Nb3Summary {
    let mut summary = Nb3Summary::default();
    for ((page, scene), report) in selected.iter().zip(scenes).zip(pages) {
        match (&report.source, scene) {
            (n2p_build::PageSource::Nb3, _) => summary.nb3_pages.push(*page),
            (n2p_build::PageSource::Nb3Fallback(reason), _) => {
                summary.fallbacks.push((*page, reason.clone()));
            }
            (n2p_build::PageSource::Local, Some(Err(reason))) => {
                summary.fallbacks.push((*page, reason.clone()));
            }
            (n2p_build::PageSource::Local, _) => {}
        }
    }
    summary
}

/// 釋放 LaMa 與 SAM 的共用引擎。
///
/// 引擎與推論暫存會一直留在行程裡（轉換後 RSS 仍有 5–7 GB）。命令列每次都是新行程，
/// 不受影響；長駐的 GUI 應在每個工作結束後呼叫。下一次轉換會自動重新載入。
pub fn release_models() {
    n2p_image::lama::release_shared();
    n2p_image::sam::release_shared();
}

/// 解析 `1-3,5` 這種頁碼範圍（1 起算）。
pub fn parse_page_range(text: &str) -> Result<Vec<usize>> {
    let bad = |part: &str| Error::Config(format!("頁碼範圍不合法：{part}"));
    let mut pages = Vec::new();
    for part in text.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        match part.split_once('-') {
            Some((start, end)) => {
                let start: usize = start.trim().parse().map_err(|_| bad(part))?;
                let end: usize = end.trim().parse().map_err(|_| bad(part))?;
                if start == 0 || end < start {
                    return Err(bad(part));
                }
                pages.extend(start..=end);
            }
            None => {
                let page: usize = part.parse().map_err(|_| bad(part))?;
                if page == 0 {
                    return Err(Error::Config(format!("頁碼從 1 開始：{part}")));
                }
                pages.push(page);
            }
        }
    }
    if pages.is_empty() {
        return Err(Error::Config("頁碼範圍是空的".into()));
    }
    Ok(pages)
}

/// 把頁面在**圖片層**補成 16:9，並同步更新頁面尺寸（點）。
///
/// 與 Windows 原版的 `pdf2png.make_wide_screen` 一致：比例在產生 PPT 之前就處理好，
/// 所以投影片不需要拉伸，圓形不會變橢圓。
///
/// **尺寸必須同步更新**，否則 `SlideSize::from_ratio` 會拿到舊的 4:3 比例，
/// 於是 16:9 的圖片被塞進 4:3 畫布 —— 整體被水平拉伸。
fn widen_to_16x9(image: RgbImage, size_pt: (f64, f64)) -> (RgbImage, (f64, f64)) {
    if n2p_image::is_widescreen(&image) || size_pt.0 <= 0.0 {
        return (image, size_pt);
    }
    // 先記下「每點幾個像素」，補白後用它換算出新的頁面寬度
    let pixels_per_pt = image.width as f64 / size_pt.0;
    let widened = n2p_image::to_widescreen(&image);
    let new_width_pt = widened.width as f64 / pixels_per_pt;
    (widened, (new_width_pt, size_pt.1))
}

fn resolve_layout(
    options: &ConvertOptions,
    images: &[RgbImage],
    page_sizes_pt: &[(f64, f64)],
    selected: &[usize],
    total: usize,
) -> Result<(String, Vec<LayoutPage>)> {
    match &options.layout {
        LayoutSource::None => Ok((
            "none".to_owned(),
            page_sizes_pt
                .iter()
                .map(|size| LayoutPage {
                    size_pt: *size,
                    blocks: Vec::new(),
                    ..Default::default()
                })
                .collect(),
        )),

        LayoutSource::Vision(config) => {
            let document = VisionDocument::from_images(images, page_sizes_pt, config)
                .map_err(|e| Error::Layout(e.to_string()))?;
            #[cfg(feature = "cloud")]
            if let Some(cfg) = &options.cloud {
                return refine_with_cloud(&document, images, page_sizes_pt, cfg);
            }
            Ok(("vision".to_owned(), document.pages()?))
        }

        LayoutSource::Mineru(path) => {
            let document = MineruDocument::open(path).map_err(|e| Error::Layout(e.to_string()))?;
            if document.page_count() < total {
                return Err(Error::Layout(format!(
                    "JSON 只有 {} 頁，PDF 有 {total} 頁",
                    document.page_count()
                )));
            }
            // 只取實際處理的頁，並在需要時平移到寬屏化座標
            let mut pages = Vec::with_capacity(images.len());
            for (slot, page_num) in selected.iter().enumerate() {
                let mut page = document
                    .page(page_num - 1)
                    .map_err(|e| Error::Layout(e.to_string()))?;
                if options.widescreen {
                    let original_width_pt = page.size_pt.0;
                    let new_width_pt = page_sizes_pt[slot].0;
                    let offset = (new_width_pt - original_width_pt) / 2.0;
                    page = page.translated_x(offset, new_width_pt);
                }
                pages.push(page);
            }
            Ok(("mineru".to_owned(), pages))
        }

        LayoutSource::Auto => {
            let vision = VisionConfig::default();
            match VisionDocument::from_images(images, page_sizes_pt, &vision) {
                Ok(document) => {
                    #[cfg(feature = "cloud")]
                    if let Some(cfg) = &options.cloud {
                        return refine_with_cloud(&document, images, page_sizes_pt, cfg);
                    }
                    Ok(("vision".to_owned(), document.pages()?))
                }
                Err(n2p_vision::Error::Unsupported) => resolve_layout(
                    &ConvertOptions {
                        layout: LayoutSource::None,
                        ..options.clone()
                    },
                    images,
                    page_sizes_pt,
                    selected,
                    total,
                ),
                Err(err) => Err(Error::Layout(err.to_string())),
            }
        }
    }
}

#[cfg(feature = "cloud")]
fn refine_with_cloud(
    document: &VisionDocument,
    images: &[RgbImage],
    page_sizes_pt: &[(f64, f64)],
    cfg: &n2p_cloud::CloudConfig,
) -> Result<(String, Vec<LayoutPage>)> {
    let mut pages = Vec::with_capacity(images.len());
    for (idx, image) in images.iter().enumerate() {
        let obs = document
            .observations()
            .get(idx)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let size_pt = page_sizes_pt
            .get(idx)
            .copied()
            .unwrap_or((image.width as f64, image.height as f64));
        let refinement = n2p_cloud::refine_page_with_gemini(image, obs, cfg)
            .map_err(|e| Error::Layout(format!("第 {} 頁 Gemini 語意精修失敗：{e}", idx + 1)))?;
        pages.push(cloud_bridge::cloud_refinement_to_layout_page(
            &refinement,
            obs,
            size_pt,
        ));
    }
    Ok(("vision+gemini".to_owned(), pages))
}

fn build_with_optional_cloud(
    options: &ConvertOptions,
    inputs: &[PageInput<'_>],
    progress: &mut dyn FnMut(usize) -> bool,
) -> n2p_build::Result<(n2p_ooxml::Deck, n2p_build::BuildReport)> {
    #[cfg(feature = "cloud")]
    if let Some(cfg) = options.cloud.as_ref().filter(|c| c.use_generative_inpaint) {
        let mut hook = |image: &mut RgbImage, mask: &n2p_image::Mask| -> n2p_build::Result<()> {
            let cleaned = n2p_cloud::inpaint_masked_regions_with_gemini(image, mask, cfg)
                .map_err(|e| n2p_build::Error::Image(e.to_string()))?;
            *image = cleaned;
            Ok(())
        };
        return n2p_build::build_deck_with_hooks(inputs, &options.build, progress, Some(&mut hook));
    }
    n2p_build::build_deck_with_progress(inputs, &options.build, progress)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn example_pdf() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/floyd.pdf")
    }

    fn temp_out(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("n2p-pipeline-tests");
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn widescreen_updates_page_size_so_the_slide_aspect_follows_the_image() {
        // 4:3 頁面（400x300 pt）→ 補成 16:9
        let image = RgbImage::filled(800, 600, [200, 220, 240]); // 每點 2 px
        let (widened, size_pt) = widen_to_16x9(image, (400.0, 300.0));

        assert_eq!(widened.height, 600, "高度不該變");
        assert_eq!(widened.width, 1067, "600 * 16/9 = 1066.67 → 1067 px");
        // 每點 2 px → 新頁寬 1067/2 = 533.5 pt，533.5/300 = 1.778（16:9）
        let _ = size_pt;
        assert!(
            (size_pt.0 / size_pt.1 - widened.width as f64 / widened.height as f64).abs() < 0.01,
            "頁面比例應與補白後的圖片一致：{:?} vs {}x{}",
            size_pt,
            widened.width,
            widened.height
        );

        // 補白處是白色、中央保留原內容
        assert_eq!(widened.pixel(0, 0), [255, 255, 255]);
        assert_eq!(widened.pixel(widened.width / 2, 300), [200, 220, 240]);
    }

    #[test]
    fn already_widescreen_pages_are_left_alone() {
        let image = RgbImage::filled(1600, 900, [10, 20, 30]);
        let (widened, size_pt) = widen_to_16x9(image.clone(), (800.0, 450.0));
        assert_eq!(widened, image);
        assert_eq!(size_pt, (800.0, 450.0));
    }

    #[test]
    fn page_ranges_are_parsed() {
        assert_eq!(parse_page_range("1-3,5").unwrap(), vec![1, 2, 3, 5]);
        assert_eq!(parse_page_range(" 2 ").unwrap(), vec![2]);
        assert_eq!(parse_page_range("4-4").unwrap(), vec![4]);
        for bad in ["0-2", "3-1", "abc", "", "0"] {
            assert!(parse_page_range(bad).is_err(), "{bad:?} 應該被拒絕");
        }
    }

    fn nb3_dir(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join("n2p-pipeline-tests").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            std::fs::write(dir.join(file), text).unwrap();
        }
        dir
    }

    fn background_only_svg() -> String {
        let png = RgbImage::filled(4, 4, [200, 200, 200]).to_png().unwrap();
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><image x="0" y="0" width="100" height="100" href="data:image/png;base64,{}"/></svg>"#,
            n2p_core::b64::encode(&png)
        )
    }

    #[test]
    fn nb3_svg_dir_routes_each_page_by_its_file() {
        let svg = background_only_svg();
        let dir = nb3_dir("nb3-route", &[("p1.svg", "<svg"), ("p2.svg", &svg)]);
        let mut options = ConvertOptions {
            layout: LayoutSource::None,
            inpaint: false,
            nb3_svg_dir: Some(dir),
            ..Default::default()
        };
        options.build.extract_objects = true;
        let report = convert(&example_pdf(), &temp_out("nb3-route.pptx"), &options).unwrap();
        let nb3 = report.nb3.expect("有 NB3 統計");
        assert_eq!(nb3.nb3_pages, vec![2]);
        assert_eq!(nb3.fallbacks.len(), 1, "{:?}", nb3.fallbacks);
        assert_eq!(nb3.fallbacks[0].0, 1);
        assert!(
            nb3.fallbacks[0].1.starts_with("parse:"),
            "{:?}",
            nb3.fallbacks
        );
    }

    #[cfg(feature = "cloud")]
    fn layers_options(name: &str) -> ConvertOptions {
        let mut options = ConvertOptions {
            dpi: 72.0,
            layout: LayoutSource::None,
            inpaint: false,
            cloud_layers: Some(cloud_layers::tests::cloud_layers(
                name,
                n2p_cloud::LayersMode::Standard,
            )),
            ..Default::default()
        };
        options.build.extract_objects = true;
        options
    }

    #[cfg(feature = "cloud")]
    #[test]
    fn layers_mode_requires_extract_objects() {
        use cloud_layers::tests::FakeTransport;
        let t = FakeTransport::new(|_, _| unreachable!("不應送出"));
        let mut options = layers_options("needs-objects");
        options.build.extract_objects = false;
        let out = temp_out("layers-needs-objects.pptx");
        let result = convert_with_transport(&example_pdf(), &out, &options, &mut |_| true, &t);
        assert!(
            matches!(result, Err(Error::Config(_))),
            "{:?}",
            result.err()
        );
        assert_eq!(t.calls(), 0);
    }

    /// 金鑰空白或含空白、控制字元：點陣化之前就拒絕，不送出任何請求。
    #[cfg(feature = "cloud")]
    #[test]
    fn bad_key_stops_before_any_request() {
        use cloud_layers::tests::FakeTransport;
        let t = FakeTransport::new(|_, _| unreachable!("不應送出"));
        for key in ["", "  ", "a b", "a\nb"] {
            let mut options = layers_options("bad-key");
            options.cloud_layers.as_mut().unwrap().api_key = key.into();
            let out = temp_out("layers-bad-key.pptx");
            let mut progressed = false;
            let result = convert_with_transport(
                &example_pdf(),
                &out,
                &options,
                &mut |_| {
                    progressed = true;
                    true
                },
                &t,
            );
            let Err(Error::Config(msg)) = result else {
                panic!("{key:?} 應為 Config 錯誤：{:?}", result.err())
            };
            assert!(msg.contains("金鑰"), "{key:?}：{msg}");
            assert!(!progressed, "{key:?}：點陣化之前就應拒絕");
        }
        assert_eq!(t.calls(), 0);
    }

    /// NB3 頁一律擦掉原圖文字再疊 SVG 文字框；不擦字的模式會疊出兩層字，送出前就拒絕。
    #[cfg(feature = "cloud")]
    #[test]
    fn layers_mode_requires_text_erasing() {
        use cloud_layers::tests::FakeTransport;
        let t = FakeTransport::new(|_, _| unreachable!("不應送出"));
        let modes: [fn(&mut ConvertOptions); 3] = [
            |o| o.build.text_mode = n2p_build::TextMode::Cover,
            |o| o.build.text_mode = n2p_build::TextMode::Overlay,
            |o| o.build.erase_background_regions = false,
        ];
        for set in modes {
            let mut options = layers_options("needs-erase");
            set(&mut options);
            let out = temp_out("layers-needs-erase.pptx");
            let result = convert_with_transport(&example_pdf(), &out, &options, &mut |_| true, &t);
            assert!(
                matches!(result, Err(Error::Config(_))),
                "{:?}",
                result.err()
            );
        }
        assert_eq!(t.calls(), 0);
    }

    #[cfg(feature = "cloud")]
    #[test]
    fn fatal_layers_error_aborts_conversion() {
        use cloud_layers::tests::FakeTransport;
        let t = FakeTransport::new(|_, _| {
            Err(n2p_cloud::TransportError::Status(401, "bad key".into()))
        });
        let out = temp_out("layers-fatal.pptx");
        let _ = std::fs::remove_file(&out);
        let result = convert_with_transport(
            &example_pdf(),
            &out,
            &layers_options("fatal"),
            &mut |_| true,
            &t,
        );
        let Err(Error::Config(msg)) = result else {
            panic!("應為 Config 錯誤：{:?}", result.err())
        };
        assert!(msg.contains("401"), "{msg}");
        assert!(!out.exists(), "中止時不寫出檔案");
    }

    #[cfg(feature = "cloud")]
    #[test]
    fn failed_page_falls_back_and_is_reported() {
        use cloud_layers::tests::{FakeTransport, nb3_response};
        let t = FakeTransport::new(|_, _| Ok(nb3_response(None)));
        let report = convert_with_transport(
            &example_pdf(),
            &temp_out("layers-failed.pptx"),
            &layers_options("failed"),
            &mut |_| true,
            &t,
        )
        .unwrap();
        let nb3 = report.nb3.expect("有 NB3 統計");
        assert!(nb3.nb3_pages.is_empty());
        assert_eq!(
            nb3.fallbacks.iter().map(|f| f.0).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert!(nb3.fallbacks[0].1.contains("SVG"), "{:?}", nb3.fallbacks);
        // 2 頁 × 2 次都收到回應：都計費
        assert_eq!(nb3.image_tokens, 4 * 1000);
        assert!(nb3.cost_usd > 0.0);
    }

    #[cfg(feature = "cloud")]
    #[test]
    fn cloud_layers_route_pages_through_nb3() {
        use cloud_layers::tests::{FakeTransport, background_only_svg, nb3_response};
        let svg = background_only_svg();
        let t = FakeTransport::new(move |_, _| Ok(nb3_response(Some(&svg))));
        let mut seen = Vec::new();
        let report = convert_with_transport(
            &example_pdf(),
            &temp_out("layers-ok.pptx"),
            &layers_options("ok"),
            &mut |p| {
                seen.push(p);
                true
            },
            &t,
        )
        .unwrap();
        let nb3 = report.nb3.expect("有 NB3 統計");
        assert_eq!(nb3.nb3_pages, vec![1, 2]);
        assert_eq!(nb3.prompt_tokens, 200);
        let layout_at = seen.iter().position(|p| *p == Progress::Layout).unwrap();
        assert!(
            seen[..layout_at]
                .iter()
                .any(|p| matches!(p, Progress::Layers { .. })),
            "拆圖層在版面辨識之前：{seen:?}"
        );
    }

    #[test]
    fn nb3_svg_dir_is_ignored_without_extract_objects() {
        let svg = background_only_svg();
        let dir = nb3_dir("nb3-ignored", &[("p1.svg", &svg)]);
        let options = ConvertOptions {
            layout: LayoutSource::None,
            inpaint: false,
            nb3_svg_dir: Some(dir),
            ..Default::default()
        };
        let report = convert(&example_pdf(), &temp_out("nb3-ignored.pptx"), &options).unwrap();
        assert!(report.nb3.is_none());
    }

    #[test]
    fn progress_reports_every_stage_in_order() {
        let options = ConvertOptions {
            layout: LayoutSource::None,
            inpaint: false,
            ..Default::default()
        };
        let mut seen = Vec::new();
        convert_with_progress(
            &example_pdf(),
            &temp_out("progress.pptx"),
            &options,
            &mut |p| {
                seen.push(p);
                true
            },
        )
        .unwrap();
        assert_eq!(
            seen,
            vec![
                Progress::Render { page: 0, total: 2 },
                Progress::Render { page: 1, total: 2 },
                Progress::Layout,
                Progress::Build { page: 0, total: 2 },
                Progress::Build { page: 1, total: 2 },
                Progress::Save,
            ]
        );
    }

    #[test]
    fn cancelling_stops_without_writing_output() {
        let options = ConvertOptions {
            layout: LayoutSource::None,
            inpaint: false,
            ..Default::default()
        };
        for stop_at in [
            Progress::Render { page: 1, total: 2 },
            Progress::Layout,
            Progress::Build { page: 1, total: 2 },
            Progress::Save,
        ] {
            let out = temp_out("cancelled.pptx");
            let _ = std::fs::remove_file(&out);
            let error =
                convert_with_progress(&example_pdf(), &out, &options, &mut |p| p != stop_at)
                    .unwrap_err();
            assert!(matches!(error, Error::Cancelled), "{stop_at:?}：{error}");
            assert!(!out.exists(), "{stop_at:?}：取消後不該寫出檔案");
        }
    }

    #[test]
    fn rejects_bad_dpi() {
        let options = ConvertOptions {
            dpi: 0.0,
            ..Default::default()
        };
        let error = convert(&example_pdf(), &temp_out("x.pptx"), &options).unwrap_err();
        assert!(error.to_string().contains("DPI"));
    }

    #[test]
    fn duplicate_pages_are_converted_once() {
        let options = ConvertOptions {
            layout: LayoutSource::None,
            inpaint: false,
            pages: Some(vec![2, 1, 2]),
            ..Default::default()
        };
        let report = convert(&example_pdf(), &temp_out("dedup.pptx"), &options).unwrap();
        assert_eq!(report.pages, 2);
    }

    #[test]
    fn plain_cancel_has_no_spend_note() {
        assert!(Error::Cancelled.is_cancelled());
        assert_eq!(Error::Cancelled.spend_note(), None);
        assert!(!Error::Config("x".into()).is_cancelled());
    }

    /// NB3 已計費後在版面、組頁或寫檔時取消：錯誤帶著花費，且不寫出檔案。
    #[cfg(feature = "cloud")]
    #[test]
    fn cancelling_after_nb3_spend_reports_it() {
        use cloud_layers::tests::{FakeTransport, background_only_svg, nb3_response};
        for stop_at in [
            Progress::Layout,
            Progress::Build { page: 1, total: 2 },
            Progress::Save,
        ] {
            let svg = background_only_svg();
            let t = FakeTransport::new(move |_, _| Ok(nb3_response(Some(&svg))));
            let out = temp_out("layers-cancel-spend.pptx");
            let _ = std::fs::remove_file(&out);
            let error = convert_with_transport(
                &example_pdf(),
                &out,
                &layers_options("cancel-spend"),
                &mut |p| p != stop_at,
                &t,
            )
            .unwrap_err();
            assert!(error.is_cancelled(), "{stop_at:?}：{error}");
            assert!(
                error.spend_note().is_some_and(|n| n.contains("US$")),
                "{stop_at:?}：{error}"
            );
            assert!(!out.exists(), "{stop_at:?}：取消後不該寫出檔案");
        }
    }

    #[test]
    fn page_count_reads_the_pdf_without_converting() {
        assert_eq!(page_count(&example_pdf()).unwrap(), 2);
        assert!(page_count(Path::new("/不存在/x.pdf")).is_err());
    }

    #[test]
    fn image_only_conversion_produces_one_slide_per_page() {
        let options = ConvertOptions {
            layout: LayoutSource::None,
            inpaint: false,
            ..Default::default()
        };
        let out = temp_out("image_only.pptx");
        let report = convert(&example_pdf(), &out, &options).unwrap();

        assert_eq!(report.pages, 2);
        assert_eq!(report.layout_name, "none");
        assert_eq!(report.text_boxes, 0);
        assert!(report.output_bytes > 0);

        let deck = n2p_ooxml::Deck::open(&out).unwrap();
        assert_eq!(deck.slide_count().unwrap(), 2);
        for index in 0..2 {
            let doc = deck.slide(index).unwrap();
            assert!(
                n2p_ooxml::slide::background(&doc).is_some(),
                "第 {index} 頁應有背景"
            );
        }
    }

    #[test]
    fn page_selection_is_one_based() {
        let options = ConvertOptions {
            layout: LayoutSource::None,
            inpaint: false,
            pages: Some(vec![2]),
            ..Default::default()
        };
        let report = convert(&example_pdf(), &temp_out("page2.pptx"), &options).unwrap();
        assert_eq!(report.pages, 1);
    }

    #[test]
    fn out_of_range_page_selection_is_rejected() {
        let options = ConvertOptions {
            pages: Some(vec![9]),
            layout: LayoutSource::None,
            ..Default::default()
        };
        let error = convert(&example_pdf(), &temp_out("bad.pptx"), &options).unwrap_err();
        assert!(matches!(error, Error::Config(_)));
    }

    #[test]
    fn work_dir_keeps_page_images() {
        let dir = std::env::temp_dir().join("n2p-pipeline-tests").join("work");
        let _ = std::fs::remove_dir_all(&dir);
        let options = ConvertOptions {
            layout: LayoutSource::None,
            inpaint: false,
            work_dir: Some(dir.clone()),
            ..Default::default()
        };
        convert(&example_pdf(), &temp_out("work.pptx"), &options).unwrap();
        assert!(dir.join("page_0001.png").exists());
        assert!(dir.join("page_0002.png").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn vision_layout_adds_text_boxes() {
        let options = ConvertOptions {
            layout: LayoutSource::Vision(VisionConfig::default()),
            inpaint: false,
            ..Default::default()
        };
        let report = convert(&example_pdf(), &temp_out("vision.pptx"), &options).unwrap();
        assert_eq!(report.layout_name, "vision");
        assert!(report.text_boxes > 0, "Vision 應辨識出文字");
        println!(
            "vision: {} 頁、{} 個文字框、{} 張圖片、{} bytes",
            report.pages, report.text_boxes, report.pictures, report.output_bytes
        );
    }
}
