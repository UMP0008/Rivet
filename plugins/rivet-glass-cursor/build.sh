#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT_DIR="${HOME}/.local/share/rivet/plugins"
OUT_SO="${OUT_DIR}/rivet-glass-cursor.so"
TMP_SO="${OUT_SO}.new.$$"

mkdir -p "${OUT_DIR}"

HYPR_CFLAGS="$(pkg-config --cflags hyprland 2>/dev/null || true)"
if [[ -z "${HYPR_CFLAGS}" ]]; then
  HYPR_CFLAGS="-I/usr/include/hyprland -I/usr/include/hyprland/protocols -I/usr/include/hyprland/src $(pkg-config --cflags pixman-1 libdrm)"
fi

echo "Building rivet-glass-cursor.so..."
g++ -shared -fPIC -O2 -std=c++23 -Wall -Wextra -Wno-unused-parameter -Wno-missing-field-initializers \
  -DWLR_USE_UNSTABLE \
  ${HYPR_CFLAGS} \
  "${SCRIPT_DIR}/main.cpp" \
  -o "${TMP_SO}" \
  -lGLESv2

mv -f "${TMP_SO}" "${OUT_SO}"
echo "Installed ${OUT_SO}"

if [[ "${1:-}" == "--reload" ]]; then
  hyprctl plugin unload "${OUT_SO}" >/dev/null 2>&1 || true
  hyprctl plugin load "${OUT_SO}"
fi
