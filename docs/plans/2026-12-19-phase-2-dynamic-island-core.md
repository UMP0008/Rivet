# Phase 2: Compositor IPC & Dynamic Island Core Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans or superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver Rivet's signature **Dynamic Island** (`crates/dynamic-island`) backed by real zero-polling Hyprland IPC, UPower battery/charger D-Bus signals, and a coexistence-safe `org.freedesktop.Notifications` D-Bus server, covering PRD §4.1 (Workspace switching), §4.2 (Vanta appearing-dot notifications), §4.3 (Charging wave + horizontal shake animation), and §4.5 (strict multi-activity state preservation).

**Architecture:** Pure-Rust headless services in `rivet-services` (`compositor`, `power`, `notifications`) stream live events over Tokio channels to `rivet-shell`, which drives a pure-Rust orthogonal `IslandState` + `IslandPhysics` engine in `crates/dynamic-island` rendered on a top-centre AMOLED `#000000` `zwlr-layer-shell-v1` Cairo surface (`Layer::Overlay`, `KeyboardMode::None`, unmapped at 0% CPU when idle).

**Tech Stack:** Rust 2024, `gtk4` (`0.10`), `gtk4-layer-shell` (`0.7`), Cairo, `tokio` (`1.x`), `zbus` (`5.x`), Hyprland IPC (`.socket.sock` + `.socket2.sock`).

**Spec:** [`../../prd.md`](../../prd.md) (§2, §3, §4, §11, §12) · [`../architecture.md`](../architecture.md) (§4, §5.1, §6)

## Global Constraints

- **Zero GTK in core/services:** `rivet-core` and `rivet-services` MUST NOT depend on `gtk4` or `gtk4-layer-shell`.
- **AMOLED-black visual identity (`prd.md` §2, §4):** Pure `#000000` capsule, off-white `#F2F2F5` typography, solid battery fill thresholds (`0–15%` `#FF453A`, `16–40%` `#FF9F0A`, `41–100%` `#32D74B`); zero neon, zero gradients, zero glassmorphism.
- **Hidden when idle & zero polling (`prd.md` §4, §12):** Unmapped (`set_visible(false)`) and tick callback stopped (`ControlFlow::Break`) when no activity is active.
- **Strict state preservation (`prd.md` §4.5):** Arriving notifications, workspace switches, or charging events MUST NEVER destroy or reset an underlying persistent activity (such as music playback).
- **Motion modes (`prd.md` §12, §13):** `AnimationMode::Reduced` disables horizontal charger shake and liquid wave oscillation; `AnimationMode::Off` snaps instantly.

## Review Focus

1. **Notification arriving while Island is active vs idle (`prd.md` §4.2 & §4.5):** While active, a circular Vanta dot emerges from the right side of the Island and retracts without resetting the left-side activity; while idle, a `36×36` Vanta dot drops at top-centre, blooms into a pill, collapses back to a dot, and retracts (tested in Task 4).
2. **Rapid workspace switching (e.g. `Super+1 → 2 → 3 → 4`):** Must update workspace indicator in-place and extend expiry smoothly without flickering, hiding mid-switch, or restarting the drop-in animation from off-screen (tested in Task 4).
3. **`org.freedesktop.Notifications` already owned by another shell (`quickshell`/`mako`):** Must degrade gracefully without crashing `rivet-shell`, while still accepting `rivetctl notify` triggers for testing (tested in Task 3).
4. **Hyprland `.socket2.sock` EOF / malformed event lines / missing env var:** `HyprlandBackend` parser must ignore unknown/malformed lines cleanly and handle missing `HYPRLAND_INSTANCE_SIGNATURE` gracefully (tested in Task 2).
5. **Charging state transitions (`UPower`):** Only a transition into charging (`!was_charging && now_charging`) triggers the horizontal shake + full-island charging animation; routine percentage ticks while already charging do NOT re-shake the Island (tested in Task 3 & Task 4).

---

### Task 1: Extend `rivet-core` IPC Protocol for Dynamic Island & Notifications

