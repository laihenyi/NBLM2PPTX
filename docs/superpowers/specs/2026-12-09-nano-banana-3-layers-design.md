# Nano Banana 3 圖層拆解模式：設計文件

- 日期：2026-12-09
- 分支：`feat/nano-banana-3-layers`
- 狀態：已核准（2026-12-09）
- 實測資料（本機，gitignored）：`archive/nb3-probe-2026-12-09/`

## 1. 目的與動機

NBLM2PPTX 把 NotebookLM 匯出的平面投影片（PDF）轉成可編輯的 PPTX。現在的本機流程用 macOS Vision 辨識文字、LaMa 去字、MobileSAM 切物件。插畫風、分格漫畫、環形圖這類版面，本機流程切不乾淨，物件常黏在背景裡。

Google 在 2026-12-08 推出 `gemini-nano-banana-3`（以下稱 NB3）。它的 `SVG_LAYERING` 任務能把一張平面圖拆成「背景 + 物件圖層 + 可編輯文字 + 向量形狀」。使用者希望：

1. 讓 PPT 裡的每個物件都能透過 NB3 拆圖層，在 PowerPoint 中單獨移動、刪除、替換。
2. 透過 API Key（使用者自備，BYOK）使用這個功能。**App Store 版也要提供**，並符合 App Store 審核規範。

## 2. 目標、非目標、反目標

### 目標

- 新增「NB3 圖層模式」：每一頁送 NB3 拆圖層，把回傳的 SVG 轉成原生 PPTX 元件。
  - 背景 → 底圖。
  - 每個物件 → 獨立的去背圖片。
  - 卡片、對話框、箭頭等向量形狀 → 原生形狀（保留漸層、外框、陰影）。
  - 文字 → 可編輯文字框。
- 文字內容、顏色、字型取自 SVG；文字框位置與字級用本機 Vision 校正。
- 物件像素盡量取自原始高解析度畫面，模型生成的像素只用於「去字」與「被遮住而補畫」的區域。
- 某頁失敗、逾時或 SVG 超出支援範圍時，該頁自動改走現有本機流程，其他頁不受影響。
- App Store 版與獨立版都提供，App Store 版符合審核規範 5.1.1、5.1.2(i)。

### 非目標

- 不做 NB3 的其他功能（重新上色、換字型、跨頁角色一致性、放大）。
- 不做 Vertex AI 路線；只支援 Gemini Developer API（AI Studio key）。
- 不在本版加入 SVG 點陣化器（rasterizer）。若後續需要，另外評估。

### 反目標（技術上能跑，但算失敗）

- 使用者沒有明確同意就把頁面送出（違反 5.1.2(i)）。
- 轉出的 PPT 文字或物件比本機流程更糟，卻沒有自動退回本機流程。
- 物件圖層的解析度或像素品質比原圖明顯差（例如整頁變成 1920 px 的重畫圖）。
- 重試或取消後重複計費同一頁。
- 金鑰出現在命令列參數、URL、日誌或任何未加密的公開位置。

## 3. 實測依據（2026-12-09）

用一份 18 頁的 NotebookLM 插畫風簡報（使用者私人資料，不進 repo）挑 5 頁實測，另有 2 頁用「點名式指令」重測。

