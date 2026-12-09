# NBLM2PPTX - Convertisseur PDF NotebookLM vers PPTX

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![GitHub stars](https://img.shields.io/github/stars/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/stargazers)
[![GitHub forks](https://img.shields.io/github/forks/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/network/members)
[![GitHub issues](https://img.shields.io/github/issues/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/issues)

Convertissez les PDF exportés de NotebookLM en présentations PPTX avec **arrière-plans reconstruits, formes/tableaux natifs éditables et texte enrichi séparé**.

> ✨ **Mise à jour (2026-12-07)** : **NBLM2PPTX v0.2.0** — texte enrichi (couleurs, surlignage, gras, CJK vertical), cartes et tableaux PowerPoint natifs, extraction d’objets au pixel près + vectorisation SVG, et nouvelle **version native Windows x64**.

[English](README.md) | [繁體中文](README-zh-TW.md) | [简体中文](README-zh-CN.md) | [日本語](README-ja.md) | [Español](README-es.md)

## Application native (macOS & Windows, hors ligne, Rust)

**NBLM2PPTX** s’exécute localement sur votre ordinateur : aucune clé API requise par défaut, aucun fichier envoyé. Code source : [`macos-app/`](macos-app/).

- **Téléchargement (v0.2.0)** :
  - **macOS** : [Mac App Store](https://apps.apple.com/app/nblm2pptx/id6825578643) ou [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/tag/v0.2.0) (`NBLM2PPTX-notarized.zip`, signée et notarisée par Apple)
  - **Windows (x64)** : [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/tag/v0.2.0) (`NBLM2PPTX-windows-x64.zip`, avec GUI `NBLM2PPTX.exe` et CLI `n2p.exe`)
- **OCR local** : Apple Vision sur macOS et `Windows.Media.Ocr` sur Windows
- **Texte enrichi, cartes et tableaux natifs** : conserve couleurs, surlignages, gras, puces et texte vertical, et recrée cartes encadrées et tableaux en formes/tableaux natifs PowerPoint
- **Extraction d’objets haute précision** : MobileSAM + recalage de contour à 1px, avec intégration double SVG + PNG pour les icônes vectorielles
- **Mode calques cloud optionnel (BYOK, dans l’édition Mac App Store comme dans la version autonome)** : 100 % hors ligne par défaut. Cochez « 用 Nano Banana 3 拆解圖層 » dans les paramètres avancés pour que Google Gemini (Nano Banana 3) découpe chaque page en calques modifiables séparément (version avec objets uniquement). Nécessite votre propre clé API Gemini avec facturation activée ; avant l’activation, l’app affiche une notice sur l’envoi des données et demande votre consentement. L’ancien affinage sémantique et la retouche générative des arrière-plans sont désormais réservés à la ligne de commande
- **Configuration requise** : macOS 12+ (Apple Silicon) ou Windows 10 (1803+) / Windows 11 (64 bits) ; modèles locaux (~253 Mo) téléchargés au premier lancement

Compilation et CLI : [`macos-app/README.md`](macos-app/README.md). Licences tierces : [`macos-app/THIRD-PARTY.md`](macos-app/THIRD-PARTY.md).

### Avant / après (version standard)

| Original (PDF NotebookLM) | Résultat (PPTX modifiable) |
|:---:|:---:|
| <img src="assets/demo-after.png" width="400"> | <img src="assets/demo-native-v0.1.1-alpha6.jpg" width="400"> |
| <img src="assets/demo-v1.1-original.jpg" width="400"> | <img src="assets/demo-native-v0.1.1-kitchen.jpg" width="400"> |

> Le texte devient modifiable et le filigrane NotebookLM est supprimé (aperçu v0.1.1 ; la v0.2.0 ajoute surlignages, gras, CJK vertical et cartes/tableaux natifs).

### v0.2.0 (2026-12-07)

- **Nouvelle version native Windows x64** (`NBLM2PPTX.exe` + `n2p.exe`, OCR hors ligne `Windows.Media.Ocr`)
- **Texte enrichi, cartes et tableaux PowerPoint natifs**
- **Extraction d’objets au pixel près + vectorisation SVG**
- **Mode Cloud BYOK optionnel** (version autonome/CLI uniquement)

### v0.1.1 (2026-10-21)

- Version avec objets ~2× plus rapide et pic mémoire réduit de ~6 Go à ~1,9 Go

### v0.1.0 (2026-10-21)

- Première version native macOS, signée et notarisée

## Version web assistée par Gemini (plus mise à jour)

Archivée dans [`legacy-web/`](legacy-web/). Documentation : [`legacy-web/README-fr.md`](legacy-web/README-fr.md).

## Licence

MIT License
