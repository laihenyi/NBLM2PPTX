//! 介面背後的邏輯：輸出命名、要不要跳過、選項對應。不碰 egui，方便測試。

use std::path::{Path, PathBuf};

use n2p_build::{BackgroundResolution, EraseMode};
use n2p_pipeline::ConvertOptions;

/// 使用者選的輸出版本。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputMode {
    Standard,
    Objects,
    Both,
}

impl OutputMode {
    pub fn variants(self) -> &'static [Variant] {
        match self {
            OutputMode::Standard => &[Variant::Standard],
            OutputMode::Objects => &[Variant::Objects],
            OutputMode::Both => &[Variant::Standard, Variant::Objects],
        }
    }

    pub fn needs_sam(self) -> bool {
        self.variants().contains(&Variant::Objects)
    }
}

/// 實際產生的一份簡報。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// 文字變成文字框，其餘留在背景圖。
    Standard,
    /// 另把圖示、插圖切成可移動的圖片。
    Objects,
}

impl Variant {
    pub fn label(self) -> &'static str {
        match self {
            Variant::Standard => "標準版",
            Variant::Objects => "物件版",
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Variant::Standard => "_可編輯",
            Variant::Objects => "_可編輯_物件",
        }
    }
}

/// 輸出檔路徑：`<PDF 檔名><後綴>.pptx`，放在 `out_dir`（未指定時與 PDF 同資料夾）。
pub fn output_path(pdf: &Path, out_dir: Option<&Path>, variant: Variant) -> PathBuf {
    let stem = pdf
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".into());
    let dir = out_dir
        .map(Path::to_path_buf)
        .or_else(|| pdf.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    dir.join(format!("{stem}{}.pptx", variant.suffix()))
}

/// PowerPoint 開啟檔案時在同目錄建立的鎖檔：`~$<檔名>`。
pub fn lock_file(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!("~${name}"))
}

/// 寫出時先寫到這個暫存檔，完成後再改名，失敗時不會毀掉既有的檔案。
pub fn partial_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(".{name}.n2p-partial"))
}

/// 一個待處理的工作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub pdf: PathBuf,
    pub out: PathBuf,
    pub variant: Variant,
}

/// 工作的處理決定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    Convert,
    /// 輸出檔已存在，且未勾選覆寫。
    SkipExists,
    /// 輸出檔正在 PowerPoint 裡開著（有 `~$` 鎖檔）。無論是否勾選覆寫都跳過。
    SkipLocked,
}

impl Plan {
    pub fn describe(self) -> &'static str {
        match self {
            Plan::Convert => "轉換",
            Plan::SkipExists => "已存在，跳過（要重做請勾選「覆寫已存在的檔案」）",
            Plan::SkipLocked => "PowerPoint 正開著這個檔案，跳過（請先關閉）",
        }
    }
}

/// 為每個 PDF、每個版本決定要做什麼。
pub fn plan_jobs(
    pdfs: &[PathBuf],
    mode: OutputMode,
    out_dir: Option<&Path>,
    overwrite: bool,
) -> Vec<(Job, Plan)> {
    let mut jobs = Vec::new();
    for pdf in pdfs {
        for &variant in mode.variants() {
            let out = output_path(pdf, out_dir, variant);
            let plan = if lock_file(&out).exists() {
                Plan::SkipLocked
            } else if out.exists() && !overwrite {
                Plan::SkipExists
            } else {
                Plan::Convert
            };
            jobs.push((
                Job {
                    pdf: pdf.clone(),
                    out,
                    variant,
                },
                plan,
            ));
        }
    }
    jobs
}