| 項目 | 結果 |
| :--- | :--- |
| API | `POST https://generativelanguage.googleapis.com/v1beta/models/gemini-nano-banana-3:generateContent`，`generationConfig: {responseModalities:["TEXT","IMAGE"], imageConfig:{task:"SVG_LAYERING"}}`，HTTP 200 |
| 回應 | `parts` 中有 `toolCall`/`toolResponse`（`MEDIA_PROCESSING`），之後是 `image/svg+xml` 與 `image/png` 預覽；兩者的 part 索引會變（part2/3 或 part4/5） |
| 時間 | 一般指令 60–111 秒；點名式指令 107–248 秒 |
| 費用 | 一般指令平均 US$0.21／頁（5 頁 US$1.03）；點名式 US$0.55 與 US$0.92 |
| SVG `viewBox` | 1280×720 或 1920×1080，每頁不同 |
| 文字 | 每行一個 `<text>`，帶 `x`、`y`（基線）、`font-size`、`fill`（色碼）、`text-anchor`；字型與粗細在 `<style>` 的 CSS class；也出現 `tspan`、`letter-spacing`、沿弧線的 `textPath`；有一頁標題沒有 `fill` |
| 文字正確率 | 繁中內容全對；Vision 誤讀處（如把箭頭讀成「-」、把「分手」讀成「纷天」）SVG 是對的 |
| 字級 | SVG 普遍偏小：觀察字寬／SVG `font-size` 的中位數 1.06–1.25 |
| 形狀 | `rect`（圓角）、`path`（含弧線 `A`）、`line`、`linearGradient`、`radialGradient`、`filter`（`feDropShadow`、柔光）、`clipPath`、`use` |
| 圖片 | 全部是滿版（等於 `viewBox`）的 `<image>`，以 base64 內嵌；1920×1072；JPEG（無透明）或 PNG（有 alpha）；有些以 `clipPath` 只露出一格 |
| 物件細度（一般指令） | 只有部分頁面把人物或物件切成獨立去背圖層；其他頁的人物仍連在整格插圖裡，環形圖的元素全留在背景 |
| 物件細度（點名式指令） | 指令逐一列出元素後，每個元素都成為獨立去背圖層（一頁 9 層、一頁 15 層）。細度可由指令控制 |
| 像素保真 | 完全不透明的內部與原圖差異 2.9–8.7（0–255 灰階平均絕對差；JPEG 重存基準 1.3）。原圖上疊有文字或被遮住的區域差異 15–28，因為模型去字或補畫 |
| 位移 | ±2 px 位移測試皆以原位置差異最小，沒有位移 |
| 系統睡眠 | 第一輪 4 次呼叫因電腦睡眠中斷（未確認是否計費） |

## 4. 限制

- **公開 repo**：不得提交使用者私人簡報的文字、圖片或衍生的 SVG。測試 fixture 一律手寫合成 SVG。
- **App Store 規範**：5.1.2(i) 要求送給第三方 AI 前，清楚說明送出哪些資料、送給誰，並取得明確同意；也要提供撤回同意的方式。
- **NB3 只開放付費層**：沒有免費額度。App Review 沒有付費 key。
- **單頁耗時長**：最長實測 248 秒；官方建議用戶端逾時至少 300 秒。現有 `n2p-cloud` 的 `MAX_TIME_SECS` 是 180。
- **嵌入圖層最高 2K**：實測 1920×1072，低於本機點陣化解析度（GUI 預設 225 dpi，約 4300×2400）。
- **SVG 是模型自由撰寫**：每頁寫法不同，必須有支援清單，清單外的寫法要有退路。
- **現有 PPTX 寫入層的缺口**：`n2p-ooxml` 目前沒有 `gradFill`、`custGeom`、陰影／光暈效果、旋轉、`srcRect` 裁切值。
- **App Store 版沙盒**：`n2p-cloud` 以子行程呼叫 `/usr/bin/curl`，這個做法從沒在沙盒裡跑過（App Store 版一直排除 cloud）。
- **模型轉址**：`gemini-2.5-flash` 自 2026-12-01 起被 Google 自動轉到 `gemini-3.5-flash-lite`。現有雲端語意校對的實際模型已經變了。

## 5. 方案比較（使用者已選 A）

| 方案 | 做法 | 取捨 |
| :--- | :--- | :--- |
| **A. SVG 逐一轉成 PPT 原生元件 + Vision 校正（已選）** | 圖片圖層 → 裁好的去背圖片；`rect`/`path` → 原生形狀；`text` → 文字框，位置與字級用 Vision 校正 | 物件、形狀、文字全部可編輯；程式量最大，要處理 SVG 的各種寫法 |
| B. 只用 NB3 的圖片圖層，文字沿用本機流程 | 物件與背景取自 SVG；向量形狀畫進背景；文字照現有方式辨識 | 程式量約一半；卡片、對話框不能單獨編輯 |
| C. 整個 SVG 以 `svgBlip` 嵌入 PPT | 一張 SVG 圖片 | 要在 PowerPoint 手動「轉換為圖形」才能編輯；Keynote、Google 簡報不支援；不符合目標 |

