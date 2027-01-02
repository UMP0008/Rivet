<p align="center">
  <img src="assets/rivet-logo.png" alt="Rivet" width="84" />
</p>

<h1 align="center">Rivet</h1>

<p align="center">
  A custom AMOLED Linux desktop shell built in Rust for Hyprland.<br/>
  <strong>Appear with purpose. Disappear with grace.</strong>
</p>

<p align="center">
  <a href="https://github.com/UMP0008/Rivet/actions/workflows/ci.yml">
    <img src="https://github.com/UMP0008/Rivet/actions/workflows/ci.yml/badge.svg" alt="CI" />
  </a>
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT License" />
  </a>
</p>

---

## Screenshots

### Native Wayland Lock Screen (`ext-session-lock-v1`)
![Rivet Lock Screen](assets/screenshots/lock-screen.png?v=2)

### Dynamic Island & Notifications
| Liquid Notifications | Dynamic Island Media Notch |
|---|---|
| ![Liquid Notifications](assets/screenshots/notifications.png?v=2) | ![Media Notch](assets/screenshots/media-notch.png?v=2) |

### Wallpaper Switcher & Accent Sync
![Wallpaper Switcher](assets/screenshots/wallpaper-switcher.png?v=2)

### Spatial App Finder & System Controls
| Spatial App Finder | System Controls | System Controls Customization |
|---|---|---|
| ![Spatial App Finder](assets/screenshots/app-finder.png?v=2) | ![System Controls](assets/screenshots/system-controls.png?v=2) | ![System Controls Edit Mode](assets/screenshots/system-controls-edit.png?v=2) |

### Rivet Settings (`rivet-settings`)
![Rivet Settings](assets/screenshots/settings.png?v=2)

---

## Features

- **Dynamic Island (`rivet-dynamic-island`):**
  - **Liquid Droplet Notifications (`org.freedesktop.Notifications`):** Viscous top-bezel / active-notch tear-off with elastic recoil, smooth contraction back into a circle, in-place `replaces_id` updates, `CloseNotification` support, **interactive D-Bus action buttons** (`ActionInvoked` / `NotificationClosed`), urgency badges, 2-line wrapped bodies, hover-pause timers, and right-click or `×` dismissal.
  - **Idle Hub, Notification History & Workspace Indicator:** Big animated Hero Clock (`Modern`, `Dual Tone`, `Editorial`, `24H Pro`) with live weather, Focus/DND toggle, battery pill, **Notification History drawer**, CPU & Memory circular-ring cards, Antigravity / Claude / Codex remaining-usage cards, and spring-sliding workspace pill-dots.
  - **Live Activities (`rivetctl activity` & `rivet-run`):** Any script or build tool can stream real-time progress cards, split-bubble dual activities, and interactive confirmation prompts (`ask`) directly into the Dynamic Island.
  - **Live Media, Timers & Controls:** MPRIS2 playback with 5-band PipeWire visualizer and synced lyrics, **live Pomodoro / countdown timers** (`rivetctl timer 25m Focus` & Mira integration) with pause/cancel controls, hardware Fn-key OSDs, notch-integrated screen/voice recorder, and monochrome Notch Power Menu.
- **Spatial Application Finder & Command Palette (`rivet-app-finder`):** 4-column Cairo OLED app grid with per-app dynamic accent colors, 60 fps damped scrolling, right-click pinning, plus built-in **inline calculator** (`=24*60` or bare math), **clipboard history** (`:clip` backed by `wl-paste --watch`), **Rivet commands** (`>timer 25m`, `>lock`, `>settings`), and **web search** (`?query`).
- **Context-Aware Dock (`rivet-dock`):** Active app centered with extracted dominant icon accent, pinned favourites, click-to-minimize/restore, drag-to-reorder, and live window thumbnail previews on hover.
- **System Controls (`rivet-system-controls`):** 4-column drag-to-resize widget grid with wallpaper-derived colors, right-click **Wi-Fi network picker** (with inline password prompt), **Bluetooth device picker**, **Per-App PipeWire Audio Mixer** (right-click Volume), customizable Night Light (`2200K–6000K`), and live notch OSD feedback.
- **Wallpaper Switcher (`rivet-wallpaper-switcher`):** Instant gallery with extracted 5-color palettes, **multi-monitor output targeting** (`All Displays` or per-monitor `awww img -o`), **`+ Custom`** native image picker (`PNG, JPG, WebP, GIF, BMP, AVIF`), live folder rescanning, and Dolphin/Nautilus right-click integration.
- **Workspace Overview (`rivet-overview`):** Fullscreen AMOLED overview (`Super + Tab` / 3-finger swipe up) with **live window thumbnails**, centered adaptive hero cards, **drag-and-drop across workspace pills**, full keyboard navigation (`Left`/`Right`/`1–9`/`Up`/`Down`/`Enter`/`F`/`M`/`Del`), workspace pill app-name peek, per-window controls, and a Minimized restore row.
- **Native Lock Screen (`rivet-lock-screen`):** Real Wayland `ext-session-lock-v1` + Linux PAM authentication (`libpam`), pre-rendered wallpaper blitting, privacy-safe notification dots, and live music + lyrics.
- **Mira Desktop Companion (`rivet-pet`):** Layered animated desktop companion with cursor-tracking eyes, PipeWire audio-reactive bobbing, Groq agentic desktop tools (including live Dynamic Island timers), and optional offline Kokoro TTS voice.
- **Rivet Settings (`rivet-settings`):** Native GTK4 settings app covering Theme & Wallpaper (with **One-Click Theme Profiles**, `.toml` export/import, and `Choose Image…`), Notch & Clock styles, Wi-Fi management (`nmcli`), Desktop Widgets, Lock Screen, and interactive **Keybinds** (live key-capture & Hyprland sync).

