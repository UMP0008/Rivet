# RIVET — System Architecture & Technical Design Specification

**Status:** Approved Architectural Blueprint (v0.1)  
**Primary Language:** Rust (Edition 2024)  
**Initial Compositor:** Hyprland (Wayland)  
**Source Product Spec:** [`../prd.md`](../prd.md)

---

## 1. Architectural Intent & Boundaries

RIVET is a Wayland desktop shell built around one core rule:

> **Appear with purpose. Disappear with grace.**

When nothing needs the user's attention, **0 pixels** of shell chrome are visible on screen, **0 timers or polling loops** are ticking, and open windows or the geometric wallpaper own the entire display. Every interactive surface emerges organically from its screen border when summoned or triggered by a real system event, and retracts cleanly back into the border when done.

### 1.1 Goals
- **Zero permanent chrome:** Four edge-anchored regions (Top-centre Dynamic Island, Bottom-left Application Finder, Bottom-centre Context Dock, Bottom-right System Controls), plus a full-screen Workspace Overview and an isolated Lock Screen.
- **Strict UI / System separation:** Pure-Rust headless core and async D-Bus/IPC service crates that compile and pass `cargo test` with zero GTK or Wayland display dependency.
- **Modest hardware baseline (PRD §12):** Smooth 60 fps animations and < 55 MB resident memory across the entire shell on an **Intel HD 520 iGPU + 8 GB RAM** laptop, with **0.0% CPU/GPU usage when idle**.
- **Terminal-free customization (PRD §1, §13):** A dedicated GUI Settings app (`rivet-settings`) controls hotkeys, animation intensity, high-contrast mode, UI scale, window-management defaults, and wallpapers, backed by human-readable TOML files for power users.

### 1.2 Non-Goals & Anti-Goals
- **Not a Wayland compositor:** RIVET delegates window compositing, input devices, and DRM/KMS scanout to Hyprland (behind a `CompositorBackend` trait so Niri/Sway/Smithay can be added later).
- **Not reinventing Linux daemons (PRD §11):** RIVET never writes custom network, audio, Bluetooth, or power daemons; it talks to NetworkManager, PipeWire/WirePlumber, BlueZ, UPower, login1, and PAM.
- **Anti-goals (PRD §2, §9):** No permanently visible bars, no aeroplane-cockpit system dashboards, no neon/glassmorphism/gradient clutter, no continuous background polling, and no forced automatic tiling.

---

## 2. Core Architectural Decisions & Approaches Considered

### 2.1 GUI & Wayland Surface Stack

| Approach | Summary | Trade-offs | Verdict |
|---|---|---|---|
| **A. GTK 4 (`gtk4-rs`) + `gtk4-layer-shell` + Custom Cairo/GSK Fluid Surfaces** | Use GTK 4 for layout, typography (Pango), freedesktop icons, Wayland drag-and-drop, and AT-SPI accessibility; use `gtk4-layer-shell` (`zwlr-layer-shell-v1` + `ext-session-lock-v1`) for edge anchoring & lock screen; use Cairo + GDK frame clock (`add_tick_callback`) for physics-driven AMOLED liquid borders. | Requires `gtk4` and `gtk4-layer-shell` system packages (standard on Arch/Fedora/Ubuntu 24.04+). Lowest GPU memory overhead on Intel HD 520; builds directly on the working Milestone 1 prototype (`src/fluid.rs`, `src/ui.rs`). | **Selected** |
| **B. Iced (`iced` + `iced_layershell`)** | Pure-Rust Elm architecture on `wgpu`/tiny-skia. | Multiple `wgpu` swapchains consume 120–220 MB RAM on Intel Mesa iGPUs; freedesktop icon themes, external Wayland file drop (`text/uri-list`), and AT-SPI screen readers are incomplete; discards Milestone 1 code. | Rejected |
| **C. Slint** | Declarative `.slint` DSL compiled to Rust. | Good low-end performance, but lacks native `zwlr-layer-shell-v1` + `ext-session-lock-v1` + external file drag-and-drop primitives needed for a desktop shell and splits UI logic across a proprietary DSL. | Rejected |

### 2.2 Runtime Process Topology

