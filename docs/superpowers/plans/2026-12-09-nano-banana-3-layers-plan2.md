# Nano Banana 3 圖層模式：實作計畫二（取消、記憶體、鑰匙圈、同意閘門、GUI、App Store）

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在 GUI（獨立版與 App Store 版）提供 NB3 圖層模式，包含同意畫面、鑰匙圈金鑰、費用預估、逐頁進度、取消即終止請求、結果報告，並完成 0.3.0 的上架準備（設計文件 M5、M6）。

**Architecture:**
- **n2p-cloud**：
  - 新增 `Consent` 同意憑證型別；所有可連網的公開型別都必須持有它才能建立。
  - 新增 `keystore`：macOS 存鑰匙圈，其他平台存 0o600 檔案。
  - curl 傳輸可以中途終止。
- **n2p-pipeline**：
  - 等待雲端回應時定時送出心跳回呼，讓取消立即生效。
  - 各頁 SVG 暫存到磁碟，組頁時逐頁載入。
- **n2p-gui**：
  - 「雲端模式」區塊取代舊的語意精修與局部去字選項。
  - App Store 建置改為包含 cloud。

**Tech Stack:** Rust 2024 workspace（`macos-app/`）、eframe／egui 0.32、security-framework 3.7（macOS 鑰匙圈）、系統 curl、fastlane（本機）。

**Spec:** `docs/superpowers/specs/2026-12-09-nano-banana-3-layers-design.md`（§6.1、6.2、6.9–6.12、§7 M5–M6、§8 的 M4 決定）

**範圍：**
- 設計文件 M5、M6。
- 計畫一延後的兩項：
  - 取消時終止進行中的 curl（§6.2）；
  - 所有頁的 Scene 同時留在記憶體（計畫一 final review #9）。
- 順手修計畫一延後的小問題 #10a、#10b、#10c、#13b，各 Task 會註明。
- 物件數門檻已決定「接受 3/4 並揭露」（§8），本計畫只負責揭露文字。

**停止點（必須停下等使用者回覆）：**
- **審閱本計畫時**：確認 Task 7 的同意畫面文案與 Task 11 的發行說明。審閱時若有修改，以修改後的版本為準。
- **D**（Task 10）：使用者在沙盒版手動走過完整流程，約 US$1–2。這一次同時完成三件事：
  - M5 驗收；
  - M6 沙盒實測（curl、鑰匙圈、同意紀錄、快取）；
  - 審查用示範影片。
- **E**（收尾）：本機打包與檢查完成後停下。推送、合併、公證、上傳、送審、發布，都由使用者決定與執行。
- **全分支審查的時間點**：在 Task 9 之後、停止點 D 之前（不是執行技能預設的「最後一個 Task 之後」）。原因：停止點 D 的付費實測與示範影片，必須驗證審查修正後的版本。

**本計畫替使用者做的決定（審閱時請核對）：**
- `--cloud-layers` 不再接受 `--gemini-key`；語意精修與局部去字仍接受，但會印警告（Task 4）。
- 取消勾選雲端模式就刪除同意紀錄；下次勾選重新詢問（Task 7）。
- 某頁發生無法繼續的錯誤（例如金鑰無效）時，其他頁進行中的請求不終止，讓它們做完並寫入快取；只有使用者按取消才終止（Task 2）。
- 結果報告與發行說明只寫「標準模式對分格漫畫拆得較粗」，不寫「改用精細模式」。原因：精細模式從沒在分格漫畫頁實測過，快取中的精細 p8 物件數反而比標準少（12 對 22）。
- 計畫一延後的小問題 #11、#12a、#12b、#13a、#13c、#14、#16 不在本計畫範圍；#15（除錯環境變數會印出投影片文字）已由 App Store 版啟動時清除 `N2P_*` 處理。
- 版本號提升（Task 11）沒有獨立的停止點；它是本機提交，可以還原。

## Global Constraints

- **公開 repo**：
  - 程式、測試、fixture、計畫與提交訊息，都不得含私人簡報的文字、標題、圖片或衍生 SVG。
  - 私人輸出一律放 `archive/`（gitignored）。私人簡報路徑只存在 `archive/nb3-eval/deck-path.txt`。
  - GUI 實測與示範影片只用 `macos-app/fixtures/floyd.pdf`（2 頁）。
- **只留本機、永不提交**：
  - 這些檔案：`macos-app/fastlane/`、`macos-app/docs/APP_STORE.md`、`macos-app/scripts/store-screenshots.py`。
  - 提交步驟一律列出檔名，不用 `git add -A` 或 `git add .`。
- **不執行 `xtask compat --record`**：它會覆寫受版控的 `macos-app/fixtures/compat/manifest.json`。
- **App Store 建置**：
  - Task 6 之前，`appstore` 仍排除 cloud。
  - Task 6 起，`appstore = ["cloud"]`。
  - n2p-cloud 中可連網的公開型別（`CloudConfig`、`LayersConfig`、`CurlTransport`），自 Task 5 起都必須持有 `Consent` 才能建立。
  - 每個 Task 結束時：
    - `cargo clippy -p n2p-gui --no-default-features --features appstore --all-targets -- -D warnings` 必須乾淨；
    - 本機 `ruby fastlane/tests/upload_verified_test.rb` 必須全過。
- **工作目錄**：本計畫的指令與提交預設在 `macos-app/` 執行；只有 Task 9 的提交在 repo 根目錄執行。
- **每個 Task 的檢查**（在 `macos-app/` 執行）：
  - 該 crate 的 `cargo test -p <crate>`；
  - `cargo clippy --workspace --all-targets -- -D warnings`；
  - 上一條的 appstore clippy；
  - `cargo fmt --check`。
- **已知偶發失敗**：完整套件 `cargo test --release --workspace` 中，`n2p-ooxml` 的 `disallowing_design_import_reports_the_mismatch` 會偶發失敗（共用暫存檔，計畫一就有）。
  - 失敗時單獨重跑一次。
  - 連續兩次失敗才算真失敗。
- **金鑰**：
  - App 的鑰匙圈項目：服務 `com.yikai.nblm2pptx.gemini`、帳號 `api-key`。
  - 開發測試用金鑰在另一個項目 `nblm2pptx-gemini`。
    - 只以 `security find-generic-password -s nblm2pptx-gemini -w` 讀取，經環境變數 `GEMINI_API_KEY` 傳入。
    - 不得印出、寫檔，或放進命令列參數。
  - 自動測試不得讀寫真實鑰匙圈，因為授權視窗會卡住 `cargo test`。
  - 真實鑰匙圈只在兩處實測：Task 4 的手動步驟、停止點 D。
- **付費**：
  - 只有停止點 D 會產生費用，由使用者操作。
  - 本計畫的付費上限 US$3。
  - 每次付費操作後更新帳本 `archive/nb3-eval/ledger.csv`，欄位同計畫一。
  - 累計費用（目前 US$7.7020）達 US$11 時停止並詢問。
- **費用與時間常數**（§6.7、實測）：
  - 每頁費用：標準 US$0.35–0.62，精細 US$0.6–1.0。
  - 每頁耗時 90–330 秒；同時處理 3 頁。
- **GUI 操作**：
  - 代理不點擊 GUI，不截全螢幕；只用 `N2P_GUI_SCREENSHOT_DIR` 截本視窗。
  - 代理可以結束自己啟動的開發版行程，但不得強制結束使用者的 App。
- **推送、合併、上傳、送審、發布**：一律在停止點 E 由使用者決定。推送前須先改寫 1ae0702 的歷史（使用者已核准）。
- **網路字串**：`n2p-svgscene` 與 `n2p-build::nb3` 不得含網路 URL 字串（沿用計畫一）。
- **註解與提交訊息**：繁體中文，沿用 `feat(scope): …` 格式，結尾加 `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`。
- **介面文字**：本計畫以「」或程式碼區塊給出的介面文字，一律照抄。

## Review Focus

1. **「兩者」模式**：
   - 只有物件版帶 `cloud_layers`，標準版完全不連網。
   - 轉換前確認的頁數只算「物件版且會轉換」的工作；「已存在跳過」與「PowerPoint 開著而跳過」不算。
   - 測試在 Task 6、Task 8。
2. **三個工作執行緒都在等待回應時按取消**：應在數秒內結束並終止 curl，不等到 600 秒逾時。測試在 Task 1、Task 2。
3. **舊 `cloud.json` 搬進鑰匙圈時寫入失敗**：保留舊檔，金鑰不遺失，下次啟動再試。測試在 Task 4。
4. **同意紀錄**：
   - 取消勾選即撤回；
   - 重開 App 時依紀錄還原；
   - 紀錄檔損壞或缺標記，視為未同意。
   - 測試在 Task 5、Task 6。
5. **SVG 暫存資料夾**：
   - 權限是 0o700，裡面的檔案是 0o600；
   - 被丟棄（drop）時整個資料夾刪除；
   - App 被強制結束而殘留的資料夾，會被 7 天清理與「清除雲端快取」刪除，同意畫面「最多 7 天」的承諾才成立。
   - 測試在 Task 3。

---

## 檔案結構

