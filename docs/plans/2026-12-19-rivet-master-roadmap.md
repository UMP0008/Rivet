# RIVET — Master Implementation Roadmap (Phases 1–8)

> **For agentic workers:** REQUIRED SUB-SKILL: Each phase below has (or receives before execution) its own bite-sized TDD plan in `docs/plans/` executed via `superpowers:subagent-driven-development` or `superpowers:executing-plans`. Do NOT attempt to generate multiple phases in one giant unreviewed commit (PRD §15).

**Goal:** Incrementally build the complete RIVET Linux desktop shell on Rust + Hyprland so every phase ships working, hardware-tested software while converging on the full specification in [`../../prd.md`](../../prd.md) and [`../architecture.md`](../architecture.md).

**Architecture:** Modular 11-crate Cargo workspace separating pure-Rust domain/physics (`rivet-core`) and zero-polling async system integrations (`rivet-services`) from GTK 4 + `gtk4-layer-shell` surfaces hosted in a single lightweight `rivet-shell` daemon (~40–55 MB RSS), triggered via `< 1 ms` `rivetctl` Unix-socket IPC and paired with a crash-isolated `rivet-lock` (`ext-session-lock-v1` + PAM) locker and on-demand `rivet-settings` GUI.

**Tech Stack:** Rust 2024, GTK 4 (`gtk4-rs` 0.10), `gtk4-layer-shell`, Cairo, Tokio, `zbus`, Hyprland IPC (0.57+), PipeWire, NetworkManager, BlueZ, UPower, PAM.

**Specs:** [`../../prd.md`](../../prd.md) · [`../architecture.md`](../architecture.md)

---

## Global Engineering Gates (Every Phase Must Pass)

1. **Headless Testability:** `cargo test --workspace` passes with `WAYLAND_DISPLAY=""` (all state machines, parsers, ranking, spring/wave math, and service mocks run without a compositor).
2. **Zero Warnings:** `cargo clippy --workspace --all-targets -- -D warnings` passes cleanly.
3. **Zero Idle Polling (PRD §12):** When all regions are settled/hidden, `rivet-shell` registers **0.0% CPU** and **0 wakeups/sec** over a 10-second window.
4. **Hardware & Motion Scaling (PRD §12, §13):** Every animated surface supports `AnimationMode::{Full, Reduced, Off}` and unmaps (`set_visible(false)`) once closed.
5. **Anti-Slop Visual Bar (PRD §2):** Deep AMOLED `#000000` border-welded membranes, crisp off-white typography, solid purposeful accents — zero gradients, zero neon glow, zero cockpit clutter, zero hollow/generic placeholder copy.

---

## Phase Dependency Map

```mermaid
flowchart LR
    P1["Phase 1\nWorkspace, Layer-Shell,\nrivet-shell + App Finder"]
    P2["Phase 2\nCompositor IPC &\nDynamic Island Core"]
    P3["Phase 3\nMPRIS, Audio, Live Lyrics\n& Island Music Mode"]
    P4["Phase 4\nContext Dock, App Accents,\nPreviews & Wayland DnD"]
    P5["Phase 5\nBottom-Right\nSystem Controls"]
    P6["Phase 6\nWorkspace Overview &\nFloating/Tiling Rules"]
    P7["Phase 7\nExpressive Lock Screen\n& Geometric Wallpapers"]
    P8["Phase 8\nrivet-settings GUI, A11y,\nPerf Gate & OSS Release"]

    P1 --> P2
    P2 --> P3
    P2 --> P4
    P1 --> P5
    P2 --> P6
    P4 --> P6
    P3 --> P7
    P5 --> P8
    P6 --> P8
    P7 --> P8
```

---

## Phase Breakdown & Deliverables

### Phase 1 — Cargo Workspace, Shared Fluid Layer-Shell Foundation & Application Finder Migration
- **Detailed Execution Plan:** [`2026-12-19-phase-1-workspace-and-shell-foundation.md`](2026-12-19-phase-1-workspace-and-shell-foundation.md)
- **PRD Coverage:** §2, §3 (Bottom-left region), §7 (Application Finder), §11, §12, §14, §15.
- **Crates Created:** `rivet-core`, `rivet-services` (`desktop` module), `rivet-ui`, `app-finder`, `shell` (`rivet-shell` + `rivetctl`).
- **What Ships:**
  - Migration of existing prototype (`src/desktop.rs`, `src/state.rs`, `src/fluid.rs`, `src/ui.rs`) into modular workspace crates without losing any working behavior.
  - Generalized 4-edge `FluidContour` (`BottomLeft`, `BottomCenter`, `BottomRight`, `TopCenter`) + `AnimationMode::{Full, Reduced, Off}` in pure Rust (`rivet-core::fluid`).
  - `gtk4-layer-shell` positioning (`FluidLayerSurface`) + bottom-left `EdgeTrigger` pointer dwell strip — eliminating manual `hyprland.lua` pixel coordinate window rules.
  - `rivet-shell` resident daemon + `< 1 ms` `rivetctl toggle app-finder` Unix-socket CLI + AT-SPI labels.
