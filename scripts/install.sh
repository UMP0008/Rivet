#!/usr/bin/env bash
set -euo pipefail

# Rivet Interactive Installer
# Arrow-key TUI menu with live pre-flight checks, component selection, Hyprland setup,
# optional Plymouth/SDDM/Kokoro TTS setup, and clean --yes / --uninstall modes.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${HOME}/.local/bin"
ICON_DIR="${HOME}/.local/share/icons/hicolor/256x256/apps"
APP_DIR="${HOME}/.local/share/applications"

# ── ANSI Styling ──────────────────────────────────────────────────────────────
if [[ -t 1 ]]; then
    C_RESET=$'\033[0m'
    C_BOLD=$'\033[1m'
    C_DIM=$'\033[2m'
    C_WHITE=$'\033[97m'
    C_MUTED=$'\033[38;5;245m'
    C_ACCENT=$'\033[38;5;141m'
    C_COPPER=$'\033[38;5;173m'
    C_GREEN=$'\033[38;5;78m'
    C_AMBER=$'\033[38;5;214m'
    C_RED=$'\033[38;5;203m'
    C_BG_SEL=$'\033[48;5;236m'
else
    C_RESET="" C_BOLD="" C_DIM="" C_WHITE="" C_MUTED="" C_ACCENT="" C_COPPER="" C_GREEN="" C_AMBER="" C_RED="" C_BG_SEL=""
fi

cleanup_term() {
    if [[ -t 1 ]]; then
        printf '\033[?25h%s' "${C_RESET}"
    fi
}
trap cleanup_term EXIT

print_banner() {
    printf '\n'
    printf '  %s%s╭────────────────────────────────────────────────────────╮%s\n' "${C_BOLD}" "${C_MUTED}" "${C_RESET}"
    printf '  %s%s│%s  %s%s◆ RIVET%s  %sAMOLED Hyprland Desktop Shell Installer%s     %s%s│%s\n' \
        "${C_BOLD}" "${C_MUTED}" "${C_RESET}" \
        "${C_BOLD}" "${C_COPPER}" "${C_RESET}" \
        "${C_MUTED}" "${C_RESET}" \
        "${C_BOLD}" "${C_MUTED}" "${C_RESET}"
    printf '  %s%s│%s  %sAppear with purpose. Disappear with grace.%s            %s%s│%s\n' \
        "${C_BOLD}" "${C_MUTED}" "${C_RESET}" \
        "${C_DIM}" "${C_RESET}" \
        "${C_BOLD}" "${C_MUTED}" "${C_RESET}"
    printf '  %s%s╰────────────────────────────────────────────────────────╯%s\n' "${C_BOLD}" "${C_MUTED}" "${C_RESET}"
    printf '\n'
}

usage() {
    cat <<EOF
Usage: ./scripts/install.sh [OPTIONS]

Options:
  (no args)     Launch the interactive TUI menu installer
  --yes, -y     Non-interactive install of core Rivet shell & desktop integration
  --uninstall   Remove Rivet binaries and desktop entries from ~/.local
  --help, -h    Show this help message
EOF
}

# ── Pre-Flight Dependency Check ───────────────────────────────────────────────
MISSING_CORE=()
MISSING_OPT=()

check_deps() {
    MISSING_CORE=()
    MISSING_OPT=()

    command -v cargo >/dev/null 2>&1 || MISSING_CORE+=("rust/cargo")
    if command -v pkg-config >/dev/null 2>&1; then
        pkg-config --exists gtk4 || MISSING_CORE+=("gtk4")
        pkg-config --exists gtk4-layer-shell-0 || MISSING_CORE+=("gtk4-layer-shell")
    else
        MISSING_CORE+=("pkgconf")
    fi

    for pair in \
        "awww:awww" \
        "playerctl:playerctl" \
        "wpctl:wireplumber" \
        "brightnessctl:brightnessctl" \
        "nmcli:networkmanager" \
        "hyprsunset:hyprsunset" \
        "grim:grim" \
        "slurp:slurp"
    do
        local bin="${pair%%:*}"
        local pkg="${pair##*:}"
        command -v "${bin}" >/dev/null 2>&1 || MISSING_OPT+=("${pkg}")
    done
}

