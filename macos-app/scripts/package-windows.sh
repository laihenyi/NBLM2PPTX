#!/usr/bin/env bash
# 交叉編譯並打包 Windows x64 發行版（dist/NBLM2PPTX-windows-x64.zip）。
#
# 產物內容：
#   NBLM2PPTX/NBLM2PPTX.exe  圖形介面（Windows GUI subsystem，不跳黑色終端機視窗）
#   NBLM2PPTX/n2p.exe        命令列工具
#   NBLM2PPTX/THIRD-PARTY.md 第三方授權
#   NBLM2PPTX/README-Windows.txt 使用說明
#
# macOS 交叉編譯需求：
#   rustup target add x86_64-pc-windows-msvc
#   brew install llvm lld
#   cargo install --locked cargo-xwin
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

TARGET="x86_64-pc-windows-msvc"
DIST="$ROOT/dist"
STAGE="$DIST/windows-x64"
BUNDLE_DIR="$STAGE/NBLM2PPTX"
OUT_ZIP="$DIST/NBLM2PPTX-windows-x64.zip"
SKIP_BUILD=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-build) SKIP_BUILD=1 ;;
    -h|--help)
      echo "Usage: package-windows.sh [--skip-build]"
      exit 0
      ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

if [[ "$(uname -s)" == "Darwin" ]]; then
  for dir in /opt/homebrew/opt/llvm/bin /opt/homebrew/opt/lld/bin /usr/local/opt/llvm/bin /usr/local/opt/lld/bin; do
    [[ -d "$dir" ]] && PATH="$dir:$PATH"
  done
  export PATH
fi

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  if [[ "$(uname -s)" == "Darwin" || "$(uname -s)" == "Linux" ]]; then
    command -v cargo-xwin >/dev/null || {
      echo "找不到 cargo-xwin，請先執行：cargo install --locked cargo-xwin" >&2
      exit 1
    }
    cargo xwin build --release --target "$TARGET" -p n2p-gui -p n2p-cli
  else
    cargo build --release --target "$TARGET" -p n2p-gui -p n2p-cli
  fi
fi

GUI_BIN="$ROOT/target/$TARGET/release/n2p-gui.exe"
CLI_BIN="$ROOT/target/$TARGET/release/n2p.exe"
[[ -f "$GUI_BIN" ]] || { echo "找不到 $GUI_BIN" >&2; exit 1; }
[[ -f "$CLI_BIN" ]] || { echo "找不到 $CLI_BIN" >&2; exit 1; }

rm -rf "$STAGE" "$OUT_ZIP"
mkdir -p "$BUNDLE_DIR"
cp "$GUI_BIN" "$BUNDLE_DIR/NBLM2PPTX.exe"
cp "$CLI_BIN" "$BUNDLE_DIR/n2p.exe"
cp "$ROOT/THIRD-PARTY.md" "$BUNDLE_DIR/THIRD-PARTY.md"

# 若 ort 預編譯庫附帶新版 DirectML.dll，一併放進發行資料夾以避免舊版 Windows 10 找不到新符號。
DIRECTML_DLL="$(find "$ROOT/target/$TARGET/release" "${HOME}/Library/Caches/ort.pyke.io/dfbin/$TARGET" "${XDG_CACHE_HOME:-${HOME}/.cache}/ort.pyke.io/dfbin/$TARGET" -name 'DirectML.dll' 2>/dev/null | head -1 || true)"
if [[ -n "$DIRECTML_DLL" && -f "$DIRECTML_DLL" ]]; then
  cp "$DIRECTML_DLL" "$BUNDLE_DIR/DirectML.dll"
fi

printf '%s\n' \
  "NBLM2PPTX v${VERSION} for Windows (x64)" \
  "=======================================" \
  "" \
  "1. 圖形介面（GUI）" \
  "   直接點擊 NBLM2PPTX.exe 即可使用，把 NotebookLM 匯出的 PDF 拖進視窗。" \
  '   首次使用請點選最上方「下載模型」（約 253 MB，存於 %LOCALAPPDATA%\n2p）。' \
  "" \
  "2. 命令列（CLI）" \
  "   n2p.exe convert deck.pdf -o deck.pptx" \
  "   n2p.exe --help" \
  "" \
  "3. 系統需求與 OCR 語言套件" \
  "   - Windows 10 (1803+) 或 Windows 11 (64-bit)" \
  "   - 文字辨識使用 Windows 內建離線 OCR（Windows.Media.Ocr），檔案不上傳。" \
  "   - 若出現「Windows 尚未安裝任何 OCR 語言套件」，請至：" \
  "     設定 → 時間與語言 → 語言與地區 → 新增「中文（繁體，台灣）」或「English (United States)」。" \
  "" \
  "4. 選配 Nano Banana 3 圖層模式（BYOK）" \
  "   預設完全離線。選「物件版（實驗性）」並在「進階設定」勾選「用 Nano Banana 3 拆解圖層」，" \
  "   同意資料傳送說明並填入自己的 Gemini API Key 後，才會把頁面影像送到 Google Gemini API 拆成可個別編輯的圖層。" \
  '   金鑰存於 %APPDATA%\NBLM2PPTX\cloud.json。此模式尚未在 Windows 實機測試。' \
  "   舊的語意校對與背景修補只保留在命令列（n2p.exe convert --help）。" \
  "" \
  "Source & docs: https://github.com/laihenyi/NBLM2PPTX" \
  > "$BUNDLE_DIR/README-Windows.txt"

(cd "$STAGE" && zip -qr "$OUT_ZIP" NBLM2PPTX)
echo "已產生：${OUT_ZIP}（版本 ${VERSION}）"
ls -lh "$OUT_ZIP" "$BUNDLE_DIR/NBLM2PPTX.exe" "$BUNDLE_DIR/n2p.exe"