## 6. 設計

### 6.1 使用者流程（GUI）

「進階設定」中的「雲端模式」區塊，兩個版本（獨立版、App Store 版）都顯示：

```
雲端模式（選配，自備 Google Gemini API Key）
[ ] 用 Nano Banana 3 拆解圖層        ← 第一次勾選時跳出同意畫面
    API Key   [••••••••••••]   [刪除金鑰]
    拆解細度  (•) 標準（約 US$0.5／頁） ( ) 精細（約 US$0.6–1.0／頁）
    ⚠ 需要已開通計費的 Google 帳號；費用由你的帳號支付。
```

- **同意畫面**：第一次勾選時跳出，不需要先輸入金鑰，所以審核員能看到。內容（定稿交使用者確認）：
  - 送出什麼：所選 PDF 每一頁的畫面影像，以及拆解指令。
  - 送給誰：Google Gemini API（`generativelanguage.googleapis.com`），使用你自己的 API Key，依你與 Google 之間的條款處理。
  - 開發者不會收到這些資料；App 沒有自己的伺服器。
  - 費用由你的 Google 帳號支付。
  - 撤回：取消勾選即停止傳送；「刪除金鑰」會從本機移除金鑰。
  - 按鈕：「同意並啟用」／「取消」。同意紀錄存在本機設定；撤回後下次勾選重新詢問。
- **與輸出版本的關係**：NB3 模式只套用在「物件版」。「標準版」照舊用本機流程。選「兩者」時，標準版走本機、物件版走 NB3，每頁只送一次。NB3 失敗的頁面退回本機「物件版」流程。
- **轉換前確認**：按「開始轉換」時，若 NB3 模式開啟，顯示「將送出 N 頁，預估 US$x–y、約 m 分鐘」，再按一次才開始。
- **進度**：逐頁顯示「上傳中／Google 處理中／組裝中／已退回本機流程」。
- **結果報告**：列出哪些頁用了 NB3、哪些頁退回本機流程與原因、實際 token 用量換算的費用。
- **金鑰輸入框**的提示文字改為通用說明（不再寫 `AIza...`），因為新格式金鑰以 `AQ.` 開頭。
- 舊的「Gemini 雲端語意精修」與「Gemini 局部無痕去字」兩個選項：GUI 上移除，CLI 保留（見 6.9）。

### 6.2 轉換流程（每頁）

```
PDF 頁 ─► 點陣化（現有設定，GUI 預設 225 dpi，約 4300×2400）
        ├─► Vision OCR（現有，本機）
        └─► 縮到寬 1920 上傳
              ├─（精細）元素清單預掃：文字模型回傳 JSON 元素清單
              └─► NB3 SVG_LAYERING（generateContent）
                    └─► 快取回應（work dir，以頁面影像雜湊+指令+模型為鍵）
                          └─► 解析 SVG → Scene（6.3）
                                ├─ 支援清單外 → 本頁退回本機流程
                                └─► 圖層像素合成（6.5）+ 文字校正（6.6）
                                      └─► 輸出投影片（6.4）
```

- **平行**：同時處理 3 頁（可設定）。Tier 1 速率上限每分鐘 100 次，不會碰到。
- **逾時**：NB3 呼叫的 `--max-time` 設 600 秒；連線逾時維持 20 秒。
- **重試**：逾時、HTTP 5xx、回應缺 SVG 時，自動重試 1 次；仍失敗就退回本機流程。HTTP 4xx（金鑰錯誤、額度不足）不重試，直接中止整份轉換並顯示原因。
- **計費承諾（盡力而為）**：快取保證「已收到回應的頁面」不重送。逾時或取消時，Google 端可能已經處理並計費，這部分無法得知，也無法避免。同意畫面與轉換前確認要寫明「逾時重試可能產生額外費用」；費用報告只計入實際收到回應的呼叫，並註明可能另有未收到回應的計費。
- **快取**：回應存在 App 的快取資料夾（`~/Library/Caches/n2p/nb3/`；App Store 版落在沙盒容器內），以「頁面影像雜湊 + 指令 + 模型」為鍵。同一份 PDF 重跑、取消後重跑，或某頁重試時，已完成的頁面不重送。快取保留 7 天，啟動時清掉過期項目；設定中提供「清除雲端快取」按鈕。同意畫面與 `PRIVACY.md` 要提到「頁面影像與回傳的圖層會在本機暫存最多 7 天」。
- **防睡眠**：轉換期間用 `NSProcessInfo.beginActivity(.userInitiated | .idleSystemSleepDisabled)` 防止閒置睡眠；闔上螢幕仍會睡眠，GUI 要提示「轉換中請勿闔上螢幕」。睡眠導致的中斷走「重試 1 次」。
- **取消**：使用者按取消時，終止進行中的 curl 子行程；已完成並快取的頁面保留。

