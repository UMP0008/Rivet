<p align="center">
  <img src="assets/rivet-logo.png" alt="Rivet" width="84" />
</p>

<h1 align="center">Rivet</h1>

Rivet is a custom Linux desktop shell built in Rust for Hyprland, guided by one rule:

> **Appear with purpose. Disappear with grace.**

See [`prd.md`](prd.md) for the product specification, [`docs/architecture.md`](docs/architecture.md) for the system architecture, and [`docs/plans/2026-12-19-rivet-master-roadmap.md`](docs/plans/2026-12-19-rivet-master-roadmap.md) for the 8-phase build roadmap.

## Workspace layout

- `crates/rivet-core` — Pure-Rust configuration, atomic state persistence, IPC codec, and 4-edge `FluidContour` spring/wave physics (zero GTK dependency).
- `crates/rivet-services` — Headless async services: XDG `.desktop` discovery & ranked search, resilient Unix-socket IPC bus (zero GTK dependency).
- `crates/rivet-ui` — Shared GTK 4 fluid surface widget, `gtk4-layer-shell` anchoring (optional `layer-shell` feature with graceful fallback), click-outside `BackdropCatcher`, and dwell `EdgeTrigger`.
- `crates/app-finder` — Bottom-left Application Finder (`AppFinderSurface`) with Favourites, Recent, All, ranked search, and AT-SPI accessibility labels.
- `crates/shell` — Resident `rivet-shell` daemon and sub-millisecond `rivetctl` IPC CLI.

## Build & Run

Requirements: Rust (Edition 2024), GTK 4 development libraries, and a Hyprland Wayland session. For native `zwlr-layer-shell-v1` edge anchoring and pointer hot-zones, install `gtk4-layer-shell` (`sudo pacman -S gtk4-layer-shell` on Arch) and build with `--features layer-shell`.

```sh
cargo install --path crates/shell
# Or with native layer-shell anchoring:
cargo install --path crates/shell --features layer-shell
```

Run the resident shell or trigger the Application Finder directly (`rivetctl` auto-starts `rivet-shell` if not yet running):

```sh
rivetctl toggle app-finder
rivetctl status
rivetctl close-all
rivetctl reload
```

Bind `Super+Shift+A` in Hyprland using [`config/hyprland-application-finder.lua`](config/hyprland-application-finder.lua).

## Tests

All core, service, and view-model tests run headlessly with no Wayland display:

```sh
WAYLAND_DISPLAY="" cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```