print_preflight() {
    check_deps
    printf '  %s%sSystem Check%s\n' "${C_BOLD}" "${C_WHITE}" "${C_RESET}"
    if [[ ${#MISSING_CORE[@]} -eq 0 ]]; then
        printf '  %s✓%s Build toolchain & GTK4 Layer Shell ready\n' "${C_GREEN}" "${C_RESET}"
    else
        printf '  %s✗%s Missing build deps: %s%s%s\n' "${C_RED}" "${C_RESET}" "${C_AMBER}" "${MISSING_CORE[*]}" "${C_RESET}"
    fi
    if [[ ${#MISSING_OPT[@]} -eq 0 ]]; then
        printf '  %s✓%s All runtime integrations detected (awww, playerctl, wpctl, nmcli, grim)\n' "${C_GREEN}" "${C_RESET}"
    else
        printf '  %s○%s Optional tools missing: %s%s%s\n' "${C_AMBER}" "${C_RESET}" "${C_MUTED}" "${MISSING_OPT[*]}" "${C_RESET}"
    fi
    printf '\n'
}

# ── Core Actions ──────────────────────────────────────────────────────────────
install_arch_deps() {
    if ! command -v pacman >/dev/null 2>&1; then
        printf '  %s!%s pacman not found — install gtk4, gtk4-layer-shell, pam, pango, cairo via your distro package manager.\n' "${C_AMBER}" "${C_RESET}"
        return 0
    fi
    printf '\n  %s==>%s Installing Arch build & runtime dependencies via pacman...\n' "${C_ACCENT}" "${C_RESET}"
    sudo pacman -S --needed gtk4 gtk4-layer-shell pam pango cairo pkgconf \
        awww playerctl wireplumber brightnessctl networkmanager hyprsunset grim slurp
}

install_core() {
    printf '\n  %s==>%s Building optimized Rivet release binaries (rivet-shell, rivetctl, rivet-settings)...\n' "${C_ACCENT}" "${C_RESET}"
    cargo build --release --manifest-path "${ROOT_DIR}/Cargo.toml" \
        --bin rivet-shell --bin rivetctl --bin rivet-settings

    printf '  %s==>%s Installing binaries to %s...\n' "${C_ACCENT}" "${C_RESET}" "${BIN_DIR}"
    mkdir -p "${BIN_DIR}" "${ICON_DIR}" "${APP_DIR}"
    install -m 755 "${ROOT_DIR}/target/release/rivet-shell" "${BIN_DIR}/rivet-shell"
    install -m 755 "${ROOT_DIR}/target/release/rivetctl" "${BIN_DIR}/rivetctl"
    install -m 755 "${ROOT_DIR}/target/release/rivet-settings" "${BIN_DIR}/rivet-settings"
    install -m 755 "${ROOT_DIR}/scripts/rivet-run" "${BIN_DIR}/rivet-run"

    printf '  %s==>%s Installing Rivet emblem, Settings desktop entry & file-manager actions...\n' "${C_ACCENT}" "${C_RESET}"
    install -m 644 "${ROOT_DIR}/assets/rivet-logo.png" "${ICON_DIR}/rivet.png"

    cat > "${APP_DIR}/rivet-settings.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Rivet Settings
GenericName=Desktop Shell Settings
Comment=Customize Rivet motion, accessibility, clock style, wallpaper, and shortcuts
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

    # Build & install Rivet-Cursor (Apple-minimal AMOLED cursor theme) if python3 + pycairo + pillow exist.
    if [[ -f "${REPO_ROOT}/scripts/build-cursor-theme.py" ]] && python3 -c "import cairo, PIL" 2>/dev/null; then
        python3 "${REPO_ROOT}/scripts/build-cursor-theme.py" "${HOME}/.local/share/icons" >/dev/null || true
    fi
    printf '  %s✓%s Core Rivet binaries, cursor theme & desktop integration installed!\n' "${C_GREEN}" "${C_RESET}"
}

configure_hyprland() {
    local hypr_conf="${HOME}/.config/hypr/hyprland.conf"
    local hypr_lua="${HOME}/.config/hypr/hyprland.lua"
    printf '\n  %s==>%s Configuring Hyprland autostart & shortcuts...\n' "${C_ACCENT}" "${C_RESET}"

    if [[ -f "${hypr_lua}" && ! -f "${hypr_conf}" ]]; then
        printf '  %s○%s Detected Lua Hyprland config (%s) — skipping auto-edit.\n' "${C_AMBER}" "${C_RESET}" "${hypr_lua}"
        printf '    Ensure %srivet-shell%s is in your autostart.\n' "${C_WHITE}" "${C_RESET}"
        return 0
    fi

    mkdir -p "$(dirname "${hypr_conf}")"
    touch "${hypr_conf}"

    if grep -q "# >>> Rivet Shell >>>" "${hypr_conf}"; then
        printf '  %s✓%s Rivet block already present in %s\n' "${C_GREEN}" "${C_RESET}" "${hypr_conf}"
        return 0
    fi

    cat >> "${hypr_conf}" <<'EOF'

# >>> Rivet Shell >>>
exec-once = awww-daemon
exec-once = rivet-shell

bind = SUPER SHIFT, A, exec, rivetctl toggle app-finder
bind = SUPER, Tab, exec, rivetctl toggle overview
bind = SUPER ALT, W, exec, rivetctl toggle wallpaper-switcher
bind = SUPER ALT, C, exec, rivetctl toggle system-controls
bind = SUPER, L, exec, rivetctl lock
# <<< Rivet Shell <<<
EOF
    printf '  %s✓%s Added Rivet autostart & keybinds to %s\n' "${C_GREEN}" "${C_RESET}" "${hypr_conf}"
}

install_plymouth() {
    printf '\n  %s==>%s Installing Rivet Plymouth Boot Splash (requires sudo)...\n' "${C_ACCENT}" "${C_RESET}"
    sudo "${ROOT_DIR}/scripts/install-plymouth-theme.sh"
}

install_sddm() {
    printf '\n  %s==>%s Installing Rivet SDDM Login Theme (requires sudo)...\n' "${C_ACCENT}" "${C_RESET}"
    sudo "${ROOT_DIR}/scripts/install-sddm-theme.sh"
}

setup_kokoro() {
    printf '\n  %s==>%s Setting up offline Kokoro-82M TTS for Mira Companion...\n' "${C_ACCENT}" "${C_RESET}"
    "${ROOT_DIR}/scripts/setup-kokoro-tts.sh"
}

restart_rivet_shell() {
    printf '\n  %s==>%s Starting / restarting rivet-shell...\n' "${C_ACCENT}" "${C_RESET}"
    pkill -x rivet-shell 2>/dev/null || true
    sleep 0.35
    if [[ -x "${BIN_DIR}/rivet-shell" ]]; then
        setsid -f "${BIN_DIR}/rivet-shell" >/tmp/rivet-shell.log 2>&1
        printf '  %s✓%s rivet-shell is running! (logs: /tmp/rivet-shell.log)\n' "${C_GREEN}" "${C_RESET}"
    else
        printf '  %s!%s %s/rivet-shell not found yet — build Core Shell first.\n' "${C_AMBER}" "${C_RESET}" "${BIN_DIR}"
    fi
}

uninstall_rivet() {
    print_banner
    printf '  %s==>%s Removing Rivet binaries and desktop entries...\n' "${C_AMBER}" "${C_RESET}"
    pkill -x rivet-shell 2>/dev/null || true
    rm -f "${BIN_DIR}/rivet-shell" "${BIN_DIR}/rivetctl" "${BIN_DIR}/rivet-settings"
    rm -f "${ICON_DIR}/rivet.png" "${APP_DIR}/rivet-settings.desktop"
    rm -f "${HOME}/.local/share/kio/servicemenus/rivet-set-wallpaper.desktop"
    rm -f "${HOME}/.local/share/nautilus/scripts/Set as Rivet Wallpaper"
    printf '  %s✓%s Rivet uninstalled cleanly. (User configs in ~/.config/rivet were preserved.)\n\n' "${C_GREEN}" "${C_RESET}"
}

# ── Interactive TUI Menu ──────────────────────────────────────────────────────
run_interactive_menu() {
    local -a LABELS=(
        "Install Arch Dependencies (pacman)"
        "Build & Install Rivet Core Shell"
        "Configure Hyprland Autostart & Keybinds"
        "Install Plymouth Boot Splash (sudo)"
        "Install SDDM Login Theme (sudo)"
        "Setup Mira Companion Offline Kokoro TTS"
        "Start / Restart Rivet Shell Now"
        "Uninstall Rivet"
    )
    local -a DESCS=(
        "gtk4, gtk4-layer-shell, awww, playerctl, nmcli, grim/slurp"
        "rivet-shell, rivetctl, rivet-settings + desktop & wallpaper menus"
        "Adds exec-once & Super shortcuts to ~/.config/hypr/hyprland.conf"
        "Pure-AMOLED Rivet splash + mkinitcpio plymouth hook"
        "Matching Qt6 login theme synced with your active wallpaper"
        "Installs local Kokoro-82M ONNX voice venv (~337 MB)"
        "Applies the fresh build immediately in your live Hyprland session"
        "Removes ~/.local/bin/rivet-* and desktop entries"
    )
    # Default selections: Core Shell + Start/Restart (+ Arch deps if missing)
    local dep_default=0
    if [[ ${#MISSING_CORE[@]} -gt 0 ]] && command -v pacman >/dev/null 2>&1; then
        dep_default=1
    fi
    local -a SELECTED=( "${dep_default}" 1 0 0 0 0 1 0 )

    local cursor=1
    local total=${#LABELS[@]}

    printf '\033[?25l' # hide cursor

    draw_menu() {
        printf '\033[H\033[2J'
        print_banner
        print_preflight
        printf '  %s%sSelect components to run:%s\n' "${C_BOLD}" "${C_WHITE}" "${C_RESET}"
        printf '  %s↑/↓ Move   Space Toggle   a Toggle All   Enter Confirm   q Quit%s\n\n' "${C_MUTED}" "${C_RESET}"

        for ((i = 0; i < total; i++)); do
            local box="[ ]"
            local box_col="${C_MUTED}"
            if [[ "${SELECTED[$i]}" -eq 1 ]]; then
                box="[✓]"
                if [[ $i -eq 7 ]]; then
                    box_col="${C_RED}"
                else
                    box_col="${C_GREEN}"
                fi
            fi

            if [[ $i -eq $cursor ]]; then
                printf '  %s%s▸ %s%s %s%s%s\n' "${C_BG_SEL}" "${C_ACCENT}" "${box_col}${box}${C_RESET}${C_BG_SEL}" "" "${C_BOLD}${C_WHITE}" "${LABELS[$i]}" "  ${C_RESET}"
                printf '      %s%s%s\n' "${C_MUTED}" "${DESCS[$i]}" "${C_RESET}"
            else
                printf '    %s%s%s %s%s%s\n' "${box_col}" "${box}" "${C_RESET}" "${C_WHITE}" "${LABELS[$i]}" "${C_RESET}"
                printf '      %s%s%s\n' "${C_DIM}${C_MUTED}" "${DESCS[$i]}" "${C_RESET}"
            fi
        done
        printf '\n'
    }

    while true; do
        draw_menu
        IFS= read -rsn1 key || break
        if [[ "${key}" == $'\x1b' ]]; then
            IFS= read -rsn2 -t 0.1 rest || true
            case "${rest}" in
                "[A") cursor=$(( (cursor - 1 + total) % total )) ;;
                "[B") cursor=$(( (cursor + 1) % total )) ;;
            esac
        elif [[ "${key}" == "k" ]]; then
            cursor=$(( (cursor - 1 + total) % total ))
        elif [[ "${key}" == "j" ]]; then
            cursor=$(( (cursor + 1) % total ))
        elif [[ "${key}" == " " ]]; then
            if [[ "${SELECTED[$cursor]}" -eq 1 ]]; then
                SELECTED[$cursor]=0
            else
                if [[ $cursor -eq 7 ]]; then
                    # Selecting Uninstall deselects install options cleanly
                    SELECTED=(0 0 0 0 0 0 0 1)
                else
                    SELECTED[7]=0
                    SELECTED[$cursor]=1
                fi
            fi
        elif [[ "${key}" == "a" || "${key}" == "A" ]]; then
            local any_off=0
            for ((i = 0; i < 7; i++)); do
                [[ "${SELECTED[$i]}" -eq 0 ]] && any_off=1
            done
            SELECTED[7]=0
            for ((i = 0; i < 7; i++)); do
                SELECTED[$i]=$any_off
            done
        elif [[ "${key}" == "q" || "${key}" == "Q" ]]; then
            printf '\033[?25h'
            printf '  %sCancelled — no changes made.%s\n\n' "${C_MUTED}" "${C_RESET}"
            exit 0
        elif [[ "${key}" == "" ]]; then
            break
        fi
    done

    printf '\033[?25h'
    printf '\033[H\033[2J'
    print_banner

    if [[ "${SELECTED[7]}" -eq 1 ]]; then
        uninstall_rivet
        exit 0
    fi

    local count=0
    for ((i = 0; i < 7; i++)); do
        count=$((count + SELECTED[i]))
    done
    if [[ $count -eq 0 ]]; then
        printf '  %sNo items selected — nothing to do.%s\n\n' "${C_MUTED}" "${C_RESET}"
        exit 0
    fi

    local step=0
    run_step() {
        step=$((step + 1))
        printf '  %s[%d/%d]%s %s%s%s\n' "${C_ACCENT}" "${step}" "${count}" "${C_RESET}" "${C_BOLD}" "$1" "${C_RESET}"
    }

    [[ "${SELECTED[0]}" -eq 1 ]] && { run_step "${LABELS[0]}"; install_arch_deps; }
    [[ "${SELECTED[1]}" -eq 1 ]] && { run_step "${LABELS[1]}"; install_core; }
    [[ "${SELECTED[2]}" -eq 1 ]] && { run_step "${LABELS[2]}"; configure_hyprland; }
    [[ "${SELECTED[3]}" -eq 1 ]] && { run_step "${LABELS[3]}"; install_plymouth; }
    [[ "${SELECTED[4]}" -eq 1 ]] && { run_step "${LABELS[4]}"; install_sddm; }
    [[ "${SELECTED[5]}" -eq 1 ]] && { run_step "${LABELS[5]}"; setup_kokoro; }
    [[ "${SELECTED[6]}" -eq 1 ]] && { run_step "${LABELS[6]}"; restart_rivet_shell; }

    printf '\n  %s%s✓ All selected Rivet steps completed!%s\n' "${C_BOLD}" "${C_GREEN}" "${C_RESET}"
    if [[ ":${PATH}:" != *":${BIN_DIR}:"* ]]; then
        printf '  %sNote:%s Add %s~/.local/bin%s to your PATH to invoke %srivet-shell%s and %srivetctl%s directly.\n' \
            "${C_AMBER}" "${C_RESET}" "${C_WHITE}" "${C_RESET}" "${C_WHITE}" "${C_RESET}" "${C_WHITE}" "${C_RESET}"
    fi
    printf '\n'
}

# ── Entry Point ───────────────────────────────────────────────────────────────
case "${1:-}" in
    --help|-h)
        usage
        exit 0
        ;;
    --uninstall)
        uninstall_rivet
        exit 0
        ;;
    --yes|-y|--core)
        print_banner
        print_preflight
        install_core
        exit 0
        ;;
    "")
        if [[ -t 0 && -t 1 ]]; then
            check_deps
            run_interactive_menu
        else
            print_banner
            install_core
        fi
        ;;
    *)
        printf 'Unknown option: %s\n\n' "$1" >&2
        usage >&2
        exit 1
        ;;
esac