### 6.3 SVG 解析：Scene 模型與支援清單

新增模組（建議新 crate `n2p-svgscene`，不依賴網路，方便測試）。把 SVG 轉成與 PPTX 無關的中間模型：

```
Scene { width, height (= viewBox), layers: Vec<Layer> }   // 依文件順序 = 由下到上
Layer { id, items: Vec<Item> }
Item =
  Raster { image: bytes + mime, rect, clip: Option<ClipShape>, opacity }
  Shape  { geom: Rect{rx,ry} | Path(Vec<PathCmd>) | Line,
           fill: None | Solid(rgb,a) | Linear(stops,dir) | Radial(stops,center,r),
           stroke: Option<(rgb, width, a)>, opacity, effect: None | Shadow{..} | Glow{..} }
  Text   { runs: Vec<Run{text, family, weight, size, fill, letter_spacing}>,
           lines: Vec<(x, y)>, anchor: Start|Middle|End, on_path: Option<Path> }
```

**支援清單（v1）**：`svg`、`defs`、`style`（只支援 class 選擇器的 `font-family`、`font-weight`、`font-size`、`fill`、`letter-spacing`）、`g`（含 `id`、`transform`、`opacity`、`clip-path`、`filter`）、`image`（data URI，PNG/JPEG）、`rect`、`path`（`M L H V C S Q T A Z`，大小寫皆可；弧線轉三次貝茲）、`line`、`linearGradient`、`radialGradient`、`stop`、`clipPath`（內含 `rect` 或 `path`）、`filter`（只認 `feDropShadow` 與高斯模糊類柔光，其他濾鏡忽略效果、保留形狀）、`text`、`tspan`、`textPath`、`use`（展開引用）、`title`/`desc`/`metadata`（忽略）。`transform` 支援 `translate`、`scale`、`rotate`、`matrix`。

**清單外的元素**（例如 `foreignObject`、`mask`、`pattern`、外部連結圖片）→ 本頁退回本機流程，並在報告中記錄元素名稱，作為擴充清單的依據。

**缺值預設**：`text` 沒有 `fill` 時用黑色；沒有字型時用使用者在 GUI 選的字型。

**解析方式（里程碑 0 決定）**：
- 選項 1：`usvg`（resvg 專案的 SVG 正規化器，純 Rust），會處理 CSS、`transform`、弧線、`use`。條件：它的 `Text` 節點必須保留文字內容、字級、顏色、位置與 `textPath`；版本與 API 由實作者用官方文件確認。
- 選項 2：以現有的 `quick-xml` 自寫解析器，只處理支援清單。
- 判定標準：用 7 份實測 SVG 跑過，能完整還原 6.3 的 Scene 欄位、程式量較少、App Store 版二進位增加不超過 3 MB 者勝出。
- **選型結果（2026-12-09，計畫一 Task 3）：選項 2（quick-xml 自寫）。** 以 usvg 0.51.0 實測 7 份 SVG：
  - 有系統字型時，文字內容、字級、粗細、顏色、基線座標與 `textPath` 都保留；**沒有字型時全部文字被丟棄**（文字需先排版成功才保留），在沙盒或 Windows 上是風險。
  - NB3 的 `<style>` 以 `@import url(…)` 開頭，usvg 的 CSS 解析因此整段失效：2 份 SVG 的字型、字級、顏色退回預設值（例如字級 12、黑色）。
  - `rect` 一律轉成路徑，`rx` 遺失；清單外元素被靜默略過，無法偵測。
  - release 二進位增加約 3.0 MB（3.44 MB 對空專案 0.43 MB），達到上限。
  - 自寫解析器必須略過 CSS 的 `@import` 等 at-rule。

