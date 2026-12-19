# Phase 1: Workspace, Layer-Shell Foundation & Application Finder Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Migrate the single-binary DOTS prototype into a modular Cargo workspace hosting a zero-idle-CPU `dots-shell` daemon, a `< 1 ms` `dotsctl` Unix-socket CLI, a generalized 4-edge `FluidContour` + `gtk4-layer-shell` surface engine (with pointer hot-edge dwell activation and `Full / Reduced / Off` motion modes), and the upgraded Bottom-Left Application Finder.

**Architecture:** Pure-Rust domain logic (`dots-core`: config, atomic state persistence, IPC protocol, 4-edge spring/wave physics) and headless system discovery (`dots-services`: XDG `.desktop` scanner & ranked search) sit strictly below GTK 4 + `gtk4-layer-shell` widgets (`dots-ui`, `dots-app-finder`), hosted together inside a single resident `dots-shell` daemon controlled over `$XDG_RUNTIME_DIR/dots/shell.sock` by `dotsctl`.

**Tech Stack:** Rust (Edition 2024), `gtk4` (`0.10`), `gtk4-layer-shell` (`0.4+`, linking system `gtk4-layer-shell` 1.3), `cairo-rs`, `tokio` (1.x, `net`, `sync`, `rt`, `io-util`, `macros`), `serde` + `toml` + `serde_json`.

**Spec:** [`../../prd.md`](../../prd.md) · [`../architecture.md`](../architecture.md)

## Global Constraints

- **Primary language:** Rust (Edition 2024); target platform: Linux + Hyprland Wayland (`prd.md` header, §11).
- **Zero GTK in core/services:** `crates/dots-core` and `crates/dots-services` MUST NOT depend on `gtk4` or `gtk4-layer-shell` (`docs/architecture.md` §3).
- **Visual rules (`prd.md` §2):** Deep AMOLED `#000000` border-welded fluid surface, off-white `#F2F2F5` typography; avoid neon, gradients, glassmorphism, random decorative dots, thick controls, and generic AI copy.
- **Hidden on idle & zero polling (`prd.md` §3, §12):** All regions remain hidden (`set_visible(false)` / unmapped) and tick callbacks stop (`ControlFlow::Break`) when settled — `0.0%` idle CPU on Intel HD 520 + 8 GB RAM baseline.
- **Motion & accessibility (`prd.md` §12, §13):** Support `AnimationMode::{Full, Reduced, Off}`, keyboard-only operation (`↑`, `↓`, `Enter`, `Ctrl+D`, `Esc`), and AT-SPI accessible roles/labels on every interactive widget.

## Review Focus

1. **Stale `$XDG_RUNTIME_DIR/dots/shell.sock` after `SIGKILL` crash:** Binding the control socket when a dead socket file exists must probe it, unlink if `ECONNREFUSED`, and bind cleanly; if a live `dots-shell` responds to `Ping`, the second daemon exits cleanly rather than panicking (tested in Task 3).
2. **Malformed `config.toml` or mid-write crash on `state` file:** Invalid config text falls back to `DotsConfig::default()` without panicking, and `FinderState::save_to` writes atomically via sibling `.tmp` + `fs::rename` so favourites/recents cannot be truncated (tested in Task 1).
3. **Rapid re-toggle mid-close & `AnimationMode::{Reduced, Off}`:** Calling `start_open()` while `Closing` reverses smoothly from current spring position/velocity without snapping to `(0, 0)`, while `AnimationMode::Off` reaches settled open/closed state in 1 tick with `0.0` wave amplitude (tested in Task 2).
4. **Running under headless CI or without Wayland layer-shell support:** `FluidLayerSurface` checks `gtk4_layer_shell::is_supported()` at runtime and falls back to an undecorated `ApplicationWindow` rather than aborting (handled & smoke-tested in Task 4).
5. **Accidental pointer corner brush & outside-click dismissal on `zwlr-layer-shell-v1`:** `EdgeTrigger` requires pointer dwell for `dwell_ms` (`140 ms` default) and cancels immediately on pointer leave; opening an interactive panel maps a transparent `Layer::Top` `BackdropCatcher` beneath `Layer::Overlay` for reliable click-outside dismissal, and dwell-opened panels auto-retract on pointer-leave unless upgraded to pinned by typing (tested in Tasks 4 & 5).

