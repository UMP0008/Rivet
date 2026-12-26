#!/usr/bin/env bash
set -euo pipefail

# Installs and activates the Rivet SDDM theme (matching the Rivet Lock Screen),
# copying your active Rivet wallpaper and user avatar (~/.face) into the theme.
# Run with: sudo ./scripts/install-sddm-theme.sh

if [[ "${EUID}" -ne 0 ]]; then
    echo "Please run as root: sudo $0"
    exit 1
fi

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REAL_USER="${SUDO_USER:-$USER}"
REAL_HOME="$(getent passwd "${REAL_USER}" | cut -d: -f6)"
SRC_DIR="${ROOT_DIR}/assets/sddm/rivet"
DEST_DIR="/usr/share/sddm/themes/rivet"

echo "==> 1. Installing Rivet SDDM theme to ${DEST_DIR}..."
rm -rf "${DEST_DIR}"
mkdir -p "${DEST_DIR}"
cp -a "${SRC_DIR}/." "${DEST_DIR}/"

# Sync active Rivet wallpaper from theme-state.json if present
STATE_FILE="${REAL_HOME}/.local/state/rivet/theme-state.json"
if [[ -f "${STATE_FILE}" ]]; then
    WALL=$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("active_wallpaper") or "")' "${STATE_FILE}" 2>/dev/null || true)
    if [[ -n "${WALL}" && -f "${WALL}" ]]; then
        cp -f "${WALL}" "${DEST_DIR}/background.jpg"
        echo "   [ok] Synced active wallpaper: ${WALL}"
    fi
fi

# Sync user avatar (~/.face) if present
if [[ -f "${REAL_HOME}/.face" ]]; then
    cp -f "${REAL_HOME}/.face" "${DEST_DIR}/avatar.png"
    echo "   [ok] Synced user avatar from ${REAL_HOME}/.face"
fi

chmod -R a+rX "${DEST_DIR}"

echo "==> 2. Activating Rivet SDDM theme in /etc/sddm.conf.d/zz-rivet.conf..."
mkdir -p /etc/sddm.conf.d
cat > /etc/sddm.conf.d/zz-rivet.conf <<EOF
[Theme]
Current=rivet
EOF

echo ""
echo "Done! Rivet SDDM theme is now active."
echo "Preview anytime with: sddm-greeter-qt6 --test-mode --theme /usr/share/sddm/themes/rivet"
