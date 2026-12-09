# Nano Banana 3 圖層模式：實作計畫一（核心引擎、指令列、去留判定）

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 把 NB3 `SVG_LAYERING` 回傳的 SVG 轉成可編輯 PPTX（指令列 `n2p convert --cloud-layers`），並以 10 頁實測完成設計文件第 8 節的去留判定。

**Architecture:** 新 crate `n2p-svgscene` 把 SVG 解析成與 PPTX 無關的 `Scene`；`n2p-build` 新增 `nb3` 模組，負責像素合成、文字校正、品質檢查與投影片組裝，失敗時逐頁退回現有 `build_page`；`n2p-cloud` 新增 `layers` 模組（請求、快取、重試、計費）；`n2p-pipeline` 與 `n2p-cli` 串接；`xtask nb3-eval` 計算判定指標。

**Tech Stack:** Rust 2024 workspace（`macos-app/`）、quick-xml 0.42、image 0.25、strsim 0.11、系統 curl、LibreOffice（評估渲染）、macOS Vision（評估 OCR）。

**Spec:** `docs/superpowers/specs/2026-12-09-nano-banana-3-layers-design.md`

**範圍：** 本計畫涵蓋設計文件 M0–M4。GUI、同意畫面、鑰匙圈、App Store（M5–M6）是計畫二，**去留判定通過、使用者同意後才撰寫**。

**停止點（必須停下等使用者回覆）：**
- **A**（Task 1 後，免費）：評估指標能否分辨好壞。
- **B**（Task 8 後，不新增 API 費用）：最小可行版本在 5 頁上的指標。
- **C**（Task 13 後）：10 頁去留判定結果。

順序與設計文件的差異：設計文件的 M0 是「先做原型再判定」。本計畫改成先做評估工具與最小可行版本，在停止點 B 先判定一次，C 再做完整判定。原型需要的零件（解析、合成、組裝）與正式版相同，所以直接寫正式版。

## Global Constraints

- **公開 repo**：本計畫、程式、fixture、指令（prompt）都不得含私人簡報的文字、標題、圖片或衍生 SVG。真值文字、點名式指令、評估輸出、帳本一律放 `archive/nb3-eval/`（gitignored）。測試 fixture 只用手寫合成 SVG。
- **私人簡報路徑**：只存在 `archive/nb3-eval/deck-path.txt`；指令中以 `NB3_DECK="$(cat ../archive/nb3-eval/deck-path.txt)"` 取用。
- **App Store 版在計畫二之前維持無雲端**：每個 Task 結束時，`cargo clippy -p n2p-gui --no-default-features --features appstore --all-targets -- -D warnings` 必須乾淨；本機 `ruby fastlane/tests/upload_verified_test.rb` 必須全過。`n2p-svgscene` 與 `n2p-build::nb3` 不得含任何網址字串。
- **每個 Task 的檢查**（在 `macos-app/` 執行）：該 crate 的 `cargo test -p <crate>`；`cargo clippy --workspace --all-targets -- -D warnings`；上一條的 appstore clippy；`cargo fmt --check`。
- **NB3 呼叫**：模型 `gemini-nano-banana-3`；`generationConfig = {"responseModalities":["TEXT","IMAGE"],"imageConfig":{"task":"SVG_LAYERING"}}`；連線逾時 20 秒、總逾時 600 秒；**最多重試 1 次**（不得走 `http.rs` 現有 `MAX_RETRIES = 3` 路徑）；回應**先寫入快取再解析**。
- **文字模型**：`gemini-3.5-flash-lite`（取代 `gemini-2.5-flash` 預設值）。
- **費用公式**（US$）：`prompt_tokens × 1.5e-6 + image_output_tokens × 30e-6 + (candidates_tokens − image_output_tokens + thoughts_tokens) × 7.5e-6`。
- **付費預算**：計畫一累計上限 US$20；帳本 `archive/nb3-eval/ledger.csv` 在**每次**付費呼叫後更新（欄位：`date,task,page,mode,prompt_tokens,image_tokens,other_tokens,cost_usd,seconds,status`）。累計達 US$18 時停止並詢問使用者。2026-12-09 探勘的 US$2.49 不計入此預算，於帳本首行註記。
- **金鑰**：只從鑰匙圈讀（`security find-generic-password -s nblm2pptx-gemini -w`），經環境變數 `GEMINI_API_KEY` 傳給 CLI；不得印出、寫檔或放進命令列參數。第一次付費呼叫前，確認鑰匙圈項目的修改日期晚於 2026-12-09 09:00（`security find-generic-password -s nblm2pptx-gemini | grep mdat`），確保使用者已換新金鑰；否則停下詢問。
- **防睡眠**：付費實測一律以 `caffeinate -i` 包住指令。
- **座標**：SVG → 投影片 x、y **分別縮放**：`sx = 投影片寬pt / viewBox寬`，`sy = 投影片高pt / viewBox高`。
- **元件命名**：`NB3_<layer-id>_<kind>_<n>`；`layer-id` 只保留 `[A-Za-z0-9_-]`，其他字元換成 `_`，最長 40 字元。
- **註解與提交訊息**：繁體中文，沿用 repo 既有格式（`feat(scope): …`），結尾加 `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`。

## Review Focus

1. 回應中 SVG 所在的 part 索引會變，或某次回應只有 PNG 沒有 SVG → 依 mimeType 找 part；缺 SVG 時重試 1 次後退回本機流程（Task 11 測試）。
2. 圖層圖片像素尺寸與擺放尺寸不同（1920×1072 的圖放在 1920×1080 的 viewBox）→ 擺放位置一律取 `<image>` 的 `x/y/width/height` 屬性（Task 4、Task 6 測試）。
3. 純插圖頁（Vision 讀不到任何文字）→ 文字涵蓋率檢查視為通過，不得除以零或誤判退回（Task 7 測試）。
4. 轉換中斷留下寫一半的快取檔 → 下次讀取視為未命中並刪除，不得當成有效回應（Task 11 測試）。
5. 漸層座標單位不同（`gradientUnits="userSpaceOnUse"` 與預設 `objectBoundingBox`）→ 一律換算成場景絕對座標（Task 4 測試）。

---

## 檔案結構

| 檔案 | 責任 |
| :--- | :--- |
| `xtask/src/nb3_eval.rs`（新） | 判定指標：像素差、文字 F1、字級誤差、物件數 |
| `crates/n2p-core/src/b64.rs`（自 n2p-cloud 搬來） | Base64 編解碼，供 svgscene 與 cloud 共用 |
| `crates/n2p-image/src/composite.rs`（自 n2p-cloud 搬來） | `composite_feathered`，供 build 與 cloud 共用 |
| `crates/n2p-svgscene/src/{lib,model,parse,path,style,text}.rs`（新 crate） | SVG → `Scene`，支援清單與清單外偵測 |
| `crates/n2p-ooxml/src/vector.rs`（新） | `VectorShape`：預設／自訂幾何、純色／漸層填色含透明度、外框、效果 |
| `crates/n2p-build/src/nb3/{mod,raster,composite,text,quality}.rs`（新） | Scene → 投影片：點陣化遮罩、像素合成、文字校正、品質檢查、組裝 |
| `crates/n2p-cloud/src/layers.rs`（新）、`http.rs`（改） | NB3 請求、依 mimeType 取 SVG、用量與費用、快取、重試策略、傳輸介面 |
| `crates/n2p-pipeline/src/lib.rs`（改） | 取得每頁 Scene（快取 SVG 目錄或 API），3 頁平行，彙整報告 |
| `crates/n2p-cli/src/main.rs`（改） | `--cloud-layers`、隱藏的 `--nb3-svg-dir`、報告輸出 |