| 檔案 | 責任 |
| :--- | :--- |
| `crates/n2p-cloud/src/http.rs`（改） | `post_once` 可中止：spawn＋輪詢、金鑰經 stdin 傳給 curl、結束碼分類 |
| `crates/n2p-cloud/src/layers.rs`（改） | `Transport::post_cancellable`、`CurlTransport::new(&Consent)`、`LayersConfig::new` |
| `crates/n2p-cloud/src/keystore.rs`（新） | `SecretStore`、`FileStore`、`KeychainStore`（macOS）、`migrate_legacy` |
| `crates/n2p-cloud/src/consent.rs`（新） | `Consent`、`ConsentRecord`、`CONSENT_MARKER`、feature `cli` 的指令列憑證 |
| `crates/n2p-cloud/src/config.rs`（改） | `CloudConfig::new(key, consent)`；金鑰存取改走 keystore |
| `crates/n2p-pipeline/src/cloud_layers.rs`（改） | 心跳、`Stoppable` 改呼叫 `post_cancellable`、SVG 暫存 |
| `crates/n2p-pipeline/src/spill.rs`（新） | `SpillDir`、`SvgFile`（實作 `n2p_build::SceneSource`） |
| `crates/n2p-pipeline/src/lib.rs`（改） | `Progress::Heartbeat`、`page_count`、金鑰檢查、逐頁載入、`CACHE_MAX_AGE` 公開 |
| `crates/n2p-build/src/lib.rs`（改） | `SceneSource` trait；`PageInput.scene` 改為來源，組頁時才載入 |
| `crates/n2p-cli/src/main.rs`、`Cargo.toml`（改） | 金鑰來源、`--gemini-key` 棄用、啟用 `n2p-cloud/cli` |
| `crates/n2p-gui/src/model.rs`（改） | 雲端設定、`convert_options`、費用預估、`JobProgress`、`LayersBoard`、報告文字 |
| `crates/n2p-gui/src/app.rs`（改） | 雲端模式區塊、同意畫面、確認畫面、進度與報告顯示、清除快取 |
| `crates/n2p-gui/src/{worker,debug}.rs`、`Cargo.toml`（改） | 不轉送心跳；`N2P_GUI_NB3`、`N2P_GUI_KEY_ENV`；`appstore = ["cloud"]` |
| `PRIVACY.md`、`README*.md`、`macos-app/README.md`（改） | 選用雲端模式的說明 |
| 本機：`macos-app/fastlane/Fastfile`、`fastlane/tests/upload_verified_test.rb`、`macos-app/docs/APP_STORE.md` | T8b／T18b 改查同意閘門標記；審查備註 |

---

### Task 1：可中止的 curl 傳輸

**Files:** Modify `crates/n2p-cloud/src/http.rs`、`crates/n2p-cloud/src/layers.rs`

**Interfaces（Produces）：**
- `Transport` 新增有預設實作的方法：
  ```rust
  fn post_cancellable(&self, model: &str, api_key: &str, body: &Value,
                      policy: &RequestPolicy, stop: &AtomicBool) -> Result<Vec<u8>, TransportError>
  ```
  - 預設實作：`stop` 已設下時回傳 `Err(TransportError::Cancelled)`，否則呼叫 `post`。
- `CurlTransport`：
  - 覆寫 `post_cancellable`，呼叫 `http::post_once(model, api_key, body, policy, Some(stop))`；
  - `post` 改呼叫 `post_once(..., None)`。
- `pub(crate) fn post_once(model: &str, api_key: &str, body: &Value, policy: &RequestPolicy, stop: Option<&AtomicBool>) -> Result<Vec<u8>, TransportError>`
- 私有輔助函式（供測試）：
  - `fn wait_or_kill(child: &mut Child, stop: Option<&AtomicBool>, poll: Duration) -> io::Result<Option<ExitStatus>>`
    - 每隔 `poll` 檢查一次。
    - `stop` 設下時 `kill` 子行程並 `wait` 回收，回傳 `Ok(None)`。
  - `fn curl_args(policy: &RequestPolicy, req: &Path, resp: &Path, url: &str) -> Vec<OsString>`
  - `enum CurlOutcome { Body, Timeout, CurlFailed, HttpError }`
  - `fn classify(exit_ok: bool, exit_code: Option<i32>, http_status: u16) -> CurlOutcome`

**規則：**
- 輪詢間隔 `POLL = 100 ms`。
- stdout 只有 `-w` 印的狀態碼，stderr 只有錯誤訊息，所以輪詢期間不讀管線也不會塞滿。
- **金鑰改由 stdin 傳入**（修 #10b：行程被終止時，含金鑰的設定檔會殘留）：
  - 參數含 `--config -`；
  - 程式把 `format_curl_config(api_key)` 寫進子行程的 stdin，然後關閉 stdin；
  - 不再建立含金鑰的暫存設定檔；
  - 請求本體仍用 0o600 暫存檔。
- **結束碼分類**（修 #13b：收到 200 標頭後逾時，曾被當成成功）：

  | `exit_ok` | `exit_code` | `http_status` | 結果 |
  | :--- | :--- | :--- | :--- |
  | true | 0 | 2xx | `Body` |
  | true | 0 | 非 2xx | `HttpError` |
  | false | 28 | 任何 | `Timeout` |
  | false | 其他 | 任何 | `CurlFailed` |

- **對應的錯誤值**：
  - `HttpError` → `TransportError::Status(code, 遮蔽金鑰後的訊息)`；
  - `CurlFailed` → `TransportError::Io("curl 結束碼 {code:?}：{遮蔽金鑰後的 stderr}")`；
  - 被終止 → `TransportError::Cancelled`。
- 舊的 `execute_once`（語意精修、局部去字，只剩 CLI 使用）不改。

- [ ] **Step 1：寫失敗測試**

  `http.rs` 的 tests：
  ```rust
  #[cfg(unix)] #[test] fn stop_flag_kills_a_running_child()
  // spawn("/bin/sleep", "30")；另一執行緒 200 ms 後設 stop
  // wait_or_kill(&mut child, Some(&stop), POLL) == Ok(None)；耗時 < 5 s；之後 child.try_wait() 為 Ok(Some(_))
  #[cfg(unix)] #[test] fn finished_child_returns_its_status()
  // "/usr/bin/true" → Ok(Some(status))，status.success()
  #[test] fn timeout_after_headers_is_a_timeout()
  // classify(false, Some(28), 200) == Timeout；classify(false, Some(28), 0) == Timeout
  #[test] fn exit_codes_are_classified()
  // classify(true, Some(0), 200) == Body；classify(true, Some(0), 429) == HttpError
  // classify(false, Some(7), 0) == CurlFailed；classify(false, Some(56), 200) == CurlFailed
  #[test] fn the_key_never_appears_in_curl_arguments()
  // curl_args(...) 含相鄰的 "--config"、"-"；沒有任何參數含 "x-goog-api-key"
  ```

  `layers.rs` 的 tests：
  ```rust
  #[test] fn default_post_cancellable_refuses_after_stop()
  // FakeTransport、stop = true → Err(Cancelled)；FakeTransport 收到 0 次請求
  ```
- [ ] **Step 2：** 執行 `cargo test -p n2p-cloud`。預期：編譯失敗（`wait_or_kill`、`classify`、`curl_args`、`post_cancellable` 尚未定義）。
- [ ] **Step 3：** 依上面的規則實作。
- [ ] **Step 4：** 執行 `cargo test -p n2p-cloud`。預期：全部 PASS。Global Constraints 的檢查全過。
- [ ] **Step 5：提交**
  ```bash
  git add crates/n2p-cloud/src/http.rs crates/n2p-cloud/src/layers.rs
  git commit -m "feat(cloud): 取消時終止進行中的 curl；金鑰改由 stdin 傳入"
  ```

---

### Task 2：等待雲端回應時，取消立即生效

**Files:** Modify `crates/n2p-pipeline/src/lib.rs`、`crates/n2p-pipeline/src/cloud_layers.rs`、`crates/n2p-gui/src/worker.rs`、`crates/n2p-gui/src/model.rs`

**Interfaces：**
- Consumes：Task 1 的 `Transport::post_cancellable`。
- Produces：
  - 新的進度事件 `Progress::Heartbeat`，文件註解：「等待雲端回應期間每 250 ms 一次；回呼回傳 `false` 即取消，進行中的請求會被終止。」
  - `Stoppable` 改為帶兩個旗標：`stop`（不再送出新請求）與 `kill`（終止進行中的請求）。`post` 在 `stop` 已設下時回傳 `Err(TransportError::Cancelled)`，否則呼叫 `self.inner.post_cancellable(model, api_key, body, policy, self.kill)`。

**規則：**
- `fetch_scenes` 的主迴圈改用 `rx.recv_timeout(HEARTBEAT)`，`HEARTBEAT = 250 ms`：
  - 逾時：呼叫 `progress(Progress::Heartbeat)`。
  - `Disconnected`：結束迴圈。
- 任何進度回呼（含心跳）回傳 `false`：設 `cancelled = true`，並同時設下 `stop` 與 `kill`。
- 某頁發生無法繼續的錯誤（`PageResult::Fatal`）：只設 `stop`，不設 `kill`。其他頁進行中的請求可能已經計費，讓它們做完並寫入快取，重跑時就不必重送。
- CLI 不變；它只印 `Layers` 事件。
- GUI `worker.rs`：心跳不轉送成 `Event::Progress`，只用來回報是否取消。
- `model.rs` 的 `progress_fraction` 加一個 `Progress::Heartbeat` 分支，回傳 `(0.0, String::new())`，並註明「worker 不轉送」。Task 8 會改用 `JobProgress` 取代整個函式。

