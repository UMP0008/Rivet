#!/usr/bin/env bash
set -euo pipefail

# Builds and installs Rivet (rivet-shell, rivetctl, rivet-settings), copper Rivet icon,
# Rivet Settings desktop entry, and Dolphin/Nautilus right-click wallpaper actions.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${HOME}/.local/bin"
ICON_DIR="${HOME}/.local/share/icons/hicolor/256x256/apps"
APP_DIR="${HOME}/.local/share/applications"

echo "==> 1. Building optimized Rivet release binaries..."
cargo build --release --manifest-path "${ROOT_DIR}/Cargo.toml" \
    --bin rivet-shell --bin rivetctl --bin rivet-settings

echo "==> 2. Installing binaries to ${BIN_DIR}..."
mkdir -p "${BIN_DIR}" "${ICON_DIR}" "${APP_DIR}"
install -m 755 "${ROOT_DIR}/target/release/rivet-shell" "${BIN_DIR}/rivet-shell"
install -m 755 "${ROOT_DIR}/target/release/rivetctl" "${BIN_DIR}/rivetctl"
install -m 755 "${ROOT_DIR}/target/release/rivet-settings" "${BIN_DIR}/rivet-settings"

echo "==> 3. Installing Rivet emblem & desktop integration..."
install -m 644 "${ROOT_DIR}/assets/rivet-logo.png" "${ICON_DIR}/rivet.png"

cat > "${APP_DIR}/rivet-settings.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Rivet Settings
GenericName=Desktop Shell Settings
Comment=Customize Rivet motion, accessibility, clock style, and shortcuts
Icon=rivet
Exec=${BIN_DIR}/rivet-settings
Categories=Settings;DesktopSettings;
Terminal=false
EOF

mkdir -p "${HOME}/.local/share/kio/servicemenus" "${HOME}/.local/share/nautilus/scripts"
cat > "${HOME}/.local/share/kio/servicemenus/rivet-set-wallpaper.desktop" <<EOF
[Desktop Entry]
Type=Service
MimeType=image/png;image/jpeg;image/webp;image/bmp;image/avif;image/gif;
Actions=setRivetWallpaper;
X-KDE-Priority=TopLevel

[Desktop Action setRivetWallpaper]
Name=Set as Rivet Wallpaper
Icon=rivet
Exec=${BIN_DIR}/rivetctl wallpaper set %f
EOF
chmod +x "${HOME}/.local/share/kio/servicemenus/rivet-set-wallpaper.desktop"

cat > "${HOME}/.local/share/nautilus/scripts/Set as Rivet Wallpaper" <<EOF
#!/usr/bin/env bash
for f in "\$@"; do
    "${BIN_DIR}/rivetctl" wallpaper set "\$f"
    break
done
EOF
chmod +x "${HOME}/.local/share/nautilus/scripts/Set as Rivet Wallpaper"

echo ""
echo "Rivet installed cleanly!"
echo "Optional system themes (requires sudo):"
echo "  sudo ${ROOT_DIR}/scripts/install-plymouth-theme.sh"
echo "  sudo ${ROOT_DIR}/scripts/install-sddm-theme.sh"
