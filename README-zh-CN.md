# NBLM2PPTX - NotebookLM PDF 转 PPTX 工具

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![GitHub stars](https://img.shields.io/github/stars/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/stargazers)
[![GitHub forks](https://img.shields.io/github/forks/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/network/members)
[![GitHub issues](https://img.shields.io/github/issues/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/issues)

将 NotebookLM 导出的 PDF 转换成**底图、原生形状／表格与可编辑文字分离**的 PPTX 演示文稿。

> 🆕 **v0.3.0 即将推出：Nano Banana 3 图层模式**——由 Google Nano Banana 3 把每页拆成图层，幻灯片上的每个对象都变成可单独编辑的 PowerPoint 元素：人物、图标、卡片、文字都能各自移动、删除或替换。可选功能，自备 Gemini API Key。[查看功能说明 ↓](#nb3)

> ✨ **更新 (2026-12-07)**: **NBLM2PPTX v0.2.0** 发布——全面升级富文本（多色、荧光笔、粗体、竖排中文）、原生可编辑卡片与表格、1px 贴边对象提取与 SVG 矢量化，并正式新增 **Windows x64 原生离线版**。

[English](README.md) | [繁體中文](README-zh-TW.md) | [日本語](README-ja.md) | [Español](README-es.md) | [Français](README-fr.md)

## 原生桌面版（macOS & Windows，离线 Rust）

**NBLM2PPTX** 是在本机运行的原生桌面应用：默认不需要 API key，文件不上传。源代码在 [`macos-app/`](macos-app/)。

- **下载（v0.2.0）**：
  - **macOS**：[Mac App Store](https://apps.apple.com/app/nblm2pptx/id6825578643) 或 [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/tag/v0.2.0)（`NBLM2PPTX-notarized.zip`，Developer ID 签名并通过 Apple 公证）
  - **Windows (x64)**：[GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/tag/v0.2.0)（`NBLM2PPTX-windows-x64.zip`，包含图形界面 `NBLM2PPTX.exe` 与命令行 `n2p.exe`）
- **离线 OCR**：macOS 使用内置 Apple Vision；Windows 使用内置 `Windows.Media.Ocr`（支持多栏顺序与竖排中文检测）
- **富文本与原生形状**：保留多色文字、荧光笔高亮、粗体、项目符号、竖排中文，并自动识别边框卡片与表格输出为原生 PowerPoint 形状与表格
- **去字与对象提取**：笔画级擦除配合本地 LaMa 模型重建；MobileSAM 框提示 + 1px 边缘收敛分离独立对象，扁平图标自动双轨嵌入 SVG + PNG
- **🆕 Nano Banana 3 图层模式（可选、BYOK，v0.3.0 推出）**：幻灯片上的每个对象都变成可单独编辑的元素，详见下方 [Nano Banana 3 图层模式](#nb3)。其余功能保持 100% 离线；旧的语义校对与生成式背景修补改为仅命令行提供
- **系统需求**：Apple Silicon macOS 12+，或 Windows 10 (1803+) / Windows 11 (64-bit)；首次运行下载本地模型（约 253 MB）

构建、命令行用法与设计笔记见 [`macos-app/README.md`](macos-app/README.md)；第三方许可见 [`macos-app/THIRD-PARTY.md`](macos-app/THIRD-PARTY.md)。

<a id="nb3"></a>
### 🆕 Nano Banana 3 图层模式（v0.3.0 即将推出）

本地流程能把文字干净分离，但插画、分格漫画、环形图这类版面，对象常粘在背景里。可选的 **Nano Banana 3 图层模式**把每页发送到 Google 的 Nano Banana 3 模型（`gemini-nano-banana-3`，`SVG_LAYERING` 任务），拆成背景、对象图层、文字与矢量形状；NBLM2PPTX 再把这些图层重建为 **PowerPoint 原生元素，幻灯片上的每个对象都能单独移动、删除或替换**。

**实例**（公开示例幻灯片；PPTX 由 LibreOffice 渲染）：

| 原稿（NotebookLM PDF） | NB3 输出（未编辑） | 拖动对象后 |
|:---:|:---:|:---:|
| <img src="assets/demo-v1.1-original.jpg" width="280"> | <img src="assets/nb3-kitchen-output.jpg" width="280"> | <img src="assets/nb3-kitchen-moved.jpg" width="280"> |

插图被拆成一张厨房背景（人物背后的区域已补画）加上 6 张独立的透明背景图片；标题、正文与红色卡片成为可编辑文本框与原生形状（停止图标由 3 个矢量形状组成）：

<img src="assets/nb3-kitchen-pieces.jpg" width="800">

同一页用本地对象版转换时，整张插图仍是一张图片：

<img src="assets/local-kitchen-pieces.jpg" width="640">

第三栏只移动了元素位置：人物、沙拉碗与油花往左移，黄油移到中间，牛油果篮移到右边，没有任何修图。

- **每个对象都是独立元素**：背景成为底图；每个插图、人物、图标各自成为透明背景图片；卡片、对话框、箭头成为 PowerPoint 原生形状，保留渐变、边框与阴影；文字成为可编辑文本框。图层前后顺序不变，每个元素在 PowerPoint 的「选择窗格」中都有名称（`NB3_…`），方便查找、隐藏或替换。
- **文字准确、画质不降**：文字内容、颜色与字体取自模型拆出的图层，文本框位置与字号再用本机 Apple Vision 校正。对象像素在对得上的地方都取自原始高分辨率画面，模型生成的像素只用来补齐去字处与被遮挡的区域，所以移开形状不会留下残影。
- **不会比本地流程差**：每页都要通过质量检查（有完整的满版背景、至少找回 80% 的文字、文字没有被烤进对象图片）。检查不通过、超时或 SVG 超出支持范围的页面，自动改走本地流程，其他页不受影响；结果报告会列出哪些页退回本地、原因是什么。
- **两种精细度**：**标准**（每页约 US$0.35–0.62）与**精细**（每页约 US$0.60–1.00，拆得更细）。
- **费用由你掌控**：转换前显示将发送的页数、预估费用与时间，等你确认才开始；处理中可看到每页状态；按「取消」会立即中止进行中的请求，并显示已产生的费用；结果报告显示实际费用（只计入已收到响应的调用）。响应会缓存在本机，同一份 PDF 重新转换时，已完成的页面不会再次计费。
- **隐私优先**：默认关闭。启用时会说明发送哪些数据并征得你的同意。页面图像直接从你的电脑发送到 Google Gemini API，使用你自己的密钥，开发者没有服务器。密钥保存在 macOS 钥匙串，按「刪除金鑰」（删除密钥）即可移除。超过 7 天的缓存会在下次打开 App 时自动删除，也可随时按「清除雲端快取」（清除云端缓存）立即删除。隐私政策（[PRIVACY.md](PRIVACY.md)）将随 v0.3.0 更新，草稿见[功能分支上的版本](https://github.com/laihenyi/NBLM2PPTX/blob/feat/nano-banana-3-layers/PRIVACY.md)。
- **App 与命令行都能用**：在 App 选「物件版」（对象版），在高级设置中勾选「用 Nano Banana 3 拆解圖層」；命令行使用 `n2p convert deck.pdf --extract-objects --cloud-layers standard`（或 `fine`）。Mac App Store 版也包含此功能。

使用前请注意：

- 需自备已开通计费的 Gemini API Key（Google AI Studio），费用由你的 Google 账号支付；超时重试可能产生额外费用。
- 速度：每次同时发送 3 页，每组 3 页约需 1.5–5.5 分钟。
- 标准模式对分格漫画拆得较粗：格内人物可能留在整格图片里。
- **还不是每一页都能走 NB3**：用三张公开示例幻灯片实测，只有上面的厨房页走 NB3 完成。漫画页（Alpha-6）NB3 拆出了人物，但背景画成纯色方块；网状图页则被整页重建为矢量。这两种情况目前都会自动退回本地流程，但已发送的调用仍会计费（这两页分别约 US$0.54 与 US$0.12）。
- 已在 macOS（Apple Silicon）实测。v0.3.0 发布前，可从 [`feat/nano-banana-3-layers`](https://github.com/laihenyi/NBLM2PPTX/tree/feat/nano-banana-3-layers) 分支的源代码构建试用（见该分支的 [`macos-app/README.md`](https://github.com/laihenyi/NBLM2PPTX/blob/feat/nano-banana-3-layers/macos-app/README.md)）。

### 前后对比（标准版）

| 原稿（NotebookLM PDF） | 输出（可编辑 PPTX，原生 App） |
|:---:|:---:|
| <img src="assets/demo-after.png" width="400"> | <img src="assets/demo-native-v0.1.1-alpha6.jpg" width="400"> |
| <img src="assets/demo-v1.1-original.jpg" width="400"> | <img src="assets/demo-native-v0.1.1-kitchen.jpg" width="400"> |

> 文字变成可编辑的文本框，NotebookLM 水印已移除（图示为 v0.1.1 预览；v0.2.0 起已新增荧光笔高亮、粗体、竖排中文与原生卡片／表格支持）。

### v0.2.0（2026-12-07）

- **新增 Windows x64 原生版**：支持 `Windows.Media.Ocr` 离线识别与便携式 `NBLM2PPTX.exe` / `n2p.exe`
- **富文本与原生形状／表格**：保留多色、荧光笔高亮、粗体、竖排中文，自动生成原生 PowerPoint 卡片与表格
- **1px 精确对象提取与 SVG 矢量化**：大幅降低光晕残留与复杂场景误切
- **可选 BYOK 云端极致模式**（仅独立下载版／CLI）：支持自备 Gemini API Key

### v0.1.1（2026-10-21）

- **对象版快约一倍，内存峰值从约 6 GB 降到约 1.9 GB**：SAM 改为只在 CPU 上运行
- 多行正文按原稿左对齐、对象提取掩码膨胀加速

### v0.1.0（2026-10-21）

- 首次发布：拖放式 macOS 原生应用，已签名并通过公证

## Gemini 辅助网页版（已停止更新）

早期的 Gemini 辅助网页版已归档在 [`legacy-web/`](legacy-web/)，**不再更新**。说明文档：[`legacy-web/README-zh-CN.md`](legacy-web/README-zh-CN.md)。

## License

MIT License