- [ ] **Step 1：寫失敗測試**（`cloud_layers.rs`）
  ```rust
  #[test] fn cancel_while_every_worker_waits_returns_promptly()
  // BlockingTransport：post_cancellable 每 10 ms 檢查 stop，設下後計數並回傳 Cancelled；post 直接 panic
  // 3 頁；progress 第一次收到 Heartbeat 時回傳 false
  // fetch_scenes(...) 為 Err(Error::Cancelled)；耗時 < 5 s；BlockingTransport 計到 3 次被取消的請求
  #[test] fn heartbeats_are_sent_while_waiting()
  // 600 ms 後才回傳成功的替身（沿用本檔測試現有的成功回應）；progress 一律回傳 true
  // 至少收到 1 次 Progress::Heartbeat；結果為 Ok
  #[test] fn fatal_error_lets_in_flight_requests_finish()
  // 第 1 頁立即回傳 HTTP 401（Fatal）；第 2 頁 300 ms 後回傳成功（沿用本檔現有的成功回應）
  // 結果為 Err(Error::Config(_))；第 2 頁的請求沒有被終止；快取資料夾中有第 2 頁的回應
  ```
- [ ] **Step 2：** 執行 `cargo test -p n2p-pipeline`。預期：編譯失敗（`Progress::Heartbeat` 尚未定義）。
- [ ] **Step 3：** 依上面的規則實作。
- [ ] **Step 4：** 執行 `cargo test -p n2p-pipeline` 與 `cargo test -p n2p-gui`。預期：全部 PASS。Global Constraints 的檢查全過。
- [ ] **Step 5：提交**
  ```bash
  git add crates/n2p-pipeline/src/lib.rs crates/n2p-pipeline/src/cloud_layers.rs crates/n2p-gui/src/worker.rs crates/n2p-gui/src/model.rs
  git commit -m "feat(pipeline): 等待雲端回應時送出心跳回呼，取消立即生效"
  ```

---

### Task 3：各頁 SVG 暫存到磁碟，組頁時逐頁載入

**Files:**
- Create `crates/n2p-pipeline/src/spill.rs`
- Modify `crates/n2p-build/src/lib.rs`（含建立 `PageInput` 的測試）、`crates/n2p-pipeline/src/lib.rs`、`crates/n2p-pipeline/src/cloud_layers.rs`、`crates/n2p-cloud/src/layers.rs`

**Interfaces（Produces）：**
- n2p-build：
  ```rust
  /// 一頁 NB3 場景的來源。組到這一頁時才呼叫 `load`，組完即釋放場景。
  pub trait SceneSource: Sync {
      fn load(&self) -> std::result::Result<n2p_svgscene::Scene, String>;
  }
  impl SceneSource for n2p_svgscene::Scene   // 回傳複本（給測試與小型呼叫端）
  pub struct PageInput<'a> { /* 其餘不變 */ pub scene: Option<&'a dyn SceneSource> }
  ```
- n2p-pipeline 的 `spill.rs`：
  - `pub(crate) struct SpillDir`
    - `create_in(base: &Path) -> std::io::Result<Self>`：在 `base` 下建立 `n2p-nb3-{pid}-{nanos}`（`base` 不存在時先建立），Unix 權限 0o700。
    - `write(&self, index: usize, svg: &str) -> std::io::Result<SvgFile>`：寫入 `p{index}.svg`，Unix 權限 0o600。
    - `Drop`：遞迴刪除整個資料夾，忽略錯誤。
  - `pub(crate) struct SvgFile { path: PathBuf }`，實作 `SceneSource`：讀檔後呼叫 `crate::parse_scene`；讀檔失敗回傳 `"read: {e}"`。
- `SceneSlot` 改為 `Option<std::result::Result<SvgFile, String>>`。
- `fetch_scenes(t, layers, images, skip, spill: &SpillDir, progress)`：
  - 解析成功後，把 SVG 文字寫進 `spill`，`PageResult::Scene` 改帶 `SvgFile`，解析出的場景直接丟棄。
  - 寫檔失敗：該頁退回本機，原因 `"暫存 SVG：{e}"`。
- `--nb3-svg-dir`（開發用）不再預先解析：檔案存在就給 `SvgFile`，解析留到組頁時。

**規則：**
- 組頁迴圈：`input.scene` 有值時先 `load()`。
  - `Ok(scene)`：走 `nb3::build_scene_page`。
  - `Err(reason)`：走本機 `build_page`，並把該頁的 `source` 設為 `PageSource::Nb3Fallback(reason)`。
- `SpillDir` 在 `convert_with_transport` 裡、`cloud_layers` 有值時建立，位置是 `layers.config.cache_dir.join("spill")`，存活到組頁結束。失敗與取消時靠 `Drop` 清除。
- n2p-cloud 的 `Cache::purge_older_than` 另外刪除 `cache_dir/spill/` 底下修改時間早於期限的資料夾，每刪一個資料夾計 1。這樣 App 被強制結束而殘留的暫存，也會被 7 天清理與「清除雲端快取」刪除。

- [ ] **Step 1：寫失敗測試**

  n2p-build：
  ```rust
  #[test] fn scenes_load_one_page_at_a_time()
  // 3 頁；每頁的 RecordingSource 在 load 時把 "load {i}" 推進共用 Vec；progress 回呼推 "progress {i}"
  // 斷言順序 == ["progress 0","load 0","progress 1","load 1","progress 2","load 2"]
  #[test] fn failed_scene_load_falls_back_with_the_reason()
  // 來源回傳 Err("read: gone") → report.pages[0].source == PageSource::Nb3Fallback("read: gone".into())
  ```

  n2p-pipeline：
  ```rust
  #[test] fn fetched_pages_are_kept_on_disk()
  // 以成功替身取 2 頁 → scenes[i] 為 Some(Ok(file))；file.path 存在且位於 spill 資料夾內
  #[test] fn spill_dir_is_private_and_removed_on_drop()
  // Unix：資料夾 0o700、檔案 0o600；drop 後資料夾不存在
  ```

  n2p-cloud：
  ```rust
  #[test] fn purge_also_removes_stale_spill_folders()
  // 建立 cache_dir/spill/n2p-nb3-x/p0.svg
  // purge_older_than(1 小時) → 資料夾保留；purge_older_than(Duration::ZERO) → 回傳值含這 1 個、資料夾不存在
  ```
- [ ] **Step 2：** 執行 `cargo test -p n2p-build -p n2p-pipeline -p n2p-cloud`。預期：編譯失敗（`SceneSource`、`SpillDir` 尚未定義），且 `purge_also_removes_stale_spill_folders` FAIL。
- [ ] **Step 3：** 依上面的規則實作。
- [ ] **Step 4：** 執行 `cargo test --release --workspace`。預期：全部 PASS。Global Constraints 的檢查全過。
- [ ] **Step 5：快取重跑與記憶體量測**（免費，只讀快取）
  ```bash
  NB3_DECK="$(cat ../archive/nb3-eval/deck-path.txt)"
  cargo build --release -q -p n2p-cli
  GEMINI_API_KEY="AQ.invalid-cache-only-run" /usr/bin/time -l target/release/n2p convert "$NB3_DECK" \
    --pages 1,2,3,4,5,7,8,12,16,18 --extract-objects --cloud-layers standard \
    -o ../archive/nb3-eval/C/mem-after.pptx > ../archive/nb3-eval/C/mem-after.log 2> ../archive/nb3-eval/C/mem-after.time
  ```
  - 預期：`mem-after.log` 中 NB3 頁為 `[1, 2, 7, 8, 12, 16, 18]`，費用 `US$0.0000`。
  - 把 `maximum resident set size` 與 `peak memory footprint` 寫入帳本的備註，與 2026-12-09 的基準並列：

    | 執行 | maximum resident set size | peak memory footprint |
    | :--- | ---: | ---: |
    | NB3（基準） | 2,450,849,792 | 2,773,912,456 |
    | 本機流程（基準） | 1,743,470,592 | 2,170,980,728 |

  - 只記錄，不設通過門檻。原因：10 頁時的尖峰可能出在取回階段（三個工作執行緒同時解析 30–153 MB 的回應）。這個 Task 要解決的是「頁數越多、記憶體越大」，那部分由 Step 1 的載入順序測試證明。
- [ ] **Step 6：回歸評估**（免費）
  ```bash
  cargo run --release -p xtask -- nb3-eval --pdf "$NB3_DECK" --pages 1,2,3,4,5,7,8,12,16,18 \
    --pptx ../archive/nb3-eval/C/mem-after.pptx --truth-dir ../archive/nb3-eval/truth --out ../archive/nb3-eval/C/eval-mem
  ```
  預期：NB3 頁（1、2、7、8、12、16、18）的逐頁指標與 `archive/nb3-eval/C/eval-h` 相同。退回頁 p3、p4、p5 走本機流程，結果本來就不固定，可能有少量差異。
- [ ] **Step 7：提交**
  ```bash
  git add crates/n2p-build/src/lib.rs crates/n2p-pipeline/src/spill.rs crates/n2p-pipeline/src/lib.rs crates/n2p-pipeline/src/cloud_layers.rs crates/n2p-cloud/src/layers.rs
  git commit -m "refactor(build,pipeline): NB3 場景暫存到磁碟，組頁時逐頁載入"
  ```
  若 n2p-build 的其他測試檔也因 `PageInput` 改動而修改，一併列出檔名加入。

