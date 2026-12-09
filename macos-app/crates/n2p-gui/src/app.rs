//! 主視窗。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui::{self, Color32, RichText};
use n2p_image::models::{ModelFile, ModelState, Purpose};
#[cfg(target_os = "macos")]
use objc2_app_kit::NSWorkspace;
#[cfg(target_os = "macos")]
use objc2_foundation::{NSArray, NSFileManager, NSString, NSURL};

use crate::debug::DebugHooks;
use crate::model::{self, Job, OutputMode, Plan, Settings};
use crate::worker::{self, Event, Outcome};

const WARN: Color32 = Color32::from_rgb(0xC0, 0x7A, 0x00);
const ERROR: Color32 = Color32::from_rgb(0xC0, 0x30, 0x30);
const OK: Color32 = Color32::from_rgb(0x2E, 0x8B, 0x57);

/// 佇列中一個工作的狀態。
enum Status {
    Waiting,
    Running(model::JobProgress),
    Done {
        text_boxes: usize,
        pictures: usize,
        /// NB3 報告（`model::nb3_report_lines`）；沒用 NB3 時是空的。
        nb3_report: Vec<String>,
    },
    Skipped(Plan),
    Failed(String),
    /// 取消；取消前已有 NB3 花費時附上說明。
    Cancelled(Option<String>),
}

struct Row {
    job: Job,
    status: Status,
    /// 這份工作會送頁面到 NB3。
    nb3: bool,
}

pub struct App {
    pdfs: Vec<PathBuf>,
    mode: OutputMode,
    out_dir: Option<PathBuf>,
    overwrite: bool,
    advanced_open: bool,
    settings: Settings,
    models: Vec<ModelFile>,
    models_error: Option<String>,
    fetching: bool,
    rows: Vec<Row>,
    running: bool,
    cancel: Arc<AtomicBool>,
    events_tx: Sender<Event>,
    events_rx: Receiver<Event>,
    message: Option<(Color32, String)>,
    debug: DebugHooks,
    /// 雲端模式的同意畫面是否開著。
    #[cfg(feature = "cloud")]
    consent_dialog: bool,
    /// 轉換前的費用確認畫面文字；`Some` 時顯示。
    #[cfg(feature = "cloud")]
    confirm: Option<String>,
}

