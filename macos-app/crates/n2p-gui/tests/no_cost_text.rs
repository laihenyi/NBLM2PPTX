//! 使用者要求（2026-12-10）：雲端模式的價格與花費由使用者自己的 Google 帳號處理，
//! App、CLI、README、隱私權政策都不顯示價格、不說明誰付費或花了多少。
//!
//! 這個測試掃描會出現在使用者面前的檔案，重新加入價格或花費說明時會失敗。
//! 保留的例外：「需要已開通計費的 key」是使用條件，不在檢查範圍。

/// (檔名, 內容, 這個檔案要檢查的字)
const FILES: &[(&str, &str, &[&str])] = &[
    ("n2p-gui/src/app.rs", include_str!("../src/app.rs"), ZH),
    ("n2p-gui/src/model.rs", include_str!("../src/model.rs"), ZH),
    (
        "n2p-gui/src/worker.rs",
        include_str!("../src/worker.rs"),
        ZH,
    ),
    (
        "n2p-cli/src/main.rs",
        include_str!("../../n2p-cli/src/main.rs"),
        ZH,
    ),
    (
        "n2p-pipeline/src/lib.rs",
        include_str!("../../n2p-pipeline/src/lib.rs"),
        ZH,
    ),
    (
        "n2p-pipeline/src/cloud_layers.rs",
        include_str!("../../n2p-pipeline/src/cloud_layers.rs"),
        ZH,
    ),
    ("PRIVACY.md", include_str!("../../../../PRIVACY.md"), ZH_EN),
    ("README.md", include_str!("../../../../README.md"), EN),
    (
        "README-zh-TW.md",
        include_str!("../../../../README-zh-TW.md"),
        ZH,
    ),
    (
        "README-zh-CN.md",
        include_str!("../../../../README-zh-CN.md"),
        ZH,
    ),
    ("README-ja.md", include_str!("../../../../README-ja.md"), JA),
    ("README-es.md", include_str!("../../../../README-es.md"), ES),
    ("README-fr.md", include_str!("../../../../README-fr.md"), FR),
];

const ZH: &[&str] = &["費用", "费用"];
const ZH_EN: &[&str] = &["費用", "费用", "cost", "Charges", "charges", "billed"];
const EN: &[&str] = &["cost", "Charges", "charges", "billed"];
const JA: &[&str] = &["費用", "課金され"];
const ES: &[&str] = &["coste", "cargos"];
const FR: &[&str] = &["coût", "frais"];

/// 價格記號；拆開寫，免得這個檔案自己被掃到時誤判（它不在掃描清單，但保險起見）。
const PRICE_MARKS: &[&str] = &[concat!("US", "$"), concat!("$ ", "US")];

#[test]
fn user_facing_text_has_no_prices_or_cost_wording() {
    let mut hits = Vec::new();
    for (name, text, words) in FILES {
        for (index, line) in text.lines().enumerate() {
            for needle in PRICE_MARKS.iter().chain(words.iter()) {
                if line.contains(needle) {
                    hits.push(format!(
                        "{name}:{}: 「{needle}」 {}",
                        index + 1,
                        line.trim()
                    ));
                }
            }
        }
    }
    assert!(
        hits.is_empty(),
        "使用者要求不顯示、不說明費用，仍有 {} 處：\n{}",
        hits.len(),
        hits.join("\n")
    );
}