---

### Task 1：評估工具 `xtask nb3-eval` 與停止點 A

**Files:**
- Create: `xtask/src/nb3_eval.rs`
- Modify: `xtask/src/main.rs`（新增子命令）、`xtask/Cargo.toml`（加 `n2p-ooxml`、`n2p-vision`、`n2p-image`、`strsim`、`image`）
- Local only: `archive/nb3-eval/deck-path.txt`、`archive/nb3-eval/truth/p{N}.txt`

**Interfaces:**
- Produces: `cargo run --release -p xtask -- nb3-eval --pdf <PDF> --pages <LIST> --pptx <FILE>... [--truth-dir DIR] [--dpi 100] --out <DIR>`，在 `--out` 寫 `metrics.json`，並在 stdout 印 Markdown 表。
- 純函式（供測試）：
  - `fn char_bag_f1(truth: &str, actual: &str) -> f64`
  - `fn count_selectable_objects(slide_xml: &str, slide_w_emu: i64, slide_h_emu: i64) -> usize`
  - `fn match_line_heights(orig: &[Observation], render: &[Observation]) -> Vec<f64>`：回傳每個配對的 `h_render / h_orig`。
  - `fn median(xs: &[f64]) -> Option<f64>`

**指標定義（本 Task 固定下來，之後不改）：**
- **像素差**：原 PDF 頁以 `--dpi` 點陣化。PPTX 用 `soffice::pptx_to_images` 以同 DPI 渲染，尺寸不同時縮放到原圖尺寸。之後計算 `compare::diff(render, original, 24).mean_abs`。PPTX 的第 i 張投影片對應 `--pages` 的第 i 頁。
- **文字 F1**：真值與投影片全部文字框文字（`slide::text_shapes`）各自去掉空白，比對字元多重集合，算精確率、召回率與 F1。沒有真值檔時記 `null`。
- **字級誤差**：原圖與渲染圖各跑一次 Vision OCR。逐行配對條件：`strsim::normalized_levenshtein ≥ 0.8`，且正規化中心距離 `< 0.05`。誤差 = `|h_render / h_orig − 1|`，取中位數；配對少於 3 行時記 `null`。
- **可選取物件數**：對 `p:spTree` 遞迴計數，進入 `p:grpSp` 時算成員、不算群組本身。
  - `p:pic` 面積小於投影片 90% 的算 1 個。
  - `p:sp` 不含任何非空 `a:t` 的算 1 個。
  - 文字框不算。

- [ ] **Step 1：寫失敗測試**（`xtask/src/nb3_eval.rs` 內 `#[cfg(test)]`）

```rust
#[test]
fn f1_ignores_order_and_whitespace() {
    assert!((char_bag_f1("甲乙 丙", "丙甲乙") - 1.0).abs() < 1e-9);
    assert!((char_bag_f1("甲乙丙丁", "甲乙") - (2.0 * 1.0 * 0.5 / 1.5)).abs() < 1e-9);
    assert_eq!(char_bag_f1("", ""), 1.0);
}
#[test]
fn objects_count_group_members_and_skip_text_and_full_page_pictures() {
    // 合成 spTree：滿版 pic（不算）、小 pic、無文字 sp、文字 sp（不算）、grpSp 內 2 個小 pic
    assert_eq!(count_selectable_objects(SAMPLE_SP_TREE, 12_192_000, 6_858_000), 4);
}
#[test]
fn line_heights_pair_by_text_and_position() {
    let r = match_line_heights(&[obs("標題文字", 0.1, 0.1, 0.4, 0.05)], &[obs("標題文字", 0.1, 0.1, 0.4, 0.055)]);
    assert_eq!(r.len(), 1);
    assert!((r[0] - 1.1).abs() < 1e-6);
}
#[test]
fn median_of_empty_is_none() { assert_eq!(median(&[]), None); assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0)); }
```

- [ ] **Step 2：執行測試確認失敗**：`cargo test -p xtask nb3_eval`，預期編譯失敗（函式不存在）。
- [ ] **Step 3：實作**上述四個函式與子命令。Vision OCR 呼叫方式比照 `n2p-cli` 的 `ocr` 子命令（`crates/n2p-cli/src/main.rs:454`）。
- [ ] **Step 4：執行測試確認通過**：`cargo test -p xtask nb3_eval`，預期 PASS。
- [ ] **Step 5：準備本機資料**
  - 把私人簡報路徑寫入 `archive/nb3-eval/deck-path.txt`。這份簡報就是 2026-12-09 探勘用的 18 頁 PDF。
  - 看 `archive/nb3-probe-2026-12-09/in/` 的 p1、p2、p5、p8、p12 頁圖，逐字抄寫真值，存為 `archive/nb3-eval/truth/p{1,2,5,8,12}.txt`，一行一個文字框，不含浮水印。
- [ ] **Step 6：本機物件版基準（免費）**

```bash
cd macos-app
NB3_DECK="$(cat ../archive/nb3-eval/deck-path.txt)"
cargo run --release -p n2p-cli -- convert "$NB3_DECK" --pages 1,2,5,8,12 --extract-objects -o ../archive/nb3-eval/local5.pptx
cargo run --release -p xtask -- nb3-eval --pdf "$NB3_DECK" --pages 1,2,5,8,12 --pptx ../archive/nb3-eval/local5.pptx --truth-dir ../archive/nb3-eval/truth --out ../archive/nb3-eval/A
```
預期：5 頁都有四項數值，或明確的 `null`。

- [ ] **Step 7：提交**

```bash
git add xtask/
git commit -m "feat(xtask): nb3-eval 判定指標（像素差、文字 F1、字級誤差、物件數）"
```

- [ ] **Step 8：停止點 A。**回報使用者 5 頁指標。
  - 若本機像素差有 3 頁以上 `< 3.0`，表示「NB3 ≤ 本機」這條門檻分不出好壞。此時提出替代指標，例如只在物件區域內算像素差，等使用者決定。
  - 否則等使用者回覆「繼續」。

---

### Task 2：指令試驗（付費，約 US$1）

**Files:**
- Local only: `archive/nb3-eval/prompts/standard_v1.txt`、`archive/nb3-eval/spike/`
- Modify: `docs/superpowers/specs/2026-12-09-nano-banana-3-layers-design.md` §6.7（寫入結果）

**目的：**確認不點名的「強化版通用指令」能否接近點名式的細度，以決定「標準／精細」的實作。

- [ ] **Step 1：寫指令草稿** `standard_v1.txt`（內容固定如下；通用，不含簡報內容）：

```
Split this slide into editable layers. Put the plain background, with all text and all objects removed, in its own bottom layer. Give every distinct person, character, animal, object, icon, illustration panel, speech bubble, card, arrow and decorative element its own separate layer with a transparent background, even when elements touch or overlap. Never merge two elements into one layer. Keep all visible text as live, editable SVG text, not raster, preserving the exact characters, colors, font weight and alignment. Name each layer id after what it contains.
```

- [ ] **Step 2：**確認金鑰已換新（見 Global Constraints），用 `archive/nb3-probe-2026-12-09/tools/probe.sh`（`PROMPT=…/standard_v1.txt`，外包 `caffeinate -i`）跑 p5、p8、p12，每次呼叫後更新帳本。
- [ ] **Step 3：量測**
  - 統計每頁「有透明度的物件圖層」數，對照點名式結果：p5 是 9 層，p8 是 15 層。
  - 逐張檢查是否有兩個人物或物件被合在同一圖層。
