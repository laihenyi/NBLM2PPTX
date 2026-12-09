# NBLM2PPTX - NotebookLM PDF 转 PPTX 工具

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![GitHub stars](https://img.shields.io/github/stars/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/stargazers)
[![GitHub forks](https://img.shields.io/github/forks/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/network/members)
[![GitHub issues](https://img.shields.io/github/issues/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/issues)

将 NotebookLM 导出的 PDF 转换成**底图、原生形状／表格与可编辑文字分离**的 PPTX 演示文稿。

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
- **可选云端图层模式（BYOK，App Store 版与独立版均提供）**：默认完全离线。在高级设置勾选「用 Nano Banana 3 拆解圖層」，由 Google Gemini（Nano Banana 3）把每页拆成可分别编辑的图层（仅适用于对象版）。需自备已开通计费的 Gemini API Key；启用前会显示数据传送说明并征得你的同意。旧的语义校对与生成式背景修补改为仅命令行提供
- **系统需求**：Apple Silicon macOS 12+，或 Windows 10 (1803+) / Windows 11 (64-bit)；首次运行下载本地模型（约 253 MB）

构建、命令行用法与设计笔记见 [`macos-app/README.md`](macos-app/README.md)；第三方许可见 [`macos-app/THIRD-PARTY.md`](macos-app/THIRD-PARTY.md)。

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
