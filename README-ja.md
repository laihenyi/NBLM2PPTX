# NBLM2PPTX - NotebookLM PDF を PPTX に変換

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![GitHub stars](https://img.shields.io/github/stars/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/stargazers)
[![GitHub forks](https://img.shields.io/github/forks/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/network/members)
[![GitHub issues](https://img.shields.io/github/issues/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/issues)

NotebookLM からエクスポートした PDF を、**背景画像・ネイティブ図形／表・編集可能なテキスト層に分離された** PPTX に変換します。

> 🆕 **v0.3.0 で登場予定：Nano Banana 3 レイヤーモード** — Google の Nano Banana 3 が各ページをレイヤーに分解し、スライド上のオブジェクトひとつひとつが個別に編集できる PowerPoint 要素になります。人物・アイコン・カード・テキストを個別に移動・削除・差し替えできます。任意機能で、ご自身の Gemini API キーを使います。[機能の詳細 ↓](#nb3)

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
- **🆕 Nano Banana 3 レイヤーモード（任意・BYOK、v0.3.0 で登場予定）**：スライド上のすべてのオブジェクトが個別に編集できる要素になります。詳しくは下の [Nano Banana 3 レイヤーモード](#nb3) を参照。それ以外の機能は 100% オフラインのままです。従来の意味補正と生成的背景補完はコマンドライン専用になりました
- **動作要件**：Apple Silicon macOS 12 以降、または Windows 10 (1803+) / Windows 11 (64-bit)。初回起動時にモデル（約 253 MB）をダウンロード

ビルド方法・CLI の使い方：[`macos-app/README.md`](macos-app/README.md)／サードパーティライセンス：[`macos-app/THIRD-PARTY.md`](macos-app/THIRD-PARTY.md)。

<a id="nb3"></a>
### 🆕 Nano Banana 3 レイヤーモード（v0.3.0 で登場予定）

ローカル処理は文字をきれいに分離できますが、イラスト、コマ割り漫画、円環図などでは、オブジェクトが背景に貼り付いたまま残りがちです。任意の **Nano Banana 3 レイヤーモード**は、各ページを Google の Nano Banana 3 モデル（`gemini-nano-banana-3`、`SVG_LAYERING` タスク）に送り、背景・オブジェクトレイヤー・テキスト・ベクター図形に分解します。NBLM2PPTX はそれを **PowerPoint のネイティブ要素として組み立て直すので、スライド上のオブジェクトをひとつずつ移動・削除・差し替えできます**。

**実例**（公開サンプルスライド。PPTX は LibreOffice でレンダリング）：

| 元のスライド（NotebookLM PDF） | NB3 の出力（未編集） | オブジェクトを動かした後 |
|:---:|:---:|:---:|
| <img src="assets/demo-v1.1-original.jpg" width="280"> | <img src="assets/nb3-kitchen-output.jpg" width="280"> | <img src="assets/nb3-kitchen-moved.jpg" width="280"> |

イラストは、キッチンの背景（人物の後ろの部分は補完済み）と 6 枚の独立した透過画像に分解されました。タイトル・本文・赤いカードは編集可能なテキストボックスとネイティブ図形になります（停止アイコンは 3 つのベクター図形）：

<img src="assets/nb3-kitchen-pieces.jpg" width="800">

同じスライドをローカルのオブジェクト版で変換すると、イラスト全体が 1 枚の画像のままです：

<img src="assets/local-kitchen-pieces.jpg" width="640">

3 列目は要素の位置を動かしただけです（人物・サラダボウル・オイルを左へ、バターを中央へ、アボカドのかごを右へ）。レタッチは一切していません。

- **オブジェクトごとに独立した要素**：背景は下地の画像に、イラスト・人物・アイコンはそれぞれ透過画像に、カード・吹き出し・矢印はグラデーション・枠線・影を保った PowerPoint のネイティブ図形に、テキストは編集可能なテキストボックスになります。重なり順はそのまま保たれ、各要素には PowerPoint の「選択ウィンドウ」で名前（`NB3_…`）が付くので、探す・隠す・差し替えるのも簡単です。
- **正確なテキスト、元の画質**：テキストの内容・色・フォントはモデルのレイヤーから取り、テキストボックスの位置と文字サイズは端末内の Apple Vision で補正します。オブジェクトの画素は、位置が合う部分では元の高解像度ページから取り、モデルが生成した画素は文字を消した部分と隠れていた部分の補完にだけ使います。そのため図形を動かしても跡が残りません。
- **ローカル処理より悪くならない**：各ページは品質チェック（全面を覆う背景がある、テキストの 80% 以上を回収できた、テキストがオブジェクト画像に焼き込まれていない）を通ります。チェックに通らない、タイムアウトした、または対応外の SVG を含むページは自動的にローカル処理に切り替わり、ほかのページには影響しません。どのページがなぜ切り替わったかはレポートに表示されます。
- **2 つの細かさ**：**標準**（1 ページあたり約 US$0.35–0.62）と**精細**（1 ページあたり約 US$0.60–1.00、より細かく分解）。
- **費用は自分で管理**：変換前に、送信するページ数と推定費用・所要時間を表示し、確認してから開始します。処理中は各ページの状態を確認できます。「取消」（キャンセル）を押すと進行中のリクエストをすぐに止め、発生済みの費用を表示します。結果レポートには実際の費用（応答を受け取った呼び出し分）が表示されます。応答はローカルにキャッシュされるので、同じ PDF をもう一度変換しても、完了済みのページには再び課金されません。
- **プライバシー重視**：既定はオフ。有効にするときは、何が送信されるかを説明して同意を求めます。ページ画像はあなたのコンピューターから Google Gemini API へ、あなた自身のキーで直接送られます。開発者のサーバーはありません。キーは macOS のキーチェーンに保存され、「刪除金鑰」（キーを削除）で消せます。7 日を過ぎたキャッシュは次にアプリを開いたときに自動で削除され、「清除雲端快取」（クラウドキャッシュを消去）ですぐに削除することもできます。プライバシーポリシー（[PRIVACY.md](PRIVACY.md)）は v0.3.0 のリリース時に更新します。草案は[機能ブランチ上の版](https://github.com/laihenyi/NBLM2PPTX/blob/feat/nano-banana-3-layers/PRIVACY.md)をご覧ください。
- **アプリでもコマンドラインでも**：アプリでは「物件版」（オブジェクト版）を選び、詳細設定で「用 Nano Banana 3 拆解圖層」にチェックします。コマンドラインでは `n2p convert deck.pdf --extract-objects --cloud-layers standard`（または `fine`）。Mac App Store 版にも含まれます。

利用前の注意：

- 課金を有効にした個人の Gemini API キー（Google AI Studio）が必要です。費用はあなたの Google アカウントに請求されます。タイムアウト後の再試行で追加の費用が発生することがあります。
- 速度：3 ページずつ同時に送信し、3 ページあたり約 1.5–5.5 分かかります。
- 標準モードはコマ割り漫画の分解が粗く、コマ内の人物がコマの画像に残ることがあります。
- **まだすべてのページが NB3 を通るわけではありません**：公開サンプル 3 枚で試したところ、NB3 で完了したのは上のキッチンのページだけでした。漫画のページ（Alpha-6）では Nano Banana 3 が人物を分離したものの背景を単色で描き、ネットワーク図のページではページ全体をベクターで描き直しました。どちらの場合も現在は自動的にローカル処理に切り替わりますが、送信済みの呼び出しには課金されます（この 2 ページでそれぞれ約 US$0.54 と US$0.12）。
- macOS（Apple Silicon）で動作を確認済みです。v0.3.0 のリリースまでは、[`feat/nano-banana-3-layers`](https://github.com/laihenyi/NBLM2PPTX/tree/feat/nano-banana-3-layers) ブランチをソースからビルドして試せます（同ブランチの [`macos-app/README.md`](https://github.com/laihenyi/NBLM2PPTX/blob/feat/nano-banana-3-layers/macos-app/README.md) を参照）。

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
