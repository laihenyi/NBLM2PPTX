//! 字型可用性偵測。
//!
//! ## 為什麼需要
//!
//! 把 `<a:ea>` 寫成一個沒安裝的字型，PowerPoint 會**靜默**落到主題字型 ——
//! 不會報錯，只是渲染結果與預期不同。實測本機沒有 `Microsoft JhengHei`，
//! 所以寫死這個名字等於沒設定。
//!
//! ## 為什麼是 Noto Sans TC
//!
//! NotebookLM（現在的 Gemini Notebook）產出的簡報是**圖片**，字型被畫進像素裡，
//! 沒有可讀的字型屬性。但它的文字外觀與 Google 自家字型一致，社群在處理繁中
//! 簡報時的共識也是 Noto Sans TC／思源黑體。且 Noto Sans CJK TC 同時包含完整
//! 拉丁字形，整份簡報可以只用這一個字型。
//!
//! ## 偵測方式
//!
//! macOS 的 `system_profiler SPFontsDataType` 要 8 秒，不能每次轉換都跑。
//! 這裡改掃標準字型目錄的檔名 —— 對這幾個候選字型而言檔名是穩定的，
//! 成本是一次 `read_dir`。

use std::path::{Path, PathBuf};

/// 候選字型，依偏好排序：(家族名稱, 檔名比對用的關鍵字)。
///
/// 偏好順序的理由：Noto Sans TC 最接近 NotebookLM 的實際外觀；其次是同樣設計的
/// 思源黑體；再來才是各系統的預設黑體。
pub const CANDIDATES: &[(&str, &[&str])] = &[
    (
        "Noto Sans TC",
        &[
            "notosanscjktc",
            "notosanstc",
            "notosanscjk-tc",
            "notosanshantc",
        ],
    ),
    (
        "Source Han Sans TC",
        &["sourcehansanstc", "sourcehansanstr", "sourcehansans-tw"],
    ),
    ("PingFang TC", &["pingfang"]),
    ("Microsoft JhengHei", &["jhenghei", "msjh"]),
    ("Heiti TC", &["stheiti", "heiti"]),
    ("LiHei Pro", &["lihei"]),
    ("Microsoft YaHei", &["msyh", "yahei"]),
    ("Yu Gothic", &["yugoth"]),
];

/// 標準字型目錄（依平台慣例）。
fn font_dirs() -> Vec<PathBuf> {
    if cfg!(target_os = "windows") {
        let mut dirs = Vec::new();
        let sys_fonts = std::env::var_os("SystemRoot")
            .filter(|v| !v.is_empty())
            .map(|root| PathBuf::from(root).join("Fonts"))
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows\Fonts"));
        dirs.push(sys_fonts);
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            dirs.push(
                PathBuf::from(local)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Fonts"),
            );
        }
        return dirs;
    }
    let mut dirs = vec![
        PathBuf::from("/System/Library/Fonts"),
        PathBuf::from("/System/Library/Fonts/Supplemental"),
        PathBuf::from("/Library/Fonts"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(Path::new(&home).join("Library/Fonts"));
    }
    dirs
}

/// 掃描字型目錄，回傳所有檔名（小寫）。
pub fn installed_files() -> Vec<String> {
    let mut names = Vec::new();
    for dir in font_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                names.push(name.to_ascii_lowercase());
            }
        }
    }
    names
}

/// 從檔名清單挑出第一個可用的候選字型。
///
/// 抽成純函式以便測試（不需要真的安裝字型）。
pub fn pick_from(files: &[String]) -> Option<&'static str> {
    for (family, tokens) in CANDIDATES {
        let found = files.iter().any(|file| {
            tokens
                .iter()
                .any(|token| file.replace([' ', '_'], "").contains(token))
        });
        if found {
            return Some(family);
        }
    }
    None
}

/// 字型家族是否已安裝（以檔名判斷）。
///
/// 候選字型用 [`CANDIDATES`] 的關鍵字；其他家族比對「只留英數字後」的檔名開頭，
/// 例如 `Inter` 對到 `Inter-Regular.ttf`。非 ASCII 的家族名稱一律視為未安裝。
pub fn family_installed(files: &[String], family: &str) -> bool {
    let key: String = family
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    if key.is_empty() {
        return false;
    }
    let tokens = CANDIDATES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(family))
        .map_or(&[][..], |(_, tokens)| *tokens);
    files.iter().any(|file| {
        let compact: String = file.chars().filter(char::is_ascii_alphanumeric).collect();
        compact.starts_with(&key)
            || tokens
                .iter()
                .any(|token| file.replace([' ', '_'], "").contains(token))
    })
}

/// 挑選目前系統可用的東亞字型。
pub fn pick_east_asian() -> Option<&'static str> {
    pick_from(&installed_files())
}

/// 回傳每個候選字型的可用狀態，供 `n2p fonts` 顯示。
pub fn availability() -> Vec<(&'static str, bool)> {
    let files = installed_files();
    CANDIDATES
        .iter()
        .map(|(family, tokens)| {
            let found = files.iter().any(|file| {
                tokens
                    .iter()
                    .any(|token| file.replace([' ', '_'], "").contains(token))
            });
            (*family, found)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_ascii_lowercase()).collect()
    }

    #[test]
    fn picks_noto_first() {
        let installed = files(&["Helvetica.ttc", "NotoSansCJKtc-Regular.otf", "PingFang.ttc"]);
        assert_eq!(pick_from(&installed), Some("Noto Sans TC"));
    }

    #[test]
    fn falls_back_in_priority_order() {
        assert_eq!(pick_from(&files(&["PingFang.ttc"])), Some("PingFang TC"));
        assert_eq!(pick_from(&files(&["STHeiti Light.ttc"])), Some("Heiti TC"));
        assert_eq!(
            pick_from(&files(&["SourceHanSansTC-Regular.otf"])),
            Some("Source Han Sans TC")
        );
    }

    #[test]
    fn returns_none_when_nothing_matches() {
        assert_eq!(pick_from(&files(&["Helvetica.ttc", "Arial.ttf"])), None);
        assert_eq!(pick_from(&[]), None);
    }

    #[test]
    fn handles_spaces_and_underscores_in_filenames() {
        assert_eq!(
            pick_from(&files(&["Noto Sans TC Regular.otf"])),
            Some("Noto Sans TC")
        );
        assert_eq!(
            pick_from(&files(&["NotoSans_TC.otf"])),
            Some("Noto Sans TC")
        );
    }

    #[test]
    fn detects_this_machine_without_panicking() {
        // 只驗證不會爆；實際裝了什麼由環境決定。
        let picked = pick_east_asian();
        let listing = availability();
        assert_eq!(listing.len(), CANDIDATES.len());
        if let Some(family) = picked {
            assert!(listing.iter().any(|(f, ok)| *f == family && *ok));
        }
    }

    #[test]
    fn family_installed_matches_filename_prefix_or_candidate_tokens() {
        let f = files(&[
            "Inter-Regular.ttf",
            "NotoSansCJKtc-Regular.otf",
            "Arial.ttf",
        ]);
        assert!(family_installed(&f, "Inter"));
        assert!(family_installed(&f, "Noto Sans TC"));
        assert!(family_installed(&f, "arial"));
        assert!(!family_installed(&f, "Roboto"));
        assert!(!family_installed(&f, "思源黑體"));
    }
}
