# NBLM2PPTX - Convertidor de PDF de NotebookLM a PPTX

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![GitHub stars](https://img.shields.io/github/stars/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/stargazers)
[![GitHub forks](https://img.shields.io/github/forks/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/network/members)
[![GitHub issues](https://img.shields.io/github/issues/laihenyi/NBLM2PPTX)](https://github.com/laihenyi/NBLM2PPTX/issues)

Convierte PDFs exportados de NotebookLM en presentaciones PPTX con **fondos limpios, formas/tablas nativas editables y capas de texto enriquecido**.

> 🆕 **Nuevo en v0.3.0: modo de capas Nano Banana 3** — Nano Banana 3 de Google divide cada página en capas, y cada objeto de la diapositiva se convierte en un elemento de PowerPoint editable por separado: mueve, borra o reemplaza cualquier personaje, icono, tarjeta o cuadro de texto. Opcional, con tu propia clave API de Gemini. Descárgalo desde [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/latest); la actualización de la Mac App Store está en revisión. [Ver qué hace ↓](#nb3)

> ✨ **Actualización (2026-12-07)**: **NBLM2PPTX v0.2.0** — texto enriquecido (colores, resaltado, negrita, CJK vertical), tarjetas y tablas nativas de PowerPoint, extracción de objetos con ajuste de borde de 1px + SVG vectorial, y nueva **versión nativa para Windows x64**.

[English](README.md) | [繁體中文](README-zh-TW.md) | [简体中文](README-zh-CN.md) | [日本語](README-ja.md) | [Français](README-fr.md)

## Aplicación nativa de escritorio (macOS y Windows, sin conexión, Rust)

**NBLM2PPTX** se ejecuta de forma local en tu equipo: sin clave de API por defecto y sin subir archivos. Código fuente: [`macos-app/`](macos-app/).

- **Descarga (v0.3.0)**:
  - **macOS**: [Mac App Store](https://apps.apple.com/app/nblm2pptx/id6825578643) (v0.3.0 en revisión) o [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/latest) (`NBLM2PPTX-notarized.zip`, firmada y notarizada por Apple)
  - **Windows (x64)**: [GitHub Releases](https://github.com/laihenyi/NBLM2PPTX/releases/latest) (`NBLM2PPTX-windows-x64.zip`, con GUI `NBLM2PPTX.exe` y CLI `n2p.exe`)
- **OCR local**: Apple Vision en macOS y `Windows.Media.Ocr` en Windows
- **Texto enriquecido, tarjetas y tablas nativas**: conserva colores, resaltados, negrita, viñetas y texto vertical, y convierte tarjetas con borde y tablas en formas/tablas nativas de PowerPoint
- **Extracción de objetos de precisión**: propuestas de primer plano + MobileSAM + ajuste de 1px, con incrustación dual SVG + PNG para iconos planos
- **🆕 Modo de capas Nano Banana 3 (opcional, BYOK, nuevo en v0.3.0)**: cada objeto de la diapositiva se convierte en un elemento editable por separado; consulta [Modo de capas Nano Banana 3](#nb3) más abajo. Todo lo demás sigue siendo 100% sin conexión; el refinamiento semántico y el relleno generativo del fondo anteriores quedan solo en la línea de comandos
- **Requisitos**: macOS 12+ (Apple Silicon) o Windows 10 (1803+) / Windows 11 (64 bits); los modelos locales (~253 MB) se descargan en el primer inicio

Compilación y uso por CLI: [`macos-app/README.md`](macos-app/README.md). Licencias de terceros: [`macos-app/THIRD-PARTY.md`](macos-app/THIRD-PARTY.md).

<a id="nb3"></a>
### 🆕 Modo de capas Nano Banana 3 (nuevo en v0.3.0)

El proceso local separa bien el texto, pero en ilustraciones, viñetas de cómic y gráficos circulares los objetos suelen quedarse pegados al fondo. El **modo de capas Nano Banana 3**, opcional, envía cada página al modelo Nano Banana 3 de Google (`gemini-nano-banana-3`, tarea `SVG_LAYERING`), que la divide en fondo, capas de objetos, texto y formas vectoriales. NBLM2PPTX reconstruye esas capas como **elementos nativos de PowerPoint, de modo que cada objeto de la diapositiva se puede mover, borrar o reemplazar por separado**.

**Ejemplo** (diapositiva de muestra pública; el PPTX se renderizó con LibreOffice):

| Original (PDF de NotebookLM) | Salida de NB3, sin editar | Tras arrastrar objetos |
|:---:|:---:|:---:|
| <img src="assets/demo-v1.1-original.jpg" width="280"> | <img src="assets/nb3-kitchen-output.jpg" width="280"> | <img src="assets/nb3-kitchen-moved.jpg" width="280"> |

La ilustración se convirtió en un fondo de cocina (la zona detrás de la chica está rellenada) más seis imágenes independientes con transparencia; el título, el texto y la tarjeta roja pasaron a ser cuadros de texto editables y formas nativas (el icono de stop son tres formas vectoriales):

<img src="assets/nb3-kitchen-pieces.jpg" width="800">

Con la versión con objetos local, la misma diapositiva conserva toda la ilustración como una sola imagen:

<img src="assets/local-kitchen-pieces.jpg" width="640">

En la tercera columna solo cambió la posición de los elementos: la chica, la ensaladera y el aceite se movieron a la izquierda, la mantequilla al centro y la cesta de aguacates a la derecha. No se retocó nada.

- **Cada objeto es un elemento propio**: el fondo pasa a ser la imagen base; cada ilustración, personaje o icono, una imagen con transparencia independiente; tarjetas, bocadillos y flechas, formas nativas de PowerPoint con sus degradados, contornos y sombras; el texto, cuadros de texto editables. Se conserva el orden de las capas y cada elemento tiene nombre en el Panel de selección de PowerPoint (`NB3_…`), para encontrarlo, ocultarlo o sustituirlo fácilmente.
- **Texto preciso, píxeles de calidad original**: el contenido, el color y la fuente del texto vienen de las capas del modelo; la posición y el tamaño de cada cuadro de texto se corrigen en el propio equipo con Apple Vision. Los píxeles de los objetos se toman de la página original en alta resolución siempre que coinciden; los píxeles generados por el modelo solo rellenan las zonas donde se quitó texto o algo quedaba oculto, así que mover una forma no deja rastro.
- **Nunca peor que el proceso local**: cada página pasa controles de calidad (un fondo a toda página, al menos el 80% del texto recuperado, ningún texto incrustado en la imagen de un objeto). Una página que no los supera, agota el tiempo de espera o usa SVG no compatible pasa automáticamente al proceso local, sin afectar a las demás; el informe indica qué páginas volvieron al proceso local y por qué.
- **Dos niveles de detalle**: **Estándar** y **Fino** (divide con más detalle).
- **Confirmación antes de enviar**: antes de convertir, la app muestra cuántas páginas se enviarán y el tiempo estimado, y espera tu confirmación. Durante el proceso ves el estado de cada página. «取消» (Cancelar) detiene al instante las solicitudes en curso. Las respuestas se guardan en caché en tu equipo, así que volver a convertir el mismo PDF no reenvía las páginas ya hechas.
- **Privacidad desde el diseño**: desactivado por defecto. Al activarlo, la app explica qué se envía y pide tu consentimiento. Las imágenes de las páginas van directamente de tu equipo a la API de Google Gemini con tu propia clave; no hay servidor del desarrollador. La clave se guarda en el Llavero de macOS y «刪除金鑰» (Eliminar clave) la borra. Los elementos en caché con más de 7 días se eliminan la próxima vez que abres la app, o al momento con «清除雲端快取» (Borrar caché en la nube). La política de privacidad ([PRIVACY.md](PRIVACY.md)) cubre este modo.
- **En la app y en la línea de comandos**: en la app, elige «物件版» (versión con objetos) y marca «用 Nano Banana 3 拆解圖層» en Ajustes avanzados. En la línea de comandos: `n2p convert deck.pdf --extract-objects --cloud-layers standard` (o `fine`). La edición de Mac App Store también lo incluye.

Antes de usarlo:

- Necesitas tu propia clave API de Gemini (Google AI Studio) con facturación activada.
- Velocidad: las páginas se envían de 3 en 3 y cada grupo de 3 tarda unos 1,5–5,5 minutos.
- El modo Estándar divide las viñetas de cómic de forma más tosca: un personaje dentro de una viñeta puede quedarse en la imagen de la viñeta.
- **Aún no todas las páginas pasan por NB3**: en una prueba con tres diapositivas de muestra públicas, solo lo hizo la de la cocina. En la diapositiva de cómic (Alpha-6), Nano Banana 3 sí separó los personajes, pero dibujó el fondo como un color plano; en una diapositiva con un diagrama de red reconstruyó toda la página como vectores. En ambos casos la página vuelve automáticamente al proceso local.
- Probado en macOS (Apple Silicon). La versión para Windows también lo incluye (la clave se guarda en `%APPDATA%\NBLM2PPTX\cloud.json`), pero aún no se ha probado en un equipo con Windows.

### Antes y después (versión estándar)

| Original (PDF de NotebookLM) | Resultado (PPTX editable) |
|:---:|:---:|
| <img src="assets/demo-after.png" width="400"> | <img src="assets/demo-native-v0.1.1-alpha6.jpg" width="400"> |
| <img src="assets/demo-v1.1-original.jpg" width="400"> | <img src="assets/demo-native-v0.1.1-kitchen.jpg" width="400"> |

> El texto se vuelve editable y se elimina la marca de agua de NotebookLM (vista previa de v0.1.1; v0.2.0 añade resaltados, negrita, CJK vertical y tarjetas/tablas nativas).

### v0.3.0 (2026-12-10)

- **Modo de capas Nano Banana 3 opcional**: divide cada página en fondo, objetos, formas y texto, para que cada objeto de la diapositiva se pueda mover por separado; consulta [Modo de capas Nano Banana 3](#nb3)
- **Limitación conocida**: el modo estándar divide las viñetas de cómic de forma gruesa; las páginas que no superan los controles de calidad vuelven automáticamente al proceso local
- **La app de macOS guarda la clave API de Gemini en el Llavero**: una clave guardada por una versión anterior se traslada allí automáticamente
- **Interfaz más simple**: el refinamiento semántico y el relleno generativo del fondo anteriores quedan solo en la línea de comandos
- **Windows**: incluye el mismo modo de capas, aún sin probar en un equipo con Windows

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