- [ ] **Step 4：依判定規則寫入設計文件 §6.7**
  - **p5、p8 都達點名式層數的 80% 以上**：標準模式使用 `standard_v1`；精細模式先不實作預掃，計畫一的 `LayersMode::Fine` 只多附「列出所有元素並逐一分層」一句。
  - **否則**：精細模式需要預掃（Task 11 實作 `inventory_elements`）。
- [ ] **Step 5：提交**設計文件更新：`git commit -m "docs: NB3 指令試驗結果與拆解細度決定"`

---

### Task 3：解析器選型（不付費）

**Files:** Local only: `archive/nb3-eval/usvg-probe/`（獨立的 `cargo new`，不進 workspace）

- [ ] **Step 1：**用 context7 查 `usvg` 目前版本的 `Tree`／`Text`／`TextChunk` API，以及「字型不存在時文字節點的處理」。
- [ ] **Step 2：**在 `usvg-probe` 載入 7 份實測 SVG（`archive/nb3-probe-2026-12-09/out/*/part*.svg`），逐份檢查並印出：
  - 文字內容、字級、顏色、基線座標、`textPath` 是否保留；
  - `rect` 的 `rx` 是否保留；
  - 能否得知原始元素名稱（清單外偵測需要）；
  - `--release` 二進位相對空專案增加的大小。
- [ ] **Step 3：依設計文件 §6.3 的判定標準決定**：完整還原 Scene 欄位、程式量較少、增加不超過 3 MB。
  - 有任何一項不確定時，選 quick-xml 自寫。
  - 選 usvg 時仍需一個 quick-xml 預掃，負責清單外偵測。
  - 決定寫入設計文件 §6.3 並提交：`git commit -m "docs: SVG 解析器選型結果"`。
- **後續 Task 4 與 Task 9 的公開 API 與測試不因選型改變**；選 usvg 時只換 `parse.rs` 內部實作。

---

### Task 4：`n2p-svgscene` 最小版（形狀、圖片、文字、漸層、裁切）

**Files:**
- Move: `crates/n2p-cloud/src/b64.rs` → `crates/n2p-core/src/b64.rs`；`n2p-cloud/src/lib.rs` 改為 `pub use n2p_core::b64;`
- Create: `crates/n2p-svgscene/{Cargo.toml, src/lib.rs, src/model.rs, src/parse.rs, src/path.rs, src/style.rs, src/text.rs}`
- Create: `crates/n2p-svgscene/tests/parse.rs`、`crates/n2p-svgscene/tests/fixtures/*.svg`（手寫合成）
- Modify: `Cargo.toml`（workspace members 加入）

**Interfaces（Produces，之後所有 Task 依此命名）：**

```rust
pub struct Scene { pub view_box: (f64, f64, f64, f64), pub layers: Vec<Layer> }
pub struct Layer { pub id: String, pub items: Vec<Item> }          // 依文件順序 = 由下到上
pub enum Item { Raster(Raster), Shape(Shape), Text(TextItem) }
pub struct RectF { pub x: f64, pub y: f64, pub w: f64, pub h: f64 } // 場景座標（viewBox 單位，已套用 transform）
pub struct Raster { pub mime: String, pub data_b64: String, pub rect: RectF, pub clip: Option<Clip>, pub opacity: f32 }
pub enum Clip { Rect { rect: RectF, rx: f64 }, Path(Vec<PathCmd>) }
pub enum PathCmd { MoveTo(f64, f64), LineTo(f64, f64), CubicTo(f64, f64, f64, f64, f64, f64), Close } // 絕對座標
pub struct Shape { pub geom: Geom, pub fill: Paint, pub stroke: Option<Stroke>, pub opacity: f32, pub effect: Option<Effect> }
pub enum Geom { Rect { rect: RectF, rx: f64 }, Path(Vec<PathCmd>), Line { x1: f64, y1: f64, x2: f64, y2: f64 } }
pub enum Paint { None, Solid { rgb: [u8; 3], alpha: f32 },
                 Linear { stops: Vec<Stop>, x1: f64, y1: f64, x2: f64, y2: f64 },
                 Radial { stops: Vec<Stop>, cx: f64, cy: f64, r: f64 } }   // 端點一律為場景絕對座標
pub struct Stop { pub offset: f32, pub rgb: [u8; 3], pub alpha: f32 }
pub struct Stroke { pub rgb: [u8; 3], pub alpha: f32, pub width: f64 }
pub enum Effect { Shadow { dx: f64, dy: f64, blur: f64, rgb: [u8; 3], alpha: f32 }, Glow { radius: f64, rgb: [u8; 3], alpha: f32 } }
pub struct TextItem { pub lines: Vec<TextLine>, pub anchor: TextAnchor, pub on_path: Option<Vec<PathCmd>> }
pub struct TextLine { pub x: f64, pub y: f64, pub runs: Vec<TextRunSpec> }  // y = 基線
pub struct TextRunSpec { pub text: String, pub family: Option<String>, pub weight: u16, pub size: f64, pub fill: [u8; 3], pub letter_spacing: f64 }
pub enum TextAnchor { Start, Middle, End }
#[derive(thiserror::Error)] pub enum SceneError { Xml(String), Unsupported(Vec<String>), Invalid(String) }
pub fn parse(svg: &str) -> Result<Scene, SceneError>;
impl Raster { pub fn decode(&self) -> Result<image::RgbaImage, SceneError>; }
```

**規則：**
- 圖層 = 根 `<svg>` 的直接 `<g>` 子節點，依文件順序；不在任何頂層 `<g>` 內的項目放進 id 為 `"root"` 的圖層。
- 巢狀 `<g>` 攤平到所屬頂層圖層，`transform`、`opacity`、`clip-path` 往下累積。
- 帶旋轉或傾斜的 `rect` 轉成 `Geom::Path`。
- 弧線 `A` 轉成三次貝茲，每段不超過 90°。
- `text` 沒有 `fill` 時用 `[0,0,0]`；`font-weight` 缺值為 400，`bold` 視為 700。
- 本 Task 的支援範圍是設計文件 §6.3 清單，但 `filter` 只保留形狀、不產生 `Effect`；遇到 `textPath`、`use` 回傳 `Unsupported`（Task 9 補上）。
- 清單外元素收集名稱，回傳 `SceneError::Unsupported(names)`（去重、排序）。

- [ ] **Step 1：寫失敗測試**（`tests/parse.rs`，每個測試讀一個手寫 fixture）

```rust
#[test] fn layers_follow_top_level_groups_in_order()      // ids == ["bg","card","title"]
#[test] fn raster_rect_comes_from_attributes_not_pixels()  // 1920x1072 PNG 放在 width=1920 height=1080 → rect.h == 1080.0
#[test] fn nested_transforms_accumulate()                  // translate(10,20) scale(2) 內 rect x=5 → rect.x == 20.0
#[test] fn rect_rx_is_kept()                               // Geom::Rect { rx: 12.0, .. }
#[test] fn arc_becomes_cubics_within_tolerance()           // 半圓弧轉換後端點誤差 < 1e-6，段數 == 2
#[test] fn css_class_sets_font_family_and_weight()         // .title{font-family:'Noto Sans TC';font-weight:700}
#[test] fn tspans_become_separate_lines()                  // 2 個 tspan(x,dy) → lines.len() == 2
#[test] fn missing_text_fill_defaults_to_black()
#[test] fn gradient_object_bbox_units_resolve_to_absolute() // rect 100..300，x1=0 x2=1 → Linear x1==100.0 x2==300.0
#[test] fn gradient_user_space_units_are_absolute()          // gradientUnits=userSpaceOnUse x1=50 → x1==50.0
#[test] fn clip_path_with_rounded_rect_attaches_to_raster()
#[test] fn unknown_elements_are_reported_sorted()            // foreignObject+mask → Unsupported(["foreignObject","mask"])
#[test] fn opacity_multiplies_down_the_tree()                // g opacity .5 > rect fill-opacity .5 → alpha == 0.25
```

