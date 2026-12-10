# NBLM2PPTX - NotebookLM PDF to PPTX Converter

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![GitHub stars](https://img.shields.io/github/stars/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/stargazers)
[![GitHub forks](https://img.shields.io/github/forks/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/network/members)
[![GitHub issues](https://img.shields.io/github/issues/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/issues)

Convert NotebookLM exported PDFs into PowerPoint presentations with **separated backgrounds, native editable shapes/tables, and rich editable text layers**.

> 🆕 **New in v0.3.0 — Nano Banana 3 layers mode**: Google's Nano Banana 3 splits every page into layers, and each object on the slide becomes its own editable PowerPoint element — move, delete or replace any character, icon, card or text box. Optional, with your own Gemini API key. Download it from [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/latest); the Mac App Store update is in review. [See what it does ↓](#nb3)

> ✨ **Updated (2026-12-07)**: **NBLM2PPTX v0.2.0** — major quality overhaul with rich text (colors, highlights, bold, vertical CJK), native editable PowerPoint cards & tables, 1px object boundary snapping + SVG vectorization, and a new **Windows x64 native offline build**. See below for details.

[繁體中文](README-zh-TW.md) | [简体中文](README-zh-CN.md) | [日本語](README-ja.md) | [Español](README-es.md) | [Français](README-fr.md)

## Native Desktop App (macOS & Windows, offline Rust)

**NBLM2PPTX** is a native desktop app that runs locally on your computer — no API key required by default, nothing uploaded. Source code: [`macos-app/`](macos-app/).

- **Download (v0.3.0)**:
  - **macOS**: [Mac App Store](https://apps.apple.com/app/nblm2pptx/id6825578643) (v0.3.0 in review) or [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/latest) (`NBLM2PPTX-notarized.zip`, signed with Developer ID and notarized by Apple)
  - **Windows (x64)**: [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/latest) (`NBLM2PPTX-windows-x64.zip`, includes `NBLM2PPTX.exe` GUI and `n2p.exe` CLI)
- **On-device OCR**: Apple Vision on macOS; built-in `Windows.Media.Ocr` on Windows (both support multi-column ordering and vertical CJK fallback)
- **Rich text fidelity**: preserves multi-color spans, highlight colors (`<a:highlight>`), stroke-thickness bold detection, bullet indentation, and alignment
- **Native shapes & tables**: automatically detects bordered cards and grid tables and exports native PowerPoint rounded shapes and editable `<a:tbl>` tables
- **Text & watermark removal**: stroke-level erasure with smooth flat-background reconstruction and local LaMa inpainting for textured scenes (CoreML GPU acceleration on macOS)
- **Object extraction & vectorization**: combines connected components with MobileSAM box prompts and full-resolution 1px boundary snapping; flat vector icons embed both scalable SVG and compatible PNG
- **🆕 Nano Banana 3 layers mode (optional, BYOK, new in v0.3.0)**: every object on the slide becomes its own editable element — see [Nano Banana 3 layers mode](#nb3) below. Everything else stays 100% offline; the older semantic refinement and generative background inpainting are now command-line only
- **Requirements**:
  - macOS: Apple Silicon; macOS 12+ for GPU acceleration; models (~253 MB) download once on first launch
  - Windows: Windows 10 (1803+) / Windows 11 (64-bit) with system OCR language pack installed; models (~253 MB) download once to `%LOCALAPPDATA%\n2p`

Build instructions, CLI usage and design notes: [`macos-app/README.md`](macos-app/README.md). Third-party licenses: [`macos-app/THIRD-PARTY.md`](macos-app/THIRD-PARTY.md).

<a id="nb3"></a>
### 🆕 Nano Banana 3 layers mode (new in v0.3.0)

The local pipeline separates text cleanly, but in illustrations, comic panels and ring charts the objects often stay stuck to the background. The optional **Nano Banana 3 layers mode** sends each page to Google's Nano Banana 3 model (`gemini-nano-banana-3`, `SVG_LAYERING` task), which splits it into a background, object layers, text and vector shapes. NBLM2PPTX then rebuilds those layers as **native PowerPoint elements, so every object on the slide can be moved, deleted or replaced on its own**.

**Example** (a public sample slide; the PPTX is rendered with LibreOffice):

| Original (NotebookLM PDF) | NB3 output, unedited | After dragging objects around |
|:---:|:---:|:---:|
| <img src="assets/demo-v1.1-original.jpg" width="280"> | <img src="assets/nb3-kitchen-output.jpg" width="280"> | <img src="assets/nb3-kitchen-moved.jpg" width="280"> |

The illustration became a kitchen background (the area behind the girl is filled in) plus six separate transparent pictures; the title, body text and red card became editable text boxes and native shapes (the stop icon is three vector shapes):

<img src="assets/nb3-kitchen-pieces.jpg" width="800">

Converted with the local object version, the same slide keeps the whole illustration as one picture:

<img src="assets/local-kitchen-pieces.jpg" width="640">

In the third column only element positions changed: the girl, salad bowl and oil moved left, the butter to the middle and the avocado basket to the right. Nothing was retouched.

- **Every object is its own element**: the background becomes the base picture; each illustration, character or icon becomes a separate transparent picture; cards, speech bubbles and arrows become native PowerPoint shapes with their gradients, outlines and shadows; text becomes editable text boxes. Layer order is kept, and every element is named in PowerPoint's Selection Pane (`NB3_…`), so it is easy to find, hide or swap.
- **Accurate text, original-quality pixels**: text content, color and font come from the model's layers; the position and size of each text box are corrected on-device with Apple Vision. Object pixels are taken from the original high-resolution page wherever they line up; model-generated pixels only fill the areas where text was removed or something was hidden, so moving a shape leaves no ghost behind.
- **Never worse than local**: every page goes through quality checks (a full-page background, at least 80% of the text recovered, no text baked into an object picture). A page that fails, times out or uses unsupported SVG automatically falls back to the local pipeline; the other pages are not affected, and the report tells you which pages fell back and why.
- **Two levels of detail**: **Standard** and **Fine** (splits more finely).
- **Confirm before sending**: before converting, the app shows how many pages will be sent and the estimated time, and waits for your confirmation. While it runs, you see each page's status. “Cancel” (「取消」) stops requests in flight right away. Responses are cached on your computer, so converting the same PDF again does not resend the finished pages.
- **Private by design**: off by default. Turning it on explains exactly what is sent and asks for your consent. Page images go straight from your computer to the Google Gemini API under your own key — there is no developer server. The key is stored in the macOS Keychain, and “Delete key” (「刪除金鑰」) removes it. Cached items older than 7 days are deleted the next time you open the app, or immediately with “Clear cloud cache” (「清除雲端快取」). The privacy policy ([PRIVACY.md](PRIVACY.md)) covers this mode.
- **In the app and on the command line**: in the app, choose the object version (「物件版」) and check “Split into layers with Nano Banana 3” (「用 Nano Banana 3 拆解圖層」) in Advanced Settings. On the command line: `n2p convert deck.pdf --extract-objects --cloud-layers standard` (or `fine`). The Mac App Store edition includes it too.

Before you use it:

- You need your own Gemini API key (Google AI Studio) with billing enabled.
- Speed: pages are sent 3 at a time, and each group of 3 takes about 1.5–5.5 minutes.
- Standard mode splits comic panels coarsely: a character inside a panel may stay part of the panel picture.
- **Not every page goes through NB3 yet**: in a test on three public sample slides, only the kitchen slide above did. On the comic slide (Alpha-6), Nano Banana 3 did separate the characters but drew the background as a flat color; on a network-diagram slide it rebuilt the whole page as vectors. Both cases currently fall back to the local pipeline automatically.
- Tested on macOS (Apple Silicon). The Windows build includes it too (the key is stored in `%APPDATA%\NBLM2PPTX\cloud.json`), but it has not been tested on Windows hardware yet.

### Before / After (standard version)

| Original (NotebookLM PDF) | Output (editable PPTX, native app) |
|:---:|:---:|
| <img src="assets/demo-after.png" width="400"> | <img src="assets/demo-native-v0.1.1-alpha6.jpg" width="400"> |
| <img src="assets/demo-v1.1-original.jpg" width="400"> | <img src="assets/demo-native-v0.1.1-kitchen.jpg" width="400"> |

> Text becomes editable text boxes, artwork stays intact, and the NotebookLM watermark is removed (preview rendered from v0.1.1; v0.2.0 adds highlights, bold detection, vertical CJK, and native cards/tables).

### v0.3.0 (2026-12-10)

- **Optional Nano Banana 3 layers mode**: splits each page into a background, objects, shapes and text, so every object on the slide can be moved on its own — see [Nano Banana 3 layers mode](#nb3)
- **Known limitation**: Standard mode splits comic panels coarsely; pages that fail the quality checks fall back to the local pipeline automatically
- **The macOS app keeps the Gemini API key in the Keychain**: a key saved by an earlier version moves there automatically
- **Simpler GUI**: the older semantic refinement and generative background inpainting are now command-line only
- **Windows**: includes the same layers mode, not yet tested on Windows hardware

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