---

### File Structure Map

- **Modify:** `Cargo.toml` — Workspace manifest (`crates/*`) with shared workspace dependencies; retires root `[package]` in Task 6 once `dots-shell` & `dotsctl` replace `src/`.
- **Create:** `crates/dots-core/Cargo.toml`, `crates/dots-core/src/lib.rs`
  - `crates/dots-core/src/config.rs` — `DotsConfig` (`AnimationMode`, `HighContrast`, `ui_scale`, `edge_dwell_ms`), TOML parser with graceful fallback.
  - `crates/dots-core/src/state.rs` — `FinderState` (`favourites`, `recent`), migrated from `src/state.rs` with atomic temp-file save.
  - `crates/dots-core/src/fluid.rs` — Pure-Rust 4-edge `AnchorOrigin`, `Spring`, `FluidContour` math & polygon point generator (`ContourPoint`), `AnimationMode` handling (no Cairo/GTK dependency).
  - `crates/dots-core/src/ipc.rs` — `RegionId`, `IpcRequest`, `IpcResponse` line-delimited JSON codec.
- **Create:** `crates/dots-services/Cargo.toml`, `crates/dots-services/src/lib.rs`
  - `crates/dots-services/src/desktop.rs` — Migrated & preserved from `src/desktop.rs` (`AppRecord`, `load_applications`, `load_applications_from`, `search_apps`).
  - `crates/dots-services/src/ipc_bus.rs` — Tokio Unix domain socket server (`IpcServer` with stale-socket recovery) & client (`send_request`).
- **Create:** `crates/dots-ui/Cargo.toml`, `crates/dots-ui/src/lib.rs`
  - `crates/dots-ui/src/tokens.css` — Shared AMOLED/high-contrast CSS tokens.
  - `crates/dots-ui/src/fluid_surface.rs` — GTK 4 `DrawingArea` rendering `dots_core::fluid::FluidContour` + `gtk4-layer-shell` anchor/fallback helper (`configure_region_window`).
  - `crates/dots-ui/src/edge_trigger.rs` — Pure dwell timer state machine + 2 px transparent `gtk4-layer-shell` edge activation strip.
- **Create:** `crates/app-finder/Cargo.toml`, `crates/app-finder/src/lib.rs`, `crates/app-finder/src/style.css` — `AppFinderController` reusable bottom-left layer-shell component with AT-SPI roles/labels + optional standalone dev binary (`crates/app-finder/src/main.rs`).
- **Create:** `crates/shell/Cargo.toml`, `crates/shell/src/main.rs` (`dots-shell` binary), `crates/shell/src/bin/dotsctl.rs` (`dotsctl` CLI binary).
- **Modify:** `config/hyprland-application-finder.lua`, `README.md`, `scripts/verify-phase1.sh` — Updated Hyprland `exec-once = dots-shell` + `dotsctl toggle app-finder` bind (no hardcoded pixel window rule needed!).

---

### Task 1: Workspace Bootstrap & `dots-core` (Config, Atomic State, IPC Codec)

**Files:**
- Modify: `Cargo.toml`
- Create: `crates/dots-core/Cargo.toml`
- Create: `crates/dots-core/src/lib.rs`
- Create: `crates/dots-core/src/config.rs`
- Create: `crates/dots-core/src/state.rs`
- Create: `crates/dots-core/src/ipc.rs`

**Interfaces:**
- Consumes: none (foundation crate; zero GTK dependency).
- Produces:
  - `dots_core::config::{AnimationMode, DotsConfig}` with `DotsConfig::parse_or_default(toml_str: &str) -> (DotsConfig, Option<String>)` and `DotsConfig::load() -> DotsConfig`
  - `dots_core::state::FinderState` (`load()`, `load_from(&Path)`, `save()`, `save_to(&Path)`, `is_favourite(&str) -> bool`, `toggle_favourite(&str) -> bool`, `record_launch(&str)`)
  - `dots_core::ipc::{RegionId, IpcRequest, IpcResponse, encode_line, decode_line}`

- [ ] **Step 1: Add `[workspace]` section to `Cargo.toml` and scaffold `crates/dots-core` with failing unit tests**