/// 進階設定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// 背景保留完整解析度。目前所有實測都在這個設定下完成，所以預設開。
    pub high_res_background: bool,
    /// 頁碼範圍，例如 `1-3,5`；空白表示全部。
    pub pages: String,
    pub widescreen: bool,
    /// 用 Nano Banana 3 拆解圖層（只套用在物件版）。
    #[cfg(feature = "cloud")]
    pub nb3_enabled: bool,
    #[cfg(feature = "cloud")]
    pub nb3_mode: n2p_cloud::LayersMode,
    #[cfg(feature = "cloud")]
    pub gemini_api_key: String,
    /// 使用者在同意畫面按下「同意並啟用」後取得；取消勾選時清掉。
    #[cfg(feature = "cloud")]
    pub consent: Option<n2p_cloud::Consent>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            high_res_background: true,
            pages: String::new(),
            widescreen: false,
            #[cfg(feature = "cloud")]
            nb3_enabled: false,
            #[cfg(feature = "cloud")]
            nb3_mode: n2p_cloud::LayersMode::Standard,
            #[cfg(feature = "cloud")]
            gemini_api_key: String::new(),
            #[cfg(feature = "cloud")]
            consent: None,
        }
    }
}

/// NB3 金鑰：去頭尾空白後不是空的，且不含空白與控制字元。
#[cfg(feature = "cloud")]
pub fn key_looks_valid(key: &str) -> bool {
    let key = key.trim();
    !key.is_empty() && !key.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// 拖入的 PDF 何時加入清單：轉換中或有對話框（同意、費用確認）開著時不加入。
pub fn accepts_dropped_files(running: bool, dialog_open: bool) -> bool {
    !running && !dialog_open
}

impl Settings {
    /// 有儲存的金鑰時一律提供「刪除金鑰」，不論是否勾選雲端模式。
    #[cfg(feature = "cloud")]
    pub fn offers_key_deletion(&self) -> bool {
        !self.gemini_api_key.trim().is_empty()
    }

    /// 開啟 NB3 但還不能轉換的原因；可以轉換時回傳 `None`。沒有 cloud 的建置一律 `None`。
    pub fn cloud_blocker(&self) -> Option<&'static str> {
        #[cfg(feature = "cloud")]
        if self.nb3_enabled {
            if self.consent.is_none() {
                return Some("請先閱讀並同意雲端模式的資料傳送說明。");
            }
            if !key_looks_valid(&self.gemini_api_key) {
                return Some("請輸入 Gemini API Key。");
            }
        }
        None
    }
}

/// 轉成 pipeline 的選項（對應命令列的預設值）。
pub fn convert_options(
    variant: Variant,
    settings: &Settings,
    lama_ready: bool,
) -> Result<ConvertOptions, String> {
    let pages = match settings.pages.trim() {
        "" => None,
        text => Some(n2p_pipeline::parse_page_range(text).map_err(|e| e.to_string())?),
    };
    let mut options = ConvertOptions {
        widescreen: settings.widescreen,
        pages,
        ..Default::default()
    };
    options.build.widescreen = settings.widescreen;
    options.build.extract_objects = variant == Variant::Objects;
    // 與命令列 `--erase auto` 相同：有 LaMa 就用，否則只擦筆畫
    options.build.erase_mode = if lama_ready {
        EraseMode::Lama
    } else {
        EraseMode::StrokeMask
    };
    options.build.background_resolution = if settings.high_res_background {
        BackgroundResolution::FullImage
    } else {
        BackgroundResolution::PageSize
    };

    // NB3 只套用在物件版：標準版沒有物件可拆
    #[cfg(feature = "cloud")]
    if variant == Variant::Objects && settings.nb3_enabled {
        if let Some(reason) = settings.cloud_blocker() {
            return Err(reason.into());
        }
        let (Some(consent), Some(cache_dir)) = (&settings.consent, n2p_cloud::default_cache_dir())
        else {
            return Err("找不到雲端快取資料夾。".into());
        };
        options.cloud_layers = Some(n2p_pipeline::CloudLayers {
            config: n2p_cloud::LayersConfig::new(settings.nb3_mode, cache_dir, consent.clone()),
            api_key: settings.gemini_api_key.trim().to_owned(),
            text_model: n2p_cloud::DEFAULT_TEXT_MODEL.into(),
        });
    }

    Ok(options)
}