- [ ] **Step 2：**`cargo test -p n2p-svgscene`，預期編譯失敗。
- [ ] **Step 3：實作。**
  - `parse.rs`：quick-xml 走訪，維護 transform／opacity／clip 堆疊，負責清單偵測。
  - `path.rs`：解析 path data（`M L H V C S Q T A Z`，大小寫皆支援），二次貝茲升為三次。
  - `style.rs`：處理 `style` 屬性、`<style>` 的 class 選擇器、顏色（`#rgb`、`#rrggbb`、`rgb()`、具名色 `none`／`black`／`white`）。
  - `text.rs`：處理 `text`／`tspan`。
  - `n2p-core` 的 `b64` 搬移後，`n2p-cloud` 既有測試要全過。
- [ ] **Step 4：**`cargo test -p n2p-svgscene && cargo test -p n2p-cloud`，預期全部 PASS。
- [ ] **Step 5：實測 SVG 驗證（本機、忽略的測試）。**
  - 新增 `#[test] #[ignore] fn probe_svgs_parse_or_report_unsupported()`：讀環境變數 `N2P_NB3_SVG_DIR` 下所有 `.svg`，每份回傳 `Ok`，或只回傳 `Unsupported(["textPath"|"use"])`。
  - 執行：`N2P_NB3_SVG_DIR=../archive/nb3-probe-2026-12-09/out cargo test -p n2p-svgscene -- --ignored`（測試內遞迴找檔）。
- [ ] **Step 6：提交**：`git commit -m "feat(svgscene): NB3 SVG 解析為 Scene（形狀、圖片、文字、漸層、裁切）"`

---

### Task 5：`n2p-ooxml` 向量形狀

**Files:**
- Create: `crates/n2p-ooxml/src/vector.rs`
- Modify: `crates/n2p-ooxml/src/lib.rs`（匯出）、`crates/n2p-ooxml/src/deck.rs`（`push_vector_shape`）

**Interfaces（Produces）：**

```rust
pub struct VectorShape { pub name: String, pub rect: Rect, pub geom: Geometry, pub fill: Fill,
                         pub line: Option<LineSpec>, pub effects: Vec<EffectSpec>, pub rot_deg: f64 }
pub enum Geometry { Preset { prst: String, adj: Option<u32> }, Custom { w: i64, h: i64, cmds: Vec<GeomCmd> } } // 局部 EMU
pub enum GeomCmd { MoveTo(i64, i64), LineTo(i64, i64), CubicTo(i64, i64, i64, i64, i64, i64), Close }
pub enum Fill { None, Solid { rgb: [u8; 3], alpha: f32 },
                Linear { stops: Vec<GradStop>, angle_deg: f64 },
                Radial { stops: Vec<GradStop>, center: (f64, f64) } }   // center 為外框內比例 0..1
pub struct GradStop { pub pos: f32, pub rgb: [u8; 3], pub alpha: f32 }
pub struct LineSpec { pub rgb: [u8; 3], pub alpha: f32, pub width_pt: f64 }
pub enum EffectSpec { OuterShadow { dist_pt: f64, dir_deg: f64, blur_pt: f64, rgb: [u8; 3], alpha: f32 },
                      Glow { radius_pt: f64, rgb: [u8; 3], alpha: f32 } }
impl VectorShape { pub fn build(&self, shape_id: u32) -> Element; }
impl Deck { pub fn push_vector_shape(&mut self, index: usize, shape: &VectorShape) -> Result<u32>; } // 比照 push_auto_shape
```

**OOXML 規則：**
- `spPr` 子節點順序固定為 `xfrm → prstGeom|custGeom → noFill|solidFill|gradFill → ln → effectLst`。
- 透明度寫成 `<a:alpha val>`，單位千分之一百分比（1.0 → 100000）；alpha 為 1.0 時省略。
- 旋轉寫成 `xfrm rot`，單位六萬分之一度；0 時省略。
- 線性漸層 `<a:lin ang scaled="0"/>`，角度單位六萬分之一度；放射漸層 `<a:path path="circle"><a:fillToRect l t r b/></a:path>`。
- `gs pos` 單位千分之一百分比。
- `effectLst` 內順序為 `glow → outerShdw`（依 CT_EffectList）。本 Task 只需讓 `effects` 為空時不輸出 `effectLst`；效果輸出在 Task 10 實作，但型別先定義好。
- `custGeom` 必須含 `avLst`、`gdLst`、`ahLst`、`cxnLst`、`rect l="0" t="0" r="r" b="b"`、`pathLst/path w h`。

- [ ] **Step 1：寫失敗測試**（`vector.rs` 內）

```rust
#[test] fn solid_fill_with_alpha_writes_alpha_child()     // xml 含 <a:alpha val="50000"/>
#[test] fn opaque_fill_omits_alpha()
#[test] fn linear_gradient_writes_stops_and_angle()       // 2 個 gs（pos 0 與 100000），<a:lin ang="5400000" scaled="0"/>
#[test] fn radial_gradient_uses_circle_path()
#[test] fn custom_geometry_has_required_children_in_order() // avLst,gdLst,ahLst,cxnLst,rect,pathLst
#[test] fn cubic_command_writes_three_points()
#[test] fn sppr_children_follow_schema_order()
#[test] fn no_effects_means_no_effect_list()
```

- [ ] **Step 2：**`cargo test -p n2p-ooxml vector`，預期失敗。
- [ ] **Step 3：**實作 `VectorShape::build` 與 `Deck::push_vector_shape`。
- [ ] **Step 4：**`cargo test -p n2p-ooxml`，預期 PASS。
- [ ] **Step 5：PowerPoint 相容性。**
  - 新增 `#[test] #[ignore] fn write_vector_sample()`：寫出一份含每種填色與幾何的 `target/vector-sample.pptx`。
  - 執行 `cargo run -p xtask -- compat --file target/vector-sample.pptx`，預期 PowerPoint 開檔無修復提示。
- [ ] **Step 6：提交**：`git commit -m "feat(ooxml): VectorShape（自訂幾何、漸層、透明度）"`

---

### Task 6：點陣化遮罩與像素合成

**Files:**
- Move: `crates/n2p-cloud/src/inpaint.rs` 的 `composite_feathered`、`DEFAULT_FEATHER_PX` 移到 `crates/n2p-image/src/composite.rs`；`n2p-cloud` 改為重新匯出
- Create: `crates/n2p-build/src/nb3/mod.rs`、`nb3/raster.rs`、`nb3/composite.rs`
- Modify: `crates/n2p-build/Cargo.toml`（加 `n2p-svgscene`、`strsim`）

**Interfaces（Produces）：**

