#!/usr/bin/env bash
# notarize-macos.sh 的離線測試：不需要憑證、不連網、不碰真正的 dist/。
# 確認公證失敗時，dist/ 不會留下舊的 NBLM2PPTX-notarized.zip（以免把舊版當新版上傳）。
#
#   bash scripts/tests/notarize-macos-test.sh
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
SCRIPT="$HERE/../notarize-macos.sh"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/n2p-notarize-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

PASS=0
FAIL=0

# 在暫存目錄建一個假的 macos-app/：scripts/notarize-macos.sh + dist/ 裡的舊 zip。
setup() {
  local root="$WORK/$1"
  mkdir -p "$root/scripts" "$root/dist"
  cp "$SCRIPT" "$root/scripts/notarize-macos.sh"
  printf 'stale 0.2.0\n' > "$root/dist/NBLM2PPTX-notarized.zip"
  printf '%s' "$root"
}

# 不帶任何公證憑證執行，確保不會連到 Apple。
run_script() {
  local root="$1"
  shift
  env -u NOTARYTOOL_PROFILE -u APP_STORE_CONNECT_API_KEY_PATH \
      -u APP_STORE_CONNECT_KEY_ID -u APP_STORE_CONNECT_ISSUER_ID \
      bash "$root/scripts/notarize-macos.sh" "$@" >"$root/out.txt" 2>&1
}

check() {
  local name="$1" root="$2" status="$3"
  if [[ "$status" -ne 0 && ! -e "$root/dist/NBLM2PPTX-notarized.zip" ]]; then
    printf 'PASS %s\n' "$name"; PASS=$((PASS + 1))
  else
    printf 'FAIL %s (exit=%s, zip exists=%s)\n' "$name" "$status" \
      "$([[ -e "$root/dist/NBLM2PPTX-notarized.zip" ]] && echo yes || echo no)"
    sed 's/^/    /' "$root/out.txt"
    FAIL=$((FAIL + 1))
  fi
}

# N1：找不到 app 就失敗，舊 zip 也要清掉。
root="$(setup n1)"
run_script "$root"; check "N1 missing app removes stale zip" "$root" $?

# N2：app 不是 Developer ID 簽章就失敗，舊 zip 也要清掉。
root="$(setup n2)"
mkdir -p "$root/dist/NBLM2PPTX.app/Contents"
printf '<?xml version="1.0"?><plist version="1.0"><dict/></plist>\n' \
  > "$root/dist/NBLM2PPTX.app/Contents/Info.plist"
run_script "$root"; check "N2 unsigned app removes stale zip" "$root" $?
# N4：同一情況要印出原因，不能靜默結束（codesign 對未簽章的 app 回傳非零）。
if grep -q "不是 Developer ID 簽章" "$root/out.txt"; then
  printf 'PASS %s\n' "N4 unsigned app explains why"; PASS=$((PASS + 1))
else
  printf 'FAIL %s\n' "N4 unsigned app explains why"; sed 's/^/    /' "$root/out.txt"
  FAIL=$((FAIL + 1))
fi

# N3：外部傳入的 app 路徑也一樣（輸出 zip 位置固定在 dist/）。
root="$(setup n3)"
run_script "$root" "$WORK/does-not-exist.app"; check "N3 explicit bad path removes stale zip" "$root" $?

printf '%s/%s passed\n' "$PASS" "$((PASS + FAIL))"
[[ "$FAIL" -eq 0 ]]