---

### Task 4：金鑰改存鑰匙圈

**Files:**
- Create `crates/n2p-cloud/src/keystore.rs`
- Modify `crates/n2p-cloud/src/{config.rs,lib.rs}`、`crates/n2p-cloud/Cargo.toml`、`crates/n2p-cli/src/main.rs`

**Interfaces（Produces）：**
```rust
pub trait SecretStore {
    fn get(&self) -> Result<Option<String>>;
    fn set(&self, key: &str) -> Result<()>;
    fn delete(&self) -> Result<()>;            // 項目不存在也回傳 Ok
}
pub struct FileStore { /* path */ }            // FileStore::new(path)；沿用現有的 0o600 原子寫入
#[cfg(target_os = "macos")]
pub struct KeychainStore { /* service: String */ }  // 帳號固定為 KEYCHAIN_ACCOUNT
#[cfg(target_os = "macos")]
impl KeychainStore {
    pub fn app() -> Self;                         // 服務 KEYCHAIN_SERVICE
    pub fn with_service(service: &str) -> Self;   // 手動測試用其他服務名
}
pub const KEYCHAIN_SERVICE: &str = "com.yikai.nblm2pptx.gemini";
pub const KEYCHAIN_ACCOUNT: &str = "api-key";
pub fn migrate_legacy(legacy: &dyn SecretStore, target: &dyn SecretStore) -> Result<bool>;
```
- 保留既有的三個函式名稱：`load_saved_key() -> Option<String>`、`save_key(&str) -> Result<()>`、`clear_saved_key() -> Result<()>`。
  - **macOS**：
    - `load_saved_key` 先執行 `migrate_legacy(&FileStore::new(config_path()?), &KeychainStore::app())`。搬移失敗時，在 stderr 印一行警告，並回傳舊檔裡的金鑰。
    - 搬移之後再讀鑰匙圈。
    - `save_key` 寫入鑰匙圈；`clear_saved_key` 刪除鑰匙圈項目。
  - **其他平台**：使用 `FileStore::new(config_path()?)`。
- 新的錯誤 `Error::Keychain(String)`：訊息只含 OSStatus 與說明，不含金鑰。
- CLI 純函式（供測試）：
  ```rust
  fn resolve_key(flag: Option<&str>, env: Option<String>, saved: impl FnOnce() -> Option<String>,
                 feature: &str, for_layers: bool) -> anyhow::Result<String>
  ```

**規則：**
- `security-framework = "3.7"` 只加在 `[target.'cfg(target_os = "macos")'.dependencies]`。
- 鑰匙圈找不到項目（`errSecItemNotFound`，-25300）：`get` 回傳 `Ok(None)`，`delete` 回傳 `Ok(())`。
- `migrate_legacy` 的流程：
  1. `legacy.get()` 有值時，呼叫 `target.set`。
  2. 寫入成功後，才呼叫 `legacy.delete()`，回傳 `Ok(true)`。
  3. `target.set` 失敗時回傳錯誤，舊檔保留。
  4. 舊檔沒有值時回傳 `Ok(false)`。
- 本機現況（2026-12-09 檢查）：`~/Library/Application Support/com.yikai.nblm2pptx/cloud.json` 不存在，所以開發機上的第一次執行不會搬移任何金鑰。
- **CLI 金鑰來源**依序為 `--gemini-key`、`GEMINI_API_KEY`、`load_saved_key()`（修 #10a）：
  - `--cloud-layers` 搭配 `--gemini-key` 時拒絕：「`--cloud-layers` 不接受 `--gemini-key`：金鑰會留在 shell 歷史與行程清單。請改用環境變數 GEMINI_API_KEY，或在 App 中存入金鑰。」
  - `--cloud-refine`、`--cloud-inpaint` 仍接受 `--gemini-key`，但在 stderr 印「警告：`--gemini-key` 會讓金鑰留在 shell 歷史與行程清單，建議改用環境變數 GEMINI_API_KEY。」
  - 三個來源都沒有時：「啟用 {feature} 需要金鑰：請設定環境變數 GEMINI_API_KEY，或在 App 中存入金鑰。」（不再推薦 `--gemini-key`）
  - `--gemini-key` 的說明文字加上「（不建議使用）」。

- [ ] **Step 1：寫失敗測試**

  `keystore.rs`：用測試專用的 `MemStore` 與 `FailStore`，不碰真實鑰匙圈。
  ```rust
  #[test] fn file_store_roundtrip_is_private()
  // set → get == Some；Unix 權限 0o600；delete 後 get == None；再 delete 仍為 Ok
  #[test] fn migration_moves_the_key_and_removes_the_file()
  // legacy = FileStore（有金鑰）、target = MemStore → Ok(true)；target 有金鑰；舊檔不存在
  #[test] fn failed_migration_keeps_the_legacy_file()
  // target = FailStore → Err；舊檔仍有金鑰
  #[test] fn nothing_to_migrate()
  // 舊檔不存在 → Ok(false)
  #[cfg(target_os = "macos")] #[test] #[ignore = "寫入真實鑰匙圈，只手動執行"]
  fn keychain_roundtrip()
  // KeychainStore::with_service("com.yikai.nblm2pptx.gemini.test")；set、get、delete；最後 get == None
  ```

  CLI：
  ```rust
  #[test] fn layers_refuse_the_key_flag()
  // resolve_key(Some("k"), None, || None, "`--cloud-layers`", true) 為 Err，訊息含 "GEMINI_API_KEY"
  #[test] fn env_key_wins_over_saved_key()
  // env = Some("e") → Ok("e")；saved 閉包不被呼叫
  #[test] fn missing_key_message_does_not_recommend_the_flag()
  // 三個來源都沒有 → Err，訊息不含 "--gemini-key"
  ```
- [ ] **Step 2：** 執行 `cargo test -p n2p-cloud -p n2p-cli`。預期：編譯失敗。
- [ ] **Step 3：** 依上面的規則實作。`config.rs` 中原有的金鑰檔測試，搬到 `keystore.rs` 改測 `FileStore`。
- [ ] **Step 4：** 執行 `cargo test -p n2p-cloud -p n2p-cli`。預期：全部 PASS。Global Constraints 的檢查全過。另執行 `cargo xwin check --target x86_64-pc-windows-msvc -p n2p-cli`，預期沒有錯誤（Windows 走 `FileStore` 分支）。
- [ ] **Step 5：手動鑰匙圈實測**
  1. 執行 `cargo test -p n2p-cloud -- --ignored keychain_roundtrip`。預期：PASS，沒有授權視窗。
  2. 執行 `security find-generic-password -s com.yikai.nblm2pptx.gemini.test`。預期：結束碼 44（找不到項目）。
- [ ] **Step 6：提交**
  ```bash
  git add crates/n2p-cloud/src/keystore.rs crates/n2p-cloud/src/config.rs crates/n2p-cloud/src/lib.rs crates/n2p-cloud/Cargo.toml crates/n2p-cli/src/main.rs Cargo.lock
  git commit -m "feat(cloud,cli): 金鑰改存 macOS 鑰匙圈並搬移舊檔；--cloud-layers 不接受 --gemini-key"
  ```

---

### Task 5：同意憑證型別

**Files:**
- Create `crates/n2p-cloud/src/consent.rs`
- Modify：
  - `crates/n2p-cloud/src/{config.rs,layers.rs,lib.rs}`、`crates/n2p-cloud/Cargo.toml`
  - `crates/n2p-cli/{Cargo.toml,src/main.rs}`
  - `crates/n2p-pipeline/src/{lib.rs,cloud_layers.rs}`
  - `crates/n2p-gui/src/{model.rs,app.rs}`

**Interfaces（Produces）：**
```rust
pub const CONSENT_MARKER: &str = "n2p-cloud-consent-v1";
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consent(());                          // 只能由下列函式取得
pub struct ConsentRecord { /* path */ }
impl ConsentRecord {
    pub fn at(path: impl Into<PathBuf>) -> Self;
    pub fn default_location() -> Option<Self>;   // 與 config_path() 同資料夾的 cloud-consent.json
    pub fn load(&self) -> Option<Consent>;       // 檔案存在，且 JSON 欄位 "marker" 等於 CONSENT_MARKER
    pub fn grant(&self) -> Result<Consent>;      // 寫入 {"marker": CONSENT_MARKER, "granted_at": <Unix 秒>}，0o600 原子寫入
    pub fn revoke(&self) -> Result<()>;          // 刪除檔案；不存在也回傳 Ok
}
#[cfg(feature = "cli")]
impl Consent { pub fn from_command_line_flag() -> Self }   // 使用者明確下了 --cloud-* 旗標
```
- **需要 `Consent` 才能建立的型別**：
  - `CloudConfig::new(api_key: impl Into<String>, consent: Consent) -> Self`：新增私有欄位 `consent`，並移除 `impl Default`。
  - `LayersConfig::new(mode: LayersMode, cache_dir: PathBuf, consent: Consent) -> Self`：`mode`、`cache_dir` 仍為 `pub`，新增私有欄位 `consent` 與 `pub fn consent(&self) -> &Consent`。
  - `CurlTransport::new(consent: &Consent) -> Self`：內含一份私有的 `Consent`。