/// 同意畫面的條目（規格 §6.2；改內容時要換 `n2p_cloud::CONSENT_MARKER` 的版本）。
#[cfg(feature = "cloud")]
const CONSENT_LINES: [&str; 6] = [
    "送出什麼：所選 PDF 每一頁的畫面影像，以及拆解指令。",
    "送給誰：Google Gemini API（generativelanguage.googleapis.com），使用你自己的 API Key，\
     依你與 Google 之間的條款處理。",
    "開發者不會收到這些資料；本 App 沒有自己的伺服器。",
    "費用由你的 Google 帳號支付。逾時重試可能產生額外費用。",
    "頁面影像與回傳的圖層暫存在本機；超過 7 天的項目會在下次開啟 App 時自動刪除，\
     也可在「進階設定」按「清除雲端快取」立即刪除。",
    "撤回：取消勾選即停止傳送；「刪除金鑰」會從本機移除金鑰。",
];

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, debug: DebugHooks) -> Self {
        install_cjk_font(&cc.egui_ctx);
        let (events_tx, events_rx) = channel();
        let mut app = Self {
            pdfs: Vec::new(),
            mode: OutputMode::Standard,
            // 一般版預設與 PDF 同資料夾。App Store 版沒有預設：沙盒只開放使用者在面板選的資料夾
            out_dir: None,
            overwrite: false,
            advanced_open: false,
            settings: Settings::default(),
            models: Vec::new(),
            models_error: None,
            fetching: false,
            rows: Vec::new(),
            running: false,
            cancel: Arc::new(AtomicBool::new(false)),
            events_tx,
            events_rx,
            message: None,
            debug,
            #[cfg(feature = "cloud")]
            consent_dialog: false,
            #[cfg(feature = "cloud")]
            confirm: None,
        };
        app.refresh_models();
        // 雲端模式：有同意紀錄才勾選；金鑰從鑰匙圈讀（macOS 順便搬移舊的 cloud.json）
        #[cfg(feature = "cloud")]
        {
            app.settings.consent =
                n2p_cloud::ConsentRecord::default_location().and_then(|record| record.load());
            app.settings.nb3_enabled = app.settings.consent.is_some();
            if let Some(key) = n2p_cloud::load_saved_key() {
                app.settings.gemini_api_key = key;
            }
            // 刪掉超過保留期限的雲端快取；失敗不影響使用
            if let Some(dir) = n2p_cloud::default_cache_dir() {
                std::thread::spawn(move || {
                    let _ =
                        n2p_cloud::Cache::new(dir).purge_older_than(n2p_pipeline::CACHE_MAX_AGE);
                });
            }
        }
        let preset = app.debug.take_preset();
        DebugHooks::apply_settings(&preset, &mut app.settings);
        #[cfg(feature = "cloud")]
        {
            if let Some(mode) = preset.nb3 {
                app.settings.nb3_mode = mode;
                if app.settings.consent.is_some() {
                    app.settings.nb3_enabled = true;
                } else {
                    app.consent_dialog = true;
                }
            }
            if preset.key_from_env
                && let Ok(key) = std::env::var("GEMINI_API_KEY")
            {
                app.settings.gemini_api_key = key;
            }
        }
        model::add_pdfs(&mut app.pdfs, preset.pdfs);
        if let Some(mode) = preset.mode {
            app.mode = mode;
        }
        if let Some(dir) = preset.out_dir {
            app.out_dir = Some(dir);
        }
        app.overwrite = preset.overwrite;
        app.advanced_open = preset.advanced_open;
        app
    }

    fn refresh_models(&mut self) {
        match n2p_image::models::manifest() {
            Ok(models) => {
                self.models = models;
                self.models_error = None;
            }
            Err(error) => self.models_error = Some(error),
        }
    }

    fn ready(&self, purpose: Purpose) -> bool {
        !self.models.is_empty() && n2p_image::models::ready(&self.models, purpose)
    }

    /// App Store 版沒有預設輸出資料夾：先請使用者選。選了（或不需要選）回傳 `true`。
    fn ensure_out_dir(&mut self) -> bool {
        if cfg!(feature = "appstore") && self.out_dir.is_none() {
            self.out_dir = pick_output_dir();
            if self.out_dir.is_none() {
                self.message = Some((ERROR, "請先選擇輸出資料夾。".into()));
                return false;
            }
        }
        true
    }

    /// 按下「開始轉換」：有頁面要送 NB3 時先顯示費用確認畫面。
    fn request_start(&mut self, ctx: &egui::Context) {
        self.message = None;
        if !self.ensure_out_dir() {
            return;
        }
        #[cfg(feature = "cloud")]
        if self.settings.nb3_enabled && self.mode.variants().contains(&model::Variant::Objects) {
            match self.nb3_confirm_text() {
                Ok(Some(text)) => {
                    self.confirm = Some(text);
                    return;
                }
                // 沒有頁面要送出（例如物件版都已存在）：直接開始
                Ok(None) => {}
                Err(error) => {
                    self.message = Some((ERROR, error));
                    return;
                }
            }
        }
        self.start(ctx);
    }

    /// 費用確認畫面的文字；沒有頁面要送出時回傳 `None`。
    #[cfg(feature = "cloud")]
    fn nb3_confirm_text(&self) -> Result<Option<String>, String> {
        let jobs = model::plan_jobs(
            &self.pdfs,
            self.mode,
            self.out_dir.as_deref(),
            self.overwrite,
        );
        let range = match self.settings.pages.trim() {
            "" => None,
            text => Some(n2p_pipeline::parse_page_range(text).map_err(|e| e.to_string())?),
        };
        let pages = model::nb3_page_total(&jobs, range.as_deref(), &mut |pdf| {
            n2p_pipeline::page_count(pdf)
                .map_err(|error| format!("無法讀取 {} 的頁數：{error}", file_name(pdf)))
        })?;
        if pages == 0 {
            return Ok(None);
        }
        let estimate = model::estimate_nb3(pages, self.settings.nb3_mode);
        Ok(Some(format!(
            "將送出 {pages} 頁到 Google Gemini，預估 US${:.2}–{:.2}、約 {}–{} 分鐘。",
            estimate.usd_low, estimate.usd_high, estimate.minutes_low, estimate.minutes_high
        )))
    }

    fn start(&mut self, ctx: &egui::Context) {
        self.message = None;
        if !self.ensure_out_dir() {
            return;
        }
        let lama_ready = self.ready(Purpose::Erase);
        let planned = model::plan_jobs(
            &self.pdfs,
            self.mode,
            self.out_dir.as_deref(),
            self.overwrite,
        );
        let mut queue = Vec::new();
        self.rows.clear();
        for (index, (job, plan)) in planned.into_iter().enumerate() {
            let (status, nb3) = if plan == Plan::Convert {
                match model::convert_options(job.variant, &self.settings, lama_ready) {
                    Ok(options) => {
                        let nb3 = uses_nb3(&options);
                        queue.push((index, job.clone(), options));
                        (Status::Waiting, nb3)
                    }
                    Err(error) => {
                        self.message = Some((ERROR, error));
                        self.rows.clear();
                        return;
                    }
                }
            } else {
                (Status::Skipped(plan), false)
            };
            self.rows.push(Row { job, status, nb3 });
        }
        if queue.is_empty() {
            self.message = Some((WARN, "沒有需要轉換的檔案。".into()));
            return;
        }
        self.cancel = Arc::new(AtomicBool::new(false));
        self.running = true;
        let ctx = ctx.clone();
        worker::spawn(
            queue,
            self.cancel.clone(),
            self.events_tx.clone(),
            move || ctx.request_repaint(),
        );
    }

    fn drain_events(&mut self) {
        while let Ok(event) = self.events_rx.try_recv() {
            match event {
                Event::Started { index } => {
                    let row = &mut self.rows[index];
                    row.status = Status::Running(model::JobProgress::new(row.nb3));
                }
                Event::Progress { index, progress } => {
                    if let Status::Running(job) = &mut self.rows[index].status {
                        job.apply(progress);
                    }
                }
                Event::Finished { index, result } => {
                    self.rows[index].status = match result {
                        Outcome::Done(report) => Status::Done {
                            text_boxes: report.text_boxes,
                            pictures: report.pictures,
                            nb3_report: self.nb3_report(&report),
                        },
                        Outcome::Failed(error) => Status::Failed(error),
                        Outcome::Cancelled(note) => Status::Cancelled(note),
                    }
                }
                Event::Idle => {
                    self.running = false;
                    let done = self
                        .rows
                        .iter()
                        .filter(|r| matches!(r.status, Status::Done { .. }))
                        .count();
                    let failed = self
                        .rows
                        .iter()
                        .filter(|r| matches!(r.status, Status::Failed(_)))
                        .count();
                    self.message = Some(if failed > 0 {
                        (ERROR, format!("完成 {done} 份，失敗 {failed} 份。"))
                    } else if self.cancel.load(Ordering::Relaxed) {
                        (WARN, format!("已取消。完成 {done} 份。"))
                    } else {
                        (OK, format!("全部完成，共 {done} 份。"))
                    });
                }
                Event::Fetched(result) => {
                    self.fetching = false;
                    self.refresh_models();
                    self.message = Some(match result {
                        Ok(()) => (OK, "模型已下載完成。".into()),
                        Err(error) => (ERROR, format!("模型下載失敗：{error}")),
                    });
                }
            }
        }
    }

    /// 轉換中設定不能改，所以完成時的細度就是這份工作用的細度。
    fn nb3_report(&self, report: &n2p_pipeline::ConvertReport) -> Vec<String> {
        #[cfg(feature = "cloud")]
        if let Some(summary) = &report.nb3 {
            return model::nb3_report_lines(summary, self.settings.nb3_mode);
        }
        let _ = report;
        Vec::new()
    }

    /// 整體進度、目前工作的說明，以及（有 NB3 時）逐頁狀態。
    fn overall_progress(&self) -> Option<(f32, String, Vec<String>)> {
        let active: Vec<&Row> = self
            .rows
            .iter()
            .filter(|r| !matches!(r.status, Status::Skipped(_)))
            .collect();
        if active.is_empty() {
            return None;
        }
        let mut sum = 0.0;
        let mut label = String::new();
        let mut pages = Vec::new();
        for (position, row) in active.iter().enumerate() {
            sum += match &row.status {
                Status::Waiting => 0.0,
                Status::Running(job) => {
                    label = format!(
                        "第 {}/{} 份：{}（{}）— {}",
                        position + 1,
                        active.len(),
                        file_name(&row.job.pdf),
                        row.job.variant.label(),
                        job.stage()
                    );
                    pages = job
                        .board()
                        .map(model::LayersBoard::page_lines)
                        .unwrap_or_default();
                    job.fraction()
                }
                _ => 1.0,
            };
        }
        Some((sum / active.len() as f32, label, pages))
    }
}