| Approach | Summary | Trade-offs | Verdict |
|---|---|---|---|
| **A. Unified `rivet-shell` Host + `rivetctl` CLI + Isolated `rivet-lock` + On-Demand `rivet-settings`** | One resident `rivet-shell` daemon owns one GTK 4 context, one Tokio service hub, and the 5 layer-shell regions. `rivetctl` sends < 1 ms Unix-socket commands. `rivet-lock` runs as a separate crash-isolated binary. `rivet-settings` spawns only when opened. | Requires clean Rust trait/module boundaries so crates stay independently testable even though `rivet-shell` links them into one binary. | **Selected** |
| **B. Six Separate Resident Daemons** | Separate long-running processes for Island, Finder, Dock, System Controls, Overview, and Lock Screen. | 6× GTK/GL/Wayland overhead (~220+ MB RAM), duplicated D-Bus/Hyprland watchers, and IPC latency when Overview must co-reveal Application Finder (PRD §5). | Rejected |
| **C. Single Monolithic Crate & Binary (including Lock Screen)** | Everything in one crate and one process. | Violates PRD §11/§14 modularity; **critical security flaw**: if any desktop widget panics while locked, an in-process `ext-session-lock-v1` surface either unlocks or deadlocks the Wayland session. | Rejected |

```mermaid
flowchart TB
    subgraph UserInput["User Triggers"]
        KB["Hyprland Keybinds / 3-Finger Swipe"]
        Edge["1px Layer-Shell Edge Hot-Zones"]
    end

    RIVETCTL["rivetctl CLI (<1ms Unix Socket)"]
    KB --> RIVETCTL

    subgraph ShellProc["rivet-shell (Single Resident Daemon · ~40-55 MB RAM)"]
        IPC["Unix Control Server ($XDG_RUNTIME_DIR/rivet/shell.sock)"]
        BUS["rivet-core Event & State Bus (tokio::sync::watch / broadcast)"]

        subgraph Regions["Layer-Shell Surfaces (0x0 / unmapped when idle)"]
            DI["dynamic-island (Top-Centre)"]
            AF["app-finder (Bottom-Left)"]
            DK["dock (Bottom-Centre)"]
            SC["system-controls (Bottom-Right)"]
            OV["overview (Fullscreen Overlay)"]
        end

        subgraph Services["rivet-services (100% Signal/Event-Driven · Zero Polling)"]
            HYPR["CompositorBackend (Hyprland .socket.sock / .socket2.sock)"]
            NOTIF["org.freedesktop.Notifications Server (zbus)"]
            UPWR["UPower + login1 Proxy (Battery / Charger / Power)"]
            MEDIA["MPRIS2 + Synced Lyrics (.lrc / LRCLIB) + PipeWire Level"]
            NETBT["NetworkManager + BlueZ Proxies"]
            AUD["PipeWire Audio + login1 Backlight + Night Light"]
            DESK["XDG .desktop Index + Icon Dominant Accent Extractor"]
            PREV["On-Demand Window Previews (hyprland-toplevel-export-v1)"]
        end
    end

    LOCK["rivet-lock (Isolated Binary · ext-session-lock-v1 + PAM)"]
    SET["rivet-settings (On-Demand GUI Configurator)"]

    RIVETCTL --> IPC
    Edge --> Regions
    IPC --> BUS
    Services <--> BUS
    BUS <--> Regions
    OV -- "Co-reveals (PRD §5)" --> AF
    SC -- "Launches" --> SET
    LOCK -. "Read-only MPRIS / Redacted Notif Count" .-> Services
```

---

## 3. Repository & Cargo Workspace Structure

Expanding incrementally from PRD §14, the single-crate prototype transitions into a clean Cargo workspace with strict unidirectional dependencies (`UI crates -> rivet-ui -> rivet-services -> rivet-core`):