/// 只接受副檔名是 `.pdf`（不分大小寫）的檔案。
pub fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

/// 加入檔案：只收 PDF、略過重複。回傳實際加入的數量。
pub fn add_pdfs(list: &mut Vec<PathBuf>, incoming: impl IntoIterator<Item = PathBuf>) -> usize {
    let mut added = 0;
    for path in incoming {
        if is_pdf(&path) && !list.contains(&path) {
            list.push(path);
            added += 1;
        }
    }
    added
}

/// NB3 每頁費用與時間的預估。
#[cfg(feature = "cloud")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nb3Estimate {
    pub usd_low: f64,
    pub usd_high: f64,
    pub minutes_low: u32,
    pub minutes_high: u32,
}

/// 預估 `pages` 頁的 NB3 費用與時間：每 3 頁一批同時處理，一批約 90–330 秒。
#[cfg(feature = "cloud")]
pub fn estimate_nb3(pages: usize, mode: n2p_cloud::LayersMode) -> Nb3Estimate {
    let (low, high) = match mode {
        n2p_cloud::LayersMode::Standard => (0.35, 0.62),
        n2p_cloud::LayersMode::Fine => (0.6, 1.0),
    };
    let batches = pages.div_ceil(3) as u32;
    Nb3Estimate {
        usd_low: pages as f64 * low,
        usd_high: pages as f64 * high,
        minutes_low: (batches * 90).div_ceil(60),
        minutes_high: (batches * 330).div_ceil(60),
    }
}

/// 這次會送到 NB3 的頁數：只算要轉換的物件版；有頁碼範圍時只算落在該 PDF 頁數內的頁。
#[cfg(feature = "cloud")]
pub fn nb3_page_total(
    jobs: &[(Job, Plan)],
    range: Option<&[usize]>,
    page_count: &mut dyn FnMut(&Path) -> Result<usize, String>,
) -> Result<usize, String> {
    // 重複的頁碼只轉一次（同 pipeline）
    let range = range.map(|pages| {
        let mut pages = pages.to_vec();
        pages.sort_unstable();
        pages.dedup();
        pages
    });
    let mut sum = 0;
    for (job, plan) in jobs {
        if job.variant != Variant::Objects || *plan != Plan::Convert {
            continue;
        }
        let total = page_count(&job.pdf)?;
        sum += match &range {
            Some(pages) => pages.iter().filter(|&&p| (1..=total).contains(&p)).count(),
            None => total,
        };
    }
    Ok(sum)
}

/// 一份工作裡每頁的 NB3 狀態（索引是處理順序，0 起算）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayersBoard {
    pages: Vec<Option<n2p_pipeline::LayersState>>,
}

impl LayersBoard {
    fn set(&mut self, page: usize, total: usize, state: n2p_pipeline::LayersState) {
        if self.pages.len() < total {
            self.pages.resize(total, None);
        }
        if let Some(slot) = self.pages.get_mut(page) {
            *slot = Some(state);
        }
    }

    fn count(&self, matches: impl Fn(n2p_pipeline::LayersState) -> bool) -> usize {
        self.pages.iter().flatten().filter(|s| matches(**s)).count()
    }

    /// 已有結果的頁數（完成或退回本機）。
    pub fn finished(&self) -> usize {
        use n2p_pipeline::LayersState::*;
        self.count(|s| matches!(s, Done | Cached | Fallback))
    }

    pub fn summary(&self) -> String {
        use n2p_pipeline::LayersState::*;
        format!(
            "完成 {}、處理中 {}、退回本機 {}，共 {} 頁",
            self.count(|s| matches!(s, Done | Cached)),
            self.count(|s| matches!(s, Uploading | Waiting)),
            self.count(|s| s == Fallback),
            self.pages.len()
        )
    }

