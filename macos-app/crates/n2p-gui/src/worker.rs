//! 背景執行緒：依序執行工作，把進度送回介面。
//!
//! 一次只跑一個工作 —— LaMa 與 SAM 都很吃記憶體，平行執行只會互搶。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};

use n2p_pipeline::{ConvertOptions, ConvertReport, Progress};

use crate::model::{Job, partial_path};

/// 背景執行緒送回介面的事件。`index` 是工作在佇列中的位置。
#[derive(Debug)]
pub enum Event {
    Started {
        index: usize,
    },
    Progress {
        index: usize,
        progress: Progress,
    },
    Finished {
        index: usize,
        result: Outcome,
    },
    /// 所有工作結束（含取消）。
    Idle,
    /// 模型下載結果。
    Fetched(Result<(), String>),
}

#[derive(Debug)]
pub enum Outcome {
    Done(ConvertReport),
    Failed(String),
    /// 取消；取消前已有 NB3 花費時附上說明。
    Cancelled(Option<String>),
}

/// 依序執行 `jobs`。每送出一個事件就呼叫 `wake`，讓介面立即重畫。
pub fn spawn(
    jobs: Vec<(usize, Job, ConvertOptions)>,
    cancel: Arc<AtomicBool>,
    events: Sender<Event>,
    wake: impl Fn() + Send + 'static,
) {
    std::thread::spawn(move || {
        let send = |event: Event| {
            let _ = events.send(event);
            wake();
        };
        let _activity = crate::activity::Activity::begin("正在轉換 PDF");
        for (index, job, options) in jobs {
            if cancel.load(Ordering::Relaxed) {
                send(Event::Finished {
                    index,
                    result: Outcome::Cancelled(None),
                });
                continue;
            }
            send(Event::Started { index });
            let result = run(&job, &options, &cancel, &mut |progress| {
                send(Event::Progress { index, progress })
            });
            // 模型與推論暫存會佔住數 GB，閒置時不該留著
            n2p_pipeline::release_models();
            send(Event::Finished { index, result });
        }
        send(Event::Idle);
    });
}

/// 等工作執行緒回報 [`Event::Idle`]（關閉 App 前用）；逾時回傳 `false`。
pub fn wait_for_idle(events: &Receiver<Event>, timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match events.recv_timeout(left) {
            Ok(Event::Idle) => return true,
            Ok(_) => continue,
            Err(_) => return false,
        }
    }
}

/// 心跳只用來回報是否取消，不轉送給介面。
fn forwarded(progress: Progress) -> bool {
    progress != Progress::Heartbeat
}

fn run(
    job: &Job,
    options: &ConvertOptions,
    cancel: &AtomicBool,
    report_progress: &mut dyn FnMut(Progress),
) -> Outcome {
    // 先寫到暫存檔，成功才改名：失敗或取消都不會毀掉既有的輸出檔
    let partial = partial_path(&job.out);
    let result =
        n2p_pipeline::convert_with_progress(&job.pdf, &partial, options, &mut |progress| {
            if forwarded(progress) {
                report_progress(progress);
            }
            !cancel.load(Ordering::Relaxed)
        });
    match result {
        Ok(report) => match std::fs::rename(&partial, &job.out) {
            Ok(()) => Outcome::Done(report),
            Err(error) => {
                let _ = std::fs::remove_file(&partial);
                Outcome::Failed(format!("無法寫入 {}：{error}", job.out.display()))
            }
        },
        Err(error) if error.is_cancelled() => {
            let _ = std::fs::remove_file(&partial);
            Outcome::Cancelled(error.spend_note().map(str::to_owned))
        }
        Err(error) => {
            let _ = std::fs::remove_file(&partial);
            Outcome::Failed(error.to_string())
        }
    }
}

/// 在背景下載所有缺少的模型。
pub fn fetch_models(events: Sender<Event>, wake: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        let _activity = crate::activity::Activity::begin("正在下載模型");
        let result = n2p_image::models::manifest().and_then(|models| {
            models.iter().try_for_each(|model| {
                model
                    .fetch(false)
                    .map_err(|e| format!("{}：{e}", model.name))
            })?;
            // 轉換失敗不算下載失敗：第一次載入時會再試，不行就用 CPU
            let _ = n2p_image::models::prepare_gpu(&models);
            Ok(())
        });
        let _ = events.send(Event::Fetched(result));
        wake();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 關閉 App 時：等到工作執行緒回報閒置（清掉暫存、終止 curl）才結束。
    #[test]
    fn waiting_for_idle_returns_once_the_worker_reports_it() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let _ = tx.send(Event::Progress {
                index: 0,
                progress: Progress::Layout,
            });
            let _ = tx.send(Event::Idle);
        });
        assert!(wait_for_idle(&rx, std::time::Duration::from_secs(5)));
    }

    #[test]
    fn waiting_for_idle_gives_up_after_the_timeout() {
        let (_tx, rx) = std::sync::mpsc::channel::<Event>();
        let started = std::time::Instant::now();
        assert!(!wait_for_idle(&rx, std::time::Duration::from_millis(200)));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn heartbeats_are_not_forwarded() {
        assert!(!forwarded(Progress::Heartbeat));
        assert!(forwarded(Progress::Layout));
        assert!(forwarded(Progress::Build { page: 0, total: 1 }));
    }
}