impl App {
    /// 同意畫面或費用確認畫面開著。
    fn dialog_open(&self) -> bool {
        #[cfg(feature = "cloud")]
        return self.consent_dialog || self.confirm.is_some();
        #[cfg(not(feature = "cloud"))]
        false
    }

    /// 刪除已儲存的金鑰並清空欄位。
    #[cfg(feature = "cloud")]
    fn delete_key_button(&mut self, ui: &mut egui::Ui) {
        if ui.button("刪除金鑰").clicked() {
            match n2p_cloud::clear_saved_key() {
                Ok(()) => self.settings.gemini_api_key.clear(),
                Err(error) => {
                    self.message = Some((ERROR, format!("刪除金鑰失敗：{error}")));
                }
            }
        }
    }
}

impl eframe::App for App {
    /// 轉換中關閉 App：先取消（終止 curl），等工作執行緒清掉暫存再結束。
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.running {
            self.cancel.store(true, Ordering::Relaxed);
            worker::wait_for_idle(&self.events_rx, std::time::Duration::from_secs(3));
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();

        // 拖放 PDF
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() && !model::accepts_dropped_files(self.running, self.dialog_open()) {
            if !self.running {
                self.message = Some((WARN, "請先關閉對話框再加入檔案。".into()));
            }
        } else if !dropped.is_empty() {
            let count = dropped.len();
            let added = model::add_pdfs(&mut self.pdfs, dropped);
            if added < count {
                self.message = Some((WARN, "只接受尚未加入的 PDF 檔。".into()));
            }
        }
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());