```rust
// nb3/raster.rs
pub(crate) struct PageMap { pub sx: f64, pub sy: f64 }   // 場景單位 → 頁面像素
pub(crate) fn fill_path_mask(cmds: &[PathCmd], map: &PageMap, w: u32, h: u32) -> Mask;   // 非零環繞規則
pub(crate) fn clip_mask(clip: &Clip, map: &PageMap, w: u32, h: u32) -> Mask;
pub(crate) fn place_raster(r: &Raster, map: &PageMap, w: u32, h: u32) -> Result<image::RgbaImage>; // 依 rect 放大（CatmullRom）到整頁畫布，套用 clip 與 opacity
// nb3/composite.rs
pub(crate) fn composite_layers(original: &RgbImage, placed: &[image::RgbaImage], text_mask: &Mask) -> Vec<image::RgbaImage>;
```

**合成規則**（設計文件 §6.5；`placed[0]` 是背景，之後依序由下到上）：
- **物件 i（i ≥ 1）**：同時符合下列三項的像素取原圖，其餘取 NB3。用 `composite_feathered`（`DEFAULT_FEATHER_PX` = 4）在交界羽化。alpha 一律保留 NB3 的值。
  - alpha_i = 255；
  - 不在 `text_mask`；
  - 所有 j > i 的 alpha_j 都是 0。
- **背景**：所有物件 alpha 都是 0、且不在 `text_mask` 的像素取原圖，其餘取 NB3，同樣羽化。
- **`text_mask`**：由呼叫端提供，= Vision 文字框（沿用 `prepare_background` 的擦字遮罩）∪ 所有 SVG 文字項目換算成像素的外框（Task 8 組合）。

**我的判斷（偏離設計文件 §6.4 表格）：**裁切直接燒進 alpha（clip 外 alpha = 0），之後裁到 alpha 外框輸出 PNG。不使用 `srcRect` 與圖片幾何。理由：
- 畫面結果相同；
- 少兩項 PowerPoint 相容風險；
- 物件仍可單獨移動與刪除。

本 Task 同時更新設計文件 §6.4 表格。

- [ ] **Step 1：寫失敗測試**（合成小圖，例如 8×8）

```rust
#[test] fn opaque_unoccluded_object_pixels_come_from_original()
#[test] fn occluded_object_pixels_come_from_nb3()
#[test] fn text_mask_forces_nb3_pixels_in_object_and_background()
#[test] fn background_under_objects_uses_nb3()
#[test] fn alpha_is_preserved_from_nb3()
#[test] fn rounded_clip_zeroes_alpha_outside()            // clip_mask 角落像素為 false、中心為 true
#[test] fn arc_path_mask_is_filled_nonzero()               // 圓形路徑內點 true，外點 false
#[test] fn raster_is_placed_by_rect_not_pixel_size()       // 4x2 圖放在 rect 8x8 → 畫布 8x8 全覆蓋
```

- [ ] **Step 2：**`cargo test -p n2p-build nb3::`，預期失敗。
- [ ] **Step 3：**實作；`n2p-cloud` 改為重新匯出後，其既有測試要全過。
- [ ] **Step 4：**`cargo test -p n2p-build nb3:: && cargo test -p n2p-cloud && cargo test -p n2p-image`，預期 PASS。
- [ ] **Step 5：提交**：`git commit -m "feat(build): NB3 圖層點陣化與原圖像素合成"`

---

### Task 7：文字校正與品質檢查

**Files:** Create: `crates/n2p-build/src/nb3/text.rs`、`crates/n2p-build/src/nb3/quality.rs`

**Interfaces（Produces）：**

```rust
// nb3/text.rs
pub(crate) enum TextSource { Matched, SvgOnly, VisionOnly }
pub(crate) struct AnchoredText { pub layer_index: usize, pub item_index: usize, // 原 Scene 位置；VisionOnly 為 usize::MAX
    pub lines: Vec<String>, pub rect: Rect /* pt */, pub font_size_pt: f64, pub rgb: [u8; 3],
    pub family: Option<String>, pub bold: bool, pub align: Align, pub letter_spacing_pt: f64,
    pub rot_deg: f64, pub source: TextSource }
pub(crate) fn anchor_texts(scene: &Scene, layout: &LayoutPage, sx: f64, sy: f64, image_scale: f64) -> Vec<AnchoredText>;
// nb3/quality.rs
pub(crate) enum QualityFail { TextCoverage { ratio: f64 }, NoBackground, TextBakedIntoObject { layer_id: String, overlap: f64 } }
pub(crate) const MIN_TEXT_COVERAGE: f64 = 0.85;
pub(crate) const MAX_BAKED_OVERLAP: f64 = 0.30;
pub(crate) fn check_scene(scene: &Scene, layout: &LayoutPage, object_alpha: &[(String, Mask)], text_px_boxes: &[BBox]) -> Result<(), QualityFail>;
```

**配對規則**（設計文件 §6.6）：
- SVG 每行與 Vision 每行（`Block.lines`，只取 `!should_skip` 且非裝飾的區塊）計算 `sim = strsim::normalized_levenshtein`（去空白）。
- 距離分數 `prox = exp(−d / (0.1 × 頁面對角線))`，d 是兩者中心距離。SVG 行中心：x 依 anchor 推算，y = 基線 − 0.35 × 字級。
- 接受條件：`sim ≥ 0.6` 且 `sim × prox ≥ 0.4`。依分數由高到低做一對一貪婪配對。門檻是常數，停止點 B 可調。

**輸出規則：**
- **每個 SVG `<text>` 一個文字框。**外框 = 已配對行的 Vision 外框聯集；未配對行用 SVG 幾何。
- **字級**：
  - 取已配對行所屬 Block 的 `estimate_font_size`（`lib.rs:1159`）。
  - SvgOnly 的字級 = SVG 字級 × 本頁「Vision／SVG」比值中位數；本頁沒有任何配對時用 1.15。
- **對齊**來自 `text-anchor`；粗體條件為 weight ≥ 600。
- **VisionOnly**：未被配對、且非略過的 Vision 區塊，輸出為 `TextSource::VisionOnly`，交給組裝時走現有 `text_box_for`。

**品質檢查**（設計文件 §6.8）：
- 文字涵蓋率：用字元多重集合計算 Vision 字元有多少出現在 SVG 字元中；**Vision 無字時視為通過**。
- 背景：第一個圖層的第一個項目必須是 Raster，且覆蓋 viewBox 面積 95% 以上。
- 文字烤進物件：任一物件 alpha 與任一 Vision 文字框的交集面積，超過該文字框面積 30%。

- [ ] **Step 1：寫失敗測試**

```rust
#[test] fn matches_by_text_and_position_not_order()        // 兩行對調順序仍正確配對
#[test] fn rejects_match_when_text_differs()                // sim < 0.6 → SvgOnly + VisionOnly
#[test] fn matched_rect_comes_from_vision_bbox()
#[test] fn svg_only_size_uses_page_median_ratio()           // 已配對比值 [1.1,1.2,1.3] → SvgOnly 字級 = svg × 1.2
#[test] fn svg_only_size_defaults_to_1_15_without_matches()
#[test] fn coverage_passes_when_page_has_no_text()          // Review Focus 3
#[test] fn coverage_fails_below_85_percent()
#[test] fn missing_background_fails()
#[test] fn text_inside_object_alpha_fails_as_baked()        // 重疊 40% → TextBakedIntoObject
```