- **Hardware Acceptance Gate:** `rivet-shell` starts cleanly under Hyprland; pointer dwell at bottom-left or `Super+Shift+A` (`rivetctl toggle app-finder`) opens/closes the AMOLED fluid Finder with zero stutter and < 40 MB RSS.

---

### Phase 2 — Compositor IPC, System Event Services & Dynamic Island Core
- **PRD Coverage:** §3 (Top-centre region), §4.1 (Workspace switching), §4.2 (Notifications), §4.3 (Charging animation), §4.5 (State preservation rule).
- **Crates Touched:** `rivet-services` (`compositor`, `notifications`, `power`), `dynamic-island`, `shell`.
- **What Ships:**
  - `CompositorBackend` trait + `HyprlandBackend` async event stream (`.socket2.sock`) and dispatcher (`.socket.sock`).
  - `org.freedesktop.Notifications` `zbus` service (with non-fatal coexistence fallback + `rivetctl notify` test command when running alongside an existing notification daemon during development).
  - `UPower` D-Bus signal watcher (`OnBattery`, `Percentage`, `State`).
  - `crates/dynamic-island`: orthogonal `IslandState` state machine preserving background activities across transients; top-centre AMOLED fluid pill; workspace switch toast (§4.1); Vanta appearing-dot notifications for both idle and active Island states (§4.2); charger connection horizontal spring shake + battery-level wave fill with `#FF453A` / `#FF9F0A` / `#32D74B` thresholds (§4.3).
- **Hardware Acceptance Gate:** Switching workspaces in Hyprland, sending `notify-send` / `rivetctl notify`, and plugging/unplugging laptop AC power each drive smooth top-centre Island transitions with 0% idle CPU after retraction.

---