- **feature `cli`**：n2p-cloud 新增 `cli = []`，只有 n2p-cli 啟用：
  ```toml
  n2p-cloud = { path = "../n2p-cloud", features = ["cli"] }
  ```
- **n2p-pipeline 的傳輸**：
  - `convert_with_progress` 只在 `options.cloud_layers` 有值時建立 `CurlTransport::new(layers.config.consent())`。
  - 其他情況傳入私有的 `Offline` 傳輸，它的 `post` 回傳 `TransportError::Io("未啟用雲端".into())`。
- **金鑰檢查**（修 #10c）：`convert_with_transport` 一開始就檢查 `cloud_layers` 的金鑰，在點陣化之前回傳錯誤。
  - 不合格的條件：去頭尾空白後為空，或含任何空白或控制字元。
  - 回傳 `Error::Config("NB3 金鑰是空的或格式不對".into())`。

**規則：**
- **GUI 不能取得指令列憑證**：GUI 不啟用 `cli` feature。`cargo clippy -p n2p-gui --no-default-features --features appstore` 只建置 n2p-gui 這一條相依鏈，所以 GUI 程式若呼叫 `from_command_line_flag`，這項檢查會編譯失敗。
- **不寫對應的 doctest**：不要寫「沒有 `cli` 時 `from_command_line_flag` 無法編譯」的 doctest。`cargo test --workspace` 會合併 feature 而啟用 `cli`，那個測試反而會失敗。
- **GUI 刪除舊的「雲端極致模式」選項**（規格 §6.1：這兩個選項從 GUI 移除，CLI 保留）。要刪除的項目：
  - `cloud_refine`、`cloud_inpaint`、`gemini_api_key`、`remember_api_key`、`gemini_model` 欄位；
  - `cloud_missing_key` 與「開始轉換」按鈕上對它的檢查；
  - `app.rs` 的整個雲端區塊，以及啟動時讀取金鑰的程式；
  - 測試 `cloud_settings_require_api_key_and_propagate_to_options`。

  這個 Task 結束時，GUI 沒有任何雲端功能。Task 6、7 再加回 NB3。
- **CLI 取得憑證**：
  - `--cloud-refine`、`--cloud-inpaint` 使用 `CloudConfig::new(key, Consent::from_command_line_flag())`；
  - `--cloud-layers` 使用 `LayersConfig::new(mode, cache_dir, Consent::from_command_line_flag())`。
- **既有測試**：建立這些型別的既有測試，改用憑證：
  - n2p-cloud 內部：`pub(crate)` 的測試輔助函式。
  - 其他 crate：`ConsentRecord::at(暫存路徑).grant()`。

- [ ] **Step 1：寫失敗測試**

  `consent.rs`：
  ```rust
  #[test] fn no_record_means_no_consent()
  // ConsentRecord::at(暫存路徑).load() == None
  #[test] fn grant_then_load_then_revoke()
  // grant → load == Some；Unix 權限 0o600；revoke → load == None；再 revoke 仍為 Ok
  #[test] fn record_without_the_marker_is_not_consent()
  // 檔案內容為 {"marker":"other"}，或不是 JSON → load == None
  ```

  `lib.rs` 的文件註解加 compile_fail doctest，各自單獨一個區塊：
  ```rust
  let _ = n2p_cloud::Consent(());
  let _ = n2p_cloud::LayersConfig { mode: n2p_cloud::LayersMode::Standard, cache_dir: "x".into() };
  let _ = n2p_cloud::CurlTransport;
  let _ = n2p_cloud::CloudConfig { api_key: String::new(), text_model: String::new(),
                                   image_model: String::new(), use_generative_inpaint: false };
  ```
  再加一個會編譯成功的 doctest：`ConsentRecord::at(...).load()` 與 `LayersConfig::new(...)` 的正常用法。它證明 compile_fail 失敗的原因是缺憑證，不是拼錯字。

  n2p-pipeline：
  ```rust
  #[test] fn bad_key_stops_before_any_request()
  // 金鑰 ""、"  "、"a b"、"a\nb" → Err(Error::Config(_))；FakeTransport 收到 0 次請求
  ```
- [ ] **Step 2：** 執行 `cargo test -p n2p-cloud -p n2p-pipeline`。預期：編譯失敗。
- [ ] **Step 3：** 依上面的規則實作，並修改所有建立這些型別的地方。
- [ ] **Step 4：** 執行 `cargo test --release --workspace`。預期：全部 PASS。Global Constraints 的檢查全過，其中 appstore clippy 這時仍不含 cloud。
- [ ] **Step 5：提交**
  ```bash
  git add crates/n2p-cloud/src/consent.rs crates/n2p-cloud/src/config.rs crates/n2p-cloud/src/layers.rs crates/n2p-cloud/src/lib.rs crates/n2p-cloud/Cargo.toml crates/n2p-cli/Cargo.toml crates/n2p-cli/src/main.rs crates/n2p-pipeline/src/lib.rs crates/n2p-pipeline/src/cloud_layers.rs crates/n2p-gui/src/model.rs crates/n2p-gui/src/app.rs Cargo.lock
  git commit -m "feat(cloud): 可連網的型別必須持有同意憑證；GUI 移除舊雲端選項"
  ```

---

### Task 6：GUI 雲端設定；App Store 建置納入 cloud

**Files:**
- Modify `crates/n2p-gui/Cargo.toml`、`crates/n2p-gui/src/model.rs`
- Local only：`macos-app/fastlane/Fastfile`、`macos-app/fastlane/tests/upload_verified_test.rb`

**Interfaces：**
- Consumes：
  - Task 5 的 `Consent`、`ConsentRecord`、`LayersConfig::new`；
  - `n2p_cloud::{default_cache_dir, DEFAULT_TEXT_MODEL, LayersMode}`。
- Produces（`model.rs`）：
  - `Settings` 新增四個欄位（都在 `#[cfg(feature = "cloud")]` 下）：
    - `nb3_enabled: bool`
    - `nb3_mode: LayersMode`（預設 `Standard`）
    - `gemini_api_key: String`
    - `consent: Option<n2p_cloud::Consent>`

    預設值分別為 false、`Standard`、空字串、`None`。
  - `pub fn key_looks_valid(key: &str) -> bool`（`#[cfg(feature = "cloud")]`）：去頭尾空白後不是空的，且不含空白與控制字元。
  - `impl Settings { pub fn cloud_blocker(&self) -> Option<&'static str> }`，在 `nb3_enabled` 時：
    - 沒有同意：「請先閱讀並同意雲端模式的資料傳送說明。」
    - 金鑰不合格：「請輸入 Gemini API Key。」
    - 其他情況：`None`。

    這個方法在所有建置都存在（`app.rs` 不必加條件編譯）；非 cloud 建置一律回傳 `None`。
  - `convert_options` 的簽名不變。`variant == Objects && nb3_enabled` 時：
    1. `cloud_blocker()` 有值：回傳 `Err(該訊息)`。
    2. `default_cache_dir()` 為 `None`：回傳 `Err("找不到雲端快取資料夾。")`。
    3. 其他情況設定：
       ```rust
       options.cloud_layers = Some(CloudLayers {
           config: LayersConfig::new(nb3_mode, cache_dir, consent.clone()),
           api_key: /* 去頭尾空白的金鑰 */,
           text_model: DEFAULT_TEXT_MODEL.into(),
       })
       ```

    標準版一律不設 `cloud_layers`。
- `Cargo.toml`：改為 `appstore = ["cloud"]`。說明註解改為「App Store 版：沙盒、只寫入面板選的資料夾、清除 N2P_* 覆寫；雲端模式須經同意閘門」。

**本機 Fastfile 規則（不提交）：**
- `inspect_pkg_appstore` 新增 `has_consent_marker: bin_bytes.include?("n2p-cloud-consent-v1".b)`。
- `verify_pkg_appstore_ready!`：
  - 有端點但沒有標記：`UI.user_error!("App Store 建置含雲端端點，但缺少同意閘門標記（n2p-cloud-consent-v1）。")`；
  - 有端點也有標記：通過。
- `upload_verified_test.rb`：
  - T18b 改為「有端點、沒有標記時中止」，預期訊息含「同意閘門」。
  - 新增 T18c「有端點也有標記時通過」，其餘欄位用合格的值。

- [ ] **Step 1：寫失敗測試**（`model.rs`；測試用的憑證以 `ConsentRecord::at(暫存路徑).grant()` 取得）
  ```rust
  #[test] fn nb3_applies_to_the_objects_variant_only()
  // nb3_enabled、有同意、金鑰 " AQ.test "、mode = Fine：
  // Standard → cloud_layers.is_none()；Objects → Some，config.mode == Fine，api_key == "AQ.test"
  #[test] fn nb3_without_consent_cannot_build_options()
  // consent = None → convert_options(Objects) 為 Err，訊息含「同意」；cloud_blocker() 為 Some
  #[test] fn nb3_without_a_valid_key_is_reported()
  // 金鑰 ""、"a b" → Err，訊息含「API Key」
  #[test] fn nb3_off_never_sets_cloud_layers()
  // nb3_enabled == false → 兩種版本的 cloud_layers 都是 None
  ```
