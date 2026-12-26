#!/usr/bin/env bash
set -euo pipefail

# Replaces Arch's scrolling boot text with the pure-AMOLED Rivet Plymouth splash
# featuring the Rivet emblem, adds `plymouth` to mkinitcpio HOOKS,
# enables silent kernel boot parameters, and rebuilds initramfs.
# Run with: sudo ./scripts/install-plymouth-theme.sh

if [[ "${EUID}" -ne 0 ]]; then
    echo "Please run as root: sudo $0"
    exit 1
fi

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRC_DIR="${ROOT_DIR}/assets/plymouth/rivet"
DEST_DIR="/usr/share/plymouth/themes/rivet"
STAMP="$(date +%Y%m%d%H%M%S)"

echo "==> 1. Installing Rivet Plymouth theme to ${DEST_DIR}..."
rm -rf "${DEST_DIR}"
mkdir -p "${DEST_DIR}"
cp -a "${SRC_DIR}/." "${DEST_DIR}/"
chmod -R a+rX "${DEST_DIR}"

echo "==> 2. Ensuring 'plymouth' hook is in /etc/mkinitcpio.conf..."
if grep -qE '^HOOKS=.*plymouth' /etc/mkinitcpio.conf; then
    echo "   [ok] plymouth hook already present in /etc/mkinitcpio.conf"
else
    cp -a /etc/mkinitcpio.conf "/etc/mkinitcpio.conf.bak.${STAMP}"
    if grep -qE '^HOOKS=.*\bkms\b' /etc/mkinitcpio.conf; then
        sed -i -E '/^HOOKS=/ s/\bkms\b/kms plymouth/' /etc/mkinitcpio.conf
    else
        sed -i -E '/^HOOKS=/ s/\budev\b/udev plymouth/' /etc/mkinitcpio.conf
    fi
    echo "   [updated] Added plymouth hook (backup: /etc/mkinitcpio.conf.bak.${STAMP})"
fi

echo "==> 3. Enabling silent boot parameters in systemd-boot entries..."
SILENT_FLAGS=(quiet splash loglevel=3 rd.udev.log_level=3 vt.global_cursor_default=0)
if [[ -d /boot/loader/entries ]]; then
    for entry in /boot/loader/entries/*.conf; do
        [[ -f "$entry" ]] || continue
        grep -q '^options ' "$entry" || continue
        cp -a "$entry" "${entry}.bak.${STAMP}"
        for flag in "${SILENT_FLAGS[@]}"; do
            key="${flag%%=*}"
            if ! grep -qE "^options .*\b${key}(=|\b)" "$entry"; then
                sed -i "/^options / s/$/ ${flag}/" "$entry"
            fi
        done
        echo "   [updated] Silent boot enabled in $entry"
    done
else
    echo "   [note] /boot/loader/entries not found; please add: ${SILENT_FLAGS[*]}"
fi

echo "==> 4. Setting default Plymouth theme to 'rivet' and rebuilding initramfs..."
plymouth-set-default-theme -R rivet

echo ""
echo "Done! Next reboot will show the pure-AMOLED Rivet copper logo splash with zero scrolling boot text."