```text
rivet/
├── Cargo.toml                     # Workspace manifest + shared dependency versions
├── crates/
│   ├── rivet-core/                 # Pure Rust (NO GTK): config, design tokens, fluid spring/wave math, event bus, state store
│   ├── rivet-services/             # Async Rust (NO GTK): compositor, desktop/icons, notifications, power, media/lyrics, net/bt, audio/backlight
│   ├── rivet-ui/                   # Shared GTK 4 + gtk4-layer-shell primitives: FluidLayerSurface, EdgeTrigger, CSS/a11y loader
│   ├── app-finder/                # Bottom-left Application Finder library + standalone dev binary
│   ├── dynamic-island/            # Top-centre Dynamic Island multi-activity state machine + GTK surface
│   ├── dock/                      # Bottom-centre context-aware running-app dock, previews, Wayland DnD
│   ├── system-controls/           # Bottom-right compact system controls panel
│   ├── overview/                  # Workspace overview + coordinated App Finder reveal
│   ├── shell/                     # `rivet-shell` unified daemon + `rivetctl` fast IPC CLI
│   ├── lock-screen/               # `rivet-lock` isolated ext-session-lock-v1 + PAM lock screen
│   └── settings/                  # `rivet-settings` terminal-free graphical configuration app
├── assets/
│   ├── fonts/                     # Bundled display & UI fonts (OFL-licensed)
│   ├── icons/                     # Minimal custom symbolic SVG icons
│   └── wallpapers/                # Geometric solid-colour vector/high-DPI wallpapers
├── config/
│   └── hyprland/                  # Modular Hyprland Lua/conf integration & optional floating-first rules
├── docs/
│   ├── architecture.md            # This specification
│   └── plans/                     # Master roadmap & per-phase TDD implementation plans
├── scripts/                       # Dev harness, install script, Intel HD 520 perf benchmark script
└── tests/                         # Workspace-level integration & IPC contract tests
```

**Dependency Rule:** `rivet-core` and `rivet-services` MUST NEVER depend on `gtk4` or `gtk4-layer-shell`. Every state machine (Dynamic Island activity stack, Dock centring order, Finder ranking, Lyrics synchronization, Notification privacy filtering) lives in pure Rust structs and is 100% unit-tested via `cargo test --workspace` in headless CI.

---

## 4. Shared Foundation Subsystems

### 4.1 `rivet-core::fluid` & `rivet-ui::FluidLayerSurface`
Generalizes the proven Milestone 1 `FluidSurface` (`src/fluid.rs`) to all four screen edges (`AnchorOrigin::{BottomLeft, BottomCenter, BottomRight, TopCenter}`):
- **Physics model:** Second-order damped harmonic springs (`Spring { pos, vel }`) for width, height, and corner radius, coupled to a continuous arc-length traveling boundary wave that vanishes at the welded screen border (`sin(π · s)` envelope).
- **Zero idle cost:** GDK `add_tick_callback` runs *only* while `Mode::{Opening, Closing}` or an active continuous wave (charging/music visualizer) is visible. Once settled (`is_settled()`), the tick callback returns `glib::ControlFlow::Break`, dropping CPU and GPU usage to **0.0%**.
- **Accessibility & hardware fallback (PRD §12, §13):** Respects `AnimationMode`:
  - `Full`: Spring + traveling wave contour (`TIME_SCALE` configurable).
  - `Reduced`: 140 ms pure opacity fade at target rounded-rectangle bounds; wave amplitude forced to `0.0`, charger horizontal shake disabled.
  - `Off`: Instant show/hide (`0 ms`), zero intermediate frames.

### 4.2 Layer-Shell Positioning & Edge Activation (`EdgeTrigger`)
Replacing hardcoded `hyprland.lua` window pixel coordinates with `zwlr-layer-shell-v1`:
- Each hidden region owns a **2 px transparent layer-shell strip** (`Layer::Top`, `exclusive_zone = 0`, `KeyboardMode::None`) anchored to its screen region on **every connected monitor** (`gdk::Display::monitors()`, hotplug-aware):
  - Top-centre (`width: 220 px, height: 2 px`) -> reveals active/recent Dynamic Island summary on dwell (140 ms hover dwell to prevent accidental triggers).
  - Bottom-left (`width: 140 px, height: 2 px` at bottom-left corner) -> opens Application Finder.
  - Bottom-centre (`width: 360 px, height: 2 px`) -> opens Context Dock.
  - Bottom-right (`width: 160 px, height: 2 px`) -> opens System Controls.
- **Single-Instance Multi-Monitor Re-Targeting:** Rather than duplicating heavy widget trees per monitor, each panel (`AppFinder`, `Dock`, `SystemControls`, `Overview`, `DynamicIsland`) is a single surface re-targeted via `LayerShell::set_monitor` while unmapped:
  - *Dwell trigger:* maps on the monitor whose `EdgeTrigger` fired.
  - *Keyboard shortcut (`rivetctl`) or passive Dynamic Island event:* maps on the **currently focused monitor** tracked from Hyprland IPC (`focusedmon` event).