**Files:**
- Modify: `crates/rivet-core/src/ipc.rs`

**Interfaces:**
- Produces:
  - `IpcRequest::Notify { app_name: String, summary: String, body: String }`
  - `IpcRequest::IslandWorkspace { id: i32, name: String }`
  - `IpcRequest::IslandCharge { percent: u8, plugged: bool }`
  - `IpcRequest::IslandMedia { title: String, artist: String }`
  - `IpcRequest::IslandClear`

- [ ] **Step 1: Write failing round-trip tests in `crates/rivet-core/src/ipc.rs` for the new Island IPC variants**
- [ ] **Step 2: Run `cargo test -p rivet-core ipc` to verify RED**
- [ ] **Step 3: Add the 5 variants to `IpcRequest` in `crates/rivet-core/src/ipc.rs`**
- [ ] **Step 4: Run `cargo test -p rivet-core` to verify GREEN**
- [ ] **Step 5: Commit**

---

### Task 2: `CompositorBackend` Trait & `HyprlandBackend` Event Stream in `rivet-services`

**Files:**
- Create: `crates/rivet-services/src/compositor.rs`
- Modify: `crates/rivet-services/src/lib.rs`

**Interfaces:**
- Produces:
  - `CompositorEvent`: `WorkspaceChanged { id: i32, name: String } | FocusedMonitorChanged { name: String, workspace_name: String }`
  - `parse_hyprland_event_line(line: &str) -> Option<CompositorEvent>`
  - `HyprlandBackend::from_env() -> Option<Self>`
  - `HyprlandBackend::spawn_event_stream(&self, tx: tokio::sync::mpsc::Sender<CompositorEvent>)`

- [ ] **Step 1: Write failing tests for `workspace>>`, `workspacev2>>`, `focusedmon>>`, and malformed/unknown Hyprland socket2 lines**
- [ ] **Step 2: Run `cargo test -p rivet-services compositor` to verify RED**
- [ ] **Step 3: Implement `compositor.rs` (zero-polling async `.socket2.sock` reader with clean EOF handling)**
- [ ] **Step 4: Run `cargo test -p rivet-services` to verify GREEN**
- [ ] **Step 5: Commit**

---

### Task 3: `UPower` Power Watcher & Coexistence-Safe `org.freedesktop.Notifications` D-Bus Server (`zbus`)

**Files:**
- Modify: `Cargo.toml`, `crates/rivet-services/Cargo.toml` (add `zbus = "5"`)
- Create: `crates/rivet-services/src/power.rs`
- Create: `crates/rivet-services/src/notifications.rs`
- Modify: `crates/rivet-services/src/lib.rs`

**Interfaces:**
- Produces:
  - `PowerEvent`: `ChargerConnected { percent: u8 } | ChargerDisconnected { percent: u8 } | BatteryUpdated { percent: u8, charging: bool }`
  - `PowerTracker::update(&mut self, percent: u8, charging: bool) -> Option<PowerEvent>`
  - `spawn_upower_watcher(tx: tokio::sync::mpsc::Sender<PowerEvent>)`
  - `IncomingNotification { id: u32, app_name: String, summary: String, body: String, timeout_ms: i32 }`
  - `NotificationServerStatus`: `PrimaryOwned | CoexistenceFallback(String)`
  - `spawn_notification_server(replace_existing: bool, tx: tokio::sync::mpsc::Sender<IncomingNotification>) -> NotificationServerStatus`

- [ ] **Step 1: Write failing tests for `PowerTracker` edge transitions (plug-in fires `ChargerConnected` once, subsequent % updates emit `BatteryUpdated` without re-triggering plug-in) and notification ID/fallback handling**
- [ ] **Step 2: Run `cargo test -p rivet-services` to verify RED**
- [ ] **Step 3: Implement `power.rs` (`org.freedesktop.UPower` DisplayDevice `PropertiesChanged` watcher) and `notifications.rs` (`org.freedesktop.Notifications` `zbus` interface with graceful coexistence when already owned)**
- [ ] **Step 4: Run `cargo test -p rivet-services` to verify GREEN**
- [ ] **Step 5: Commit**