Add `[workspace]` (`members = ["crates/dots-core"]`, `[workspace.dependencies]` for `serde = { version = "1", features = ["derive"] }`, `serde_json = "1"`, `toml = "0.8"`) to `Cargo.toml`. Create `crates/dots-core/src/{lib.rs,config.rs,state.rs,ipc.rs}` with tests:

```rust
// crates/dots-core/src/config.rs
#[test]
fn malformed_toml_falls_back_to_defaults_with_warning() {
    let (cfg, warn) = DotsConfig::parse_or_default("animation_mode = [broken");
    assert_eq!(cfg.animation_mode, AnimationMode::Full);
    assert_eq!(cfg.edge_dwell_ms, 140);
    assert!(!cfg.high_contrast);
    assert!(warn.is_some());
}

// crates/dots-core/src/state.rs
#[test]
fn atomic_save_leaves_no_tmp_file_and_preserves_round_trip() {
    let dir = std::env::temp_dir().join("dots-core-atomic-state-test");
    let path = dir.join("finder-state");
    let mut state = FinderState::default();
    state.toggle_favourite("kitty.desktop");
    state.record_launch("firefox.desktop");
    state.save_to(&path).unwrap();
    assert!(!dir.join("finder-state.tmp").exists());
    assert_eq!(FinderState::load_from(&path), state);
    let _ = std::fs::remove_dir_all(dir);
}

// crates/dots-core/src/ipc.rs
#[test]
fn ipc_request_and_response_round_trip_single_json_line() {
    let line = encode_line(&IpcRequest::ToggleRegion(RegionId::AppFinder)).unwrap();
    assert!(line.ends_with('\n'));
    let req: IpcRequest = decode_line(&line).unwrap();
    assert_eq!(req, IpcRequest::ToggleRegion(RegionId::AppFinder));
}
```

- [ ] **Step 2: Run `cargo test -p dots-core` to verify failure**

Run: `cargo test -p dots-core`
Expected: FAIL (unimplemented structs/functions).

- [ ] **Step 3: Implement `config.rs`, `state.rs` (migrating all 3 existing tests from `src/state.rs` + atomic `.tmp` + `fs::rename`), and `ipc.rs`**

`RegionId` variants: `AppFinder`, `DynamicIsland`, `Dock`, `SystemControls`, `Overview`.  
`IpcRequest` variants: `Ping`, `Status`, `ToggleRegion(RegionId)`, `OpenRegion(RegionId)`, `CloseRegion(RegionId)`, `CloseAll`, `ReloadConfig`.  
`IpcResponse` variants: `Pong`, `Ok`, `Status { visible_regions: Vec<RegionId> }`, `Error { message: String }`.

- [ ] **Step 4: Run tests to verify `dots-core` passes**

Run: `cargo test -p dots-core`
Expected: PASS (6 tests passed, 0 warnings).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock crates/dots-core
git commit -m "feat(core): bootstrap workspace with config, atomic state, and IPC codec"
```

---

### Task 2: Pure-Rust 4-Edge `FluidContour` Physics Engine in `dots-core`

**Files:**
- Create: `crates/dots-core/src/fluid.rs`
- Modify: `crates/dots-core/src/lib.rs`

**Interfaces:**
- Consumes: `dots_core::config::AnimationMode`
- Produces:
  - `dots_core::fluid::{AnchorOrigin, ContourMode, ContourPoint, FluidSpec, FluidContour}`
  - `AnchorOrigin`: `BottomLeft | BottomCenter | BottomRight | TopCenter`
  - `FluidContour::new(spec: FluidSpec) -> Self`
  - `FluidContour::start_open(&mut self, anim: AnimationMode)`
  - `FluidContour::start_close(&mut self, anim: AnimationMode)`
  - `FluidContour::tick(&mut self, frame_time_us: i64, anim: AnimationMode) -> bool`
  - `FluidContour::content_opacity(&self) -> f64`
  - `FluidContour::sample_polygon(&self, view_w: f64, view_h: f64) -> Vec<ContourPoint>`

- [ ] **Step 1: Write failing unit tests for 4-edge anchors, mid-close reversal, and `AnimationMode::{Reduced, Off}`**

```rust
#[test]
fn off_mode_snaps_open_and_closed_without_extra_ticks() {
    let mut c = FluidContour::new(FluidSpec::bottom_left(372.0, 504.0, 24.0));
    c.start_open(AnimationMode::Off);
    assert!(!c.tick(16_667, AnimationMode::Off));
    assert_eq!(c.mode(), ContourMode::IdleOpen);
    assert!((c.content_opacity() - 1.0).abs() < 1e-9);

    c.start_close(AnimationMode::Off);
    assert!(!c.tick(33_334, AnimationMode::Off));
    assert_eq!(c.mode(), ContourMode::IdleHidden);
    assert_eq!(c.content_opacity(), 0.0);
}

