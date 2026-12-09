//! NB3 場景暫存：各頁 SVG 先寫進私有暫存資料夾，組頁時才逐頁載入，記憶體只留一頁的場景。

use std::fs;
use std::path::PathBuf;

/// 私有暫存資料夾（Unix 0o700），被丟棄時整個刪除。轉換失敗或取消也靠 `Drop` 清除；
/// App 被強制結束而殘留的資料夾，由快取的過期清理刪除。
#[cfg(feature = "cloud")]
pub(crate) struct SpillDir {
    path: PathBuf,
}

#[cfg(feature = "cloud")]
impl SpillDir {
    /// 在 `base` 下建立 `n2p-nb3-{pid}-{nanos}-{seq}`；`base` 不存在時先建立。
    /// `seq` 是行程內遞增的序號：同一微秒建立的資料夾也不會撞名。
    pub(crate) fn create_in(base: &std::path::Path) -> std::io::Result<Self> {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        fs::create_dir_all(base)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = base.join(format!("n2p-nb3-{}-{nanos}-{seq}", std::process::id()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&path)?;
        }
        #[cfg(not(unix))]
        fs::DirBuilder::new().create(&path)?;
        Ok(Self { path })
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// 寫入 `p{index}.svg`（Unix 0o600）。
    pub(crate) fn write(&self, index: usize, svg: &str) -> std::io::Result<SvgFile> {
        use std::io::Write;
        let path = self.path.join(format!("p{index}.svg"));
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&path)?.write_all(svg.as_bytes())?;
        Ok(SvgFile { path })
    }
}

#[cfg(feature = "cloud")]
impl Drop for SpillDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// 一頁 NB3 SVG 檔；組到這一頁時才讀檔解析。
#[derive(Debug, Clone)]
pub(crate) struct SvgFile {
    path: PathBuf,
}

impl SvgFile {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path }
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl n2p_build::SceneSource for SvgFile {
    fn load(&self) -> std::result::Result<n2p_svgscene::Scene, String> {
        let text = fs::read_to_string(&self.path).map_err(|e| format!("read: {e}"))?;
        crate::parse_scene(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同一時間建立的暫存資料夾不能撞名（平行轉換、平行測試）。
    #[cfg(feature = "cloud")]
    #[test]
    fn spill_dirs_created_together_do_not_collide() {
        let base = std::env::temp_dir().join(format!("n2p-spill-burst-{}", std::process::id()));
        let barrier = std::sync::Barrier::new(8);
        let created: Vec<std::io::Result<SpillDir>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        (0..25)
                            .map(|_| SpillDir::create_in(&base))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap())
                .collect()
        });
        let failed: Vec<String> = created
            .iter()
            .filter_map(|r| r.as_ref().err().map(|e| e.to_string()))
            .collect();
        assert!(
            failed.is_empty(),
            "{} 個撞名：{:?}",
            failed.len(),
            failed.first()
        );
        drop(created);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(all(unix, feature = "cloud"))]
    #[test]
    fn spill_dir_is_private_and_removed_on_drop() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("n2p-spill-test-{}", std::process::id()));
        let spill = SpillDir::create_in(&base).unwrap();
        let folder = spill.path().to_path_buf();
        let file = spill.write(0, "<svg/>").unwrap();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(mode(file.path()), 0o600);
        drop(spill);
        assert!(!folder.exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