- [ ] **Step 2：**`cargo test -p n2p-build nb3::`，預期失敗。
- [ ] **Step 3：**實作。
- [ ] **Step 4：**`cargo test -p n2p-build nb3::`，預期 PASS。
- [ ] **Step 5：提交**：`git commit -m "feat(build): NB3 文字配對校正與逐頁品質檢查"`

---

### Task 8：投影片組裝、開發用入口、停止點 B

**Files:**
- Modify: `crates/n2p-build/src/lib.rs`
  - `PageInput` 加 `pub scene: Option<&'a n2p_svgscene::Scene>`；
  - `PageReport` 加 `pub source: PageSource`；
  - 在 `build_deck_with_hooks` 的逐頁迴圈分流。
- Modify: `crates/n2p-build/src/nb3/mod.rs`（`build_page_from_scene`）
- Modify: `crates/n2p-pipeline/src/lib.rs`（`ConvertOptions.nb3_svg_dir`、`ConvertReport.nb3`）、`crates/n2p-cli/src/main.rs`（隱藏參數 `--nb3-svg-dir`）

**Interfaces（Produces）：**

```rust
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PageSource { #[default] Local, Nb3, Nb3Fallback(String) }
pub(crate) fn build_page_from_scene(deck: &mut Deck, slide_index: usize, input: &PageInput<'_>, scene: &Scene,
    options: &BuildOptions, fonts: &PickedFonts) -> std::result::Result<PageReport, Nb3Fallback>;
pub(crate) enum Nb3Fallback { Quality(QualityFail), Build(String) }
// n2p-pipeline
pub struct Nb3Summary { pub nb3_pages: Vec<usize>, pub fallbacks: Vec<(usize, String)>, pub prompt_tokens: u64,
                        pub image_tokens: u64, pub other_tokens: u64, pub cost_usd: f64 }
// ConvertOptions 新增：pub nb3_svg_dir: Option<PathBuf>
// ConvertReport 新增：pub nb3: Option<Nb3Summary>
```

`PickedFonts` 指 `build_deck_with_hooks` 已經挑好的 latin／east_asian 字型；把現有區域變數包成結構傳入。

**組裝規則：**
- 依 Scene 文件順序，由下到上放置元件。
  - 背景：用現有背景圖片的放法（`insert_picture_at_bottom`）。背景輸出 JPEG 的條件比照現有 `smart_jpeg_background`。
  - 每個 Raster：一張 PNG，裁到 alpha 外框外加 4 px。全透明的 Raster 略過。
  - Shape：一個 `VectorShape`。
    - `Geom::Rect`：`rx = 0` 時用 `rect`；否則用 `roundRect`，`adj = min(50000, rx / min(w, h) × 100000)`。
    - `Path` 與 `Line`：用 `Custom`。`Line` 沒有填色、只有外框。
  - Text：一個 `TextBox`，以 `rich_paragraphs` 寫多行。
- 同一圖層有 2 個以上元件時，用 `GroupShape` 包起來，群組名 `NB3_<layer-id>`。
- 漸層角度：`ang = atan2((y2 − y1) × sy, (x2 − x1) × sx)`，換成度，正規化到 0..360。
- `text_mask` = Vision 擦字遮罩 ∪ 所有 AnchoredText 的外框（換算成像素）。
- 任何 `QualityFail` 或組裝錯誤時，回傳 `Nb3Fallback`；外層改呼叫現有 `build_page`，並把 `PageSource::Nb3Fallback(原因)` 記入報告。
- `--nb3-svg-dir DIR`：對每個選定頁讀取 `DIR/p{頁碼}.svg`。
  - 讀不到檔案：該頁 `Local`。
  - 解析失敗：`Nb3Fallback("parse: …")`。
  - 只在 `extract_objects` 為真時生效。

- [ ] **Step 1：寫失敗測試**（`n2p-build` 內，使用手寫 Scene 與合成頁面）

```rust
#[test] fn scene_page_emits_background_object_shape_and_text_in_order() // shape_kinds 依序 pic,pic,sp,sp(text)
#[test] fn xy_scale_independently()                       // viewBox 1280x720 → 1376x768 pt：x=640 → 688pt，y=360 → 384pt
#[test] fn quality_failure_falls_back_to_local_build()    // 無背景 Scene → PageSource::Nb3Fallback("…NoBackground…")
#[test] fn non_ascii_layer_ids_are_sanitized()            // id="層-1 a" → 名稱以 "NB3___-1_a_" 開頭
#[test] fn round_rect_adj_is_clamped()                    // rx 大於半邊 → adj == 50000
#[test] fn multi_item_layer_becomes_named_group()
```

- [ ] **Step 2：**`cargo test -p n2p-build`，預期失敗。
- [ ] **Step 3：實作**組裝、分流、pipeline 與 CLI 參數。`n2p-pipeline` 與 `n2p-build` 既有建立 `PageInput { … }` 之處補上 `scene: None`。
- [ ] **Step 4：**`cargo test -p n2p-build && cargo test -p n2p-pipeline`，預期全部 PASS。
- [ ] **Step 5：用已付費的 SVG 組出 5 頁（不新增費用）。**
  - 複製到 `archive/nb3-eval/svg/`，對應如下：
    - `p1.svg` ← `out/p1/part4.svg`
    - `p2.svg` ← `out/p2/part2.svg`
    - `p5.svg` ← `out/n5/part4.svg`
    - `p8.svg` ← `out/n8/part4.svg`
    - `p12.svg` ← `out/p12/part4.svg`
  - 執行：

```bash
cargo run --release -p n2p-cli -- convert "$NB3_DECK" --pages 1,2,5,8,12 --extract-objects --nb3-svg-dir ../archive/nb3-eval/svg -o ../archive/nb3-eval/nb3-5.pptx
cargo run --release -p xtask -- nb3-eval --pdf "$NB3_DECK" --pages 1,2,5,8,12 --pptx ../archive/nb3-eval/local5.pptx --pptx ../archive/nb3-eval/nb3-5.pptx --truth-dir ../archive/nb3-eval/truth --out ../archive/nb3-eval/B
cargo run -p xtask -- compat --file ../archive/nb3-eval/nb3-5.pptx
```
預期：CLI 報告列出每頁 `Nb3` 或退回原因；PowerPoint 無修復提示。

- [ ] **Step 6：提交**：`git commit -m "feat(build): NB3 Scene 組裝成投影片並逐頁退回本機流程"`
- [ ] **Step 7：停止點 B。**向使用者回報：
  - 5 頁四項指標（本機 vs NB3）；
  - 退回頁與原因；
  - 用 `soffice` 渲染的對照圖。
  - 若 NB3 有 2 頁以上在像素差或文字 F1 輸給本機，先分析原因，再與使用者決定修正方向或停止。**等使用者回覆「繼續」才做 Task 9。**

---

### Task 9：`n2p-svgscene` 補齊（濾鏡效果、`textPath`、`use`）

**Files:** Modify: `crates/n2p-svgscene/src/{parse,style,text}.rs`、`tests/parse.rs`、新 fixture

**規則：**
- `filter` 內含 `feDropShadow`：轉成 `Effect::Shadow`（`dx`、`dy`、`stdDeviation` → blur、`flood-color`、`flood-opacity`）。
- 只有 `feGaussianBlur` 接 `feMerge`（柔光）：轉成 `Effect::Glow { radius: stdDeviation × 2 }`。
- 其他濾鏡：形狀照常輸出，`effect = None`。
- `textPath`：`TextItem.on_path = Some(路徑)`，`lines` 只有一行，x 與 y 設為 0。
- `use`：展開 `href`／`xlink:href` 指向的元素，套用 `use` 本身的 `x`、`y`、`transform`。循環引用回傳 `SceneError::Invalid`。