- **Click-Outside Dismissal & Dwell-vs-Shortcut Auto-Hide:**
  - Because `zwlr-layer-shell-v1` panels do not receive outside pointer clicks, opening any interactive panel (`AppFinder`, `Dock`, `SystemControls`) maps a shared zero-draw transparent fullscreen `BackdropCatcher` surface on `Layer::Top` immediately beneath the `Layer::Overlay` panel (`KeyboardMode::None`). Clicking anywhere outside the panel hits `BackdropCatcher` and dismisses the panel smoothly.
  - *Shortcut-summoned panels* stay open until `Esc`, item activation, toggle, or click-outside.
  - *Dwell-summoned panels* (`Dock`, `SystemControls`) auto-retract `350 ms` after the pointer leaves both the panel and any child preview popover; `AppFinder` auto-retracts on pointer-leave unless the user types into Search (which upgrades the session to pinned-open).
- **Keyboard Focus Policy:** `KeyboardMode::Exclusive` for `AppFinder` and `Overview`; `KeyboardMode::OnDemand` for `SystemControls` and `Dock`; `KeyboardMode::None` for passive `DynamicIsland` toasts so typing in the focused application is never interrupted.

### 4.3 `rivetctl` & Shell IPC Protocol
- Unix domain stream socket at `$XDG_RUNTIME_DIR/rivet/shell.sock`.
- Line-delimited JSON messages (`Command` -> `Response`):
  - `ToggleRegion(AppFinder | Dock | SystemControls | Overview)`
  - `OpenRegion(...)` / `CloseAll`
  - `WindowAction(ToggleFloat | TileWorkspaceToggle)`
  - `ReloadConfig` / `Ping` / `Status`
- Execution latency: `< 1 ms` end-to-end (no GTK initialization in `rivetctl`).

### 4.4 Configuration, State & Session Coexistence
- **User configuration:** `$XDG_CONFIG_HOME/rivet/config.toml` (live-watched via `gio::FileMonitor` / `inotify` so changes in `rivet-settings` or a text editor apply immediately without restarting `rivet-shell`).
- **Ephemeral user state:** `$XDG_STATE_HOME/rivet/state.toml` (Application Finder favourites & recent launches, Dock manual icon ordering overrides, night-light state, selected wallpaper).
- **Incremental Coexistence & Session Daemons (PRD §11, §15):**
  - *Notifications coexistence:* During incremental development alongside an existing shell (e.g., `quickshell`/`mako`), if `org.freedesktop.Notifications` is already owned and `--replace-notifications` is not set, `rivet-shell` logs a non-fatal notice, keeps all regions running, and still accepts notifications over `rivetctl notify` / `dev.rivet.Notifications`. Full standalone RIVET sessions pass `--replace-notifications`.
  - *Polkit & Idle/Suspend Lock:* Following PRD §11 (*"avoid reinventing working system services"*), RIVET delegates Polkit authorization prompts to `hyprpolkitagent` / `polkit-gnome` and idle/lid-close/suspend sleep-inhibitor orchestration to `hypridle` (configured via `config/hyprland/hypridle-rivet.conf` invoking `rivet-lock`).
  - *System Tray (`StatusNotifierItem`):* Deliberately omitted from permanent chrome (PRD §3, §9); background apps remain launchable/focusable via Application Finder.
  - *Desktop Wallpaper Scanout:* To keep `rivet-shell` at `0` mapped idle surfaces and `≤ 55 MB RSS`, `rivet-services::wallpaper` rasterizes bundled geometric SVGs to `$XDG_CACHE_HOME/rivet/wallpapers/*.png`, extracts OKLCH accent tokens, shares the cached PNG with `rivet-lock`, and delegates live desktop background scanout to `hyprpaper` / `swww` (`awww`).

---

## 5. Component & Service Architecture (PRD §4–§10)

