# NBLM2PPTX - NotebookLM PDF to PPTX Converter

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![GitHub stars](https://img.shields.io/github/stars/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/stargazers)
[![GitHub forks](https://img.shields.io/github/forks/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/network/members)
[![GitHub issues](https://img.shields.io/github/issues/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/issues)

Convert NotebookLM exported PDFs into PowerPoint presentations with **separated backgrounds, native editable shapes/tables, and rich editable text layers**.

> ✨ **Updated (2026-12-07)**: **NBLM2PPTX v0.2.0** — major quality overhaul with rich text (colors, highlights, bold, vertical CJK), native editable PowerPoint cards & tables, 1px object boundary snapping + SVG vectorization, and a new **Windows x64 native offline build**. See below for details.

[繁體中文](README-zh-TW.md) | [简体中文](README-zh-CN.md) | [日本語](README-ja.md) | [Español](README-es.md) | [Français](README-fr.md)

## Native Desktop App (macOS & Windows, offline Rust)

**NBLM2PPTX** is a native desktop app that runs locally on your computer — no API key required by default, nothing uploaded. Source code: [`macos-app/`](macos-app/).

- **Download (v0.2.0)**:
  - **macOS**: [Mac App Store](https://apps.apple.com/app/nblm2pptx/id6825578643) or [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/tag/v0.2.0) (`NBLM2PPTX-notarized.zip`, signed with Developer ID and notarized by Apple)
  - **Windows (x64)**: [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/tag/v0.2.0) (`NBLM2PPTX-windows-x64.zip`, includes `NBLM2PPTX.exe` GUI and `n2p.exe` CLI)
- **On-device OCR**: Apple Vision on macOS; built-in `Windows.Media.Ocr` on Windows (both support multi-column ordering and vertical CJK fallback)
- **Rich text fidelity**: preserves multi-color spans, highlight colors (`<a:highlight>`), stroke-thickness bold detection, bullet indentation, and alignment
- **Native shapes & tables**: automatically detects bordered cards and grid tables and exports native PowerPoint rounded shapes and editable `<a:tbl>` tables
- **Text & watermark removal**: stroke-level erasure with smooth flat-background reconstruction and local LaMa inpainting for textured scenes (CoreML GPU acceleration on macOS)
- **Object extraction & vectorization**: combines connected components with MobileSAM box prompts and full-resolution 1px boundary snapping; flat vector icons embed both scalable SVG and compatible PNG
- **Optional cloud layers mode (BYOK, in both the Mac App Store and standalone editions)**: 100% offline by default. Check “Split into layers with Nano Banana 3” in Advanced Settings to have Google Gemini (Nano Banana 3) split each page into separately editable layers (object version only). Requires your own Gemini API key with billing enabled; the app shows a data-transfer notice and asks for your consent before turning it on. The older semantic refinement and generative background inpainting are now command-line only
- **Requirements**:
  - macOS: Apple Silicon; macOS 12+ for GPU acceleration; models (~253 MB) download once on first launch
  - Windows: Windows 10 (1803+) / Windows 11 (64-bit) with system OCR language pack installed; models (~253 MB) download once to `%LOCALAPPDATA%\n2p`

Build instructions, CLI usage and design notes: [`macos-app/README.md`](macos-app/README.md). Third-party licenses: [`macos-app/THIRD-PARTY.md`](macos-app/THIRD-PARTY.md).

### Before / After (standard version)

| Original (NotebookLM PDF) | Output (editable PPTX, native app) |
|:---:|:---:|
| <img src="assets/demo-after.png" width="400"> | <img src="assets/demo-native-v0.1.1-alpha6.jpg" width="400"> |
| <img src="assets/demo-v1.1-original.jpg" width="400"> | <img src="assets/demo-native-v0.1.1-kitchen.jpg" width="400"> |

> Text becomes editable text boxes, artwork stays intact, and the NotebookLM watermark is removed (preview rendered from v0.1.1; v0.2.0 adds highlights, bold detection, vertical CJK, and native cards/tables).

### v0.2.0 (2026-12-07)

- **New Windows x64 native build**: offline OCR via `Windows.Media.Ocr`, Windows font detection (`Microsoft JhengHei` / `Noto Sans TC`), sleep prevention, and portable `NBLM2PPTX.exe` + `n2p.exe`
- **Rich text upgrade**: multi-color runs, `<a:highlight>` preservation, stroke-thickness bold detection, bullet indentation, multi-column reading order, and vertical CJK (`eaVert`, including speech bubbles)
- **Native PowerPoint cards & tables**: detects bordered cards and grid tables and exports editable OOXML shapes and `<a:tbl>` tables
- **Precision object extraction**: foreground proposals + MobileSAM box prompts + 1px full-resolution edge snapping + scene-aware anti-over-segmentation, plus dual SVG/PNG embedding for flat icons
- **Zero-halo text & watermark erasure**: fixes white-outline artifacts on large dark/textured areas
- **Optional BYOK Cloud Mode** (standalone & CLI only): bring your own Gemini API key for semantic refinement and generative inpainting

### v0.1.1 (2026-10-21)

- **Object version about 2× faster, peak memory ~6 GB → ~1.9 GB**: SAM now runs on the CPU only (11-page deck: 47–86 s, was 103–183 s)
- Multi-line body text is left-aligned when the original is (it used to be always centered)
- Faster mask dilation for object extraction
- GUI: the model section shows whether the GPU version of LaMa is ready
- Developer tooling: the PowerPoint compatibility check only reads and closes the presentation it opened itself

### v0.1.0 (2026-10-21)

- First release: drag-and-drop app, signed and notarized
- Speed (Apple Silicon, 11-page deck): standard version 29–45 s (~1.1–1.4 GB), object version 103–183 s (~6 GB)

## Gemini-Assisted Web Version (no longer updated)

The earlier Gemini-assisted web version (`index.html` and its language versions, demo video project) is archived in [`legacy-web/`](legacy-web/). It is **no longer updated**; developers who need it can take it from there. Its documentation: [`legacy-web/README.md`](legacy-web/README.md).

## License

MIT License
