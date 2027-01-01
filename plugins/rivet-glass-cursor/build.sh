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
g++ -shared -fPIC -fno-gnu-unique -O2 -std=c++23 -Wall -Wextra -Wno-unused-parameter -Wno-missing-field-initializers \
  -DWLR_USE_UNSTABLE \
  ${HYPR_CFLAGS} \
  "${SCRIPT_DIR}/main.cpp" \
  -o "${TMP_SO}" \
  -lGLESv2

mv -f "${TMP_SO}" "${OUT_SO}"
echo "Installed ${OUT_SO}"

if [[ "${1:-}" == "--reload" ]]; then
  # Unload any previously loaded rivet-glass-cursor*.so
  for loaded in "${OUT_DIR}"/rivet-glass-cursor*.so; do
    [[ -e "${loaded}" ]] || continue
    hyprctl plugin unload "${loaded}" >/dev/null 2>&1 || true
  done
  # Load from a unique build path so glibc never serves a stale NODELETE cache entry
  RUN_SO="${OUT_DIR}/rivet-glass-cursor-live.so"
  rm -f "${OUT_DIR}"/rivet-glass-cursor-live-*.so
  RUN_SO="${OUT_DIR}/rivet-glass-cursor-live-$$.so"
  cp -f "${OUT_SO}" "${RUN_SO}"
  hyprctl plugin load "${RUN_SO}"
fi