### 5.1 Dynamic Island (`crates/dynamic-island` · PRD §4)
- **Visuals:** Pure AMOLED black (`#000000`), welded to or emerging from top-centre (`Layer::Overlay`, `KeyboardMode::None` passively, `OnDemand` only when expanded interactive controls are hovered).
- **Non-Destructive Multi-Activity State Machine (PRD §4.5):**
  Activities are modeled as orthogonal slots rather than a single enum that overwrites previous state:
  ```rust
  pub struct IslandState {
      /// Long-lived background activity (preserved across all transient events).
      pub persistent_media: Option<MediaSessionState>,
      /// High-priority full-island transient override (auto-restores persistent_media when done).
      pub transient_primary: Option<PrimaryTransient>, // WorkspaceSwitch { id, name, windows } | ChargingEvent { percent, plugged }
      /// Side-emerging Vanta dot compartment (coexists alongside active Island!).
      pub side_notification: Option<NotificationToast>,
      /// Pointer hover expansion (reveals live synced lyrics & media controls).
      pub hovered: bool,
  }
  ```
- **4.1 Workspace Switching:** Subscribes to `CompositorEvent::WorkspaceChanged`. Expands smoothly for `1100 ms` showing workspace number/name and subtle dot indicator of open windows, then retracts (or morphs back to `persistent_media` if music is playing).
- **4.2 Notifications (Idle vs Active rule — resolves PRD §16):**
  - *When Island is active (e.g. Music playing):* A circular AMOLED dot emerges from the right edge of the Island (metaball/smooth fillet bridge in Cairo), expands into a circular/pill compartment displaying app icon + sender + summary while Music remains visible on the left, holds `4.5 s` (paused on hover), then retracts back into the Island.
  - *When Island is idle (hidden):* A `36×36 px` Vanta dot drops from the top-centre border, blooms horizontally into a clean notification pill, holds `4.5 s`, collapses back into the dot, and slips back into the top border.
- **4.3 Charging Animation:** Triggered by `UPower` `OnBattery` transition (`true -> false`).
  - Horizontal damped spring shake (`x_offset = A · e^(-ζt) · sin(ωt)`, `320 ms`, skipped in `Reduced` animation mode) on plug-in.
  - Island expands (`360 × 56 px`) and fills left-to-right to `battery_percent` with a continuous sine-wave liquid crest; unfilled right side stays `#000000`.
  - Solid battery fill color thresholds (resolves PRD §16):
    - `0% – 15%`: Coral Red (`#FF453A`)
    - `16% – 40%`: Warm Amber (`#FF9F0A`)
    - `41% – 100%`: Vibrant Emerald (`#32D74B`)
  - Displays crisp text (`Charging · 68%` / `Full`) for `2.8 s`, then smoothly morphs back to prior state.
- **4.4 Music Mode & Live Lyrics:**
  - Driven by `rivet-services::media`: watches `org.mpris.MediaPlayer2.*` via `zbus`.
  - Compact state: `280 × 44 px` — rounded album artwork on left, scrolling/ellipsized track + artist in middle, 4-bar audio-reactive visualizer on right (fed by a lightweight PipeWire monitor stream at 24 fps *only* while visible & playing; falls back to gentle rhythmic pulse if audio capture is unavailable).
  - Hover expanded state: `440 × 190 px` — playback controls (`Prev`, `Play/Pause`, `Next`, seek bar) + **Live Synchronized Lyrics** viewport (`prev line` dimmed `#6E6E77`, `current line` bold `#FFFFFF` scaled `1.05x`, `next line` dimmed).
  - Lyrics resolution pipeline: (1) embedded `USLT`/`SYLT` or local `.lrc` file next to audio file if `xesam:url` is `file://`, (2) cached `.lrc` in `$XDG_CACHE_HOME/rivet/lyrics/`, (3) async fetch from `lrclib.net/api/get` (opt-out toggle in Settings). Graceful fallback when unavailable: clean expanded player with larger artwork + controls (PRD §4.4).

### 5.2 Workspace Overview (`crates/overview` · PRD §5)
- **Activation:** `rivetctl toggle overview` bound to `Super+Tab` AND Hyprland 0.55+ Lua 3-finger downward swipe (`hl.gesture({ fingers = 3, direction = "down", action = ... })`, with reference `.conf` fallback documented).
- **Coordinated Application Finder Reveal (PRD §5):** Opening `overview` on the active monitor publishes `ShellCommand::CoRevealFinder(true)` on the in-process bus, causing `app-finder` to emerge simultaneously from the bottom-left border of that monitor with keyboard focus routed to type-to-search (while arrow/Tab navigation seamlessly switches between open window cards and app results). Closing Overview retracts both.
- **Layout:** Top horizontal workspace strip for the active monitor (click or `Ctrl+←/→` to switch workspaces; `+` virtual workspace target) + responsive spatial grid of current-workspace window cards (on-open single-frame snapshot + app icon + window title; click or `Enter` focuses window and closes Overview).