### Phase 3 — Media, Audio Envelope, Synchronized Lyrics & Dynamic Island Music Mode
- **PRD Coverage:** §4.4 (Music mode + hover live lyrics), §4.5 (Notification arriving during music playback preserves music state).
- **Crates Touched:** `rivet-services` (`media`, `lyrics`, `audio_level`), `dynamic-island`.
- **What Ships:**
  - MPRIS2 (`org.mpris.MediaPlayer2.Player`) active-player multiplexer, album-art loader/cache, and playback controls (`PlayPause`, `Next`, `Previous`, `Seek`).
  - Synchronized `.lrc` parser + local file / `$XDG_CACHE_HOME/rivet/lyrics/` / async `LRCLIB` lyrics resolver matched to MPRIS playback position.
  - On-demand low-overhead PipeWire monitor envelope detector (runs *only* while music is actively playing and Island/LockScreen is visible; auto-suspends on pause/hide).
  - Dynamic Island compact music view + pointer-hover expansion showing highlighted live lyrics and playback controls (gracefully degrading to controls-only when lyrics don't exist), verified against simultaneous incoming notifications (§4.5).
- **Hardware Acceptance Gate:** Playing a track in Spotify/Brave expands the Island with cover art & reactive bars; hovering reveals live highlighted lyrics; firing a notification emerges from the side dot and retracts without resetting or glitching music state.

---

### Phase 4 — Context-Aware Bottom-Centre Dock, App Accents, Previews & Wayland DnD
- **PRD Coverage:** §3 (Bottom-centre region), §8 (Appearance, Running-only visibility, Window previews, Drag-and-drop).
- **Crates Touched:** `rivet-services` (`desktop::accent`, `previews`), `dock`, `shell`.
- **What Ships:**
  - OKLCH dominant vibrant accent extractor from app icons (cached per icon ID).
  - On-demand window thumbnail capture via `hyprland-toplevel-export-v1` / `ext-image-copy-capture-v1` (with clean icon+title card fallback).
  - `crates/dock`: hidden-on-idle bottom-centre fluid surface + edge hot-zone; running-applications-only model; active application always spring-animated into the enlarged centre slot (`64 px` vs `44 px` flanking) driving the dock's dominant accent colour; multi-window hover preview popovers with click-to-focus; drag-to-reorder flanking icons + external Wayland file `DropTarget` (`gdk::FileList`) opening dropped files in the target app.
- **Hardware Acceptance Gate:** Switching focus between VS Code, Browser, and Spotify smoothly slides the newly active app into the centre of the dock and shifts the dock's accent colour; hovering shows open window previews; dragging a file onto an icon opens it in that app.

---

### Phase 5 — Bottom-Right System Controls
- **PRD Coverage:** §3 (Bottom-right region), §9 (Essential controls, anti-cockpit rule).
- **Crates Touched:** `rivet-services` (`network_bt`, `audio_display`), `system-controls`, `shell`.
- **What Ships:**
  - `NetworkManager` Wi-Fi toggle/SSID/network picker & `BlueZ` Bluetooth toggle/device list via `zbus`.
  - PipeWire default sink volume/mute watcher, `org.freedesktop.login1.Session.SetBrightness` + `inotify` backlight controller, and `hyprsunset` Night Light controller.
  - `crates/system-controls`: compact `340 × 376 px` bottom-right fluid panel with Wi-Fi, Bluetooth, Night Light, Floating/Tiling toggle, Volume & Brightness sliders, Battery info, Settings launcher, and inline Power options (`Lock`, `Suspend`, `Reboot`, `Power Off`).
- **Hardware Acceptance Gate:** Bottom-right hot-zone or shortcut opens System Controls; all 7 essential controls manipulate real system hardware smoothly with zero polling loops.

---

### Phase 6 — Workspace Overview & Flexible Floating / Tiling Window Management
- **PRD Coverage:** §5 (Workspace overview + co-revealing Application Finder + 3-finger swipe), §6 (Floating by default, explicit on-demand tiling).
- **Crates Touched:** `overview`, `rivet-services` (`compositor`), `shell`, `config/hyprland/`.
- **What Ships:**
  - `crates/overview`: fullscreen layer-shell overview activated via Hyprland 3-finger downward swipe or `Super+Tab` (`rivetctl toggle overview`); workspace switcher strip + live current-workspace window grid + simultaneous `app-finder` co-reveal so typing searches apps while clicking/selecting focuses windows.
  - Predictable Floating + Tiling workflow: `floating_first` window policy support, `rivetctl window toggle-tile` (`Super+T`), `rivetctl workspace toggle-tile` (`Super+Shift+T`), and floating edge-snap helpers.
- **Hardware Acceptance Gate:** 3-finger downward swipe opens Overview + Bottom-Left Finder together; selecting a window focuses it and retracts both; new windows operate smoothly in floating mode and tile predictably on explicit command.

---

### Phase 7 — Expressive Lock Screen (`rivet-lock`) & Geometric Wallpaper System
- **PRD Coverage:** §2 (Vibrant geometric wallpapers & confident typography), §10 (Lock screen normal state, music + live lyrics state, notification privacy).
- **Crates Touched:** `lock-screen`, `assets/wallpapers/`, `assets/fonts/`, `rivet-services` (`wallpaper`).
- **What Ships:**
  - Curated vibrant geometric SVG/high-DPI wallpapers (`assets/wallpapers/`) + bundled OFL expressive display & UI fonts (`assets/fonts/`) + wallpaper accent extractor.
  - Standalone `rivet-lock` binary implementing Wayland `ext-session-lock-v1` across all monitors (including hotplug safety) + non-blocking PAM authentication thread.
  - Hero bold centred clock + date, minimal battery/redacted-notification-count indicator (strictly zero private notification content before unlock), and active Music Mode placing live highlighted lyrics between the clock/date block and compact media player.
- **Hardware Acceptance Gate:** `rivetctl lock` locks all displays cleanly via `ext-session-lock-v1`; playing music displays live synced lyrics above album art/controls without crowding the geometric wallpaper; private `notify-send` text never appears on lock screen; valid password unlocks via PAM immediately.

---

### Phase 8 — Graphical Settings (`rivet-settings`), Accessibility, Hardware Benchmark & Open-Source Release
- **PRD Coverage:** §1 (Customizable without terminal), §12 (Intel HD 520 + 8 GB RAM baseline), §13 (Accessibility & usability), §14 (Open-source readiness).
- **Crates Touched:** `settings`, `scripts/`, `docs/`, root OSS metadata (`LICENSE`, `CONTRIBUTING.md`).
- **What Ships:**
  - `rivet-settings` GUI covering Wallpaper & Theme (including High-Contrast & UI Scale `1.0x / 1.25x / 1.5x`), Motion (`Full / Reduced / Off`), Window Management defaults, Shortcut recorder, and Lock Screen / Lyrics privacy toggles.
  - Full AT-SPI screen-reader role/label verification + keyboard-only navigation pass across every surface.
  - Automated resource benchmark (`scripts/verify-perf-budget.sh`) asserting `0.0%` idle CPU and `≤ 55 MB` RSS for `rivet-shell`.
  - Public GitHub release package: `LICENSE` (MIT + font/third-party attributions), `CONTRIBUTING.md`, installation guide, `scripts/install.sh`, Arch `PKGBUILD`, and GitHub Actions CI workflow.
- **Hardware Acceptance Gate:** End-to-end daily-driver session runs every region, overview, lock screen, and GUI settings without touching a config file in a terminal, passing all memory, idle-CPU, and accessibility checks.