- [ ] **Step 2：** 執行 `cargo test -p n2p-gui`。預期：編譯失敗。
- [ ] **Step 3：** 依上面的規則實作 `model.rs` 與 `Cargo.toml`。
- [ ] **Step 4：Fastfile 先紅後綠（本機）**
  1. 先改 `upload_verified_test.rb`，執行 `ruby fastlane/tests/upload_verified_test.rb`。預期：T18b 或 T18c FAIL。
  2. 再改 `Fastfile`，重跑。預期：全過。
- [ ] **Step 5：** 執行下列檢查：
  - `cargo test -p n2p-gui`：PASS。
  - `cargo check -p n2p-gui --no-default-features`：沒有 cloud 也能編譯。
  - Global Constraints 的檢查全過。appstore clippy 從這個 Task 起包含 cloud。
- [ ] **Step 6：提交**（只提交受版控的檔案；Fastfile 的變更寫進帳本備註）
  ```bash
  git add crates/n2p-gui/Cargo.toml crates/n2p-gui/src/model.rs
  git commit -m "feat(gui): NB3 雲端設定只套用在物件版；App Store 建置納入 cloud"
  ```

---

### Task 7：雲端模式區塊與同意畫面

**Files:** Modify `crates/n2p-gui/src/app.rs`、`crates/n2p-gui/src/debug.rs`

**Interfaces：**
- Consumes：
  - Task 4 的 `load_saved_key`、`save_key`、`clear_saved_key`；
  - Task 5 的 `ConsentRecord`；
  - Task 6 的 `Settings` 欄位、`cloud_blocker`、`key_looks_valid`。
- Produces：
  - `App` 新增狀態 `consent_dialog: bool`。
  - 兩個開發用掛鉤，寫進 `debug.rs` 開頭的表格：
    - `N2P_GUI_NB3`：值為 `standard` 或 `fine`。有同意紀錄時直接勾選並設定細度；沒有時開啟同意畫面。
    - `N2P_GUI_KEY_ENV`：設了就以環境變數 `GEMINI_API_KEY` 當本次的金鑰，不儲存。

**介面文字（照抄；同意畫面文案請在審閱本計畫時確認）：**

區塊：
```
雲端模式（選配，自備 Google Gemini API Key）
[ ] 用 Nano Banana 3 拆解圖層
    API Key   [••••••••••••]   [刪除金鑰]
    拆解細度  (•) 標準（約 US$0.5／頁）  ( ) 精細（約 US$0.6–1.0／頁）
    ⚠ 需要已開通計費的 Google 帳號；費用由你的帳號支付。
```
- 金鑰欄的提示文字：「貼上 Google AI Studio 的 API Key」。
- 已勾選、但輸出版本是「標準版」時，多顯示一行：「雲端模式只套用在物件版；目前的輸出版本不會送出任何頁面。」

同意畫面（`egui::Modal`，標題「雲端模式：資料傳送說明」）：
```
啟用前請確認以下內容：

• 送出什麼：所選 PDF 每一頁的畫面影像，以及拆解指令。
• 送給誰：Google Gemini API（generativelanguage.googleapis.com），使用你自己的 API Key，依你與 Google 之間的條款處理。
• 開發者不會收到這些資料；本 App 沒有自己的伺服器。
• 費用由你的 Google 帳號支付。逾時重試可能產生額外費用。
• 頁面影像與回傳的圖層會在本機暫存最多 7 天；可在「進階設定」按「清除雲端快取」立即刪除。
• 撤回：取消勾選即停止傳送；「刪除金鑰」會從本機移除金鑰。

[同意並啟用]  [取消]
```

**規則：**
- **啟動時**：
  - `settings.consent = ConsentRecord::default_location().and_then(|r| r.load())`；
  - `nb3_enabled = consent.is_some()`；
  - 金鑰欄填入 `load_saved_key()`。macOS 會在這一步順便搬移舊的 `cloud.json`。
- **勾選**：沒有同意紀錄時，維持未勾選，並開啟同意畫面。
  - 按「同意並啟用」：呼叫 `ConsentRecord::grant()`。
    - 成功：`consent = Some`、`nb3_enabled = true`。
    - 失敗：顯示「無法記錄同意：{錯誤}」，維持未勾選。
  - 按「取消」：關閉畫面，維持未勾選。
- **取消勾選**：呼叫 `ConsentRecord::revoke()`，並設 `consent = None`。下次勾選會重新詢問。
- **金鑰欄**：
  - 欄位失去焦點、且 `key_looks_valid` 時，呼叫 `save_key`。失敗時顯示「儲存金鑰失敗：{錯誤}」。
  - 按「刪除金鑰」：呼叫 `clear_saved_key`，並清空欄位。
- **「開始轉換」按鈕**：`cloud_blocker()` 有值時停用，並以警告色顯示該訊息。
- **轉換中**：整個雲端區塊停用，沿用 `add_enabled_ui(!self.running, …)`。
- **版本**：App Store 版與獨立版顯示相同的區塊，不再有 `not(feature = "appstore")` 條件。

- [ ] **Step 1：** 依上面的規則實作。egui 畫面沒有單元測試；可測的邏輯已在 Task 6 測過。
- [ ] **Step 2：** 執行 `cargo test -p n2p-gui`。預期：PASS。Global Constraints 的檢查全過。
- [ ] **Step 3：同意畫面截圖**（免費）
  1. 先確認開發版的同意紀錄檔 `~/Library/Application Support/com.yikai.nblm2pptx/cloud-consent.json` 不存在。若已存在，跳過本步並在帳本註明原因。
  2. 在背景執行下列指令。取得至少一張截圖後，結束這個自己啟動的行程。
     ```bash
     N2P_GUI_ADVANCED=1 N2P_GUI_NB3=standard N2P_GUI_SCREENSHOT_DIR=../archive/nb3-eval/D/consent \
       N2P_GUI_SCREENSHOT_EVERY=2 cargo run --release -p n2p-gui
     ```
  3. 預期：截圖中可以看到同意畫面的全部條目與兩個按鈕。
- [ ] **Step 4：App Store 二進位含端點與標記**
  1. 執行 `cargo build --release -p n2p-gui --no-default-features --features appstore`。
  2. 執行 `strings target/release/n2p-gui | grep -c generativelanguage.googleapis.com`。預期：≥ 1。
  3. 執行 `strings target/release/n2p-gui | grep -c n2p-cloud-consent-v1`。預期：≥ 1。
- [ ] **Step 5：提交**
  ```bash
  git add crates/n2p-gui/src/app.rs crates/n2p-gui/src/debug.rs
  git commit -m "feat(gui): 雲端模式區塊與同意畫面"
  ```

---

### Task 8：轉換前確認、逐頁進度、結果報告、快取清理

**Files:** Modify `crates/n2p-gui/src/{model.rs,app.rs,worker.rs}`、`crates/n2p-pipeline/src/lib.rs`

**Interfaces（Produces）：**
- n2p-pipeline：
  - `pub fn page_count(pdf: &Path) -> Result<usize>`，以 `n2p_pdf::PdfDoc::open(pdf)?.page_count()` 實作。
  - 現有的 `CACHE_MAX_AGE` 改為 `pub`。
- `model.rs`（`progress_fraction` 刪除，改由 `JobProgress` 取代）：
  ```rust
  pub struct Nb3Estimate { pub usd_low: f64, pub usd_high: f64, pub minutes_low: u32, pub minutes_high: u32 }
  pub fn estimate_nb3(pages: usize, mode: LayersMode) -> Nb3Estimate;
  pub fn nb3_page_total(jobs: &[(Job, Plan)], range: Option<&[usize]>,
                        page_count: &mut dyn FnMut(&Path) -> Result<usize, String>) -> Result<usize, String>;
  pub struct LayersBoard { /* Vec<Option<LayersState>> */ }
  impl LayersBoard {
      pub fn finished(&self) -> usize;
      pub fn summary(&self) -> String;
      pub fn page_lines(&self) -> Vec<String>;
  }
  pub struct JobProgress { /* fraction、stage、board */ }
  impl JobProgress {
      pub fn new(nb3: bool) -> Self;
      pub fn apply(&mut self, progress: Progress);
      pub fn fraction(&self) -> f32;
      pub fn stage(&self) -> &str;
      pub fn board(&self) -> Option<&LayersBoard>;
  }
  pub fn nb3_report_lines(summary: &Nb3Summary, mode: LayersMode) -> Vec<String>;
  ```

**規則：**
- **`estimate_nb3`**：
  - 每頁費用：標準 0.35–0.62，精細 0.6–1.0。
  - 批次數 = ceil(pages / 3)。
  - `minutes_low = ceil(批次數 × 90 / 60)`，`minutes_high = ceil(批次數 × 330 / 60)`。
- **`nb3_page_total`**：
  - 只算 `variant == Objects` 且為 `Plan::Convert` 的工作。
  - 每個 PDF 的頁數，是 `range` 中落在 1..=總頁數 的頁數；沒有 `range` 時就是總頁數。
- **轉換前確認**：有物件版工作且 `nb3_enabled` 時，按「開始轉換」先計算頁數與預估，顯示確認畫面。在畫面上再按「開始轉換」，才執行現有的 `start`：
  ```
  將送出 {N} 頁到 Google Gemini，預估 US${low:.2}–{high:.2}、約 {m1}–{m2} 分鐘。
  已快取的頁面不另計費；逾時重試可能產生額外費用。
  [開始轉換]  [返回]
  ```
  讀不到頁數時，顯示「無法讀取 {檔名} 的頁數：{錯誤}」，不開始轉換。