### 6.4 SVG → PPTX 對應

座標：`x_slide = x_svg × (投影片寬 / viewBox 寬)`，`y_slide = y_svg × (投影片高 / viewBox 高)`，x、y **分別縮放**（頁面是 1376×768 pt，不是嚴格 16:9）。

| Scene 項目 | PPTX | 需新增到 `n2p-ooxml` |
| :--- | :--- | :--- |
| 背景圖層（第一個滿版 Raster） | 置底圖片 | — |
| Raster（有 alpha） | 裁到 alpha 外框（外加 4 px）的去背 PNG 圖片 | — |
| Raster + 矩形 `clipPath` | 圖片，`a:srcRect` 裁到 clip 外框 | `srcRect` 數值 |
| Raster + 圓角或路徑 `clipPath` | 圖片，`spPr` 用 `roundRect` 或 `custGeom` 當遮罩 | 圖片幾何 |
| `rect`（含 `rx`） | `rect`／`roundRect`，調整值由 `rx` 換算 | — |
| `path` | `custGeom` | `custGeom`（moveTo/lnTo/cubicBezTo/close） |
| `line` | 直線形狀（`line` preset 或 `custGeom`） | — |
| 實心、漸層填色 | `solidFill`、`gradFill`（`lin` 或 `path="circle"`），保留透明度 | `gradFill`、alpha |
| `feDropShadow` | `a:outerShdw` | `effectLst` |
| 柔光濾鏡 | `a:glow` | `effectLst` |
| `g` 圖層 | 同一圖層的項目包成群組，群組名稱用 SVG `id` | — |
| `text` | 文字框（6.6） | — |
| `textPath` | 每個標籤一個文字框，置於路徑中點，`xfrm rot` = 中點切線角度 | `xfrm rot` |

每個 PPTX 元件的名稱帶上 SVG 圖層 `id`（例如 `NB3_layer-card-1_frame`），方便使用者在「選取窗格」辨認。

### 6.5 圖層像素合成（保住原解析度與原像素）

NB3 回傳的圖層是 1920 寬、部分像素為模型重畫。合成規則（沿用 `n2p-cloud::inpaint::composite_feathered` 的精神）：

1. 把每個 Raster 的 alpha（與 clip）放大到本機點陣化解析度（沿用現有 DPI 設定，GUI 預設 225 dpi，約 4300×2400；不為 NB3 模式另改 DPI）。
2. 計算三個遮罩：
   - **文字遮罩**：現有流程的去字遮罩（由 Vision 文字框產生）。
   - **遮擋遮罩**：在這個圖層「之上」的所有圖層 alpha 聯集。
   - **完全不透明區**：alpha = 255 的區域。
3. 物件圖層的像素：完全不透明、且不在文字遮罩、且未被上層遮擋的區域 → **原始畫面像素**；其他區域 → NB3 像素（放大後），邊界羽化。
4. 背景圖層：沒有被任何物件或文字覆蓋的區域 → 原始畫面像素；其他 → NB3 像素，羽化接縫。
5. 去背圖片輸出為 PNG（含 alpha），裁到 alpha 外框；背景輸出 JPEG 或 PNG（依現有規則）。

### 6.6 文字校正（SVG + Vision）

1. **配對**：每行 SVG 文字與 Vision 觀測，以「文字相似度 × 位置距離」配對，不依順序。多行 `tspan` 先拆成多行再配對。
2. **配對成功**：
   - 內容、顏色、字型、粗細、字距取自 SVG。
   - 文字框位置取自 Vision 外框。
   - 字級取自 Vision 外框（沿用 `n2p-build::fontsize` 的估算），對齊方式取自 SVG `text-anchor`。
