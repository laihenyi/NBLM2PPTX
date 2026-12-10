# NBLM2PPTX - NotebookLM PDF 轉 PPTX 工具

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![GitHub stars](https://img.shields.io/github/stars/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/stargazers)
[![GitHub forks](https://img.shields.io/github/forks/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/network/members)
[![GitHub issues](https://img.shields.io/github/issues/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/issues)

將 NotebookLM 產出的 PDF 轉換成**底圖、原生形狀／表格與可編輯文字分離**的 PPTX 簡報檔案。

> 🆕 **v0.3.0 即將推出：Nano Banana 3 圖層模式**——由 Google Nano Banana 3 把每頁拆成圖層，投影片上的每個物件都變成可單獨編輯的 PowerPoint 元件：人物、圖示、卡片、文字都能各自移動、刪除或替換。選配功能，自備 Gemini API Key。[看功能說明 ↓](#nb3)

> ✨ **更新 (2026-12-07)**: **NBLM2PPTX v0.2.0** 發布——全面升級富文本（多色、螢光筆、粗體、直排中文）、原生可編輯卡片與表格、1px 貼邊物件切出與 SVG 向量化，並正式新增 **Windows x64 原生離線版**。詳見下方說明。

[English](README.md) | [简体中文](README-zh-CN.md) | [日本語](README-ja.md) | [Español](README-es.md) | [Français](README-fr.md)

## 原生桌面版（macOS & Windows，離線 Rust）

**NBLM2PPTX** 是在本機執行的原生桌面 App：預設不需要 API key，檔案不上傳。原始碼在 [`macos-app/`](macos-app/)。

- **下載（v0.2.0）**：
  - **macOS**：[Mac App Store](https://apps.apple.com/app/nblm2pptx/id6825578643) 或 [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/tag/v0.2.0)（`NBLM2PPTX-notarized.zip`，Developer ID 簽章並通過 Apple 公證）
  - **Windows (x64)**：[GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/tag/v0.2.0)（`NBLM2PPTX-windows-x64.zip`，內含圖形介面 `NBLM2PPTX.exe` 與命令列 `n2p.exe`）
- **離線 OCR**：macOS 使用內建 Apple Vision；Windows 使用內建 `Windows.Media.Ocr`（皆支援多欄閱讀順序與直排中文補辨識）
- **富文本與排版**：保留多色文字、螢光筆標記色（`<a:highlight>`）、筆畫粗體偵測、項目符號縮排與段落對齊
- **原生形狀與表格**：自動偵測框線卡片與格線表格，轉為 PowerPoint 原生圓角形狀與可編輯 `<a:tbl>` 表格
- **去字與去浮水印**：只擦文字筆畫與浮水印；平坦背景平滑還原，有紋理背景交給本機 LaMa 模型重建（macOS 支援 CoreML GPU 加速）
- **物件切出與向量化**：結合連通元件與 MobileSAM 框提示加上 1px 全解析度貼邊收斂，切出可移動圖片；扁平色塊圖示自動同時嵌入無損 SVG 與相容 PNG
- **🆕 Nano Banana 3 圖層模式（選配、BYOK，v0.3.0 推出）**：投影片上的每個物件都變成可單獨編輯的元件，詳見下方 [Nano Banana 3 圖層模式](#nb3)。其餘功能維持 100% 離線；舊的語意校對與生成式背景修補改為僅指令列提供
- **系統需求**：
  - macOS：Apple Silicon；macOS 12 以上支援 GPU 加速；首次啟動下載模型（約 253 MB）
  - Windows：Windows 10 (1803+) / Windows 11 (64-bit)，需安裝系統中文或英文 OCR 語言套件；首次啟動下載模型（約 253 MB，存於 `%LOCALAPPDATA%\n2p`）

建置、命令列用法與設計筆記見 [`macos-app/README.md`](macos-app/README.md)；第三方授權見 [`macos-app/THIRD-PARTY.md`](macos-app/THIRD-PARTY.md)。

<a id="nb3"></a>
### 🆕 Nano Banana 3 圖層模式（v0.3.0 即將推出）

本機流程能把文字乾淨分離，但插畫、分格漫畫、環形圖這類版面，物件常黏在背景裡。選配的 **Nano Banana 3 圖層模式**把每頁送到 Google 的 Nano Banana 3 模型（`gemini-nano-banana-3`，`SVG_LAYERING` 任務），拆成背景、物件圖層、文字與向量形狀；NBLM2PPTX 再把這些圖層重建成 **PowerPoint 原生元件，投影片上的每個物件都能單獨移動、刪除或替換**。

**實例**（公開範例投影片；PPTX 以 LibreOffice 渲染）：

| 原稿（NotebookLM PDF） | NB3 輸出（未編輯） | 拖曳物件後 |
|:---:|:---:|:---:|
| <img src="assets/demo-v1.1-original.jpg" width="280"> | <img src="assets/nb3-kitchen-output.jpg" width="280"> | <img src="assets/nb3-kitchen-moved.jpg" width="280"> |

插圖被拆成一張廚房背景（人物背後的區域已補畫）加上 6 張獨立的去背圖片；標題、內文與紅色卡片成為可編輯文字框與原生形狀（停止圖示由 3 個向量形狀組成）：

<img src="assets/nb3-kitchen-pieces.jpg" width="800">

同一頁用本機物件版轉換時，整張插圖仍是一張圖片：

<img src="assets/local-kitchen-pieces.jpg" width="640">

第三欄只移動了元件位置：人物、沙拉碗與油花往左移，奶油移到中間，酪梨籃移到右邊，沒有任何修圖。

- **每個物件都是獨立元件**：背景成為底圖；每個插圖、人物、圖示各自成為去背圖片；卡片、對話框、箭頭成為 PowerPoint 原生形狀，保留漸層、外框與陰影；文字成為可編輯文字框。圖層前後順序不變，每個元件在 PowerPoint 的「選取窗格」都有名稱（`NB3_…`），方便找到、隱藏或替換。
- **文字準確、畫質不降**：文字內容、顏色與字型取自模型拆出的圖層，文字框位置與字級再用本機 Apple Vision 校正。物件像素在對得上的地方都取自原始高解析度畫面，模型生成的像素只用來補去字處與被遮住的區域，所以移開形狀不會留下殘影。
- **不會比本機流程差**：每頁都要通過品質檢查（有完整的滿版背景、至少找回 80% 的文字、文字沒有被烤進物件圖片）。檢查不過、逾時或 SVG 超出支援範圍的頁面，自動改走本機流程，其他頁不受影響；結果報告會列出哪些頁退回本機、原因是什麼。
- **兩種細度**：**標準**（每頁約 US$0.35–0.62）與**精細**（每頁約 US$0.60–1.00，拆得更細）。
- **費用由你掌握**：轉換前顯示將送出的頁數、預估費用與時間，等你確認才開始；處理中可看到每頁狀態；按「取消」會立即中止進行中的請求，並顯示已發生的費用；結果報告顯示實際費用（只計入已收到回應的呼叫）。回應會快取在本機，同一份 PDF 重新轉換時，已完成的頁面不會再計費。
- **隱私優先**：預設關閉。啟用時會說明送出哪些資料並取得你的同意。頁面影像直接從你的電腦送到 Google Gemini API，使用你自己的金鑰，開發者沒有伺服器。金鑰存在 macOS 鑰匙圈，按「刪除金鑰」即可移除。超過 7 天的快取會在下次開啟 App 時自動刪除，也可隨時按「清除雲端快取」立即刪除。隱私權政策（[PRIVACY.md](PRIVACY.md)）將隨 v0.3.0 更新，草稿見[功能分支上的版本](https://github.com/laihenyi/NBLM2PPTX/blob/feat/nano-banana-3-layers/PRIVACY.md)。
- **App 與指令列都能用**：在 App 選「物件版」，到「進階設定」勾選「用 Nano Banana 3 拆解圖層」；指令列用 `n2p convert deck.pdf --extract-objects --cloud-layers standard`（或 `fine`）。Mac App Store 版也包含這項功能。

使用前請注意：

- 需自備已開通計費的 Gemini API Key（Google AI Studio），費用由你的 Google 帳號支付；逾時重試可能產生額外費用。
- 速度：每次同時送 3 頁，每組 3 頁約需 1.5–5.5 分鐘。
- 標準模式對分格漫畫拆得較粗：格內人物可能留在整格圖片裡。
- **還不是每一頁都能走 NB3**：用三張公開範例投影片實測，只有上面的廚房頁走 NB3 完成。漫畫頁（Alpha-6）NB3 有拆出人物，但背景畫成純色方塊；網狀圖頁則被整頁重建成向量。這兩種情況目前都會自動退回本機流程，但已送出的呼叫仍會計費（這兩頁分別約 US$0.54 與 US$0.12）。
- 已在 macOS（Apple Silicon）實測。v0.3.0 發布前，可從 [`feat/nano-banana-3-layers`](https://github.com/laihenyi/NBLM2PPTX/tree/feat/nano-banana-3-layers) 分支的原始碼建置試用（見該分支的 [`macos-app/README.md`](https://github.com/laihenyi/NBLM2PPTX/blob/feat/nano-banana-3-layers/macos-app/README.md)）。

### 前後比較（標準版）

| 原稿（NotebookLM PDF） | 輸出（可編輯 PPTX，原生 App） |
|:---:|:---:|
| <img src="assets/demo-after.png" width="400"> | <img src="assets/demo-native-v0.1.1-alpha6.jpg" width="400"> |
| <img src="assets/demo-v1.1-original.jpg" width="400"> | <img src="assets/demo-native-v0.1.1-kitchen.jpg" width="400"> |

> 文字變成可編輯的文字框，插圖與背景乾淨分離，NotebookLM 浮水印自動移除（上圖為 v0.1.1 基準截圖；v0.2.0 起已進一步支援螢光筆標記、粗體、直排中文與原生卡片／表格）。

### v0.2.0（2026-12-07）

- **新增 Windows x64 原生版**：支援 Windows 10/11 內建 `Windows.Media.Ocr` 離線文字辨識、原生字型偵測（`Microsoft JhengHei`／`Noto Sans TC`）、防休眠與單檔解壓即用的 `NBLM2PPTX.exe` / `n2p.exe`
- **富文本深度還原**：支援多色文字、螢光筆標記色（`<a:highlight>`）、筆畫粗體偵測、項目符號縮排、多欄閱讀順序與直排中文（`eaVert`，含漫畫氣泡自動偵測）
- **原生 PowerPoint 卡片與表格**：自動辨識框線卡片與格線表格，轉為可直接修改底色、邊框與儲存格的原生 OOXML 形狀與表格
- **物件切出全面升級**：以背景前景分析搭配 MobileSAM 框提示與 1px 全解析度邊界收斂，大幅減少光暈白邊與複雜場景誤切；扁平圖示自動雙軌嵌入無損 SVG + PNG
- **零殘影智慧去字與去浮水印**：修正大面積遮罩白邊與深色背景殘留
- **選配 BYOK 雲端極致模式**（僅獨立下載版／CLI）：可自備 Gemini API Key 進行語意精修與生成式背景修補

### v0.1.1（2026-10-21）

- **物件版快約一倍，記憶體峰值從約 6 GB 降到約 1.9 GB**：SAM 改在純 CPU 上跑（11 頁簡報 47–86 秒，原本 103–183 秒）
- 多行內文依原稿靠左（原本一律置中）
- 物件切出的遮罩外擴加速
- GUI：模型區塊顯示 LaMa 的 GPU 版是否就緒
- 開發工具：PowerPoint 相容性檢查只讀取、只關閉自己開啟的簡報

### v0.1.0（2026-10-21）

- 首次發布：拖放式 App，已簽章並通過公證
- 速度（Apple Silicon，11 頁簡報）：標準版 29–45 秒（約 1.1–1.4 GB），物件版 103–183 秒（約 6 GB）

## Gemini 輔助網頁版（已停止更新）

早期的 Gemini 輔助網頁版（`index.html` 與各語言版本、示範影片專案）已封存在 [`legacy-web/`](legacy-web/)，**不再更新**；需要的開發者可自行取用。說明文件：[`legacy-web/README-zh-TW.md`](legacy-web/README-zh-TW.md)。

## License

MIT License