- **`JobProgress` 的進度比例**：

  | 階段 | 沒有 NB3（同現有 `progress_fraction`） | 有 NB3 |
  | :--- | :--- | :--- |
  | 讀取頁面 | 0–0.05 | 0–0.03 |
  | 雲端拆圖層 | 0–0.05 | 0.03 + 0.6 × finished/total |
  | 辨識文字 | 0.05 | 0.63 |
  | 產生投影片 | 0.15–0.95 | 0.65 + 0.3 × 比例 |
  | 寫出檔案 | 0.95 | 0.95 |

  - 階段文字：
    - 雲端階段：「雲端拆圖層：{board.summary()}」。
    - 產生階段：有 NB3 時為「組裝投影片 {i}/{total}」，沒有時沿用「產生投影片 {i}/{total}」。
  - `Heartbeat` 不改變任何值。
- **`LayersBoard`**：
  - `summary()` 格式：「完成 {a}、處理中 {b}、退回本機 {c}，共 {n} 頁」。
    - `Uploading`、`Waiting` 算處理中；
    - `Done`、`Cached` 算完成；
    - `Fallback` 算退回。
  - `page_lines()`：每頁一行「第 {i} 頁：{狀態}」。狀態文字依序對應：
    - `Uploading`：上傳中；
    - `Waiting`：Google 處理中；
    - `Done`、`Cached`：完成；
    - `Fallback`：已退回本機流程。

    滑鼠移到進度列上時以提示框顯示。
- **結果報告**：`Status::Done` 增加 `nb3: Option<Nb3Summary>`。完成列下方用可展開區塊顯示 `nb3_report_lines`，依序為：
  1. 「NB3 頁：1、2、7」；沒有任何頁時為「沒有頁面使用 NB3」。
  2. 每個退回頁一行：「退回本機 p{頁}：{原因}」。
  3. 「費用約 US${cost:.4}（只計入已收到回應的呼叫；逾時或中斷的呼叫可能另有計費）」。
  4. 預掃 token 大於 0 時：「精細模式預掃 token：輸入 {in}、輸出 {out}（另計，未含在上方費用）」。
  5. `mode == Standard` 時：「標準模式對分格漫畫拆得較粗：格內人物可能留在整格圖裡。」（§8 揭露）
- **闔螢幕提示**：轉換中、且有 NB3 工作時，在進度列下方顯示「轉換中請勿闔上螢幕：闔上會讓電腦睡眠，中斷雲端處理。」
  - 防止閒置睡眠已由 `activity.rs` 處理：它用的 `NSActivityOptions::UserInitiated` 已包含 `IdleSystemSleepDisabled`，不需要改。
- **取消按鈕**：按下後文字改為「取消中…」。
- **快取**：
  - App 啟動時，在背景執行緒呼叫 `Cache::new(dir).purge_older_than(n2p_pipeline::CACHE_MAX_AGE)`，錯誤忽略。
  - 「進階設定」新增按鈕「清除雲端快取」，轉換中停用。按下後呼叫 `purge_older_than(Duration::ZERO)`：
    - 成功：顯示「已清除 {n} 個雲端快取項目。」
    - 失敗：顯示「清除雲端快取失敗：{錯誤}」。

- [ ] **Step 1：寫失敗測試**（`model.rs`）
  ```rust
  #[test] fn estimate_scales_with_pages_and_mode()
  // estimate_nb3(10, Standard)：費用 3.5–6.2（容差 1e-9），分鐘 6–22
  // estimate_nb3(10, Fine)：費用 6.0–10.0
  // estimate_nb3(0, Standard)：全部為 0
  #[test] fn only_objects_jobs_that_convert_count_toward_the_total()
  // 兩份 PDF（5 頁、3 頁）、Both 模式；第二份的物件版是 Plan::SkipExists
  // range None → 5；range Some(&[1, 2, 9]) → 2
  #[test] fn job_progress_is_monotonic_with_and_without_nb3()
  // 依序送 Render×n、Layers（夾雜 Heartbeat）、Layout、Build×n、Save
  // 兩種模式下 fraction 都不遞減，且都在 [0, 1) 之間
  #[test] fn heartbeat_changes_nothing()
  #[test] fn board_summarises_page_states()
  // 4 頁依序 Done、Cached、Waiting、Fallback → "完成 2、處理中 1、退回本機 1，共 4 頁"；finished() == 3
  // page_lines()[2] == "第 3 頁：Google 處理中"
  #[test] fn report_lines_cover_pages_fallbacks_cost_and_the_disclosure()
  // Nb3Summary { nb3_pages: [1,2,7], fallbacks: [(3, "NoBackground：第一個圖層不是滿版圖片")], cost_usd: 1.23456, .. }
  // Standard：第 1 行 == "NB3 頁：1、2、7"；含 "退回本機 p3：NoBackground：第一個圖層不是滿版圖片"；含 "US$1.2346"；最後一行是揭露文字
  // Fine：不含揭露文字
  ```
- [ ] **Step 2：** 執行 `cargo test -p n2p-gui`。預期：編譯失敗。
- [ ] **Step 3：** 依上面的規則實作 model、app、worker 與 `page_count`。
- [ ] **Step 4：** 執行下列檢查：
  - `cargo test -p n2p-gui -p n2p-pipeline`：PASS。
  - `cargo check -p n2p-gui --no-default-features`：可編譯。
  - `cargo xwin check --target x86_64-pc-windows-msvc -p n2p-gui`：沒有錯誤。
  - Global Constraints 的檢查全過。
- [ ] **Step 5：提交**
  ```bash
  git add crates/n2p-gui/src/model.rs crates/n2p-gui/src/app.rs crates/n2p-gui/src/worker.rs crates/n2p-pipeline/src/lib.rs
  git commit -m "feat(gui): 轉換前費用確認、逐頁雲端進度、結果報告與雲端快取清理"
  ```

---

### Task 9：隱私權政策與說明文件

**Files:**
- Modify `PRIVACY.md`、`README.md`、`README-zh-TW.md`、`README-zh-CN.md`、`README-ja.md`、`README-es.md`、`README-fr.md`、`macos-app/README.md`
- Local only：`macos-app/docs/APP_STORE.md`

**規則：**
- **`PRIVACY.md`**：
  - 「最後更新」改為執行當天。
  - 開頭句改為：
    - 中文：「NBLM2PPTX … 不收集任何個人資料。開發者沒有伺服器，不會收到你的檔案或任何資料。」
    - 英文：同義改寫。
  - 「轉換在本機完成」一項，句末加「（除非你啟用下方的選用雲端模式）」，英文同義。
  - 「唯一的網路連線」一項改名為「網路連線」，保留模型下載的說明，並新增一項「選用的雲端模式（預設關閉）」：

    > 只有在你於「進階設定」勾選「用 Nano Banana 3 拆解圖層」、閱讀並同意資料傳送說明、並填入你自己的 Google Gemini API Key 之後才會連線。轉換時，App 把所選 PDF 每一頁的畫面影像與拆解指令，直接送到 Google Gemini API（generativelanguage.googleapis.com），以你的 API Key 處理，適用你與 Google 之間的條款及 Google 的隱私權政策；開發者不會收到這些資料。費用由你的 Google 帳號支付。金鑰存在 macOS 鑰匙圈，只用於呼叫 Google Gemini API，按「刪除金鑰」即移除。頁面影像與回傳的圖層暫存在 App 的快取資料夾最多 7 天後自動刪除，也可以隨時按「清除雲端快取」刪除。取消勾選即停止傳送，下次啟用會重新詢問。

    英文版譯出同一內容。內容必須與 Task 7 的同意畫面一致。
  - 「沒有帳號、沒有追蹤」與「檔案存取」兩項不改。
- **根目錄的六份 `README*.md`**：
  - 把「雲端模式僅獨立版／CLI、App Store 版不含」的那一項，改為：
    - 兩個版本都提供選用的 NB3 圖層模式；
    - 需要自備付費 Gemini API Key；
    - 啟用前會取得同意。
  - 舊的語意精修與生成式修補改為「僅指令列」。
  - 各語言譯出同一內容。
- **`macos-app/README.md`**：
  - 改寫第 9、64、108、297 行附近所有「App Store 版停用雲端」的敘述。
  - CLI 段落補上 `--cloud-layers standard|fine`，金鑰來源為 `GEMINI_API_KEY` 或 App 存入的鑰匙圈金鑰。
- **本機 `APP_STORE.md`**（不提交）：新增「0.3.0 審查備註（雲端模式）」，用英文撰寫，內容包括：
  - 功能預設關閉；需要使用者自備付費 Google Gemini API Key，因此不附測試金鑰。
  - 不需要金鑰也能看到同意畫面的操作路徑：開啟 App →「進階設定」→ 勾選「用 Nano Banana 3 拆解圖層」。
  - 示範影片連結，先留空，停止點 E 再填。
  - 開發者沒有伺服器，資料從使用者裝置直接送到使用者自己的 Google 帳號，所以隱私標示維持 Data Not Collected。