### 5.3 Window Management (`rivet-services::compositor` + `config/hyprland/` · PRD §6)
- **Compositor Baseline:** Targets **Hyprland ≥ 0.55** Lua config (`hl.*`), shipping a clean `~/.config/rivet/hyprland.lua` module `require`d from `~/.config/hypr/custom/keybinds.lua` so user configs are never clobbered (plus a reference legacy `.conf` snippet).
- **Floating-First, Tiling-On-Demand:**
  - Ships a toggleable RIVET window-management policy (`window_mode = "floating_first" | "tiling_first"`, defaulting to `floating_first` in full RIVET sessions):
  - In `floating_first` mode, newly opened normal windows float automatically at smart cascade/centred sizes (`72% × 76%` for primary apps, respecting min/max hints), with mouse drag/resize (`Super + LMB/RMB`, border resize handles, and stock Hyprland `general.snap` gap snapping).
  - **Explicit Tiling & Snapping (Zero Cursor Polling):** Users can tile or snap at any moment without editing configs:
    1. `Super + T` (`rivetctl window toggle-tile`): snaps/tiles the focused window into Hyprland's tiling tree (or pops it back out to floating).
    2. `Super + Shift + T` (`rivetctl workspace toggle-tile`): switches the entire current workspace between floating mode and automatic dwindle/master tiling.
    3. `Super + ← / → / ↑` (`rivetctl window snap left|right|maximize`): crisp half-screen and maximize snapping for floating windows without background cursor-position polling.

### 5.4 Application Finder (`crates/app-finder` · PRD §7)
- Migrates the working Milestone 1 code (`desktop.rs`, `state.rs`, `fluid.rs`, `ui.rs`, `style.css`) into `rivet-services::desktop`, `rivet-core::fluid`, and `crates/app-finder`.
- Upgraded from XDG floating window to `FluidLayerSurface` anchored at `BottomLeft` (`margin: 0`) + bottom-left `EdgeTrigger` hot-zone + full AT-SPI accessible labels.
- Preserves sections (**Favourites**, **Recent**, **All**), ranked search, `↑/↓/Enter/Ctrl+D/Esc` keyboard control, and zero-flicker content-locked opacity.

### 5.5 Bottom-Centre Context-Aware Dock (`crates/dock` · PRD §8)
- **Visibility:** Hidden on idle; emerges from bottom-centre border on pointer dwell over bottom-centre `EdgeTrigger` or `rivetctl toggle dock`. Shows *only* currently running applications (grouped by `app_id` / `class`); never pins non-running favourites (PRD §8).
- **Active-Centre & App-Derived Accent Algorithm:**
  - Given running apps `[A, B, C, D, E]` where `B` is currently focused, the dock orders slots symmetrically around the centre slot (`[A, C, (B: 64px centre), D, E]`, surrounding icons `44px`), animating slot X-positions with damped springs whenever focus changes so the newly active app glides into the centre.
  - `rivet-services::desktop::accent` samples the active app's resolved icon pixbuf once (cached by `icon_name`), filters out near-black/near-white/desaturated pixels (`chroma < 0.18`), clusters the dominant vibrant hue in OKLCH, and clamps lightness (`L ∈ [0.62, 0.78]`) so the dock's active indicator pill/glow is always vivid and legible against `#000000`.