    /// 每頁一行，滑鼠移到進度列上時顯示。
    pub fn page_lines(&self) -> Vec<String> {
        use n2p_pipeline::LayersState::*;
        self.pages
            .iter()
            .enumerate()
            .map(|(i, state)| {
                let text = match state {
                    None => "等待",
                    Some(Uploading) => "上傳中",
                    Some(Waiting) => "Google 處理中",
                    Some(Done | Cached) => "完成",
                    Some(Fallback) => "已退回本機流程",
                };
                format!("第 {} 頁：{text}", i + 1)
            })
            .collect()
    }
}

/// 一份工作的進度：比例、階段文字與（有 NB3 時）逐頁狀態。
#[derive(Debug, Clone, PartialEq)]
pub struct JobProgress {
    nb3: bool,
    fraction: f32,
    stage: String,
    board: Option<LayersBoard>,
}

impl JobProgress {
    pub fn new(nb3: bool) -> Self {
        Self {
            nb3,
            fraction: 0.0,
            stage: "準備中".into(),
            board: None,
        }
    }

    /// 有 NB3 時，雲端階段佔進度的 60%；沒有時沿用原本的比例。
    pub fn apply(&mut self, progress: n2p_pipeline::Progress) {
        use n2p_pipeline::Progress;
        let ratio = |page: usize, total: usize| page as f32 / total.max(1) as f32;
        let nb3 = self.nb3;
        let (fraction, stage) = match progress {
            Progress::Heartbeat => return,
            Progress::Render { page, total } => (
                if nb3 { 0.03 } else { 0.05 } * ratio(page, total),
                format!("讀取頁面 {}/{total}", page + 1),
            ),
            Progress::Layers { page, total, state } => {
                let board = self.board.get_or_insert_with(LayersBoard::default);
                board.set(page, total, state);
                let fraction = if nb3 {
                    0.03 + 0.6 * ratio(board.finished(), total)
                } else {
                    0.05 * ratio(page, total)
                };
                (fraction, format!("雲端拆圖層：{}", board.summary()))
            }
            Progress::Layout => (if nb3 { 0.63 } else { 0.05 }, "辨識文字".into()),
            Progress::Build { page, total } if nb3 => (
                0.65 + 0.3 * ratio(page, total),
                format!("組裝投影片 {}/{total}", page + 1),
            ),
            Progress::Build { page, total } => (
                0.15 + 0.8 * ratio(page, total),
                format!("產生投影片 {}/{total}", page + 1),
            ),
            Progress::Save => (0.95, "寫出檔案".into()),
        };
        self.fraction = fraction;
        self.stage = stage;
    }

    pub fn fraction(&self) -> f32 {
        self.fraction
    }

    pub fn stage(&self) -> &str {
        &self.stage
    }

    pub fn board(&self) -> Option<&LayersBoard> {
        self.board.as_ref()
    }
}

/// 標準模式的已知限制（設計文件 §8 揭露）。
#[cfg(feature = "cloud")]
const STANDARD_MODE_DISCLOSURE: &str = "標準模式對分格漫畫拆得較粗：格內人物可能留在整格圖裡。";

