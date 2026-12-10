# NBLM2PPTX - Convertisseur PDF NotebookLM vers PPTX

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![GitHub stars](https://img.shields.io/github/stars/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/stargazers)
[![GitHub forks](https://img.shields.io/github/forks/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/network/members)
[![GitHub issues](https://img.shields.io/github/issues/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/issues)

Convertissez les PDF exportés de NotebookLM en présentations PPTX avec **arrière-plans reconstruits, formes/tableaux natifs éditables et texte enrichi séparé**.

> 🆕 **Nouveau dans la v0.3.0 : mode calques Nano Banana 3** — Nano Banana 3 de Google découpe chaque page en calques, et chaque objet de la diapositive devient un élément PowerPoint modifiable séparément : déplacez, supprimez ou remplacez n’importe quel personnage, icône, carte ou zone de texte. Optionnel, avec votre propre clé API Gemini. Téléchargez-le depuis [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/latest) ; la mise à jour sur le Mac App Store est en cours d’examen. [Voir ce qu’il fait ↓](#nb3)

> ✨ **Mise à jour (2026-12-07)** : **NBLM2PPTX v0.2.0** — texte enrichi (couleurs, surlignage, gras, CJK vertical), cartes et tableaux PowerPoint natifs, extraction d’objets au pixel près + vectorisation SVG, et nouvelle **version native Windows x64**.

[English](README.md) | [繁體中文](README-zh-TW.md) | [简体中文](README-zh-CN.md) | [日本語](README-ja.md) | [Español](README-es.md)

## Application native (macOS & Windows, hors ligne, Rust)

**NBLM2PPTX** s’exécute localement sur votre ordinateur : aucune clé API requise par défaut, aucun fichier envoyé. Code source : [`macos-app/`](macos-app/).

- **Téléchargement (v0.3.0)** :
  - **macOS** : [Mac App Store](https://apps.apple.com/app/nblm2pptx/id6825578643) (v0.3.0 en cours d’examen) ou [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/latest) (`NBLM2PPTX-notarized.zip`, signée et notarisée par Apple)
  - **Windows (x64)** : [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/latest) (`NBLM2PPTX-windows-x64.zip`, avec GUI `NBLM2PPTX.exe` et CLI `n2p.exe`)
- **OCR local** : Apple Vision sur macOS et `Windows.Media.Ocr` sur Windows
- **Texte enrichi, cartes et tableaux natifs** : conserve couleurs, surlignages, gras, puces et texte vertical, et recrée cartes encadrées et tableaux en formes/tableaux natifs PowerPoint
- **Extraction d’objets haute précision** : MobileSAM + recalage de contour à 1px, avec intégration double SVG + PNG pour les icônes vectorielles
- **🆕 Mode calques Nano Banana 3 (optionnel, BYOK, nouveau dans la v0.3.0)** : chaque objet de la diapositive devient un élément modifiable séparément — voir [Mode calques Nano Banana 3](#nb3) ci-dessous. Tout le reste reste 100 % hors ligne ; l’ancien affinage sémantique et la reconstruction générative de l’arrière-plan sont désormais réservés à la ligne de commande
- **Configuration requise** : macOS 12+ (Apple Silicon) ou Windows 10 (1803+) / Windows 11 (64 bits) ; modèles locaux (~253 Mo) téléchargés au premier lancement

Compilation et CLI : [`macos-app/README.md`](macos-app/README.md). Licences tierces : [`macos-app/THIRD-PARTY.md`](macos-app/THIRD-PARTY.md).

<a id="nb3"></a>
### 🆕 Mode calques Nano Banana 3 (nouveau dans la v0.3.0)

Le traitement local sépare proprement le texte, mais dans les illustrations, les cases de bande dessinée ou les graphiques en anneau, les objets restent souvent collés à l’arrière-plan. Le **mode calques Nano Banana 3**, optionnel, envoie chaque page au modèle Nano Banana 3 de Google (`gemini-nano-banana-3`, tâche `SVG_LAYERING`), qui la découpe en arrière-plan, calques d’objets, texte et formes vectorielles. NBLM2PPTX reconstruit ensuite ces calques en **éléments PowerPoint natifs : chaque objet de la diapositive peut être déplacé, supprimé ou remplacé séparément**.

**Exemple** (diapositive d’exemple publique ; PPTX rendu avec LibreOffice) :

| Original (PDF NotebookLM) | Sortie NB3, non modifiée | Après déplacement d’objets |
|:---:|:---:|:---:|
| <img src="assets/demo-v1.1-original.jpg" width="280"> | <img src="assets/nb3-kitchen-output.jpg" width="280"> | <img src="assets/nb3-kitchen-moved.jpg" width="280"> |

L’illustration est devenue un arrière-plan de cuisine (la zone derrière la jeune fille est reconstituée) et six images détourées distinctes ; le titre, le texte et la carte rouge sont devenus des zones de texte modifiables et des formes natives (l’icône stop est faite de trois formes vectorielles) :

<img src="assets/nb3-kitchen-pieces.jpg" width="800">

Avec la version avec objets locale, la même diapositive garde toute l’illustration en une seule image :

<img src="assets/local-kitchen-pieces.jpg" width="640">

Dans la troisième colonne, seules les positions des éléments ont changé : la jeune fille, le saladier et l’huile vers la gauche, le beurre au centre, le panier d’avocats à droite. Aucune retouche.

- **Chaque objet est un élément à part** : l’arrière-plan devient l’image de fond ; chaque illustration, personnage ou icône devient une image détourée distincte ; cartes, bulles et flèches deviennent des formes PowerPoint natives avec leurs dégradés, contours et ombres ; le texte devient des zones de texte modifiables. L’ordre des calques est conservé et chaque élément est nommé dans le volet Sélection de PowerPoint (`NB3_…`), pour le retrouver, le masquer ou le remplacer facilement.
- **Texte exact, pixels de qualité d’origine** : le contenu, la couleur et la police du texte proviennent des calques du modèle ; la position et la taille de chaque zone de texte sont corrigées sur l’appareil avec Apple Vision. Les pixels des objets sont repris de la page d’origine en haute résolution partout où ils coïncident ; les pixels générés par le modèle ne servent qu’à combler les zones où le texte a été retiré ou qui étaient masquées : déplacer une forme ne laisse donc pas de trace.
- **Jamais moins bien que le traitement local** : chaque page passe des contrôles de qualité (un arrière-plan pleine page, au moins 80 % du texte retrouvé, aucun texte incrusté dans l’image d’un objet). Une page qui échoue, dépasse le délai ou utilise du SVG non pris en charge repasse automatiquement par le traitement local, sans effet sur les autres ; le rapport indique quelles pages ont basculé et pourquoi.
- **Deux niveaux de détail** : **Standard** et **Fin** (découpage plus fin).
- **Confirmation avant l’envoi** : avant la conversion, l’app indique combien de pages seront envoyées et la durée estimée, et attend votre confirmation. Pendant le traitement, vous voyez l’état de chaque page. « 取消 » (Annuler) arrête immédiatement les requêtes en cours. Les réponses sont mises en cache sur votre ordinateur : reconvertir le même PDF ne renvoie pas les pages déjà traitées.
- **Confidentialité dès la conception** : désactivé par défaut. À l’activation, l’app explique ce qui est envoyé et demande votre consentement. Les images des pages partent directement de votre ordinateur vers l’API Google Gemini avec votre propre clé ; il n’y a pas de serveur du développeur. La clé est stockée dans le trousseau macOS et « 刪除金鑰 » (Supprimer la clé) l’efface. Les éléments en cache de plus de 7 jours sont supprimés à la prochaine ouverture de l’app, ou immédiatement avec « 清除雲端快取 » (Vider le cache cloud). La politique de confidentialité ([PRIVACY.md](PRIVACY.md)) couvre ce mode.
- **Dans l’app et en ligne de commande** : dans l’app, choisissez « 物件版 » (version avec objets) et cochez « 用 Nano Banana 3 拆解圖層 » dans les paramètres avancés. En ligne de commande : `n2p convert deck.pdf --extract-objects --cloud-layers standard` (ou `fine`). L’édition Mac App Store l’inclut aussi.

À savoir avant de l’utiliser :

- Il vous faut votre propre clé API Gemini (Google AI Studio) avec facturation activée.
- Vitesse : les pages sont envoyées par 3, et chaque groupe de 3 prend environ 1,5–5,5 minutes.
- Le mode Standard découpe grossièrement les cases de bande dessinée : un personnage dans une case peut rester dans l’image de la case.
- **Toutes les pages ne passent pas encore par NB3** : sur un test de trois diapositives d’exemple publiques, seule celle de la cuisine y est parvenue. Sur la diapositive de bande dessinée (Alpha-6), Nano Banana 3 a bien séparé les personnages mais a dessiné l’arrière-plan en aplat de couleur ; sur une diapositive de diagramme en réseau, il a redessiné toute la page en vecteurs. Dans les deux cas, la page repasse automatiquement par le traitement local.
- Testé sur macOS (Apple Silicon). La version Windows l’inclut aussi (la clé est stockée dans `%APPDATA%\NBLM2PPTX\cloud.json`), mais elle n’a pas encore été testée sur une machine Windows.

### Avant / après (version standard)

| Original (PDF NotebookLM) | Résultat (PPTX modifiable) |
|:---:|:---:|
| <img src="assets/demo-after.png" width="400"> | <img src="assets/demo-native-v0.1.1-alpha6.jpg" width="400"> |
| <img src="assets/demo-v1.1-original.jpg" width="400"> | <img src="assets/demo-native-v0.1.1-kitchen.jpg" width="400"> |

> Le texte devient modifiable et le filigrane NotebookLM est supprimé (aperçu v0.1.1 ; la v0.2.0 ajoute surlignages, gras, CJK vertical et cartes/tableaux natifs).

### v0.3.0 (2026-12-10)

- **Mode calques Nano Banana 3 optionnel** : découpe chaque page en arrière-plan, objets, formes et texte, pour que chaque objet de la diapositive puisse être déplacé séparément — voir [Mode calques Nano Banana 3](#nb3)
- **Limite connue** : le mode standard découpe grossièrement les cases de bande dessinée ; les pages qui échouent aux contrôles de qualité repassent automatiquement par le traitement local
- **L’app macOS conserve la clé API Gemini dans le trousseau** : une clé enregistrée par une version précédente y est déplacée automatiquement
- **Interface simplifiée** : l’ancien affinage sémantique et la reconstruction générative de l’arrière-plan sont désormais réservés à la ligne de commande
- **Windows** : inclut le même mode calques, pas encore testé sur une machine Windows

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