- **Hover Window Previews (On-Demand Single-Frame Snapshots):** Hovering any dock icon pops an anchored preview strip above the dock showing each open window of that app. To keep `rivet-services` headless and protect Intel HD 520 memory bandwidth, `rivet-services::previews` captures a **single downscaled SHM snapshot (`220 px` wide)** per window on hover/open via `hyprland-toplevel-export-v1` (returning raw `RgbaThumbnail` converted once to `gdk::MemoryTexture` in `rivet-ui`, with graceful fallback to an app-icon + title card for unrendered off-workspace windows) rather than streaming continuous 60 fps video. Clicking a preview focuses that exact window address.
- **Drag-and-Drop:**
  - Internal `gdk::ContentProvider` (`application/x-rivet-dock-item`) lets users drag running app icons to reorder flanking positions.
  - External `gtk::DropTarget` accepting `gdk::FileList` (`text/uri-list`): dropping files onto an app icon launches `DesktopAppInfo::launch_uris` with those files (and auto-reveals the dock when a cursor carrying a Wayland drag enters the bottom-centre hot-zone!).

### 5.6 Bottom-Right System Controls (`crates/system-controls` · PRD §9)
- Compact `340 × 376 px` AMOLED fluid membrane emerging from bottom-right border. **Zero graphs, zero telemetry gauges, zero cockpit clutter.**
- **Layout:**
  1. **Quick Tiles (2×2 compact grid):**
     - `Wi-Fi` (toggle + active SSID subtitle; chevron expands inline network picker; "More…" opens `nm-connection-editor` / Settings).
     - `Bluetooth` (toggle + connected device name; chevron expands paired devices).
     - `Night Light` (toggles warm colour temperature `4000K` via `hyprsunset` / wlsunset backend).
     - `Tiling` (quick visual toggle for current workspace Floating vs Tiling mode, linking PRD §6 & §13).
  2. **Sliders:**
     - `Volume` (icon mute button + smooth 0–100% PipeWire slider).
     - `Brightness` (sun icon + smooth 5–100% backlight slider via `org.freedesktop.login1.Session.SetBrightness`).
  3. **Footer Bar:**
     - `Battery` pill (icon + `%` + time to empty/full from UPower; hidden on desktop PCs without a battery).
     - `Settings` gear button (spawns `rivet-settings`).
     - `Power` button (toggles clean inline action row: `Lock`, `Suspend`, `Reboot`, `Power Off`).

### 5.7 Lock Screen (`crates/lock-screen` -> `rivet-lock` · PRD §10)
- **Protocol & Auth:** Standalone binary using `gtk4-layer-shell`'s `ext-session-lock-v1` API (locks every connected monitor, blanks/covers hotplugged monitors automatically) + `pam` worker thread (`std::thread` communicating over `async_channel` so PAM blocking conversation never stalls the 60 fps UI thread).
- **Normal Visual State:**
  - Full-bleed vibrant geometric wallpaper (`assets/wallpapers/` or user-configured solid/geometric composition).
  - Massive centred typographic clock (bundled expressive geometric display font, `128–156 px`, heavy weight `800`, tabular numerals), crisp date line directly beneath (`EEE, d MMMM`).
  - Minimal status pill (battery `%` if charging/low + count/app-icons of unread notifications — **strict privacy rule: notification titles, senders, and body text are NEVER rendered or even loaded in `rivet-lock` memory prior to PAM unlock**).
  - Password prompt pill remains discreet until the user types a key or clicks/swipes, then fades in smoothly beneath the clock/music area with shake feedback on auth failure.
- **Music State (PRD §10):**
  - When MPRIS reports `PlaybackStatus == Playing | Paused`:
  - **Live synchronized lyrics** render in a clean 3-line focus band *between* the clock/date block and a compact media card (`album art + title/artist + Prev / Play-Pause / Next`), sized so the geometric wallpaper continues to frame the composition cleanly.

### 5.8 Graphical Settings (`crates/settings` -> `rivet-settings` · PRD §1, §13)
- Standard decorated/floating GTK 4 window opened from System Controls, Application Finder ("Rivet Settings"), or `rivetctl settings`.
- **5 clean pages:** `Appearance & Wallpaper` (geometric presets, high-contrast toggle, UI scale), `Motion` (`Full`, `Reduced`, `Off` + fluid speed slider), `Windows` (Floating-first vs Tiling-first default), `Shortcuts` (interactive keybind recorder writing `~/.config/rivet/config.toml` & generated `~/.config/rivet/hyprland.lua` `require`d once from `~/.config/hypr/custom/keybinds.lua` + `/usr/bin/hyprctl reload`), and `Privacy & Island` (idle lock timeout in `hypridle`, lock-screen indicators, LRCLIB online lyrics toggle).

---