        egui::TopBottomPanel::bottom("actions").show(ctx, |ui| {
            ui.add_space(8.0);
            self.actions(ui, ctx);
            ui.add_space(8.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading("NotebookLM PDF → 可編輯 PowerPoint");
                ui.add_space(6.0);
                self.first_run(ui);
                self.sources(ui, hovering);
                ui.add_space(10.0);
                self.output_options(ui);
                ui.add_space(10.0);
                self.advanced(ui);
                ui.add_space(10.0);
                self.queue(ui);
            });
        });

        #[cfg(feature = "cloud")]
        if self.consent_dialog {
            self.consent_modal(ctx);
        }
        #[cfg(feature = "cloud")]
        if self.confirm.is_some() {
            self.confirm_modal(ctx);
        }

        self.debug.tick(ctx, self.running);
        if self.debug.autofetch_due() && self.missing_models() {
            self.fetch(ctx);
        }
        if !self.fetching && self.debug.autostart_due() {
            self.start(ctx);
        }
        if self.debug.cancel_due(self.running) {
            self.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl App {
    fn missing_models(&self) -> bool {
        self.models.iter().any(|m| m.state() != ModelState::Ready)
    }

    fn fetch(&mut self, ctx: &egui::Context) {
        self.fetching = true;
        self.message = None;
        let ctx = ctx.clone();
        worker::fetch_models(self.events_tx.clone(), move || ctx.request_repaint());
    }

    /// 缺模型時放在最上方：第一次使用的人一定看得到。
    fn first_run(&mut self, ui: &mut egui::Ui) {
        if !self.fetching && !self.missing_models() {
            return;
        }
        let (done, total) = n2p_image::models::download_progress(&self.models);
        let mb = |bytes: u64| bytes as f64 / 1_000_000.0;
        section(ui, "首次使用：下載模型", |ui| {
            if self.fetching {
                ui.add(
                    egui::ProgressBar::new(done as f32 / total.max(1) as f32).text(format!(
                        "下載中… {:.0} / {:.0} MB",
                        mb(done),
                        mb(total)
                    )),
                );
                // curl 在背景寫檔，定時重畫以更新進度
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(500));
            } else {
                ui.label(format!(
                    "去字與物件切出需要 AI 模型，只需下載一次（還差約 {:.0} MB）。",
                    mb(total - done)
                ));
                if ui
                    .add_enabled(!self.running, egui::Button::new("下載模型"))
                    .clicked()
                {
                    self.fetch(ui.ctx());
                }
                note(
                    ui,
                    "不下載也能轉換：標準版只擦文字筆畫，品質較差；物件版只處理平坦底色的頁面。",
                );
            }
        });
        ui.add_space(10.0);
    }

    fn sources(&mut self, ui: &mut egui::Ui, hovering: bool) {
        section(ui, "1. 來源 PDF", |ui| {
            if self.pdfs.is_empty() {
                let text = if hovering {
                    "放開以加入"
                } else {
                    "把 PDF 拖進視窗，或按「加入 PDF…」"
                };
                ui.label(RichText::new(text).weak());
            }
            let mut remove = None;
            for (index, pdf) in self.pdfs.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!self.running, egui::Button::new("移除").small())
                        .clicked()
                    {
                        remove = Some(index);
                    }
                    ui.label(file_name(pdf))
                        .on_hover_text(pdf.display().to_string());
                });
            }
            if let Some(index) = remove {
                self.pdfs.remove(index);
            }
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!self.running, |ui| {
                    if ui.button("加入 PDF…").clicked() {
                        if let Some(files) = rfd::FileDialog::new()
                            .add_filter("PDF", &["pdf", "PDF"])
                            .pick_files()
                        {
                            model::add_pdfs(&mut self.pdfs, files);
                        }
                    }
                    if !self.pdfs.is_empty() && ui.button("全部清除").clicked() {
                        self.pdfs.clear();
                        self.rows.clear();
                    }
                });
            });
        });
    }

    fn output_options(&mut self, ui: &mut egui::Ui) {
        let sam_ready = self.ready(Purpose::Objects);
        section(ui, "2. 輸出版本", |ui| {
            ui.add_enabled_ui(!self.running, |ui| {
                ui.radio_value(&mut self.mode, OutputMode::Standard, "標準版（建議）");
                note(
                    ui,
                    "文字變成可編輯的文字框，圖片留在背景。檔名結尾「_可編輯」。",
                );
                ui.radio_value(&mut self.mode, OutputMode::Objects, "物件版（實驗性）");
                note(
                    ui,
                    "另把圖示、插圖切成可移動的圖片。移走物件後，原位是補出來的背景，可能有暗塊。\
                     檔名結尾「_可編輯_物件」。",
                );
                ui.radio_value(&mut self.mode, OutputMode::Both, "兩種都產生");
            });
            if self.mode.needs_sam() && !sam_ready {
                ui.label(
                    RichText::new(
                        "物件版需要 SAM 模型。目前缺少，只有平坦底色的頁面能切出物件。請先下載模型。",
                    )
                    .color(WARN),
                );
            }
        });

        section(ui, "3. 輸出位置", |ui| {
            ui.add_enabled_ui(!self.running, |ui| {
                if cfg!(feature = "appstore") {
                    self.sandboxed_output_dir(ui);
                } else {
                    self.output_dir(ui);
                }
                ui.checkbox(&mut self.overwrite, "覆寫已存在的檔案");
                note(ui, "PowerPoint 正開著的檔案一律不覆寫。");
            });
        });
    }

    /// App Store 版：沙盒只能寫入使用者在面板裡選的資料夾。
    fn sandboxed_output_dir(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("存到");
            let (shown, full, button) = match &self.out_dir {
                Some(dir) => (display_name(dir), dir.display().to_string(), "更改…"),
                None => (
                    "（尚未選擇，開始轉換時會詢問）".to_owned(),
                    String::new(),
                    "選擇…",
                ),
            };
            let label = ui.add(egui::Label::new(shown).truncate());
            if !full.is_empty() {
                label.on_hover_text(full);
            }
            if ui.button(button).clicked() {
                if let Some(dir) = pick_output_dir() {
                    self.out_dir = Some(dir);
                }
            }
        });
    }

    /// 一般版：預設與 PDF 同資料夾，也可指定資料夾。
    fn output_dir(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let mut custom = self.out_dir.is_some();
            ui.radio_value(&mut custom, false, "與 PDF 相同的資料夾");
            ui.radio_value(&mut custom, true, "指定資料夾");
            if custom && self.out_dir.is_none() {
                self.out_dir = rfd::FileDialog::new().pick_folder();
            } else if !custom {
                self.out_dir = None;
            }
        });
        if let Some(shown) = self.out_dir.as_ref().map(|d| d.display().to_string()) {
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(RichText::new(shown).monospace()).truncate());
                if ui.button("更改…").clicked() {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        self.out_dir = Some(dir);
                    }
                }
            });
        }
    }

    /// 進階設定裡的雲端模式區塊。
    #[cfg(feature = "cloud")]
    fn cloud_section(&mut self, ui: &mut egui::Ui) {
        use n2p_cloud::LayersMode;
        ui.add_space(6.0);
        ui.label(RichText::new("雲端模式（選配，自備 Google Gemini API Key）").strong());
        let mut checked = self.settings.nb3_enabled;
        if ui
            .checkbox(&mut checked, "用 Nano Banana 3 拆解圖層")
            .changed()
        {
            if !checked {
                // 取消勾選即撤回同意；下次勾選重新詢問
                self.settings.nb3_enabled = false;
                self.settings.consent = None;
                if let Some(record) = n2p_cloud::ConsentRecord::default_location()
                    && let Err(error) = record.revoke()
                {
                    self.message = Some((ERROR, format!("無法刪除同意紀錄：{error}")));
                }
            } else if self.settings.consent.is_some() {
                self.settings.nb3_enabled = true;
            } else {
                // 維持未勾選，先讓使用者讀資料傳送說明
                self.consent_dialog = true;
            }
        }
        ui.indent("nb3-options", |ui| {
            if self.settings.nb3_enabled {
                ui.horizontal(|ui| {
                    ui.label("API Key");
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.settings.gemini_api_key)
                            .password(true)
                            .hint_text("貼上 Google AI Studio 的 API Key")
                            .desired_width(240.0),
                    );
                    if response.lost_focus()
                        && model::key_looks_valid(&self.settings.gemini_api_key)
                        && let Err(error) = n2p_cloud::save_key(&self.settings.gemini_api_key)
                    {
                        self.message = Some((ERROR, format!("儲存金鑰失敗：{error}")));
                    }
                    self.delete_key_button(ui);
                });
                ui.horizontal(|ui| {
                    ui.label("拆解細度");
                    ui.radio_value(
                        &mut self.settings.nb3_mode,
                        LayersMode::Standard,
                        "標準（約 US$0.5／頁）",
                    );
                    ui.radio_value(
                        &mut self.settings.nb3_mode,
                        LayersMode::Fine,
                        "精細（約 US$0.6–1.0／頁）",
                    );
                });
                if self.mode == OutputMode::Standard {
                    ui.label(
                        RichText::new("雲端模式只套用在物件版；目前的輸出版本不會送出任何頁面。")
                            .color(WARN),
                    );
                }
            }
            // 撤回同意後（或舊版搬來的金鑰）仍可刪除金鑰，不必重新同意
            if !self.settings.nb3_enabled && self.settings.offers_key_deletion() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("已儲存 Gemini API Key").weak());
                    self.delete_key_button(ui);
                });
            }
            ui.label(
                RichText::new("⚠ 需要已開通計費的 Google 帳號；費用由你的帳號支付。")
                    .weak()
                    .size(12.0),
            );
            // 轉換中整個區塊停用：清除會刪掉進行中的暫存
            if ui.button("清除雲端快取").clicked() {
                let purged = n2p_cloud::default_cache_dir()
                    .ok_or_else(|| "找不到雲端快取資料夾。".to_owned())
                    .and_then(|dir| {
                        n2p_cloud::Cache::new(dir)
                            .purge_older_than(std::time::Duration::ZERO)
                            .map_err(|e| e.to_string())
                    });
                self.message = Some(match purged {
                    Ok(count) => (OK, format!("已清除 {count} 個雲端快取項目。")),
                    Err(error) => (ERROR, format!("清除雲端快取失敗：{error}")),
                });
            }
        });
    }

    /// 轉換前的費用確認：再按一次「開始轉換」才送出。
    #[cfg(feature = "cloud")]
    fn confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(text) = self.confirm.clone() else {
            return;
        };
        let modal = egui::Modal::new(egui::Id::new("nb3-confirm")).show(ctx, |ui| {
            ui.set_max_width(480.0);
            ui.label(RichText::new(text).strong());
            ui.label("已快取的頁面不另計費；逾時重試可能產生額外費用。");
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let start = ui.button(RichText::new("開始轉換").strong()).clicked();
                let back = ui.button("返回").clicked();
                (start, back)
            })
            .inner
        });
        let (start, back) = modal.inner;
        if start {
            self.confirm = None;
            self.start(ctx);
        } else if back || modal.should_close() {
            self.confirm = None;
        }
    }

    /// 雲端模式的同意畫面：按「同意並啟用」才寫入同意紀錄並勾選。
    #[cfg(feature = "cloud")]
    fn consent_modal(&mut self, ctx: &egui::Context) {
        let modal = egui::Modal::new(egui::Id::new("nb3-consent")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            ui.heading("雲端模式：資料傳送說明");
            ui.add_space(6.0);
            ui.label("啟用前請確認以下內容：");
            ui.add_space(4.0);
            for line in CONSENT_LINES {
                ui.label(format!("• {line}"));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let agree = ui.button(RichText::new("同意並啟用").strong()).clicked();
                let cancel = ui.button("取消").clicked();
                (agree, cancel)
            })
            .inner
        });
        let (agree, cancel) = modal.inner;
        if agree {
            let granted = n2p_cloud::ConsentRecord::default_location()
                .ok_or_else(|| "找不到設定資料夾".to_owned())
                .and_then(|record| record.grant().map_err(|e| e.to_string()));
            match granted {
                Ok(consent) => {
                    self.settings.consent = Some(consent);
                    self.settings.nb3_enabled = true;
                }
                Err(error) => self.message = Some((ERROR, format!("無法記錄同意：{error}"))),
            }
            self.consent_dialog = false;
        } else if cancel || modal.should_close() {
            self.consent_dialog = false;
        }
    }

    fn advanced(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("進階設定")
            .default_open(self.advanced_open)
            .show(ui, |ui| {
                ui.add_enabled_ui(!self.running, |ui| {
                    ui.checkbox(
                        &mut self.settings.high_res_background,
                        "高解析度背景（較清晰，檔案較大）",
                    );
                    ui.checkbox(&mut self.settings.widescreen, "把頁面補成 16:9");
                    ui.horizontal(|ui| {
                        ui.label("頁碼範圍");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.settings.pages)
                                .hint_text("全部（例：1-3,5）")
                                .desired_width(160.0),
                        );
                    });
                });
                #[cfg(feature = "cloud")]
                ui.add_enabled_ui(!self.running, |ui| self.cloud_section(ui));
                ui.add_space(6.0);
                ui.label(RichText::new("模型").strong());
                if let Some(error) = &self.models_error {
                    ui.label(RichText::new(error).color(ERROR));
                }
                for model in &self.models {
                    let (color, text) = match model.state() {
                        ModelState::Ready => (OK, "已就緒".to_owned()),
                        ModelState::Missing => (WARN, "未下載".to_owned()),
                        ModelState::Partial { size } => (
                            WARN,
                            format!("不完整（{size} / {} 位元組）", model.expected_size),
                        ),
                    };
                    ui.horizontal(|ui| {
                        ui.label(model.name);
                        ui.label(RichText::new(text).color(color));
                    });
                    // 只在模型已下載時才有意義：沒下載就談不上 GPU 版
                    if model.state() == ModelState::Ready {
                        match model.gpu_converted() {
                            Some(true) => note(ui, "GPU 版已就緒（去字在 GPU 上跑）"),
                            Some(false) => {
                                note(ui, "GPU 版尚未產生（第一次轉換時自動產生，約 1 秒）")
                            }
                            None => {}
                        }
                    }
                }
                let all_ready = self.ready(Purpose::Erase) && self.ready(Purpose::Objects);
                if !all_ready {
                    ui.horizontal(|ui| {
                        let button = ui.add_enabled(
                            !self.fetching && !self.running,
                            egui::Button::new("下載缺少的模型"),
                        );
                        if self.fetching {
                            ui.spinner();
                            ui.label("下載中…");
                        }
                        if button.clicked() {
                            self.fetch(ui.ctx());
                        }
                    });
                }
                note(
                    ui,
                    "沒有 LaMa 時只擦文字筆畫；沒有 SAM 時物件版只處理平坦底色的頁面。",
                );
            });
    }

    fn queue(&mut self, ui: &mut egui::Ui) {
        if self.rows.is_empty() {
            return;
        }
        section(ui, "處理結果", |ui| {
            for (index, row) in self.rows.iter().enumerate() {
                ui.horizontal(|ui| {
                    let name =
                        format!("{}（{}）", file_name(&row.job.pdf), row.job.variant.label());
                    match &row.status {
                        Status::Waiting => {
                            ui.label(RichText::new("等待").weak());
                            ui.label(name);
                        }
                        Status::Running(job) => {
                            ui.spinner();
                            ui.label(name);
                            ui.label(
                                RichText::new(format!(
                                    "{}（{:.0}%）",
                                    job.stage(),
                                    job.fraction() * 100.0
                                ))
                                .weak(),
                            );
                        }
                        Status::Done {
                            text_boxes,
                            pictures,
                            ..
                        } => {
                            ui.label(RichText::new("完成").color(OK));
                            ui.label(name);
                            let detail = if row.job.variant == model::Variant::Objects {
                                format!("文字框 {text_boxes}、物件 {pictures}")
                            } else {
                                format!("文字框 {text_boxes}")
                            };
                            ui.label(RichText::new(detail).weak());
                            if ui.small_button("開啟").clicked() {
                                open_file(&row.job.out);
                            }
                            let reveal_label = if cfg!(target_os = "windows") {
                                "在檔案總管顯示"
                            } else {
                                "在 Finder 顯示"
                            };
                            if ui.small_button(reveal_label).clicked() {
                                reveal_in_finder(&row.job.out);
                            }
                        }
                        Status::Skipped(plan) => {
                            ui.label(RichText::new("跳過").color(WARN));
                            ui.label(name);
                            ui.label(RichText::new(plan.describe()).weak());
                        }
                        Status::Failed(error) => {
                            ui.label(RichText::new("失敗").color(ERROR));
                            ui.label(name);
                            ui.label(RichText::new(error).color(ERROR));
                        }
                        Status::Cancelled(note) => {
                            ui.label(RichText::new("已取消").color(WARN));
                            ui.label(name);
                            if let Some(note) = note {
                                ui.label(RichText::new(note).weak());
                            }
                        }
                    }
                });
                if let Status::Done { nb3_report, .. } = &row.status
                    && !nb3_report.is_empty()
                {
                    ui.indent(("nb3-report", index), |ui| {
                        egui::CollapsingHeader::new("雲端拆圖層報告")
                            .id_salt(("nb3-report", index))
                            .show(ui, |ui| {
                                for line in nb3_report {
                                    ui.label(RichText::new(line).size(12.0));
                                }
                            });
                    });
                }
            }
        });
    }

    fn actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.running {
            if let Some((fraction, label, pages)) = self.overall_progress() {
                let bar = ui.add(egui::ProgressBar::new(fraction).show_percentage());
                if !pages.is_empty() {
                    bar.on_hover_ui(|ui| {
                        for line in &pages {
                            ui.label(line);
                        }
                    });
                }
                ui.label(label);
            }
            if self.rows.iter().any(|row| row.nb3) {
                ui.label(
                    RichText::new("轉換中請勿闔上螢幕：闔上會讓電腦睡眠，中斷雲端處理。")
                        .color(WARN),
                );
            }
        } else if let Some((color, text)) = &self.message {
            ui.label(RichText::new(text).color(*color));
        }
        ui.horizontal(|ui| {
            if self.running {
                let cancelling = self.cancel.load(Ordering::Relaxed);
                let text = if cancelling { "取消中…" } else { "取消" };
                if ui
                    .add_enabled(!cancelling, egui::Button::new(text))
                    .clicked()
                {
                    self.cancel.store(true, Ordering::Relaxed);
                }
            } else {
                let count = self.pdfs.len() * self.mode.variants().len();
                let label = format!("開始轉換（{count} 份）");
                // 雲端模式只套用在物件版：只有要產生物件版時才擋
                let blocker = self
                    .mode
                    .variants()
                    .contains(&model::Variant::Objects)
                    .then(|| self.settings.cloud_blocker())
                    .flatten();
                if ui
                    .add_enabled(
                        count > 0 && !self.fetching && blocker.is_none(),
                        egui::Button::new(RichText::new(label).strong()),
                    )
                    .clicked()
                {
                    self.request_start(ctx);
                }
                if let Some(reason) = blocker {
                    ui.label(RichText::new(reason).color(WARN));
                }
            }
            ui.label(
                RichText::new("11 頁的簡報：標準版約 0.5–1 分鐘，物件版約 1–1.5 分鐘。").weak(),
            );
        });
    }
}

