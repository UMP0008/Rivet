# Contributing to Rivet

Rivet is a custom Rust desktop shell for Hyprland Wayland guided by:

> **Appear with purpose. Disappear with grace.**

## Development Setup

Requirements:
- Rust toolchain (Edition 2024)
- GTK 4, `gtk4-layer-shell`, `libpam`, and `pango`/`cairo` development headers
- Hyprland Wayland session for live UI testing

## Verification Gates

Every pull request must pass with zero warnings:

```sh
WAYLAND_DISPLAY="" cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release --workspace
```

## Design Principles

- **Pure AMOLED `#000000`** bezel-welded surfaces — no neon borders, no decorative bloat.
- **Zero idle CPU** — animation tick callbacks stop the exact frame springs settle.
- **Native Wayland & D-Bus** — prefer `ext-session-lock-v1`, `zwlr-layer-shell-v1`, Hyprland sockets, and `zbus` over shell polling.