---

### Task 4: `crates/dynamic-island` — Orthogonal `IslandState`, Spring/Wave Physics & AMOLED Cairo Surface

**Files:**
- Modify: `Cargo.toml`
- Create: `crates/dynamic-island/Cargo.toml`
- Create: `crates/dynamic-island/src/lib.rs`
- Create: `crates/dynamic-island/src/model.rs`
- Create: `crates/dynamic-island/src/physics.rs`
- Create: `crates/dynamic-island/src/surface.rs`

**Interfaces:**
- Consumes: `rivet_core::config::{AnimationMode, RivetConfig}`, `rivet_ui::fluid_surface::{configure_layer_window, LayerKeyboardPolicy}`
- Produces:
  - `rivet_dynamic_island::model::{IslandState, IslandView, BatteryColorTier, MediaSummary, NotificationToast, PrimaryActivity, battery_color_for_percent}`
  - `rivet_dynamic_island::physics::{IslandPhysics, IslandRenderFrame}`
  - `rivet_dynamic_island::DynamicIslandSurface` with `mount(app, config) -> Self`, `on_workspace_switch(id, name)`, `on_notification(app, summary, body)`, `on_charging(percent, plugged)`, `on_media(title, artist)`, `clear()`, `is_active() -> bool`, `reload_config(&RivetConfig)`

- [ ] **Step 1: Write failing unit tests in `model.rs` and `physics.rs` covering:**
  - Notification arriving while Media is active emits `side_notification` AND preserves `persistent_media` after expiry (PRD §4.2, §4.5).
  - Notification arriving while idle uses Vanta dot-to-pill lifecycle.
  - Rapid workspace switches update in-place and extend expiry without resetting.
  - Battery color tier thresholds: `0–15%` Red `#FF453A`, `16–40%` Amber `#FF9F0A`, `41–100%` Emerald `#32D74B`.
  - Charging shake triggers in `AnimationMode::Full` and stays `0.0` in `AnimationMode::Reduced` / `Off`.
  - Idle Island settles to `ControlFlow::Break` (zero CPU).
- [ ] **Step 2: Run `cargo test -p rivet-dynamic-island` to verify RED**
- [ ] **Step 3: Implement `model.rs`, `physics.rs`, and `surface.rs` (AMOLED `#000000` Cairo capsule + smooth metaball side-emerging Vanta notification dot + clipped liquid battery wave fill + horizontal spring shake + crisp typography)**
- [ ] **Step 4: Run `cargo test -p rivet-dynamic-island` to verify GREEN**
- [ ] **Step 5: Commit**

---

### Task 5: Wire Dynamic Island & Live Services into `rivet-shell` and `rivetctl`

**Files:**
- Modify: `Cargo.toml`, `crates/shell/Cargo.toml`
- Modify: `crates/shell/src/main.rs`
- Modify: `crates/shell/src/bin/rivetctl.rs`

**Interfaces:**
- Consumes: `rivet_dynamic_island::DynamicIslandSurface`, `rivet_services::{compositor, power, notifications}`
- Produces:
  - Live Hyprland workspace switching, UPower charging detection, and D-Bus notifications driving `DynamicIslandSurface` in `rivet-shell`
  - `rivetctl notify <summary> [body]`, `rivetctl island charge <percent>`, `rivetctl island workspace <id> [name]`, `rivetctl island media <title> <artist>`, `rivetctl island clear`

- [ ] **Step 1: Write failing CLI parser tests in `crates/shell/src/bin/rivetctl.rs` for the new `notify` and `island` subcommands**
- [ ] **Step 2: Run `cargo test -p rivet-shell` to verify RED**
- [ ] **Step 3: Wire `DynamicIslandSurface` + background Hyprland/UPower/Notifications tasks into `rivet-shell` (bridged via `glib::MainContext::default().invoke`, zero polling) and add `rivetctl` subcommands**
- [ ] **Step 4: Run `WAYLAND_DISPLAY="" cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && cargo build --workspace --release`**
- [ ] **Step 5: Commit**