/// 這份工作會不會送頁面到 NB3。
#[cfg(feature = "cloud")]
fn uses_nb3(options: &n2p_pipeline::ConvertOptions) -> bool {
    options.cloud_layers.is_some()
}

#[cfg(not(feature = "cloud"))]
fn uses_nb3(_: &n2p_pipeline::ConvertOptions) -> bool {
    false
}

fn section(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style())
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).strong().size(15.0));
            ui.add_space(4.0);
            body(ui);
        });
}

fn note(ui: &mut egui::Ui, text: &str) {
    ui.indent(text, |ui| {
        ui.label(RichText::new(text).weak().size(12.0));
    });
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// 用 macOS 的 `open` 開檔或在 Finder 顯示。
// 走 NSWorkspace 而不是啟動 `open` 子程序：App Sandbox 下子程序繼承沙盒，行為不可靠。
fn pick_output_dir() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("選擇輸出資料夾")
        .pick_folder()
}

/// 檔案總管／Finder 顯示的資料夾名稱（例如「下載項目」），不露出含使用者名稱的完整路徑。
#[cfg(target_os = "macos")]
fn display_name(path: &std::path::Path) -> String {
    let path = NSString::from_str(&path.to_string_lossy());
    NSFileManager::defaultManager()
        .displayNameAtPath(&path)
        .to_string()
}

