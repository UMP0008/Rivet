-- Add the autostart line to your Hyprland autostart module and the bind to
-- your keybinds module (e.g. ~/.config/hypr/custom/keybinds.lua).
--
-- When built with `--features layer-shell` (requires `gtk4-layer-shell`),
-- Rivet anchors itself natively to the bottom-left screen border via
-- `zwlr-layer-shell-v1` and needs no floating window rule at all.
-- If running without `layer-shell`, keep the fallback window rule below.

hl.window_rule({
    name  = "rivet-application-finder",
    match = { class = "^(dev\\.rivet\\.(Shell|ApplicationFinder))$" },

    float       = true,
    size        = {400, 540},
    move        = {0, "monitor_h-window_h"},
    border_size = 0,
    rounding    = 0,
    no_shadow   = true,
    no_anim     = true,
    no_blur     = true,
})

hl.bind("SUPER + SHIFT + A", hl.dsp.exec_cmd("rivetctl toggle app-finder"), {
    description = "Rivet · Toggle the application finder",
})
