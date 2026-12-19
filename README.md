# Dots

Dots is an early Linux desktop shell prototype built in Rust. The first milestone is the **Application Finder**, one of the four hidden-on-idle desktop regions described in [`prd.md`](prd.md).

## Run

Requirements: Rust (via rustup), GTK 4 development libraries, and a Hyprland Wayland session.

```sh
cargo install --path .
dots
```

The Finder is a compact, undecorated panel for the bottom-left desktop corner. It reads installed `.desktop` application entries from the user's XDG data directory and system application directories, respecting XDG override precedence.

- Type to search by name, generic name, keywords, or description.
- Use `↑` / `↓` to navigate (section headers are skipped automatically).
- Press `Enter` or click an application to launch it.
- Press `Ctrl+D` or click the star button to add or remove favourites.
- Press `Esc` to close the panel.

Favourites and recently launched applications are persisted to `$XDG_STATE_HOME/dots/finder-state` (falling back to `~/.local/state/dots/finder-state`).

To place it at the bottom-left and open it with `Super+Shift+A`, copy the `hl.window_rule` block from [`config/hyprland-application-finder.lua`](config/hyprland-application-finder.lua) into your window rules module and the `hl.bind` block into your keybinds module.

## Current milestone

- Modular Rust layout (`src/desktop.rs`, `src/state.rs`, `src/ui.rs`, `src/style.css`, `src/main.rs`) using GTK 4 with zero extra crate dependencies.
- Installed application discovery from `.desktop` files with icon, generic name, comment, keyword parsing, and XDG override deduplication.
- **Favourites**, **Recent**, and **All applications** sections with persistent state.
- Ranked search, keyboard navigation with auto-scroll, mouse interaction, and deep charcoal PRD-aligned styling.
- Unit tests for `.desktop` parsing, override precedence, search ranking, and state persistence (`cargo test`).

## Next steps

Following [`prd.md`](prd.md) Section 15 (incremental development): test and refine the Application Finder on real hardware, then move to the next component (Dynamic Island, Bottom-centre Dock, System Controls, Workspace Overview, or Lock Screen).