- [ ] **Step 1：寫失敗測試**

```rust
#[test] fn drop_shadow_becomes_shadow_effect()
#[test] fn blur_merge_becomes_glow_effect()
#[test] fn unknown_filter_keeps_shape_without_effect()
#[test] fn text_path_keeps_path_and_text()
#[test] fn use_expands_referenced_element_with_offset()
#[test] fn cyclic_use_is_invalid()
```

- [ ] **Step 2：**`cargo test -p n2p-svgscene`，預期失敗。
- [ ] **Step 3：**實作；Task 4 中「`textPath`／`use` 回傳 Unsupported」的行為與對應測試一併改掉。
- [ ] **Step 4：**`cargo test -p n2p-svgscene`，並執行 `N2P_NB3_SVG_DIR=../archive/nb3-probe-2026-12-09/out cargo test -p n2p-svgscene -- --ignored`，預期 7 份 SVG 全部 `Ok`。
- [ ] **Step 5：提交**：`git commit -m "feat(svgscene): 陰影與柔光效果、沿路徑文字、use 展開"`

---

### Task 10：效果輸出與旋轉文字框

**Files:** Modify: `crates/n2p-ooxml/src/vector.rs`（`effectLst`）、`crates/n2p-ooxml/src/shape.rs`（`TextBox.rot_deg: f64`，預設 0）、`crates/n2p-build/src/nb3/mod.rs`

**規則：**
- **陰影換算**：`dist_pt = hypot(dx×sx, dy×sy)`，`dir_deg = atan2(dy×sy, dx×sx)` 換成度，`blur_pt = blur × 2 × (sx+sy)/2`。
- **柔光換算**：`radius_pt = radius × (sx+sy)/2`。
- **單位**：`a:outerShdw` 的 `blurRad`、`dist` 用 EMU，`dir` 用六萬分之一度，`algn="ctr" rotWithShape="0"`。
- **`textPath`**：計算路徑總長的中點，取該點與切線角。文字框中心放在中點，`rot_deg` = 切線角；中點附近有已配對的 Vision 行時，字級用 Vision 校正。

- [ ] **Step 1：寫失敗測試**

```rust
#[test] fn shadow_writes_outer_shdw_with_emu_and_angle()
#[test] fn glow_precedes_outer_shadow_in_effect_list()
#[test] fn text_box_rotation_writes_xfrm_rot()            // 30° → rot="1800000"
#[test] fn zero_rotation_omits_rot()
#[test] fn text_path_label_sits_at_path_midpoint_with_tangent() // 水平線 → rot 0、中心在中點；垂直線 → rot 90
```

- [ ] **Step 2：**`cargo test -p n2p-ooxml && cargo test -p n2p-build nb3::`，預期失敗。
- [ ] **Step 3：**實作。
- [ ] **Step 4：**同 Step 2 的指令，預期 PASS。另重跑 Task 5 Step 5 的 `compat`，預期無修復提示。
- [ ] **Step 5：提交**：`git commit -m "feat(ooxml,build): 陰影／柔光效果與沿路徑文字的旋轉文字框"`

---

### Task 11：`n2p-cloud` NB3 用戶端（請求、快取、重試、計費）

**Files:**
- Create: `crates/n2p-cloud/src/layers.rs`、`crates/n2p-cloud/src/prompts/layers_standard.txt`（Task 2 定稿的通用指令）
- Modify: `crates/n2p-cloud/src/http.rs`（加入可指定逾時、能區分錯誤類型的單次請求）、`config.rs`（`DEFAULT_TEXT_MODEL = "gemini-3.5-flash-lite"`）、`lib.rs`

**Interfaces（Produces）：**

```rust
pub const NB3_MODEL: &str = "gemini-nano-banana-3";
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum LayersMode { Standard, Fine }
pub struct LayersConfig { pub mode: LayersMode, pub cache_dir: PathBuf }   // 與 CloudConfig 分開（計畫二的同意閘門包這層）
pub struct RequestPolicy { pub connect_timeout_secs: u32, pub max_time_secs: u32 }
pub const NB3_POLICY: RequestPolicy = RequestPolicy { connect_timeout_secs: 20, max_time_secs: 600 };
pub enum TransportError { Timeout, Status(u16, String), Io(String) }
pub trait Transport: Sync { fn post(&self, model: &str, api_key: &str, body: &Value, policy: &RequestPolicy) -> Result<Vec<u8>, TransportError>; }
pub struct CurlTransport;                               // 唯一呼叫 curl 的地方（計畫二可換 NSURLSession）
#[derive(Debug, Clone, Copy, Default, PartialEq)] pub struct Usage { pub prompt_tokens: u64, pub image_tokens: u64, pub other_tokens: u64 }
impl Usage { pub fn cost_usd(&self) -> f64; }
pub struct LayersResult { pub svg: String, pub usage: Usage, pub from_cache: bool, pub attempts: u32 }
pub enum LayersError { Fatal(String), Failed(String) }   // Fatal = 中止整份轉換；Failed = 本頁退回
pub fn build_layers_body(png: &[u8], prompt: &str) -> Value;
pub fn extract_svg(resp: &Value) -> Option<String>;      // 依 inlineData.mimeType == "image/svg+xml" 找 part，不依索引
pub fn parse_usage(resp: &Value) -> Usage;
pub fn fetch_layers(t: &dyn Transport, api_key: &str, cfg: &LayersConfig, png: &[u8], inventory: Option<&[String]>) -> Result<LayersResult, LayersError>;
pub fn inventory_elements(t: &dyn Transport, api_key: &str, text_model: &str, png: &[u8]) -> Result<Vec<String>, LayersError>; // 只在 Task 2 判定需要預掃時實作；否則不建立
pub struct Cache { dir: PathBuf }
impl Cache { pub fn key(model: &str, prompt: &str, png: &[u8]) -> String; // FNV-1a 64 位元十六進位，各段以 0x00 分隔
             pub fn get(&self, key: &str) -> Option<Value>; pub fn put(&self, key: &str, raw: &[u8]) -> io::Result<()>;
             pub fn purge_older_than(&self, age: Duration) -> io::Result<usize>; }
pub fn default_cache_dir() -> Option<PathBuf>;  // macOS: $HOME/Library/Caches/n2p/nb3；Windows: %LOCALAPPDATA%\n2p\cache\nb3
```

**策略：**
- **快取**：命中就直接回傳 `from_cache = true`，不呼叫網路。`put` 先寫 `{key}.json.tmp` 再 `rename`；`get` 解析失敗時刪檔並視為未命中。**原始回應先 `put` 再 `extract_svg`。**
- **逾時、5xx、回應缺 SVG**：重試 1 次，仍失敗回傳 `Failed`。
- **429**：等 30 秒（sleep 函式可注入，測試時不真的等）後重試 1 次。
- **400、401、403**：不重試，回傳 `Fatal`。錯誤訊息中的金鑰必須遮蔽（沿用 `redact_secret`）。
- **用量**：`image_tokens` 取 `usageMetadata.candidatesTokensDetails` 中 `modality == "IMAGE"` 的總和；`other_tokens = candidatesTokenCount − image_tokens + thoughtsTokenCount`。
- **Fine 模式的指令**：通用指令後加上 `"\nCreate exactly one separate layer for each of these elements:\n- {name}"`，每個元素一行，最多 30 個。