3. **只有 SVG 有**（Vision 漏讀，例如彎曲文字）：用 SVG 幾何，字級乘上本頁配對成功行的「Vision／SVG 字級比」中位數。
4. **只有 Vision 有**：浮水印、插圖裡的手寫字等，依現有 `should_skip` 與裝飾判定略過；其餘以 Vision 結果補上並在報告中記錄。
5. **`textPath`**：每個標籤一個旋轉文字框（6.4），字級用路徑中點附近的 Vision 觀測校正（若有）。

### 6.7 拆解細度

- **標準**：一次 NB3 呼叫，使用通用指令（要求每個人物、物件、圖示、對話框、卡片各自成層）。實測一般指令約 US$0.21／頁，但細度不穩定。
- **精細**：先用文字模型（`gemini-3.5-flash-lite`，結構化 JSON 輸出）預掃頁面，列出所有可見元素（名稱 + 大概位置）；再把清單寫進 NB3 指令逐一點名。實測點名式指令每個元素都成為獨立圖層，約 US$0.55–0.92／頁。
- 預設「標準」。里程碑 0 要量「強化版通用指令」能否接近點名式的細度；若可以，「精細」可改為只是更強的通用指令，省掉預掃。

**指令試驗結果（2026-12-09，計畫一 Task 2）**：強化版通用指令（不點名，要求每個人物、物件、圖示、對話框、卡片、箭頭、裝飾各自成層，文字保持可編輯）在同 3 頁的去背物件圖層數：

| 頁 | 舊通用指令 | 強化版通用指令 | 點名式 | 強化版／點名式 |
| ---: | ---: | ---: | ---: | ---: |
| A（環形圖） | 0 | 6 | 8 | 75% |
| B（五欄卡片） | 1 | 7 | 14 | 50% |
| C（單一主體＋標註） | 2 | 4 | — | — |

- 強化版的主角都乾淨單獨成層，沒有多人合併；但配角（背景人物）仍留在插圖裡。
- 費用：每頁 US$0.35–0.62（平均 US$0.47），比舊通用指令高約一倍，因為嵌入圖層變多（每個約 1,680 個影像 token ≈ US$0.05）。
- **決定**：「標準」改用強化版通用指令；「精細」需要文字模型預掃元素清單後逐一點名（未達「兩頁都 ≥ 80%」的門檻）。GUI 費用預估改為標準約 US$0.5／頁、精細約 US$0.6–1.0／頁。

### 6.8 錯誤處理與退路

| 情況 | 處理 |
| :--- | :--- |
| 沒有 key、key 格式錯 | 不開始轉換，提示輸入 |
| HTTP 401/403 | 中止整份轉換：「金鑰無效或沒有權限」 |
| HTTP 429 | 等待後重試 1 次；仍失敗則本頁退回本機流程 |
| HTTP 400（付費層限制、參數錯） | 中止整份轉換，顯示 Google 的錯誤訊息（遮蔽金鑰） |
| 逾時、5xx、缺 SVG | 重試 1 次 → 退回本機流程 |
| SVG 解析失敗或含清單外元素 | 本頁退回本機流程 |
| 品質檢查未過（見下） | 本頁退回本機流程，報告記錄原因 |
| 本機模型（LaMa/SAM）未下載時退回 | 照現有規則：沒有 LaMa 只擦文字筆畫；沒有 SAM 不切物件 |

**轉換中的品質檢查**（v1 不做點陣化比對，因為不加點陣化器）。每頁解析後檢查，任一項不過就退回本機流程：

1. **文字涵蓋率**：Vision 讀到、且非裝飾（依現有 `should_skip` 與裝飾判定）的文字字元中，至少 85% 能在 SVG 文字裡找到對應。
2. **背景存在**：至少有一個滿版 Raster 作為背景。
3. **文字沒有烤進物件**：每個物件圖層的不透明區域，與 Vision 文字框的重疊面積不超過該文字框的 30%（超過表示文字被畫進物件圖裡，而不是可編輯文字）。

門檻值是起始值，M0 用 10 頁實測校正後寫回本節。

### 6.9 模型與設定