## 6. Visual Tokens, Performance Budgets & Open Decisions Resolved

### 6.1 Foundational Design Tokens
| Token | Value | Usage |
|---|---|---|
| `surface.amoled` | `#000000` | Dynamic Island, all 4 border-welded FluidLayerSurfaces |
| `surface.elevated` | `#121216` | Inputs, slider tracks, inactive quick tiles |
| `surface.elevated_hover` | `#1A1A20` | Hovered rows and tiles |
| `ink.primary` | `#F2F2F5` | Primary labels, clock numerals, active lyric |
| `ink.secondary` | `#8A8A94` | Subtitles, inactive lyrics, section headers |
| `accent.selection` | `#F2F2F5` bg / `#000000` ink | High-clarity monochromatic selection (Finder/System) |
| `accent.dock_dynamic` | OKLCH `(L: 0.70, C: 0.16, H: icon)` | Derived per active app icon in Bottom-Centre Dock |
| `font.display` | `Syne` / `Space Grotesk` (700–800) | Lock screen hero clock, Workspace Overview numbers |
| `font.ui` | `Plus Jakarta Sans` / `Inter` (500–600) | All shell panels, controls, and lyrics |

### 6.2 Performance & Resource Guardrails (Intel HD 520 + 8 GB RAM Baseline)
1. **Idle CPU = 0.0%:** Verified via `pidstat -p $(pidof rivet-shell) 5`: zero wakeups/sec when no D-Bus signal or user input arrives.
2. **Resident Memory Budget:** `rivet-shell` ≤ **55 MB RSS** with all 5 regions initialized; `rivet-lock` ≤ **40 MB RSS** (exits completely on unlock).
3. **Unmapped Hidden Regions:** When a region finishes its closing animation, `window.set_visible(false)` unmaps its Wayland surface so Hyprland skips compositing, damage tracking, and blur/alpha passes over that region completely.
4. **Bounded Caches:** Icon accent cache capped at 256 RGBA samples (4 bytes each); window preview textures captured *only* while Dock or Overview is visible and dropped 5 seconds after close.

### 6.3 Resolution Matrix for PRD §16 ("Decisions still open")
| Open Item in PRD §16 | Architectural Resolution in v0.1 |
|---|---|
| Final Rust GUI framework | **GTK 4 (`gtk4-rs`) + `gtk4-layer-shell` + Cairo physics surfaces + Tokio + `zbus`** (§2.1). |
| Exact visual dimensions & timings | Finder `372×504`, System Controls `340×376`, Island compact `180–280×44` / expanded `440×190`, Dock `height 76` dynamic width; open settle `~380 ms`, close `~220 ms` (§5, §6.1). |
| Battery colour thresholds | `0–15%` `#FF453A` (Red), `16–40%` `#FF9F0A` (Amber), `41–100%` `#32D74B` (Emerald) (§5.1). |
| Wallpaper & typography system | Bundled OFL geometric display font (`Space Grotesk`/`Syne`) + clean UI sans (`Plus Jakarta Sans`) + curated SVG geometric wallpapers with OKLCH palette extraction (§5.7, §6.1). |
| Notification when Island is idle | `36×36` Vanta dot drops at top-centre -> expands into notification pill (`4.5 s`) -> collapses to dot -> retracts into top border (§5.1). |
| Detailed system-control layout | 2×2 quick tiles (`Wi-Fi`, `Bluetooth`, `Night Light`, `Tiling`), 2 sliders (`Volume`, `Brightness`), footer (`Battery`, `Settings`, `Power`) (§5.6). |
| Accessibility implementation | Native GTK 4 AT-SPI roles/labels, full keyboard navigation, `Full/Reduced/Off` motion modes, High-Contrast theme override, `1.0x–1.5x` UI scale (§4.1, §5.8). |
| Repository & release structure | 11-crate Cargo workspace under `crates/` with pure-Rust `rivet-core` & `rivet-services` headless layers (§3). |
| Packaging & distribution | `cargo install` + `scripts/install.sh` + Arch `PKGBUILD` first (matching development host), followed by Nix flake & Fedora COPR spec in Phase 8. |
| Compositors beyond Hyprland | All compositor calls isolated behind `rivet_services::compositor::CompositorBackend` trait; `HyprlandBackend` ships first (§1.2, §5.3). |