- [ ] **Step 1：** 依上面的規則修改文件。
- [ ] **Step 2：** 執行下列檢查：
  - `grep -n "唯一的網路連線\|Only network use" PRIVACY.md`：沒有輸出。
  - 下列指令沒有輸出（六種語言的舊敘述與 `macos-app/README.md` 的舊敘述都已改掉）：
    ```bash
    grep -n "App Store 版停用\|完全編譯移除\|停用雲端極致模式\|excluded from the sandboxed Mac App Store\|App Store 版には含まれません\|沙盒版完全不含雲端\|沙盒版不含云端\|excluido en la edición Mac App Store\|exclu de la version Mac App Store" README*.md macos-app/README.md
    ```
  - `grep -c "generativelanguage.googleapis.com" PRIVACY.md`：結果為 2。
- [ ] **Step 3：提交**（在 repo 根目錄執行；只提交受版控的檔案）
  ```bash
  git add PRIVACY.md README.md README-zh-TW.md README-zh-CN.md README-ja.md README-es.md README-fr.md macos-app/README.md
  git commit -m "docs: 隱私權政策與說明加入選用的 NB3 雲端模式"
  ```

---

## 審查點：全分支審查與修正（Task 9 之後、Task 10 之前）

- [ ] **Step 1：** 依執行技能（subagent-driven-development 或 executing-plans）做全分支審查，並完成修正。範圍是目前分支相對於 `main` 的全部變更。
- [ ] **Step 2：** 修正後執行 `cargo test --release --workspace`。預期：PASS。Global Constraints 的檢查全過。
- **規則**：停止點 D 之後，若有任何修改碰到 `n2p-gui`、`n2p-cloud`、`n2p-pipeline` 的程式碼，要請使用者重跑停止點 D 的第 3–9 步。Task 11 只改版本檔，不在此限。

---

### Task 10：沙盒版手動走過（停止點 D，付費約 US$1–2）

**Files:** Local only：`archive/nb3-eval/D/`、`archive/nb3-eval/ledger.csv`

- [ ] **Step 1：** 執行 `./scripts/package-macos-app.sh --sandbox-test`。預期：成功，最後印出 .app 的路徑。
- [ ] **Step 2：沙盒版同意畫面截圖**（代理執行，免費）
  1. 以背景方式直接執行 .app 內的 `Contents/MacOS/n2p-gui`，帶入環境變數：
     ```bash
     N2P_GUI_ADVANCED=1 N2P_GUI_NB3=standard \
       N2P_GUI_SCREENSHOT_DIR="$PWD/../archive/nb3-eval/D/sandbox-consent" N2P_GUI_SCREENSHOT_EVERY=2 \
       "<.app 路徑>/Contents/MacOS/n2p-gui"
     ```
  2. 取得至少一張截圖後，結束這個自己啟動的行程。
  3. 預期：截圖中可以看到同意畫面。沙盒容器裡還沒有同意紀錄，所以會跳出同意畫面。
  4. 若截圖資料夾是空的（沙盒不允許寫入該路徑），把截圖資料夾改到沙盒容器內，在帳本註明實際路徑。
- [ ] **Step 3：停止點 D。** 把下列清單交給使用者執行，然後等待回覆。
  1. 開啟沙盒版 App。拖入 `macos-app/fixtures/floyd.pdf`，輸出版本選「物件版」，選擇輸出資料夾。
  2. 「進階設定」→ 勾選「用 Nano Banana 3 拆解圖層」。確認同意畫面出現，按「同意並啟用」。
  3. **先用假金鑰測連線（免費）**：金鑰欄輸入 `AQ.not-a-real-key` → 細度選「標準」→ 開始轉換 → 確認畫面按「開始轉換」。預期：轉換中止，訊息帶有 Google 回傳的錯誤（例如 HTTP 400、API key not valid）。這證明沙盒裡的 curl 連得到 Google。若訊息是 curl、連線失敗或結束碼 6、7，停在這裡回報。
  4. 開始螢幕錄影；這段錄影就是審查用的示範影片。
  5. 貼上真正的金鑰（可用 `security find-generic-password -s nblm2pptx-gemini -w | pbcopy` 複製），然後點別處，讓欄位失去焦點。
  6. 開始轉換。確認畫面應顯示「將送出 2 頁」→ 開始轉換。觀察逐頁進度。完成後展開報告，確認有 NB3 頁、費用、揭露文字。停止錄影。
  7. 結束 App 後重開：金鑰欄應有值（鑰匙圈讀取正常），且仍是勾選狀態（同意紀錄正常）。
  8. （選做，可能計費約 US$0.6）細度選「精細」→ 開始轉換 → 約 20 秒後按「取消」：應在 2 秒內顯示已取消。
  9. 按「刪除金鑰」→ 取消勾選 → 結束 App 後重開：金鑰欄應為空白，且未勾選。

  請使用者回報：每一步的結果、報告中的費用數字、示範影片的存放位置。
- [ ] **Step 4：使用者回覆後，代理核對**
  - 執行 `pgrep -x curl`。預期：沒有輸出，表示沒有殘留的 curl。
  - 解壓使用者輸出的 PPTX，數 `NB3_` 開頭的元件。預期：至少 1 個。
  - 執行 `security find-generic-password -s com.yikai.nblm2pptx.gemini`。預期：結束碼 44（第 9 步已刪除金鑰）。
  - 依報告的費用更新帳本。
- [ ] **Step 5：判斷結果**
  - 第 3 步或第 6 步因連線失敗而中止：停下詢問使用者。改用 NSURLSession 傳輸需要另外設計，不在本計畫內。
  - 第 5 步或第 7 步的鑰匙圈失敗：停下詢問使用者。
  - 全部通過：在帳本記錄「M5 手動走過、M6 沙盒實測通過」與費用，進入 Task 11。

---

### Task 11：0.3.0 版本、打包與發行說明

**Files:**
- Modify `macos-app/Cargo.toml`（workspace `version`）、`macos-app/macos/appstore-build-number`、`Cargo.lock`
- Local only：`archive/release-0.3.0-notes.md`、`macos-app/dist/`

**規則：**
- workspace 版本從 `0.2.0` 改為 `0.3.0`。
- `macos/appstore-build-number` 從 `3` 改為 `4`。
- `dist/NBLM2PPTX.pkg` 目前是 0.2.0 (3) 的舊產物。版本號一改，fastlane 測試 T8 就會因版本不一致而失敗，所以本 Task 在改版本後立刻重新打包，再跑 fastlane 測試。
- 發行說明草稿（請在審閱本計畫時確認），寫入 `archive/release-0.3.0-notes.md`：
  ```
  ## 0.3.0
  - 新增選用的雲端模式（App Store 版與獨立版）：用 Google Nano Banana 3 把每頁拆成背景、物件、形狀與文字，物件可以個別移動。需要自備已開通計費的 Google Gemini API Key，費用由你的帳號支付（標準約 US$0.5／頁，精細約 US$0.6–1.0／頁）。啟用前會顯示資料傳送說明並取得同意。
  - 已知限制：標準模式對分格漫畫拆得較粗，格內人物可能留在整格圖裡。品質檢查未通過的頁面會自動改用本機流程。
  - 金鑰改存 macOS 鑰匙圈；舊版存在設定檔的金鑰會自動搬移。
  - GUI 移除「Gemini 雲端語意精修」與「局部無痕去字」選項（指令列保留）。
  - Windows 版編入同一套雲端模式，但未在 Windows 實機驗證。
  ```

- [ ] **Step 1：** 修改版本號與 build number，然後執行 `cargo build --release -q`，讓 `Cargo.lock` 更新版本號。
- [ ] **Step 2：** 執行 `cargo test --release --workspace`。預期：PASS。除了 fastlane 測試之外，Global Constraints 的檢查全過。
- [ ] **Step 3：** 執行 `./scripts/package-macos-app.sh --app-store`，再執行 `ruby fastlane/tests/upload_verified_test.rb`。預期：全過，其中：
  - T8b（真實 pkg）通過：有端點也有標記；
  - T8、T9、T11 讀到的版本為 0.3.0 (4)。
- [ ] **Step 4：** 執行 `./scripts/package-macos-app.sh --developer-id --zip`。預期：成功。這一步不公證，因為公證會上傳到 Apple。
- [ ] **Step 5：** 執行 `./scripts/package-windows.sh`。預期：產出 Windows x64 zip。只做交叉編譯（§6.12）。
- [ ] **Step 6：提交**
  ```bash
  git add Cargo.toml Cargo.lock macos/appstore-build-number
  git commit -m "chore: 版本 0.3.0（App Store build 4）"
  ```

---

## 收尾：停止點 E

- [ ] **Step 1：停止點 E。** 向使用者回報：測試、打包、帳本費用、延後的小問題，以及需要使用者決定或執行的事項（建議順序）：
  1. 改寫 1ae0702 的歷史後推送分支。
  2. 合併到 main。`PRIVACY.md` 是 App Store 隱私權政策網址，合併後才會生效，必須在送審之前完成。
  3. 上傳示範影片，把連結填進本機 `APP_STORE.md` 的審查備註。
  4. 公證獨立版，建立 GitHub release，附上發行說明。
  5. 依序執行 `fastlane mac release`，等 build VALID 後執行 `fastlane mac submit_review`。送審指令由使用者以 `!` 執行。
  6. App Store 過審後，兩個版本同時公告（§9 第 3 點）。
