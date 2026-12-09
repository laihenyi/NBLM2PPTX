# NBLM2PPTX - NotebookLM PDF 轉 PPTX 工具

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![GitHub stars](https://img.shields.io/github/stars/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/stargazers)
[![GitHub forks](https://img.shields.io/github/forks/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/network/members)
[![GitHub issues](https://img.shields.io/github/issues/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/issues)

將 NotebookLM 產出的 PDF 轉換成**底圖、原生形狀／表格與可編輯文字分離**的 PPTX 簡報檔案。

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
- **選配雲端圖層模式（BYOK，App Store 版與獨立版都提供）**：預設 100% 離線。在「進階設定」勾選「用 Nano Banana 3 拆解圖層」，由 Google Gemini（Nano Banana 3）把每頁拆成可個別編輯的圖層（只套用在物件版）。需自備已開通計費的 Gemini API Key；啟用前會顯示資料傳送說明並取得你的同意。舊的語意校對與生成式背景修補改為僅指令列提供
- **系統需求**：
  - macOS：Apple Silicon；macOS 12 以上支援 GPU 加速；首次啟動下載模型（約 253 MB）
  - Windows：Windows 10 (1803+) / Windows 11 (64-bit)，需安裝系統中文或英文 OCR 語言套件；首次啟動下載模型（約 253 MB，存於 `%LOCALAPPDATA%\n2p`）

建置、命令列用法與設計筆記見 [`macos-app/README.md`](macos-app/README.md)；第三方授權見 [`macos-app/THIRD-PARTY.md`](macos-app/THIRD-PARTY.md)。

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