#[test]
fn reopening_mid_close_preserves_nonzero_dimensions_and_reverses() {
    let mut c = FluidContour::new(FluidSpec::bottom_left(372.0, 504.0, 24.0));
    c.start_open(AnimationMode::Off);
    c.start_close(AnimationMode::Full);
    assert!(c.tick(1_000_000, AnimationMode::Full));
    assert!(c.tick(1_050_000, AnimationMode::Full));
    let (w_mid, h_mid) = c.current_size();
    assert!(w_mid > 50.0 && w_mid < 372.0);

    c.start_open(AnimationMode::Full);
    c.tick(1_066_667, AnimationMode::Full);
    let (w_after, h_after) = c.current_size();
    assert!(w_after > 10.0 && h_after > 10.0);
}

#[test]
fn all_four_anchors_weld_cleanly_to_their_screen_edges() {
    for (origin, expected_edge_y) in [
        (AnchorOrigin::BottomLeft, 540.0),
        (AnchorOrigin::BottomCenter, 540.0),
        (AnchorOrigin::BottomRight, 540.0),
        (AnchorOrigin::TopCenter, 0.0),
    ] {
        let mut c = FluidContour::new(FluidSpec { origin, target_w: 280.0, target_h: 120.0, corner_radius: 24.0 });
        c.start_open(AnimationMode::Off);
        let pts = c.sample_polygon(400.0, 540.0);
        assert!(pts.len() > 16);
        assert!((pts[0].y - expected_edge_y).abs() < 1e-6);
    }
}
```

- [ ] **Step 2: Run `cargo test -p dots-core fluid` to verify failure**

Run: `cargo test -p dots-core fluid`
Expected: FAIL.

- [ ] **Step 3: Implement `FluidContour` in `crates/dots-core/src/fluid.rs`**

Extract the spring & continuous arc-length traveling-wave physics from `src/fluid.rs`, parameterizing polygon generation across `BottomLeft` (free top + right edges, 1 rounded corner), `BottomRight` (free top + left edges, 1 rounded corner), `BottomCenter` (free left + top + right edges, 2 rounded top corners), and `TopCenter` (free left + bottom + right edges, 2 rounded bottom corners). In `AnimationMode::Reduced`, set `wave_amp = 0.0` and animate linear/critically-damped opacity over `140 ms` at full target bounds.

- [ ] **Step 4: Run tests to verify `FluidContour` passes**

Run: `cargo test -p dots-core`
Expected: PASS (all `dots-core` tests including `bounded_radius` pass).

- [ ] **Step 5: Commit**

```bash
git add crates/dots-core
git commit -m "feat(core): add 4-edge FluidContour physics engine with Reduced/Off motion modes"
```

---

### Task 3: `dots-services` Crate — XDG Desktop Discovery & Resilient Unix IPC Bus

**Files:**
- Modify: `Cargo.toml`
- Create: `crates/dots-services/Cargo.toml`
- Create: `crates/dots-services/src/lib.rs`
- Create: `crates/dots-services/src/desktop.rs`
- Create: `crates/dots-services/src/ipc_bus.rs`

**Interfaces:**
- Consumes: `dots_core::ipc::{IpcRequest, IpcResponse}`
- Produces:
  - `dots_services::desktop::{AppRecord, load_applications, load_applications_from, search_apps}`
  - `dots_services::ipc_bus::{BindOutcome, IpcServer, send_request, default_socket_path}`
  - `BindOutcome`: `Bound(IpcServer) | AlreadyRunning`
  - `IpcServer::bind_or_detect_running(path: &Path) -> io::Result<BindOutcome>`
  - `send_request(path: &Path, req: &IpcRequest) -> io::Result<IpcResponse>`

- [ ] **Step 1: Scaffold `crates/dots-services` (depends on `dots-core` and `tokio`) and write failing IPC stale-socket & round-trip tests**

```rust
// crates/dots-services/src/ipc_bus.rs
#[tokio::test]
async fn recovers_stale_socket_and_detects_live_instance() {
    let dir = std::env::temp_dir().join(format!("dots-ipc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("shell.sock");

    // Create a dead stale Unix socket file by binding and immediately dropping a std listener.
    {
        let _dead = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    }
    assert!(sock.exists());

    // First server should unlink stale socket and bind cleanly.
    let BindOutcome::Bound(server) = IpcServer::bind_or_detect_running(&sock).await.unwrap() else {
        panic!("expected stale socket recovery");
    };
    let handle = tokio::spawn(server.serve(|req| async move {
        match req {
            IpcRequest::Ping => IpcResponse::Pong,
            _ => IpcResponse::Ok,
        }
    }));

    // Second bind attempt against live server must report AlreadyRunning.
    let second = IpcServer::bind_or_detect_running(&sock).await.unwrap();
    assert!(matches!(second, BindOutcome::AlreadyRunning));

    // Client round-trip completes with Pong.
    let resp = send_request(&sock, &IpcRequest::Ping).await.unwrap();
    assert_eq!(resp, IpcResponse::Pong);

    handle.abort();
    let _ = std::fs::remove_dir_all(dir);
}
```

- [ ] **Step 2: Run `cargo test -p dots-services` to verify failure**

Run: `cargo test -p dots-services`
Expected: FAIL.

- [ ] **Step 3: Migrate `src/desktop.rs` (with its 4 unit tests) into `crates/dots-services/src/desktop.rs` and implement `ipc_bus.rs`**

In `bind_or_detect_running(path)`: create parent dir (`0o700`); if `path.exists()`, attempt `send_request(path, &IpcRequest::Ping)` with a `150 ms` timeout — if `Ok(IpcResponse::Pong)`, return `Ok(BindOutcome::AlreadyRunning)`; otherwise `fs::remove_file(path)` and bind `tokio::net::UnixListener`.

- [ ] **Step 4: Run tests across workspace**

Run: `cargo test -p dots-core -p dots-services`
Expected: PASS (all desktop + IPC + core tests pass with zero GTK dependency).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock crates/dots-services
git commit -m "feat(services): add XDG desktop discovery and Unix IPC bus with stale-socket recovery"
```

---

### Task 4: `dots-ui` Crate — `FluidLayerSurface`, Layer-Shell Fallback & Dwell `EdgeTrigger`

**Files:**
- Modify: `Cargo.toml`
- Create: `crates/dots-ui/Cargo.toml`
- Create: `crates/dots-ui/src/lib.rs`
- Create: `crates/dots-ui/src/tokens.css`
- Create: `crates/dots-ui/src/fluid_surface.rs`
- Create: `crates/dots-ui/src/edge_trigger.rs`

**Interfaces:**
- Consumes: `dots_core::config::{AnimationMode, DotsConfig}`, `dots_core::fluid::{AnchorOrigin, FluidContour, FluidSpec}`
- Produces:
  - `dots_ui::tokens::install_base_css(high_contrast: bool)`
  - `dots_ui::fluid_surface::{FluidWidget, BackdropCatcher, OpenTriggerSource, configure_layer_window, set_target_monitor, LayerKeyboardPolicy}`
  - `dots_ui::edge_trigger::{DwellGate, spawn_edge_triggers_all_monitors}`

- [ ] **Step 1: Verify `gtk4-layer-shell` system library & write failing `DwellGate` unit tests**

Check `pkg-config --exists gtk4-layer-shell` (if missing on host, prompt user once to install `sudo pacman -S gtk4-layer-shell` or gate behind Cargo feature `layer-shell` enabled by default when present — check before building). Write pure-Rust `DwellGate` tests in `crates/dots-ui/src/edge_trigger.rs`:

```rust
#[test]
fn pointer_leave_cancels_pending_dwell_generation() {
    let mut gate = DwellGate::new(140);
    let token = gate.on_enter();
    assert!(!gate.should_fire(token - 1));
    assert!(gate.should_fire(token));
    gate.on_leave();
    assert!(!gate.should_fire(token));
}
```

- [ ] **Step 2: Run `cargo test -p dots-ui` to verify failure**

Run: `cargo test -p dots-ui`
Expected: FAIL.

- [ ] **Step 3: Implement `FluidWidget`, `configure_layer_window`, `DwellGate` & `spawn_edge_trigger`**

- `FluidWidget` wraps `gtk::DrawingArea` + `Rc<RefCell<FluidContour>>`, drawing `sample_polygon` in `#000000`, syncing bound content widget opacity per frame, and updating the window's Cairo input region on open/settle so transparent headroom outside `(target_w, target_h)` passes pointer clicks through.
- `configure_layer_window(window, origin, keyboard_policy, namespace)`: if `gtk4_layer_shell::is_supported()`, calls `window.init_layer_shell()`, sets `Layer::Overlay`, `exclusive_zone(0)`, anchors matching `AnchorOrigin` (`Bottom + Left` for `BottomLeft`, etc.), and sets `KeyboardMode`; otherwise sets `window.set_decorated(false)` fallback. `set_target_monitor(window, monitor)` re-targets the unmapped single-instance panel to whichever monitor triggered it.
- `BackdropCatcher`: single reusable transparent fullscreen `Layer::Top` (`KeyboardMode::None`) surface mapped on the active monitor immediately below `Layer::Overlay` panels so clicking anywhere outside an open panel reliably invokes `on_dismiss`.
- `spawn_edge_triggers_all_monitors(app, origin, width, height, dwell_ms, on_activate)`: attaches a 2 px transparent `Layer::Top` `KeyboardMode::None` strip on every monitor in `gdk::Display::monitors()` (watching `items-changed` for monitor hotplug) using `EventControllerMotion` + `DwellGate`.

- [ ] **Step 4: Run `cargo test -p dots-ui` and `cargo check -p dots-ui`**

Run: `cargo test -p dots-ui`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock crates/dots-ui
git commit -m "feat(ui): add layer-shell FluidWidget, graceful fallback, and dwell EdgeTrigger"
```

---

### Task 5: `crates/app-finder` Component Crate with AT-SPI Accessibility

**Files:**
- Modify: `Cargo.toml`
- Create: `crates/app-finder/Cargo.toml`
- Create: `crates/app-finder/src/lib.rs`
- Create: `crates/app-finder/src/style.css`
- Create: `crates/app-finder/src/main.rs`

**Interfaces:**
- Consumes: `dots_core::{config::DotsConfig, fluid::{AnchorOrigin, FluidSpec}, state::FinderState}`, `dots_services::desktop::{AppRecord, load_applications, search_apps}`, `dots_ui::fluid_surface::{FluidWidget, LayerKeyboardPolicy, configure_layer_window}`
- Produces:
  - `dots_app_finder::AppFinderSurface` with methods `mount(app: &gtk::Application, config: Rc<RefCell<DotsConfig>>, backdrop: BackdropCatcher) -> Self`, `open(&self, source: OpenTriggerSource, monitor: Option<&gtk::gdk::Monitor>)`, `close(&self)`, `toggle(&self, monitor: Option<&gtk::gdk::Monitor>)`, `is_open(&self) -> bool`, `reload_config(&self, cfg: &DotsConfig)`

- [ ] **Step 1: Write unit tests for `AppFinderSurface` view-model section builder (Favourites / Recent / All / Search deduplication)**

```rust
#[test]
fn empty_query_groups_favourites_then_unpinned_recents_then_all() {
    // Verifies pinned apps appear under Favourites, are excluded from Recent, and remain in All.
    let sections = build_display_sections(&sample_apps(), &sample_state(), "");
    assert_eq!(sections[0].title, Some("Favourites"));
    assert_eq!(sections[1].title, Some("Recent"));
    assert!(!sections[1].items.iter().any(|i| i.is_fav));
    assert_eq!(sections[2].title, Some("All"));
}
```

- [ ] **Step 2: Run `cargo test -p dots-app-finder` to verify failure**

Run: `cargo test -p dots-app-finder`
Expected: FAIL.

- [ ] **Step 3: Implement `AppFinderSurface` in `crates/app-finder/src/lib.rs` and standalone dev runner in `src/main.rs`**

Port UI from `src/ui.rs` + `src/style.css` onto `FluidWidget` + `configure_layer_window(..., AnchorOrigin::BottomLeft, LayerKeyboardPolicy::ExclusiveWhenOpen, "dots-app-finder")`. Add AT-SPI properties (`update_property(&[gtk::accessible::Property::Label(...)])`) to the search entry, list box, and pin/unpin star buttons. Wire `BackdropCatcher` for click-outside dismissal, and when opened with `OpenTriggerSource::EdgeDwell`, auto-retract `350 ms` after pointer leave unless the user types into Search (which pins the session open).

- [ ] **Step 4: Run `cargo test -p dots-app-finder`**

Run: `cargo test -p dots-app-finder`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock crates/app-finder
git commit -m "feat(app-finder): extract layer-shell AppFinderSurface crate with AT-SPI labels"
```

---

### Task 6: `dots-shell` Resident Daemon, `dotsctl` Fast CLI & Hyprland Integration Cleanup

**Files:**
- Modify: `Cargo.toml` (remove legacy root `[package]` and `src/`, making root a pure workspace)
- Delete: `src/main.rs`, `src/ui.rs`, `src/fluid.rs`, `src/desktop.rs`, `src/state.rs`, `src/style.css`
- Create: `crates/shell/Cargo.toml`
- Create: `crates/shell/src/main.rs` (`dots-shell` binary, plus backward-compat `dots` alias/subcommand)
- Create: `crates/shell/src/bin/dotsctl.rs` (`dotsctl` CLI binary)
- Modify: `config/hyprland-application-finder.lua`
- Modify: `README.md`

**Interfaces:**
- Consumes: `dots_core::{config::DotsConfig, ipc::{IpcRequest, IpcResponse, RegionId}}`, `dots_services::ipc_bus::{BindOutcome, IpcServer, default_socket_path, send_request}`, `dots_ui::{edge_trigger::spawn_edge_triggers_all_monitors, fluid_surface::{BackdropCatcher, OpenTriggerSource}, tokens::install_base_css}`, `dots_app_finder::AppFinderSurface`
- Produces:
  - Installed binaries: `dots-shell` and `dotsctl` (`dotsctl toggle app-finder`, `dotsctl open app-finder`, `dotsctl close-all`, `dotsctl status`, `dotsctl ping`, `dotsctl reload`)

- [ ] **Step 1: Write CLI argument parser & IPC integration test in `crates/shell`**

```rust
#[test]
fn parses_dotsctl_subcommands() {
    assert_eq!(
        parse_cli_args(&["toggle", "app-finder"]).unwrap(),
        IpcRequest::ToggleRegion(RegionId::AppFinder)
    );
    assert_eq!(parse_cli_args(&["ping"]).unwrap(), IpcRequest::Ping);
    assert_eq!(parse_cli_args(&["close-all"]).unwrap(), IpcRequest::CloseAll);
}
```

- [ ] **Step 2: Run `cargo test -p dots-shell` to verify failure**

Run: `cargo test -p dots-shell`
Expected: FAIL.

- [ ] **Step 3: Implement `dots-shell` and `dotsctl`, remove legacy root `src/`, and update `config/hyprland-application-finder.lua` + `README.md`**

- `dots-shell`: starts a background single-threaded Tokio runtime running `IpcServer::bind_or_detect_running` and forwards incoming `IpcRequest`s over `glib::MainContext::default().spawn_local` / `async_channel` to the GTK 4 main thread, where `AppFinderSurface` and the bottom-left `spawn_edge_trigger` (`140×2 px`, `140 ms` dwell) live.
- `dotsctl`: pure Tokio/std Unix socket client (zero GTK link!) — if `dots-shell` is not running when `dotsctl toggle ...` is invoked, auto-spawns `dots-shell` detached, waits up to `800 ms` for `Ping -> Pong`, and delivers the toggle request so keybinds work even without `exec-once`!
- Update `config/hyprland-application-finder.lua` to use `dotsctl toggle app-finder` and `exec-once` `dots-shell` (removing obsolete floating pixel coordinates).

- [ ] **Step 4: Run full workspace verification**

Run: `WAYLAND_DISPLAY="" cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings && cargo build --workspace --release`
Expected: PASS (all unit & async IPC tests pass headlessly; clippy reports 0 warnings; `target/release/dots-shell` and `target/release/dotsctl` build cleanly).

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat(shell): ship dots-shell layer-shell host and dotsctl sub-millisecond IPC CLI"
```
