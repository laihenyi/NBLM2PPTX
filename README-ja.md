# NBLM2PPTX - NotebookLM PDF を PPTX に変換

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![GitHub stars](https://img.shields.io/github/stars/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/stargazers)
[![GitHub forks](https://img.shields.io/github/forks/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/network/members)
[![GitHub issues](https://img.shields.io/github/issues/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/issues)

NotebookLM からエクスポートした PDF を、**背景画像・ネイティブ図形／表・編集可能なテキスト層に分離された** PPTX に変換します。

> ✨ **更新 (2026-12-07)**: **NBLM2PPTX v0.2.0** リリース — リッチテキスト（色・蛍光マーカー・太字・縦書き）、ネイティブ図形／表、1px 精度のオブジェクト切り出し＋SVG ベクター化、そして **Windows x64 ネイティブ版** を追加しました。

[English](README.md) | [繁體中文](README-zh-TW.md) | [简体中文](README-zh-CN.md) | [Español](README-es.md) | [Français](README-fr.md)

## ネイティブアプリ（macOS & Windows、オフライン Rust）

**NBLM2PPTX** はローカル環境で完結するネイティブアプリです。標準では API キー不要、ファイルはアップロードされません。ソースコード：[`macos-app/`](macos-app/)。

- **ダウンロード（v0.2.0）**：
  - **macOS**：[Mac App Store](https://apps.apple.com/app/nblm2pptx/id6825578643) または [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/tag/v0.2.0)（`NBLM2PPTX-notarized.zip`、公証済み）
  - **Windows (x64)**：[GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/tag/v0.2.0)（`NBLM2PPTX-windows-x64.zip`、`NBLM2PPTX.exe` GUI ＋ `n2p.exe` CLI）
- **オフライン OCR**：macOS は Apple Vision、Windows は内蔵 `Windows.Media.Ocr` を使用（縦書き補完対応）
- **リッチテキスト＆ネイティブ図形／表**：文字色・蛍光マーカー・太字・箇条書き・縦書き（`eaVert`）を保持し、枠線カードや表を PowerPoint ネイティブの図形・表として出力
- **高精度オブジェクト切り出し**：MobileSAM ボックスプロンプト＋1px 境界スナップで切り出し、フラットアイコンは SVG＋PNG で二重埋め込み
- **任意のクラウドレイヤーモード（BYOK、Mac App Store 版・単体配布版の両方）**：既定は完全オフライン。詳細設定で「用 Nano Banana 3 拆解圖層」にチェックすると、Google Gemini（Nano Banana 3）が各ページを個別に編集できるレイヤーに分解します（オブジェクト版のみ）。課金を有効にした個人の Gemini API キーが必要で、有効にする前にデータ送信の説明を表示して同意を得ます。従来の意味補正と生成的背景補完はコマンドライン専用になりました
- **動作要件**：Apple Silicon macOS 12 以降、または Windows 10 (1803+) / Windows 11 (64-bit)。初回起動時にモデル（約 253 MB）をダウンロード

ビルド方法・CLI の使い方：[`macos-app/README.md`](macos-app/README.md)／サードパーティライセンス：[`macos-app/THIRD-PARTY.md`](macos-app/THIRD-PARTY.md)。

### 変換前後の比較（標準版）

| 元の PDF（NotebookLM） | 出力（編集可能な PPTX） |
|:---:|:---:|
| <img src="assets/demo-after.png" width="400"> | <img src="assets/demo-native-v0.1.1-alpha6.jpg" width="400"> |
| <img src="assets/demo-v1.1-original.jpg" width="400"> | <img src="assets/demo-native-v0.1.1-kitchen.jpg" width="400"> |

> テキストは編集可能になり、NotebookLM の透かしは自動除去されます（画像は v0.1.1 プレビュー。v0.2.0 で蛍光マーカー・太字・縦書き・ネイティブ図形／表に対応しました）。

### v0.2.0（2026-12-07）

- **Windows x64 ネイティブ版を追加**：`Windows.Media.Ocr` オフライン認識とポータブルな `NBLM2PPTX.exe` / `n2p.exe`
- **リッチテキスト・ネイティブ図形／表**：蛍光マーカー・太字・縦書き・枠線カード・表のネイティブ出力に対応
- **1px 精度オブジェクト切り出し＋SVG ベクター化**：白縁や誤分割を大幅に低減
- **任意 BYOK クラウドモード**（単体配布版／CLI のみ）

### v0.1.1（2026-10-21）

- オブジェクト版を約 2 倍高速化し、ピークメモリを約 6 GB → 約 1.9 GB に削減

### v0.1.0（2026-10-21）

- 初回リリース：ドラッグ＆ドロップ対応 macOS アプリ

## Gemini 支援 Web 版（更新終了）

旧 Web 版は [`legacy-web/`](legacy-web/) にアーカイブ済みで**更新終了**です。説明：[`legacy-web/README-ja.md`](legacy-web/README-ja.md)。

## License

MIT License