- NB3 模型 ID 常數：`gemini-nano-banana-3`。
- `DEFAULT_TEXT_MODEL` 由 `gemini-2.5-flash` 改為明確的 `gemini-3.5-flash-lite`（Google 目前就把舊名稱轉到這個模型，行為不變，只是寫明）。
- `DEFAULT_IMAGE_MODEL`（舊的生成式去字）維持 `gemini-2.5-flash-image`，本版不動。
- 每次呼叫可指定 `--max-time`：NB3 600 秒，其他維持 180 秒。
- CLI 新增 `--cloud-layers [standard|fine]`；舊的 `--cloud-refine`、`--cloud-inpaint` 保留。
- 金鑰仍只透過 `0o600` 暫存設定檔傳給 curl（不進命令列或 URL）。

### 6.10 金鑰儲存

- **macOS（兩個版本）**：改存 macOS 鑰匙圈（服務名 `com.yikai.nblm2pptx.gemini`）。首次啟動若發現舊的 `cloud.json`，搬進鑰匙圈後刪除舊檔。
- **Windows／其他**：維持現有 `0o600` 檔案。
- 這是實作選擇，審核規範沒有要求；選它是因為金鑰屬於憑證，鑰匙圈比明文檔案安全。

### 6.11 App Store 合規

- **建置**：`appstore` feature 不再排除 `cloud`；改為 App Store 版必須經過同意閘門才能呼叫網路。
  - 強制機制：`CloudConfig` 在 `appstore` 建置下只能由「已同意」狀態建立（型別上需要一個同意憑證值）；加單元測試證明未同意時無法建立。
- **沙盒**：用 `--sandbox-test` 建置實測 curl 子行程能否連線。若被擋，macOS 改用 `NSURLSession`（經 `objc2`）實作同一介面。
- **隱私權政策**（`PRIVACY.md`，中英文）：改寫「唯一的網路連線」段落，加入「選用的雲端模式」說明，內容與同意畫面一致。
- **App Store 隱私標示**：維持 DATA_NOT_COLLECTED（使用者決定，見第 9 節）。
- **審查備註**：說明功能需使用者自備付費 key、不附測試 key；同意畫面在勾選選項時即出現，不需要 key 也能看到；附示範影片連結。審查備註與上架步驟寫在本機的 `macos-app/docs/APP_STORE.md`（不進 repo）。
- **打包檢查**（本機 Fastfile）：`verify_pkg_appstore_ready!` 的「商店版不得含雲端端點」檢查（T8b、T18b）改為「可以含端點，但二進位必須含同意閘門的標記字串」；相應更新回歸測試。

### 6.12 平台範圍

- macOS GUI（獨立版、App Store 版）與 CLI：本版完整支援與驗證。
- Windows：程式碼路徑相同（curl.exe），隨版本編入；只做交叉編譯檢查，實機未驗證，發行說明標註。

## 7. 里程碑

| 里程碑 | 內容 | 完成條件 |
| :--- | :--- | :--- |
| **M0 原型與去留判定** | 用 7 份實測 SVG + 再實測 3 頁，寫最小 SVG→PPTX 原型；決定解析方式（6.3）；量強化通用指令的細度 | 見第 8 節門檻；未達門檻則停下與使用者重新討論 |
| M1 `n2p-ooxml` 擴充 | `gradFill`、alpha、`custGeom`、`effectLst`（陰影、光暈）、`xfrm rot`、圖片 `srcRect` 與圖片幾何 | 每項有單元測試；PowerPoint 開檔無修復提示（`xtask compat`） |
| M2 SVG 解析 | Scene 模型、支援清單、缺值預設、清單外偵測 | 合成 fixture 測試；7 份實測 SVG 本機驗證全數可解析或正確判為清單外 |
| M3 NB3 用戶端 | `generateContent` + `imageConfig.task`、依 mimeType 取 part、逾時、重試、快取、費用計算、預掃 | 以錄製的回應做離線測試；真實呼叫 1 頁 |
| M4 合成與組裝 | 6.5 像素合成、6.6 文字校正、6.4 輸出、逐頁退路 | 10 頁實測達第 8 節門檻 |
| M5 GUI 與 CLI | 同意畫面、鑰匙圈、費用預估、細度、進度、防睡眠、取消、報告 | 手動走過完整流程；`cargo test`、`clippy`、`fmt` 全過 |
| M6 App Store | feature 調整、同意閘門強制機制、`PRIVACY.md`、本機 `APP_STORE.md` 與 Fastfile、沙盒實測、示範影片 | `--sandbox-test` 實測連線成功；回歸測試全過；兩版以 0.3.0 一起發布 |

