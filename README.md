<p align="center">
  <img src="assets/rivet-logo.png" alt="Rivet" width="84" />
</p>

<h1 align="center">Rivet</h1>

<p align="center">
  A custom AMOLED Linux desktop shell built in Rust for Hyprland.<br/>
  <strong>Appear with purpose. Disappear with grace.</strong>
</p>

---

## Features

- **Top-Center Dynamic Island (`rivet-dynamic-island`):** Compositional multi-slot AMOLED notch with MPRIS2 media + 5-band PipeWire visualizer + live synced lyrics, tear-off droplet notifications (`org.freedesktop.Notifications`), hardware Fn-key OSDs, Wi-Fi/Bluetooth/Battery indicators, customizable Idle Hub clock (`Modern`, `Dual Tone`, `Editorial`, `24H Pro`) with CPU/RAM/Temp stats, and monochrome Notch Power Menu (`Lock · Sleep · Restart · Shut Down`).
- **Bottom-Left Spatial Application Finder (`rivet-app-finder`):** Custom Cairo 4-column visual OLED app grid with exact icon alignment, per-app dynamic accent selection, 60 fps damped scrolling, right-click pinning, and ergonomic bottom-anchored search with a Hero Top-Match card.
- **Bottom-Center Context-Aware Dock (`rivet-dock`):** Active app centered with real dominant icon accent, persistent Favourite Apps, click-to-minimize/restore with amber indicator, drag-to-reorder, and live window previews.
- **Bottom-Right System Controls (`rivet-system-controls`):** One UI 9-inspired freeform 4-column drag-to-resize widget grid with wallpaper-derived colors, customizable Night Light (`2200K–6000K`), and live notch OSD feedback.
- **Workspace Overview (`rivet-overview`):** Fullscreen AMOLED overview (`Super + Tab` / 3-finger swipe up) with predictable workspace pills (`1–4+`), per-window minimize/close/float controls, and a dedicated **Minimized** restore row.
- **Native Lock Screen (`rivet-lock-screen`):** Real Wayland `ext-session-lock-v1` session locking + Linux PAM authentication (`libpam`), pre-rendered `< 0.5 ms` wallpaper blitting, 60 fps spring password capsule, account avatar pill, privacy-safe notification dots, and live music + synced lyrics.
- **Trackpad, Touchscreen & Boot Polish:** Direct zero-idle-CPU `evdev` trackpad & touchscreen gesture monitor (including 2-finger swipe-right Go Back + pure expanding touch ripples), right-click `"Set as Rivet Wallpaper"` in Dolphin/Nautilus, matching Qt6 **Rivet SDDM Theme**, pure-AMOLED **Rivet Plymouth Boot Splash**, and **`rivet-settings`** GUI.

## Quick Install

```sh
./scripts/install.sh
```

Optional system boot & login themes (requires `sudo`):
```sh
sudo ./scripts/install-plymouth-theme.sh
sudo ./scripts/install-sddm-theme.sh
```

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
