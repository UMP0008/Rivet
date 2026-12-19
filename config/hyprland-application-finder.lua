-- Add the rule to your Hyprland window rules module (or custom/windowrules.lua)
-- and the bind to your keybinds module (or custom/keybinds.lua).

hl.window_rule({
    name  = "dots-application-finder",
    match = { class = "^(dev\\.dots\\.ApplicationFinder)$" },

    float       = true,
    size        = {400, 540},
    move        = {0, "monitor_h-window_h"},
    border_size = 0,
    rounding    = 0,
    no_shadow   = true,
    no_anim     = true,
    no_blur     = true,
})

hl.bind("SUPER + SHIFT + A", hl.dsp.exec_cmd("dots"), {
    description = "Dots · Open the application finder",
})
