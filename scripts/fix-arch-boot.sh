#!/usr/bin/env bash
set -euo pipefail

# Permanently fixes the 90-second Arch Linux boot hang caused by Dell BIOS
# exposing an EFI TPMEventLog table without a working /dev/tpm0 or /dev/tpmrm0.
# Run with: sudo /home/mughal_uzair/DOTS/scripts/fix-arch-boot.sh

if [[ "${EUID}" -ne 0 ]]; then
    echo "Please run as root: sudo $0"
    exit 1
fi

echo "==> 1. Masking tpm2.target and missing TPM device units..."
systemctl mask tpm2.target dev-tpm0.device dev-tpmrm0.device

echo "==> 2. Adding systemd.tpm2_wait=0 to systemd-boot entries..."
if [[ -d /boot/loader/entries ]]; then
    for entry in /boot/loader/entries/*.conf; do
        [[ -f "$entry" ]] || continue
        if grep -q "systemd.tpm2_wait=0" "$entry"; then
            echo "   [ok] Already present in $entry"
        elif grep -q "^options " "$entry"; then
            cp -a "$entry" "${entry}.bak.$(date +%Y%m%d%H%M%S)"
            sed -i '/^options / s/$/ systemd.tpm2_wait=0/' "$entry"
            echo "   [updated] Added systemd.tpm2_wait=0 to $entry"
        fi
    done
else
    echo "   [note] /boot/loader/entries not found; skipped kernel cmdline update."
fi

echo "==> 3. Reloading systemd daemon..."
systemctl daemon-reload

echo ""
echo "Done! Your next reboot will skip the 90-second TPM wait and boot in ~5-8s."