- [ ] **Step 1：寫失敗測試**（以 `FakeTransport { responses: Mutex<VecDeque<Result<Vec<u8>, TransportError>>>, calls: AtomicU32 }` 測試）

```rust
#[test] fn extract_svg_finds_part_by_mime_not_index()      // SVG 在 part 2 與 part 4 兩種回應都取到
#[test] fn missing_svg_retries_once_then_fails()           // 兩次都只有 PNG → Failed，calls == 2
#[test] fn timeout_retries_once_then_succeeds()            // [Timeout, Ok] → attempts == 2
#[test] fn auth_error_is_fatal_without_retry()             // Status(403) → Fatal，calls == 1
#[test] fn rate_limit_waits_then_retries_once()
#[test] fn cache_hit_skips_network()                       // 第二次呼叫 calls 不增加，from_cache == true
#[test] fn raw_response_is_cached_before_parsing()         // 回應缺 SVG 仍寫入快取（第二次不重送，直接 Failed）
#[test] fn truncated_cache_entry_is_a_miss()               // Review Focus 4
#[test] fn usage_cost_matches_formula()                    // prompt 1000、image 1680、candidates 2000、thoughts 100 → 0.0015+0.0504+0.003150
#[test] fn fatal_error_message_redacts_key()
#[test] fn default_text_model_is_flash_lite()
```

- [ ] **Step 2：**`cargo test -p n2p-cloud layers`，預期失敗。
- [ ] **Step 3：**實作。`CurlTransport` 由 `http.rs` 新增的 `pub(crate) fn post_once(model, api_key, body, policy) -> Result<Vec<u8>, TransportError>` 構成。curl 結束碼 28 對應 `Timeout`。HTTP 狀態碼的取得方式比照 `execute_once`。
- [ ] **Step 4：**`cargo test -p n2p-cloud`，預期全部 PASS（含既有 refine／inpaint 測試）。
- [ ] **Step 5：提交**：`git commit -m "feat(cloud): NB3 SVG_LAYERING 用戶端（快取、單次重試、計費）"`

---

### Task 12：Pipeline 與 CLI `--cloud-layers`

**Files:** Modify: `crates/n2p-pipeline/src/lib.rs`、`crates/n2p-cli/src/main.rs`

**Interfaces（Produces）：**
- `ConvertOptions` 新增 `pub cloud_layers: Option<n2p_cloud::LayersConfig>`（`#[cfg(feature = "cloud")]`）。
- `Progress::Layers { page: usize, total: usize, state: LayersState }`，其中 `enum LayersState { Uploading, Waiting, Cached, Done, Fallback }`。
- CLI 參數：
  - `--cloud-layers <standard|fine>`：需要金鑰，來源依序為 `--gemini-key`、`GEMINI_API_KEY`、已儲存的金鑰；必須搭配 `--extract-objects`，否則報錯。
  - `--gemini-model` 預設改為 `gemini-3.5-flash-lite`。

**規則：**
- 每頁先縮到寬 1920（CatmullRom，維持比例），編成 PNG。
- 用 `std::thread::scope` 開 3 個工作執行緒，從共用佇列取頁；所有頁取完才進入 build。
- 任一頁回傳 `Fatal`：取消其餘頁，回傳 `Error::Config(訊息)`。
- `progress` 回呼回傳 `false`（使用者取消）：不再取新頁，等進行中的請求結束後回傳 `Error::Cancelled`；已完成的回應保留在快取。
- `Failed` 或 SVG 解析失敗：該頁 `scene = None`，記錄 `Nb3Fallback(原因)`。
- 轉換開始時呼叫 `Cache::purge_older_than(7 天)`。
- CLI 結束時印出：
  - NB3 頁數；
  - 退回頁與原因；
  - token 與費用；
  - 固定一行「費用只計入已收到回應的呼叫；逾時或中斷的呼叫可能另有計費。」

- [ ] **Step 1：寫失敗測試**（`n2p-pipeline`，以 FakeTransport 注入；`convert_with_progress` 內部改呼叫 `convert_with_transport`，後者是 `pub(crate)` 測試接縫）

```rust
#[test] fn layers_mode_requires_extract_objects()
#[test] fn fatal_layers_error_aborts_conversion()
#[test] fn failed_page_falls_back_and_is_reported()
#[test] fn pages_are_fetched_at_most_three_at_a_time()     // FakeTransport 記錄同時進行數的最大值 == 3
#[test] fn upload_png_is_1920_wide()
#[test] fn cancel_stops_fetching_new_pages()
```

- [ ] **Step 2：**`cargo test -p n2p-pipeline`，預期失敗。
- [ ] **Step 3：**實作。
- [ ] **Step 4：**`cargo test --release --workspace`，預期全部 PASS；Global Constraints 的 appstore clippy 與 Fastfile 測試全過；`cargo xwin check --target x86_64-pc-windows-msvc -p n2p-cli`（Windows 快取路徑與 curl.exe 分支）無錯誤。
- [ ] **Step 5：提交**：`git commit -m "feat(pipeline,cli): --cloud-layers 逐頁送 NB3 拆解圖層"`

---

### Task 13：10 頁去留判定（付費，預估 US$3–6）與停止點 C

**Files:** Local only: `archive/nb3-eval/truth/`（補 5 頁）、`archive/nb3-eval/C/`、`ledger.csv`

- [ ] **Step 1：選 10 頁。**以 p1、p2、p5、p8、p12 為基礎，另從 18 頁中補 5 頁，使封面、分格漫畫、環形圖、多欄卡片、標註五類版面各至少 2 頁。補上新頁的真值檔。
- [ ] **Step 2：本機基準（免費）**：`convert --pages <10頁> --extract-objects -o ../archive/nb3-eval/local10.pptx`。
- [ ] **Step 3：NB3 標準模式（付費）**

```bash
GEMINI_API_KEY="$(security find-generic-password -s nblm2pptx-gemini -w)" caffeinate -i \
  cargo run --release -p n2p-cli -- convert "$NB3_DECK" --pages <10頁> --extract-objects --cloud-layers standard -o ../archive/nb3-eval/nb3-10.pptx
```
完成後把 CLI 報告的 token 與費用寫入帳本。

- [ ] **Step 4：**若 Task 2 判定需要精細模式，挑 3 頁以 `--cloud-layers fine` 再跑一次，並更新帳本。累計不得超過 US$18。
- [ ] **Step 5：評估**：`nb3-eval --pptx local10.pptx --pptx nb3-10.pptx [--pptx nb3-fine.pptx] --out ../archive/nb3-eval/C`；再跑 `compat --file nb3-10.pptx`。
- [ ] **Step 6：依設計文件 §8 判定。**四項全過才算通過：
  - 像素差：10 頁平均，NB3 ≤ 本機；
  - 文字 F1：10 頁平均，NB3 ≥ 本機；
  - 字級誤差中位數 ≤ 10%；
  - 可選取物件數：10 頁總和，NB3 ≥ 本機。
  
  同時以實測校正 `MIN_TEXT_COVERAGE` 與 `MAX_BAKED_OVERLAP`，結果寫回設計文件 §6.8 並提交。
- [ ] **Step 7：停止點 C。**向使用者回報下列內容，並詢問是否撰寫計畫二（GUI、同意畫面、鑰匙圈、App Store）：
  - 判定結果；
  - 每頁指標與退回原因；
  - 實際花費（含帳本累計）；
  - 對照圖。