## 8. 驗證與門檻

- **M0 去留門檻**（10 頁，同頁比較 NB3 模式與現有本機「物件版」）：
  - 轉出的 PPTX 截圖與原頁的平均像素差：NB3 模式 ≤ 本機流程。
  - 文字內容字元正確率：NB3 模式 ≥ 本機流程。
  - 校正後字級誤差中位數 ≤ 10%。
  - 可獨立選取的物件數：NB3 模式 ≥ 本機流程。
- **自動測試**：Scene 解析、座標換算、`custGeom` 產生、像素合成遮罩邏輯、文字配對、同意閘門，都用合成資料做單元測試。
- **相容性**：`xtask compat` 用 PowerPoint 開啟產物，無修復提示。
- **費用**：每次轉換的報告列出 token 用量與換算費用；測試期間累計，與 Google 帳單對帳一次。

## 9. 使用者的決定（2026-12-09）

1. **App Store 隱私標示：維持 DATA_NOT_COLLECTED。** 理由：開發者沒有伺服器，資料直接送到使用者自己的 Google 帳號。風險：審核員可能認定為第三方資料分享而要求修改；屆時依退件理由改為申報。`PRIVACY.md` 與同意畫面仍須如實說明資料送往 Google（5.1.1、5.1.2(i) 的要求與標示無關）。
2. **審查備註不附測試金鑰。** 風險：依 2.1「功能無法驗證」被拒。補救（我的判斷）：審查備註寫明「需使用者自備付費 Gemini 金鑰」、說明不需金鑰即可看到同意畫面的操作路徑，並附一段實際轉換的示範影片連結（螢幕錄影，用公開的 `fixtures/floyd.pdf`，不用私人簡報）。
3. **發布時程：App Store 版與獨立版同為 0.3.0 一起發布。** App Store 版過審後兩邊同時公告。
4. **付費實測預算上限 US$20。** 測試集用同一份 18 頁簡報（只存在本機），M0／M4 的 10 頁由我挑選，涵蓋封面、分格漫畫、環形圖、多欄卡片、標註五類版面。每次實測後累計 token 換算費用，接近上限前先停下詢問。金鑰：使用者撤銷對話中貼過的舊金鑰後，以剪貼簿方式存入新金鑰到鑰匙圈（`security add-generic-password -s nblm2pptx-gemini`）。

## 10. 我做的判斷（請使用者核對）

- 舊的兩個 GUI 雲端選項移除、CLI 保留（6.1、6.9）。
- macOS 金鑰改存鑰匙圈並自動搬移舊檔（6.10）。
- 預設細度「標準」；「精細」用文字模型預掃（6.7）。
- 同時處理 3 頁、NB3 逾時 600 秒、重試 1 次（6.2）。
- Windows 隨版本編入但不實機驗證（6.12）。
- 不加 SVG 點陣化器；清單外元素整頁退回本機流程（2、6.3）。
- `DEFAULT_TEXT_MODEL` 改為明確的 `gemini-3.5-flash-lite`（6.9）。
- NB3 模式只套用在「物件版」；「兩者」時標準版仍走本機，每頁只送一次（6.1）。
- 轉換中只做三項不需點陣化的品質檢查，門檻 M0 校正（6.8）。
- 計費採「盡力而為」：快取避免重送已完成頁；逾時或取消可能已計費，於同意畫面與報告中說明（6.2）。
- 回應快取放 App 快取資料夾，保留 7 天，可手動清除，並寫進同意畫面與隱私權政策（6.2）。
- 沿用現有 DPI 設定（GUI 預設 225 dpi），不為 NB3 另改（6.5）。