/// 完成後的 NB3 報告：用了哪些頁、退回原因、費用與已知限制。
#[cfg(feature = "cloud")]
pub fn nb3_report_lines(
    summary: &n2p_pipeline::Nb3Summary,
    mode: n2p_cloud::LayersMode,
) -> Vec<String> {
    let pages: Vec<String> = summary.nb3_pages.iter().map(usize::to_string).collect();
    let mut lines = vec![if pages.is_empty() {
        "沒有頁面使用 NB3".to_owned()
    } else {
        format!("NB3 頁：{}", pages.join("、"))
    }];
    for (page, reason) in &summary.fallbacks {
        lines.push(format!("退回本機 p{page}：{reason}"));
    }
    lines.push(format!(
        "費用約 US${:.4}（只計入已收到回應的呼叫；逾時或中斷的呼叫可能另有計費）",
        summary.cost_usd
    ));
    if summary.prescan_input_tokens + summary.prescan_output_tokens > 0 {
        lines.push(format!(
            "精細模式預掃 token：輸入 {}、輸出 {}（另計，未含在上方費用）",
            summary.prescan_input_tokens, summary.prescan_output_tokens
        ));
    }
    if mode == n2p_cloud::LayersMode::Standard {
        lines.push(STANDARD_MODE_DISCLOSURE.to_owned());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("n2p-gui-tests").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn output_names_follow_the_variant() {
        let pdf = Path::new("/書稿/CH4_用信任點亮學生.pdf");
        assert_eq!(
            output_path(pdf, None, Variant::Standard),
            Path::new("/書稿/CH4_用信任點亮學生_可編輯.pptx")
        );
        assert_eq!(
            output_path(pdf, Some(Path::new("/輸出")), Variant::Objects),
            Path::new("/輸出/CH4_用信任點亮學生_可編輯_物件.pptx")
        );
    }

    #[test]
    fn modes_expand_to_variants() {
        assert_eq!(OutputMode::Standard.variants(), &[Variant::Standard]);
        assert_eq!(OutputMode::Objects.variants(), &[Variant::Objects]);
        assert_eq!(
            OutputMode::Both.variants(),
            &[Variant::Standard, Variant::Objects]
        );
        assert!(!OutputMode::Standard.needs_sam());
        assert!(OutputMode::Objects.needs_sam());
        assert!(OutputMode::Both.needs_sam());
    }

    #[test]
    fn lock_and_partial_files_sit_next_to_the_output() {
        let out = Path::new("/a/簡報_可編輯.pptx");
        assert_eq!(lock_file(out), Path::new("/a/~$簡報_可編輯.pptx"));
        assert_eq!(
            partial_path(out),
            Path::new("/a/.簡報_可編輯.pptx.n2p-partial")
        );
    }

    #[test]
    fn existing_outputs_are_skipped_unless_overwrite_is_on() {
        let dir = temp_dir("plan-exists");
        let pdf = dir.join("講義.pdf");
        std::fs::write(dir.join("講義_可編輯.pptx"), b"x").unwrap();

        let plans = plan_jobs(std::slice::from_ref(&pdf), OutputMode::Both, None, false);
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].1, Plan::SkipExists);
        assert_eq!(plans[1].1, Plan::Convert);

        let plans = plan_jobs(std::slice::from_ref(&pdf), OutputMode::Standard, None, true);
        assert_eq!(plans[0].1, Plan::Convert);
    }

    #[test]
    fn files_open_in_powerpoint_are_never_overwritten() {
        let dir = temp_dir("plan-locked");
        let pdf = dir.join("講義.pdf");
        std::fs::write(dir.join("講義_可編輯.pptx"), b"x").unwrap();
        std::fs::write(dir.join("~$講義_可編輯.pptx"), b"lock").unwrap();

        let plans = plan_jobs(std::slice::from_ref(&pdf), OutputMode::Standard, None, true);
        assert_eq!(plans[0].1, Plan::SkipLocked);
    }

    #[test]
    fn options_follow_variant_and_settings() {
        let settings = Settings::default();
        let standard = convert_options(Variant::Standard, &settings, true).unwrap();
        assert!(!standard.build.extract_objects);
        assert_eq!(standard.build.erase_mode, EraseMode::Lama);
        assert_eq!(
            standard.build.background_resolution,
            BackgroundResolution::FullImage
        );
        assert_eq!(standard.pages, None);

        #[allow(clippy::needless_update)]
        let obj_settings = Settings {
            high_res_background: false,
            pages: "1-2, 5".into(),
            widescreen: true,
            ..Default::default()
        };
        let objects = convert_options(Variant::Objects, &obj_settings, false).unwrap();
        assert!(objects.build.extract_objects);
        assert_eq!(objects.build.erase_mode, EraseMode::StrokeMask);
        assert_eq!(
            objects.build.background_resolution,
            BackgroundResolution::PageSize
        );
        assert_eq!(objects.pages, Some(vec![1, 2, 5]));
        assert!(objects.widescreen && objects.build.widescreen);
    }

    #[test]
    fn bad_page_ranges_are_reported() {
        let settings = Settings {
            pages: "3-1".into(),
            ..Default::default()
        };
        assert!(convert_options(Variant::Standard, &settings, true).is_err());
    }

    #[test]
    fn only_new_pdfs_are_added() {
        let mut list = vec![PathBuf::from("/a/x.pdf")];
        let added = add_pdfs(
            &mut list,
            [
                PathBuf::from("/a/x.pdf"),
                PathBuf::from("/a/y.PDF"),
                PathBuf::from("/a/z.pptx"),
            ],
        );
        assert_eq!(added, 1);
        assert_eq!(
            list,
            vec![PathBuf::from("/a/x.pdf"), PathBuf::from("/a/y.PDF")]
        );
    }

    /// 已同意、金鑰合格、開啟 NB3 的設定。
    #[cfg(feature = "cloud")]
    fn nb3_settings(name: &str) -> Settings {
        let consent = n2p_cloud::ConsentRecord::at(temp_dir(name).join("cloud-consent.json"))
            .grant()
            .unwrap();
        Settings {
            nb3_enabled: true,
            nb3_mode: n2p_cloud::LayersMode::Fine,
            gemini_api_key: " AQ.test ".into(),
            consent: Some(consent),
            ..Default::default()
        }
    }

    #[cfg(feature = "cloud")]
    #[test]
    fn nb3_applies_to_the_objects_variant_only() {
        let settings = nb3_settings("nb3-objects");
        let standard = convert_options(Variant::Standard, &settings, true).unwrap();
        assert!(standard.cloud_layers.is_none());
        let objects = convert_options(Variant::Objects, &settings, true).unwrap();
        let layers = objects.cloud_layers.expect("物件版應帶 NB3 設定");
        assert_eq!(layers.config.mode, n2p_cloud::LayersMode::Fine);
        assert_eq!(layers.api_key, "AQ.test");
    }

    #[cfg(feature = "cloud")]
    #[test]
    fn nb3_without_consent_cannot_build_options() {
        let settings = Settings {
            consent: None,
            ..nb3_settings("nb3-no-consent")
        };
        assert!(settings.cloud_blocker().is_some());
        let error = convert_options(Variant::Objects, &settings, true).unwrap_err();
        assert!(error.contains("同意"), "{error}");
    }

    #[cfg(feature = "cloud")]
    #[test]
    fn nb3_without_a_valid_key_is_reported() {
        for key in ["", "a b"] {
            let settings = Settings {
                gemini_api_key: key.into(),
                ..nb3_settings("nb3-bad-key")
            };
            let error = convert_options(Variant::Objects, &settings, true).unwrap_err();
            assert!(error.contains("API Key"), "{key:?}：{error}");
        }
    }

    #[cfg(feature = "cloud")]
    #[test]
    fn nb3_off_never_sets_cloud_layers() {
        let settings = Settings {
            nb3_enabled: false,
            ..nb3_settings("nb3-off")
        };
        for variant in [Variant::Standard, Variant::Objects] {
            let options = convert_options(variant, &settings, true).unwrap();
            assert!(options.cloud_layers.is_none());
        }
        assert_eq!(settings.cloud_blocker(), None);
    }

    #[cfg(feature = "cloud")]
    #[test]
    fn estimate_scales_with_pages_and_mode() {
        use n2p_cloud::LayersMode;
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        let standard = estimate_nb3(10, LayersMode::Standard);
        assert!(close(standard.usd_low, 3.5) && close(standard.usd_high, 6.2));
        assert_eq!((standard.minutes_low, standard.minutes_high), (6, 22));
        let fine = estimate_nb3(10, LayersMode::Fine);
        assert!(close(fine.usd_low, 6.0) && close(fine.usd_high, 10.0));
        let none = estimate_nb3(0, LayersMode::Standard);
        assert_eq!(none.usd_low, 0.0);
        assert_eq!(none.usd_high, 0.0);
        assert_eq!((none.minutes_low, none.minutes_high), (0, 0));
    }

    #[cfg(feature = "cloud")]
    #[test]
    fn only_objects_jobs_that_convert_count_toward_the_total() {
        let a = PathBuf::from("/in/a.pdf");
        let b = PathBuf::from("/in/b.pdf");
        let job = |pdf: &PathBuf, variant| Job {
            pdf: pdf.clone(),
            out: output_path(pdf, None, variant),
            variant,
        };
        let jobs = vec![
            (job(&a, Variant::Standard), Plan::Convert),
            (job(&a, Variant::Objects), Plan::Convert),
            (job(&b, Variant::Standard), Plan::Convert),
            (job(&b, Variant::Objects), Plan::SkipExists),
        ];
        let mut count =
            |pdf: &Path| -> Result<usize, String> { Ok(if pdf == a.as_path() { 5 } else { 3 }) };
        assert_eq!(nb3_page_total(&jobs, None, &mut count), Ok(5));
        assert_eq!(nb3_page_total(&jobs, Some(&[1, 2, 9]), &mut count), Ok(2));
        // 重複的頁碼只送一次
        assert_eq!(nb3_page_total(&jobs, Some(&[2, 1, 2]), &mut count), Ok(2));
        let mut broken = |_: &Path| -> Result<usize, String> { Err("壞掉".into()) };
        assert_eq!(nb3_page_total(&jobs, None, &mut broken), Err("壞掉".into()));
    }

    /// 撤回同意後仍要能刪除已儲存的金鑰（同意說明與隱私權政策都這樣承諾）。
    #[cfg(feature = "cloud")]
    #[test]
    fn delete_key_is_offered_whenever_a_key_is_stored() {
        let mut settings = Settings {
            gemini_api_key: "AQ.saved".into(),
            ..Settings::default()
        };
        assert!(!settings.nb3_enabled);
        assert!(settings.offers_key_deletion());
        settings.gemini_api_key = "  ".into();
        assert!(!settings.offers_key_deletion());
    }

    /// 同意或費用確認畫面開著時拖入的檔案不加入：確認過的頁數不能在背後變多。
    #[test]
    fn dropped_files_wait_while_a_dialog_is_open() {
        assert!(accepts_dropped_files(false, false));
        assert!(!accepts_dropped_files(true, false));
        assert!(!accepts_dropped_files(false, true));
    }

    fn layers(
        page: usize,
        total: usize,
        state: n2p_pipeline::LayersState,
    ) -> n2p_pipeline::Progress {
        n2p_pipeline::Progress::Layers { page, total, state }
    }

    #[test]
    fn job_progress_is_monotonic_with_and_without_nb3() {
        use n2p_pipeline::{LayersState, Progress};
        let steps = vec![
            Progress::Render { page: 0, total: 2 },
            Progress::Render { page: 1, total: 2 },
        ];
        let nb3_steps = [
            layers(0, 2, LayersState::Uploading),
            Progress::Heartbeat,
            layers(1, 2, LayersState::Uploading),
            layers(0, 2, LayersState::Waiting),
            Progress::Heartbeat,
            layers(0, 2, LayersState::Done),
            layers(1, 2, LayersState::Fallback),
        ];
        let tail = [
            Progress::Layout,
            Progress::Build { page: 0, total: 2 },
            Progress::Build { page: 1, total: 2 },
            Progress::Save,
        ];
        for nb3 in [false, true] {
            let mut all = steps.clone();
            if nb3 {
                all.extend(nb3_steps);
            }
            all.extend(tail);
            let mut job = JobProgress::new(nb3);
            let mut fractions = vec![job.fraction()];
            for step in all {
                job.apply(step);
                fractions.push(job.fraction());
            }
            assert!(
                fractions.windows(2).all(|w| w[0] <= w[1]),
                "nb3={nb3} {fractions:?}"
            );
            assert!(
                fractions.iter().all(|f| (0.0..1.0).contains(f)),
                "{fractions:?}"
            );
        }

        // 有 NB3：辨識文字在 0.63；組裝階段的文字改為「組裝投影片」
        let mut job = JobProgress::new(true);
        job.apply(Progress::Layout);
        assert!((job.fraction() - 0.63).abs() < 1e-6);
        job.apply(Progress::Build { page: 0, total: 2 });
        assert_eq!(job.stage(), "組裝投影片 1/2");
        let mut plain = JobProgress::new(false);
        plain.apply(Progress::Build { page: 0, total: 2 });
        assert_eq!(plain.stage(), "產生投影片 1/2");
    }

    #[test]
    fn heartbeat_changes_nothing() {
        use n2p_pipeline::{LayersState, Progress};
        let mut job = JobProgress::new(true);
        job.apply(layers(0, 3, LayersState::Done));
        let (fraction, stage) = (job.fraction(), job.stage().to_owned());
        job.apply(Progress::Heartbeat);
        assert_eq!(job.fraction(), fraction);
        assert_eq!(job.stage(), stage);
        assert_eq!(job.board().map(LayersBoard::finished), Some(1));
    }

    #[test]
    fn board_summarises_page_states() {
        use n2p_pipeline::LayersState;
        let mut job = JobProgress::new(true);
        assert!(job.board().is_none());
        for (page, state) in [
            LayersState::Done,
            LayersState::Cached,
            LayersState::Waiting,
            LayersState::Fallback,
        ]
        .into_iter()
        .enumerate()
        {
            job.apply(layers(page, 4, state));
        }
        let board = job.board().unwrap();
        assert_eq!(board.summary(), "完成 2、處理中 1、退回本機 1，共 4 頁");
        assert_eq!(board.finished(), 3);
        assert_eq!(board.page_lines()[2], "第 3 頁：Google 處理中");
        assert_eq!(job.stage(), format!("雲端拆圖層：{}", board.summary()));
        // 0.03 + 0.6 × 3/4
        assert!((job.fraction() - 0.48).abs() < 1e-6);
    }

    #[cfg(feature = "cloud")]
    #[test]
    fn report_lines_cover_pages_fallbacks_cost_and_the_disclosure() {
        use n2p_cloud::LayersMode;
        let summary = n2p_pipeline::Nb3Summary {
            nb3_pages: vec![1, 2, 7],
            fallbacks: vec![(3, "NoBackground：第一個圖層不是滿版圖片".into())],
            cost_usd: 1.23456,
            ..Default::default()
        };
        let disclosure = "標準模式對分格漫畫拆得較粗：格內人物可能留在整格圖裡。";
        let standard = nb3_report_lines(&summary, LayersMode::Standard);
        assert_eq!(standard[0], "NB3 頁：1、2、7");
        assert!(standard.contains(&"退回本機 p3：NoBackground：第一個圖層不是滿版圖片".to_owned()));
        assert!(
            standard.iter().any(|l| l.contains("US$1.2346")),
            "{standard:?}"
        );
        assert_eq!(standard.last().map(String::as_str), Some(disclosure));
        assert!(!standard.iter().any(|l| l.contains("預掃")));

        let fine_summary = n2p_pipeline::Nb3Summary {
            prescan_input_tokens: 1200,
            prescan_output_tokens: 300,
            ..summary.clone()
        };
        let fine = nb3_report_lines(&fine_summary, LayersMode::Fine);
        assert!(!fine.iter().any(|l| l == disclosure));
        assert!(fine.contains(
            &"精細模式預掃 token：輸入 1200、輸出 300（另計，未含在上方費用）".to_owned()
        ));

        let empty = nb3_report_lines(&n2p_pipeline::Nb3Summary::default(), LayersMode::Fine);
        assert_eq!(empty[0], "沒有頁面使用 NB3");
    }
}
