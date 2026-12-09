# NBLM2PPTX - Convertidor de PDF de NotebookLM a PPTX

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![GitHub stars](https://img.shields.io/github/stars/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/stargazers)
[![GitHub forks](https://img.shields.io/github/forks/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/network/members)
[![GitHub issues](https://img.shields.io/github/issues/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/issues)

Convierte PDFs exportados de NotebookLM en presentaciones PPTX con **fondos limpios, formas/tablas nativas editables y capas de texto enriquecido**.

> ✨ **Actualización (2026-12-07)**: **NBLM2PPTX v0.2.0** — texto enriquecido (colores, resaltado, negrita, CJK vertical), tarjetas y tablas nativas de PowerPoint, extracción de objetos con ajuste de borde de 1px + SVG vectorial, y nueva **versión nativa para Windows x64**.

[English](README.md) | [繁體中文](README-zh-TW.md) | [简体中文](README-zh-CN.md) | [日本語](README-ja.md) | [Français](README-fr.md)

## Aplicación nativa de escritorio (macOS y Windows, sin conexión, Rust)

**NBLM2PPTX** se ejecuta de forma local en tu equipo: sin clave de API por defecto y sin subir archivos. Código fuente: [`macos-app/`](macos-app/).

- **Descarga (v0.2.0)**:
  - **macOS**: [Mac App Store](https://apps.apple.com/app/nblm2pptx/id6825578643) o [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/tag/v0.2.0) (`NBLM2PPTX-notarized.zip`, firmada y notarizada por Apple)
  - **Windows (x64)**: [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/tag/v0.2.0) (`NBLM2PPTX-windows-x64.zip`, con GUI `NBLM2PPTX.exe` y CLI `n2p.exe`)
- **OCR local**: Apple Vision en macOS y `Windows.Media.Ocr` en Windows
- **Texto enriquecido, tarjetas y tablas nativas**: conserva colores, resaltados, negrita, viñetas y texto vertical, y convierte tarjetas con borde y tablas en formas/tablas nativas de PowerPoint
- **Extracción de objetos de precisión**: propuestas de primer plano + MobileSAM + ajuste de 1px, con incrustación dual SVG + PNG para iconos planos
- **Modo de capas en la nube opcional (BYOK, en la edición Mac App Store y en la independiente)**: 100% sin conexión por defecto. Marca «用 Nano Banana 3 拆解圖層» en Ajustes avanzados para que Google Gemini (Nano Banana 3) divida cada página en capas editables por separado (solo en la versión con objetos). Requiere tu propia clave API de Gemini con facturación activada; antes de activarlo, la app muestra un aviso sobre el envío de datos y pide tu consentimiento. El refinamiento semántico y el relleno generativo de fondos anteriores ahora solo están disponibles en la línea de comandos
- **Requisitos**: macOS 12+ (Apple Silicon) o Windows 10 (1803+) / Windows 11 (64 bits); los modelos locales (~253 MB) se descargan en el primer inicio

Compilación y uso por CLI: [`macos-app/README.md`](macos-app/README.md). Licencias de terceros: [`macos-app/THIRD-PARTY.md`](macos-app/THIRD-PARTY.md).

### Antes y después (versión estándar)

| Original (PDF de NotebookLM) | Resultado (PPTX editable) |
|:---:|:---:|
| <img src="assets/demo-after.png" width="400"> | <img src="assets/demo-native-v0.1.1-alpha6.jpg" width="400"> |
| <img src="assets/demo-v1.1-original.jpg" width="400"> | <img src="assets/demo-native-v0.1.1-kitchen.jpg" width="400"> |

> El texto se vuelve editable y se elimina la marca de agua de NotebookLM (vista previa de v0.1.1; v0.2.0 añade resaltados, negrita, CJK vertical y tarjetas/tablas nativas).

### v0.2.0 (2026-12-07)

- **Nueva versión nativa para Windows x64** (`NBLM2PPTX.exe` + `n2p.exe`, OCR sin conexión `Windows.Media.Ocr`)
- **Texto enriquecido y tarjetas/tablas nativas** de PowerPoint
- **Extracción de objetos con ajuste de 1px y SVG vectorial**
- **Modo Nube BYOK opcional** (solo descarga independiente/CLI)

### v0.1.1 (2026-10-21)

- Versión con objetos ~2× más rápida y pico de memoria reducido de ~6 GB a ~1,9 GB

### v0.1.0 (2026-10-21)

- Primera versión nativa para macOS, firmada y notarizada

## Versión web asistida por Gemini (ya no se actualiza)

Archivada en [`legacy-web/`](legacy-web/). Documentación: [`legacy-web/README-es.md`](legacy-web/README-es.md).

## Licencia

MIT License