---

## Requirements

- **Hyprland** Wayland compositor
- **Rust toolchain** (Edition 2024)
- **Build libraries (Arch Linux):**
  ```sh
  sudo pacman -S gtk4 gtk4-layer-shell pam pango cairo pkgconf
  ```
- **Recommended runtime tools:**
  ```sh
  sudo pacman -S awww playerctl wireplumber brightnessctl networkmanager hyprsunset grim slurp wl-clipboard
  ```

## Quick Install

```sh
git clone https://github.com/UMP0008/Rivet.git
cd Rivet
./scripts/install.sh
```

Running `./scripts/install.sh` launches an **interactive TUI menu** (`↑/↓` navigate, `Space` toggle, `Enter` run) with live dependency checks and checkboxes for:
- Installing Arch build/runtime dependencies (`pacman`)
- Building & installing `rivet-shell`, `rivetctl`, `rivet-settings`, Rivet icon, and Dolphin/Nautilus wallpaper menus
- Configuring Hyprland autostart & keybinds
- Installing the Rivet Plymouth Boot Splash & SDDM Login Theme
- Setting up Mira Companion's offline Kokoro-82M TTS voice
- Starting / restarting `rivet-shell` or uninstalling cleanly

Non-interactive flags: `./scripts/install.sh --yes` (core install) and `./scripts/install.sh --uninstall`.

## Hyprland Configuration

Add Rivet to your `~/.config/hypr/hyprland.conf`:

```ini
exec-once = awww-daemon
exec-once = rivet-shell

bind = SUPER SHIFT, A, exec, rivetctl toggle app-finder
bind = SUPER, Tab, exec, rivetctl toggle overview
bind = SUPER ALT, W, exec, rivetctl toggle wallpaper-switcher
bind = SUPER ALT, C, exec, rivetctl toggle system-controls
bind = SUPER, L, exec, rivetctl lock
```

## Live Activities

Any local app or script can display live progress cards and interactive prompts in the Dynamic Island via `rivetctl activity` over the current-user-only (`0600` + `SO_PEERCRED`) Unix socket:

```sh
# Start, update, and finish a progress card (hover notch to expand)
rivetctl activity start "Building" --id build --progress 0 --detail "Preparing"
rivetctl activity update build --progress 40 --detail "Compiling"
rivetctl activity end build --status success

# Ask an interactive question (blocks until clicked, prints action id, non-zero on timeout)
choice=$(rivetctl activity ask build "Allow this command?" --action allow --action deny --timeout 30)
```

In **fish**:
```fish
set choice (rivetctl activity ask build "Allow this command?" --action allow --action deny --timeout 30)
```

For long-running shell commands, wrap any command with `rivet-run` (installed to `~/.local/bin/rivet-run` or run directly from `./scripts/rivet-run`):

```sh
rivet-run --title "Release Build" -- cargo build --release
rivet-run --title "Deploy" --confirm "Deploy to production?" -- ./deploy.sh
```

- **Automatic Browser & App Downloads:** Listens for `com.canonical.Unity.LauncherEntry` progress signals on D-Bus (Brave, Chromium, Firefox, Dolphin, Steam, torrent clients) and shows live download `%` + active filename/size from `~/Downloads` automatically.
- **Priority & Split View:** Questions (`ask`) always take top priority, followed by timers & live progress activities, then media. Running two activities splits into a primary notch card and a detached secondary bubble (click the secondary bubble to swap).
- **Safety & Reliability:** All fields are rendered strictly as plain text with length caps (max 4 concurrent activities, max 4 buttons), activities never execute commands (only return the chosen action ID), prompts are blocked while the lock screen is active, and stale activities auto-expire if their owner stops updating.

## Optional Setup

### Mira Companion AI & Kokoro Voice
Edit `~/.config/rivet/companion-ai.toml` (auto-created on first launch) to add your `groq_api_key` and customize Mira's name, personality preset, or voice. To enable offline Kokoro-82M TTS:

```sh
./scripts/setup-kokoro-tts.sh
./scripts/test-companion-voices.sh
```

### AI Usage Cards in the Idle Notch
- **Codex** is auto-detected from `~/.codex/sessions/**/*.jsonl`.
- **Claude Code** is auto-detected when `~/.claude/stats-cache.json` is present.
- You can feed or override live remaining percentages for any provider via `~/.config/rivet/ai-usage.json`:
  ```json
  {
    "antigravity": { "remaining": 85, "detail": "Pro" },
    "claude": { "remaining": 62, "detail": "5h window" },
    "codex": { "remaining": 73, "detail": "Monthly" }
  }
  ```

---

## Shortcuts & Gestures

| Action | Shortcut / Gesture |
|---|---|
| Application Finder | `Super` tap / `Super + Shift + A` / 4-finger swipe up |
| Workspace Overview | `Super + Tab` / 3-finger swipe up |
| Switch Workspace | `Super + 1..9` / 3-finger swipe left & right |
| Go Back | 2-finger swipe right |
| Lock Screen | `Super + L` |
| Wallpaper Switcher | `Super + Alt + W` |
| System Controls | `Super + Alt + C` / 4-finger swipe down |
| Minimize Window | `Super + H` / Click active Dock icon |

## License

MIT — see [`LICENSE`](LICENSE).