#[cfg(not(target_os = "macos"))]
fn display_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(target_os = "macos")]
fn open_file(path: &std::path::Path) {
    if let Some(url) = NSURL::from_file_path(path) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

#[cfg(target_os = "windows")]
fn open_file(path: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::process::Command::new("rundll32.exe")
        .arg("url.dll,FileProtocolHandler")
        .arg(path)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn open_file(path: &std::path::Path) {
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

#[cfg(target_os = "macos")]
fn reveal_in_finder(path: &std::path::Path) {
    if let Some(url) = NSURL::from_file_path(path) {
        NSWorkspace::sharedWorkspace()
            .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
    }
}

#[cfg(target_os = "windows")]
fn reveal_in_finder(path: &std::path::Path) {
    let mut arg = std::ffi::OsString::from("/select,");
    arg.push(path.as_os_str());
    let _ = std::process::Command::new("explorer.exe").arg(arg).spawn();
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn reveal_in_finder(path: &std::path::Path) {
    if let Some(parent) = path.parent() {
        let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
    }
}

/// egui 內建字型沒有中文。依序找系統內建的中文字型，找到第一個就用。
fn install_cjk_font(ctx: &egui::Context) {
    let candidates: Vec<PathBuf> = if cfg!(target_os = "macos") {
        vec![
            PathBuf::from("/System/Library/Fonts/Hiragino Sans GB.ttc"),
            PathBuf::from("/System/Library/Fonts/STHeiti Medium.ttc"),
            PathBuf::from("/System/Library/Fonts/Supplemental/Arial Unicode.ttf"),
        ]
    } else if cfg!(target_os = "windows") {
        let sys_fonts = std::env::var_os("SystemRoot")
            .filter(|v| !v.is_empty())
            .map(|r| PathBuf::from(r).join("Fonts"))
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows\Fonts"));
        let mut list = Vec::new();
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            let user_fonts = PathBuf::from(local)
                .join("Microsoft")
                .join("Windows")
                .join("Fonts");
            list.push(user_fonts.join("NotoSansTC-Regular.ttf"));
            list.push(user_fonts.join("NotoSansTC-VariableFont_wght.ttf"));
        }
        list.push(sys_fonts.join("NotoSansTC-Regular.ttf"));
        list.push(sys_fonts.join("msjh.ttc"));
        list.push(sys_fonts.join("msyh.ttc"));
        list.push(sys_fonts.join("yugothm.ttc"));
        list.push(sys_fonts.join("arialuni.ttf"));
        list
    } else {
        vec![
            PathBuf::from("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"),
            PathBuf::from("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc"),
        ]
    };
    let Some(data) = candidates.iter().find_map(|p| std::fs::read(p).ok()) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert("cjk".into(), Arc::new(egui::FontData::from_owned(data)));
    // 放在第一順位：中英文都用同一個字型，基線才會對齊。
    // 等寬字型只當備援（路徑多半是英數字）。
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "cjk".into());
    fonts
        .families
        .entry(egui::FontFamily::Monospace)
        .or_default()
        .push("cjk".into());
    ctx.set_fonts(fonts);
}

#[cfg(all(test, feature = "cloud"))]
mod tests {
    use super::*;

    /// 同意畫面與隱私權政策（中英文）對快取保留的說法一致：過期項目在下次開啟 App 時刪除。
    #[test]
    fn consent_and_privacy_policy_agree_on_cache_retention() {
        let phrase = "超過 7 天的項目會在下次開啟 App 時自動刪除";
        let privacy = include_str!("../../../../PRIVACY.md");
        assert!(CONSENT_LINES.iter().any(|l| l.contains(phrase)));
        assert!(privacy.contains(phrase));
        assert!(privacy.contains("deleted automatically the next time you open the app"));
        // 舊說法（App 不開就不會刪，「最多」不成立）
        assert!(!CONSENT_LINES.iter().any(|l| l.contains("最多 7 天")));
        assert!(!privacy.contains("最多 7 天") && !privacy.contains("at most 7 days"));
    }
}
