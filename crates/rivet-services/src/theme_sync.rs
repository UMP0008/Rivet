//! System-Wide AMOLED Theme Sync engine for Rivet.
//!
//! Synchronizes Rivet's pure-AMOLED (`#000000`) tonal palette and live accent color
//! (wallpaper-extracted or custom) across GTK3, GTK4/libadwaita, Qt5/Qt6/KDE, Kitty,
//! Foot, btop, and Hyprland using atomic writes and non-blocking live reloads.

use rivet_core::config::{AnimationMode, GlassMaterialPreset, ThemeConfig, parse_hex_rgb};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Accent-tinted neutral palette and Liquid Glass material settings derived from Rivet config.
#[derive(Clone, Debug, PartialEq)]
pub struct RivetPalette {
    pub bg_void: String,
    pub bg_rail: String,
    pub bg_surface: String,
    pub bg_elevated: String,
    pub bg_void_rgb: [u8; 3],
    pub bg_rail_rgb: [u8; 3],
    pub bg_surface_rgb: [u8; 3],
    pub fg_primary: String,
    pub fg_muted: String,
    pub accent: String,
    pub accent_hover: String,
    pub accent_soft: String,
    pub accent_fg: String,
    pub accent_rgb: [u8; 3],
    pub opacity: f64,
    pub glass_preset: GlassMaterialPreset,
    pub glass_refraction: f64,
    pub glass_specular: f64,
    pub animated: bool,
}

/// Summary of which system targets were updated during a sync pass.
#[derive(Clone, Debug, Default)]
pub struct ThemeSyncReport {
    pub synced_targets: Vec<&'static str>,
    pub errors: Vec<String>,
}

impl RivetPalette {
    /// Builds a neutral-obsidian palette with Liquid Glass material settings from either
    /// the wallpaper's extracted RGB or the user's custom accent hex.
    pub fn resolve(theme_cfg: &ThemeConfig, wallpaper_rgb: Option<[u8; 3]>) -> Self {
        let rgb = if theme_cfg.use_wallpaper_accent {
            if let Some([r, g, b]) = wallpaper_rgb {
                calibrate_wallpaper_accent(r, g, b)
            } else {
                hex_to_u8(&theme_cfg.accent_color, [217, 119, 69])
            }
        } else {
            hex_to_u8(&theme_cfg.accent_color, [217, 119, 69])
        };
        let mut pal = Self::from_rgb_with_opacity(rgb, theme_cfg.system_opacity);
        pal.glass_preset = theme_cfg.glass_preset;
        pal.glass_refraction = theme_cfg.glass_refraction.clamp(0.0, 1.6);
        pal.glass_specular = theme_cfg.glass_specular.clamp(0.2, 1.6);
        pal
    }

    pub fn from_rgb(rgb: [u8; 3]) -> Self {
        Self::from_rgb_with_opacity(rgb, 0.86)
    }

    pub fn from_rgb_with_opacity([r, g, b]: [u8; 3], opacity: f64) -> Self {
        let opacity = opacity.clamp(0.60, 0.98);
        let accent = fmt_hex(r, g, b);
        let hover = lift_rgb([r, g, b], 0.14);
        // Calm, deep neutral obsidian bases with very restrained accent warmth (2.5%-4.5%)
        // so red/warm accents never tint windows muddy brown.
        let bg_void_rgb = blend_rgb([r, g, b], [15, 16, 21], 0.025);
        let bg_rail_rgb = blend_rgb([r, g, b], [20, 22, 28], 0.032);
        let bg_surface_rgb = blend_rgb([r, g, b], [26, 28, 36], 0.038);
        let bg_elev_rgb = blend_rgb([r, g, b], [36, 39, 49], 0.045);
        let soft = blend_rgb([r, g, b], bg_surface_rgb, 0.24);
        // WCAG relative luminance check for readable foreground on accent
        let lum =
            0.2126 * (r as f64 / 255.0) + 0.7152 * (g as f64 / 255.0) + 0.0722 * (b as f64 / 255.0);
        let accent_fg = if lum > 0.52 { "#050507" } else { "#ffffff" };

        Self {
            bg_void: fmt_hex(bg_void_rgb[0], bg_void_rgb[1], bg_void_rgb[2]),
            bg_rail: fmt_hex(bg_rail_rgb[0], bg_rail_rgb[1], bg_rail_rgb[2]),
            bg_surface: fmt_hex(bg_surface_rgb[0], bg_surface_rgb[1], bg_surface_rgb[2]),
            bg_elevated: fmt_hex(bg_elev_rgb[0], bg_elev_rgb[1], bg_elev_rgb[2]),
            bg_void_rgb,
            bg_rail_rgb,
            bg_surface_rgb,
            fg_primary: "#f5f6fa".to_string(),
            fg_muted: "#a4a8b8".to_string(),
            accent,
            accent_hover: fmt_hex(hover[0], hover[1], hover[2]),
            accent_soft: fmt_hex(soft[0], soft[1], soft[2]),
            accent_fg: accent_fg.to_string(),
            accent_rgb: [r, g, b],
            opacity,
            glass_preset: GlassMaterialPreset::Clear,
            glass_refraction: 1.0,
            glass_specular: 1.0,
            animated: true,
        }
    }

    /// Computes grounded window, clear glass sidebar, and crystal-clear right-click menu opacities
    /// so Hyprland's GPU `acrylicfinish.frag` curved-lens refraction shines clearly through.
    fn surface_opacities(&self) -> (f64, f64, f64, f64) {
        let op = self.opacity.clamp(0.60, 0.98);
        let (window_op, sidebar_op, menu_op) = match self.glass_preset {
            GlassMaterialPreset::Clear => {
                let w = (op - 0.32).clamp(0.46, 0.64);
                (w, (w - 0.20).clamp(0.26, 0.48), 0.24)
            }
            GlassMaterialPreset::Balanced => {
                let w = (op - 0.20).clamp(0.58, 0.78);
                (w, (w - 0.18).clamp(0.38, 0.62), 0.36)
            }
            GlassMaterialPreset::Frosted => {
                let w = (op - 0.08).clamp(0.72, 0.88);
                (w, (w - 0.12).clamp(0.56, 0.78), 0.50)
            }
        };
        let dialog_op = (window_op - 0.08).clamp(0.44, 0.82);
        (window_op, sidebar_op, dialog_op, menu_op)
    }
}

/// Synchronizes all enabled system targets under `$HOME/.config` atomically.
pub fn sync_system_themes(
    theme_cfg: &ThemeConfig,
    wallpaper_rgb: Option<[u8; 3]>,
) -> ThemeSyncReport {
    sync_system_themes_with_motion(theme_cfg, wallpaper_rgb, AnimationMode::Full)
}

/// Synchronizes all enabled system targets respecting the active `AnimationMode`.
pub fn sync_system_themes_with_motion(
    theme_cfg: &ThemeConfig,
    wallpaper_rgb: Option<[u8; 3]>,
    animation_mode: AnimationMode,
) -> ThemeSyncReport {
    let mut report = ThemeSyncReport::default();
    if !theme_cfg.system_theme_sync {
        return report;
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        report.errors.push("HOME is not set".to_string());
        return report;
    };
    let config_dir = home.join(".config");
    let mut pal = RivetPalette::resolve(theme_cfg, wallpaper_rgb);
    pal.animated = animation_mode != AnimationMode::Off;

    if theme_cfg.sync_gtk {
        match apply_gtk(&config_dir, &pal, &theme_cfg.font_family) {
            Ok(()) => report.synced_targets.push("GTK3 & GTK4"),
            Err(e) => report.errors.push(format!("GTK: {e}")),
        }
    }
    if theme_cfg.sync_qt {
        match apply_qt_and_kde(&config_dir, &pal, &theme_cfg.font_family) {
            Ok(()) => report.synced_targets.push("Qt5/Qt6 & KDE"),
            Err(e) => report.errors.push(format!("Qt/KDE: {e}")),
        }
    }
    if theme_cfg.sync_terminals {
        match apply_terminals(&config_dir, &pal) {
            Ok(()) => report.synced_targets.push("Kitty & Foot"),
            Err(e) => report.errors.push(format!("Terminals: {e}")),
        }
    }
    if theme_cfg.sync_btop {
        match apply_btop(&config_dir, &pal) {
            Ok(()) => report.synced_targets.push("btop"),
            Err(e) => report.errors.push(format!("btop: {e}")),
        }
    }
    if theme_cfg.sync_hyprland {
        match apply_hyprland_colors(&config_dir, &pal) {
            Ok(()) => report.synced_targets.push("Hyprland"),
            Err(e) => report.errors.push(format!("Hyprland: {e}")),
        }
    }

    report
}

/// Runs `sync_system_themes` asynchronously on a detached worker thread so GTK/UI
/// threads never wait on filesystem or reload commands.
pub fn sync_system_themes_async(theme_cfg: ThemeConfig, wallpaper_rgb: Option<[u8; 3]>) {
    sync_system_themes_with_motion_async(theme_cfg, wallpaper_rgb, AnimationMode::Full);
}

/// Runs `sync_system_themes_with_motion` asynchronously on a detached worker thread.
pub fn sync_system_themes_with_motion_async(
    theme_cfg: ThemeConfig,
    wallpaper_rgb: Option<[u8; 3]>,
    animation_mode: AnimationMode,
) {
    std::thread::spawn(move || {
        let _ = sync_system_themes_with_motion(&theme_cfg, wallpaper_rgb, animation_mode);
    });
}

fn apply_gtk(config_dir: &Path, pal: &RivetPalette, font_family: &str) -> Result<(), String> {
    let css4 = render_gtk4_css(pal);
    let css3 = render_gtk3_css(pal);
    let font = if font_family.trim().is_empty() {
        "Inter"
    } else {
        font_family.trim()
    };
    let settings_ini = format!(
        "[Settings]\n\
         gtk-application-prefer-dark-theme=1\n\
         gtk-theme-name=adw-gtk3-dark\n\
         gtk-font-name={font} 10\n"
    );

    let dir3 = config_dir.join("gtk-3.0");
    atomic_write(&dir3.join("gtk.css"), &css3)?;
    atomic_write(&dir3.join("settings.ini"), &settings_ini)?;

    let dir4 = config_dir.join("gtk-4.0");
    atomic_write(&dir4.join("gtk.css"), &css4)?;
    atomic_write(&dir4.join("settings.ini"), &settings_ini)?;

    // Best-effort gsettings sync for portals & libadwaita apps
    let _ = Command::new("gsettings")
        .args([
            "set",
            "org.gnome.desktop.interface",
            "color-scheme",
            "prefer-dark",
        ])
        .status();
    let _ = Command::new("gsettings")
        .args([
            "set",
            "org.gnome.desktop.interface",
            "gtk-theme",
            "adw-gtk3-dark",
        ])
        .status();
    Ok(())
}

pub fn render_gtk_css(pal: &RivetPalette) -> String {
    render_gtk4_css(pal)
}

/// Generates GTK4 / libadwaita WWDC25 Clear 3D Liquid Glass CSS.
///
/// Design invariants:
/// - Main window & view canvases stay grounded (not completely see-through).
/// - Zero `window, .background` rule so `rivet-shell` layer-shell overlays remain transparent.
/// - Zero resting boxes/borders on headerbar icons, window controls, or flat buttons.
/// - Right-click context menus, selections, switches, sliders, and active segments use
///   clear 3D Liquid Glass with directional Fresnel rims and smooth spring motion.
pub fn render_gtk4_css(pal: &RivetPalette) -> String {
    let [vr, vg, vb] = pal.bg_void_rgb;
    let [rr, rg, rb] = pal.bg_rail_rgb;
    let [sr, sg, sb] = pal.bg_surface_rgb;
    let [ar, ag, ab] = pal.accent_rgb;
    let (window_op, sidebar_op, dialog_op, menu_op) = pal.surface_opacities();
    let spec = pal.glass_specular.clamp(0.2, 1.6);

    let rim_border = (0.24 * spec).min(0.48);
    let rim_top = (0.68 * spec).min(0.92);
    let rim_left = (0.34 * spec).min(0.60);
    let rim_counter = (0.26 * spec).min(0.48);
    let dome_a = (0.32 * spec).min(0.52);
    let dome_mid = (0.10 * spec).min(0.20);
    let item_top = (0.68 * spec).min(0.90);
    let item_left = (0.34 * spec).min(0.58);
    let item_counter = (0.26 * spec).min(0.46);
    let item_dome = (0.36 * spec).min(0.56);
    let card_border = (0.14 * spec).min(0.30);
    let card_top = (0.28 * spec).min(0.52);

    let keyframes = if pal.animated {
        "@keyframes rivetGlassBloom {\n\
             from { opacity: 0.72; transform: scale(0.965); }\n\
             to   { opacity: 1.0;  transform: scale(1.0); }\n\
         }\n"
    } else {
        ""
    };
    let menu_anim = if pal.animated {
        "    animation: rivetGlassBloom 165ms cubic-bezier(0.22, 1.0, 0.36, 1.0);\n"
    } else {
        ""
    };
    let t_fast = if pal.animated {
        "    transition: background-color 155ms cubic-bezier(0.22, 1.0, 0.36, 1.0), box-shadow 155ms cubic-bezier(0.22, 1.0, 0.36, 1.0);\n"
    } else {
        ""
    };
    let t_knob = if pal.animated {
        "    transition: transform 170ms cubic-bezier(0.22, 1.0, 0.36, 1.0), box-shadow 170ms cubic-bezier(0.22, 1.0, 0.36, 1.0);\n"
    } else {
        ""
    };
    let t_switch = if pal.animated {
        "    transition: background-color 190ms cubic-bezier(0.22, 1.0, 0.36, 1.0), box-shadow 190ms cubic-bezier(0.22, 1.0, 0.36, 1.0);\n"
    } else {
        ""
    };

    format!(
        "/* Generated automatically by Rivet System-Wide Apple WWDC25 Clear 3D Liquid Glass */\n\
         @define-color accent_color {accent};\n\
         @define-color accent_bg_color {accent};\n\
         @define-color accent_fg_color {accent_fg};\n\
         @define-color window_bg_color rgba({vr}, {vg}, {vb}, {window_op:.2});\n\
         @define-color window_fg_color {fg_primary};\n\
         @define-color view_bg_color rgba({vr}, {vg}, {vb}, {window_op:.2});\n\
         @define-color view_fg_color {fg_primary};\n\
         @define-color headerbar_bg_color rgba({rr}, {rg}, {rb}, {sidebar_op:.2});\n\
         @define-color headerbar_fg_color {fg_primary};\n\
         @define-color headerbar_border_color transparent;\n\
         @define-color headerbar_backdrop_color rgba({vr}, {vg}, {vb}, {window_op:.2});\n\
         @define-color headerbar_shade_color transparent;\n\
         @define-color sidebar_bg_color rgba({rr}, {rg}, {rb}, {sidebar_op:.2});\n\
         @define-color sidebar_fg_color {fg_primary};\n\
         @define-color sidebar_backdrop_color rgba({vr}, {vg}, {vb}, {sidebar_op:.2});\n\
         @define-color sidebar_shade_color transparent;\n\
         @define-color card_bg_color rgba({sr}, {sg}, {sb}, 0.36);\n\
         @define-color card_fg_color {fg_primary};\n\
         @define-color card_shade_color transparent;\n\
         @define-color popover_bg_color rgba(16, 19, 26, {menu_op:.2});\n\
         @define-color popover_fg_color {fg_primary};\n\
         @define-color dialog_bg_color rgba({sr}, {sg}, {sb}, {dialog_op:.2});\n\
         @define-color dialog_fg_color {fg_primary};\n\
         @define-color shade_color rgba(0, 0, 0, 0.16);\n\n\
         {keyframes}\
         /* ── Real GPU Backdrop Refraction for CSD Windows (never bare `window`) ── */\n\
         window.csd {{\n\
             backdrop-filter: blur(4px) saturate(1.35);\n\
             box-shadow: inset 0 1.5px 1px 0 rgba(255, 255, 255, {card_top:.2}),\n\
                         inset 1.5px 0 1px 0 rgba(255, 255, 255, {card_border:.2}),\n\
                         inset -2px -3px 6px 0 rgba(0, 0, 0, 0.30),\n\
                         inset 0 -1px 0.5px 0 rgba(255, 255, 255, 0.14);\n\
         }}\n\
         /* ── Seamless Clutter-Free Window Chrome (zero resting icon boxes) ── */\n\
         headerbar {{\n\
             background-color: transparent;\n\
             border: none;\n\
             box-shadow: none;\n\
         }}\n\
         windowcontrols button {{\n\
             border: none;\n\
             box-shadow: none;\n\
             background: transparent;\n\
         }}\n\
         .navigation-sidebar, .sidebar-pane {{\n\
             backdrop-filter: blur(4px) saturate(1.45) brightness(1.04);\n\
             background-image: linear-gradient(155deg, rgba(255, 255, 255, 0.08) 0%, rgba(255, 255, 255, 0.0) 44%, rgba(0, 0, 0, 0.16) 100%);\n\
         }}\n\
         headerbar button, button.flat, menubutton > button {{\n\
             border-radius: 10px;\n\
         {t_fast}\
         }}\n\
         headerbar button:hover, headerbar button:checked,\n\
         button.flat:hover, button.flat:checked,\n\
         menubutton > button:hover, menubutton > button:checked {{\n\
             backdrop-filter: blur(6px) saturate(1.70) brightness(1.16);\n\
             background-color: rgba(255, 255, 255, 0.07);\n\
             background-image: radial-gradient(120% 90% at 16% 10%, rgba(255, 255, 255, {item_dome:.2}) 0%, rgba(255, 255, 255, 0.06) 42%, rgba(255, 255, 255, 0.0) 74%),\n\
                               linear-gradient(142deg, rgba(255, 255, 255, 0.14) 0%, rgba(255, 255, 255, 0.02) 42%, rgba(0, 0, 0, 0.14) 74%, rgba(0, 0, 0, 0.34) 94%, rgba(255, 255, 255, 0.14) 100%);\n\
             box-shadow: inset 0 1.5px 1px 0 rgba(255, 255, 255, {item_top:.2}),\n\
                         inset 1.5px 0 1px 0 rgba(255, 255, 255, {item_left:.2}),\n\
                         inset -2px -2.5px 5px 0 rgba(0, 0, 0, 0.34),\n\
                         inset 0 -1px 0.5px 0 rgba(255, 255, 255, {item_counter:.2}),\n\
                         0 4px 14px rgba(0, 0, 0, 0.22);\n\
         }}\n\n\
         /* ── Right-Click Context Menus & Popovers (Clear 3D Liquid Glass) ── */\n\
         popover.background {{\n\
             background-color: transparent;\n\
         }}\n\
         popover.background > arrow, popover > arrow {{\n\
             background: none;\n\
             border: none;\n\
             box-shadow: none;\n\
             min-width: 0;\n\
             min-height: 0;\n\
             margin: 0;\n\
             padding: 0;\n\
         }}\n\
         popover.background > contents, popover.menu > contents, popover > contents {{\n\
             backdrop-filter: blur(2px) saturate(1.50) brightness(1.06);\n\
             background-color: rgba(16, 19, 26, {menu_op:.2});\n\
             background-image: radial-gradient(125% 88% at 14% 7%, rgba(255, 255, 255, {dome_a:.2}) 0%, rgba(255, 255, 255, {dome_mid:.2}) 34%, rgba(255, 255, 255, 0.0) 68%),\n\
                               linear-gradient(138deg, rgba(255, 255, 255, 0.14) 0%, rgba(255, 255, 255, 0.0) 36%, rgba(0, 0, 0, 0.08) 66%, rgba(0, 0, 0, 0.34) 93%, rgba(255, 255, 255, 0.20) 100%);\n\
             border-radius: 18px;\n\
             border: 1px solid rgba(255, 255, 255, {rim_border:.2});\n\
             box-shadow: inset 0 1.5px 1px 0 rgba(255, 255, 255, {rim_top:.2}),\n\
                         inset 1.5px 0 1px 0 rgba(255, 255, 255, {rim_left:.2}),\n\
                         inset -2px -3px 6px 0 rgba(0, 0, 0, 0.36),\n\
                         inset 0 -1px 0.5px 0 rgba(255, 255, 255, {rim_counter:.2});\n\
             color: #ffffff;\n\
         {menu_anim}\
         }}\n\
         popover.menu modelbutton, popover modelbutton, popover.menu > contents button {{\n\
             border-radius: 11px;\n\
             color: #ffffff;\n\
             text-shadow: 0 1px 3px rgba(0, 0, 0, 0.78), 0 0 6px rgba(0, 0, 0, 0.35);\n\
         {t_fast}\
         }}\n\
         popover.menu modelbutton > accelerator, popover modelbutton > accelerator {{\n\
             color: rgba(244, 247, 255, 0.80);\n\
             text-shadow: 0 1px 3px rgba(0, 0, 0, 0.72), 0 0 5px rgba(0, 0, 0, 0.32);\n\
         }}\n\
         popover.menu modelbutton:hover, popover.menu modelbutton:selected, popover.menu modelbutton:focus,\n\
         popover modelbutton:hover, popover modelbutton:selected, popover modelbutton:focus,\n\
         popover.menu > contents button:hover, popover.menu > contents button:focus {{\n\
             backdrop-filter: blur(6px) saturate(1.70) brightness(1.16);\n\
             background-color: rgba(255, 255, 255, 0.07);\n\
             background-image: radial-gradient(120% 90% at 16% 10%, rgba(255, 255, 255, {item_dome:.2}) 0%, rgba(255, 255, 255, 0.06) 42%, rgba(255, 255, 255, 0.0) 74%),\n\
                               linear-gradient(142deg, rgba(255, 255, 255, 0.14) 0%, rgba(255, 255, 255, 0.02) 42%, rgba(0, 0, 0, 0.14) 74%, rgba(0, 0, 0, 0.34) 94%, rgba(255, 255, 255, 0.14) 100%);\n\
             color: #ffffff;\n\
             box-shadow: inset 0 1.5px 1px 0 rgba(255, 255, 255, {item_top:.2}),\n\
                         inset 1.5px 0 1px 0 rgba(255, 255, 255, {item_left:.2}),\n\
                         inset -2px -2.5px 5px 0 rgba(0, 0, 0, 0.34),\n\
                         inset 0 -1px 0.5px 0 rgba(255, 255, 255, {item_counter:.2}),\n\
                         0 4px 14px rgba(0, 0, 0, 0.22);\n\
         }}\n\
         popover separator {{\n\
             background-color: rgba(255, 255, 255, 0.12);\n\
             min-height: 1px;\n\
             margin: 4px 10px;\n\
         }}\n\n\
         /* ── 3D Liquid Glass Selections (zero layout shift) ── */\n\
         gridview > child, listview > row, columnview > listview > row,\n\
         .navigation-sidebar > row, listbox > row, flowbox > flowboxchild {{\n\
             border-radius: 12px;\n\
         {t_fast}\
         }}\n\
         gridview > child:hover:not(:selected), listview > row:hover:not(:selected),\n\
         columnview > listview > row:hover:not(:selected), .navigation-sidebar > row:hover:not(:selected),\n\
         listbox > row:hover:not(:selected), flowbox > flowboxchild:hover:not(:selected) {{\n\
             background-color: rgba(255, 255, 255, 0.05);\n\
             box-shadow: inset 0 1px 0 0 rgba(255, 255, 255, 0.18), inset -1px -1px 3px 0 rgba(0, 0, 0, 0.16);\n\
         }}\n\
         gridview > child:selected, listview > row:selected,\n\
         columnview > listview > row:selected, .navigation-sidebar > row:selected,\n\
         listbox > row:selected, flowbox > flowboxchild:selected {{\n\
             backdrop-filter: blur(6px) saturate(1.70) brightness(1.16);\n\
             background-color: rgba(255, 255, 255, 0.07);\n\
             background-image: radial-gradient(120% 90% at 16% 10%, rgba(255, 255, 255, {item_dome:.2}) 0%, rgba(255, 255, 255, 0.06) 42%, rgba(255, 255, 255, 0.0) 74%),\n\
                               linear-gradient(142deg, rgba(255, 255, 255, 0.14) 0%, rgba(255, 255, 255, 0.02) 42%, rgba(0, 0, 0, 0.14) 74%, rgba(0, 0, 0, 0.34) 94%, rgba(255, 255, 255, 0.14) 100%);\n\
             color: #ffffff;\n\
             box-shadow: inset 0 1.5px 1px 0 rgba(255, 255, 255, {item_top:.2}),\n\
                         inset 1.5px 0 1px 0 rgba(255, 255, 255, {item_left:.2}),\n\
                         inset -2px -2.5px 5px 0 rgba(0, 0, 0, 0.34),\n\
                         inset 0 -1px 0.5px 0 rgba(255, 255, 255, {item_counter:.2}),\n\
                         0 4px 14px rgba(0, 0, 0, 0.22);\n\
         }}\n\
         selection, entry > text > selection, textview text selection, label > selection {{\n\
             background-color: rgba({ar}, {ag}, {ab}, 0.34);\n\
             color: #ffffff;\n\
         }}\n\n\
         /* ── 3D Liquid Glass Controls: Switches, Sliders, Tabs, Pills ── */\n\
         switch {{\n\
             background-color: rgba(255, 255, 255, 0.08);\n\
             border: 1px solid rgba(255, 255, 255, 0.16);\n\
             border-radius: 999px;\n\
             box-shadow: inset 0 1.5px 3.5px 0 rgba(0, 0, 0, 0.32), inset 0 -0.5px 0 0 rgba(255, 255, 255, 0.16);\n\
         {t_switch}\
         }}\n\
         switch:checked {{\n\
             background-color: rgba({ar}, {ag}, {ab}, 0.62);\n\
             background-image: linear-gradient(180deg, rgba(255, 255, 255, 0.22) 0%, rgba(255, 255, 255, 0.0) 55%, rgba(0, 0, 0, 0.18) 100%);\n\
             border-color: rgba(255, 255, 255, 0.30);\n\
             box-shadow: inset 0 1px 0.5px 0 rgba(255, 255, 255, 0.42), inset 0 -1px 2px 0 rgba(0, 0, 0, 0.24);\n\
         }}\n\
         switch > slider {{\n\
             backdrop-filter: blur(4px) brightness(1.22);\n\
             background-color: rgba(255, 255, 255, 0.28);\n\
             background-image: radial-gradient(95% 85% at 28% 22%, rgba(255, 255, 255, 0.90) 0%, rgba(255, 255, 255, 0.34) 48%, rgba(20, 24, 34, 0.26) 86%, rgba(255, 255, 255, 0.28) 100%);\n\
             border: 1px solid rgba(255, 255, 255, 0.72);\n\
             border-radius: 999px;\n\
             box-shadow: inset 0 1.5px 1px 0 rgba(255, 255, 255, 0.92), inset -1.5px -2px 3.5px 0 rgba(0, 0, 0, 0.30), inset 0 -1px 0 0 rgba(255, 255, 255, 0.32), 0 2px 6px rgba(0, 0, 0, 0.28);\n\
         {t_knob}\
         }}\n\
         switch:active > slider {{\n\
             transform: scale(1.06);\n\
         }}\n\
         scale > trough {{\n\
             background-color: rgba(255, 255, 255, 0.10);\n\
             border: none;\n\
             border-radius: 999px;\n\
             box-shadow: inset 0 1px 2px 0 rgba(0, 0, 0, 0.30);\n\
         }}\n\
         scale > trough > highlight {{\n\
             background-color: rgba({ar}, {ag}, {ab}, 0.82);\n\
             background-image: linear-gradient(180deg, rgba(255, 255, 255, 0.22) 0%, rgba(255, 255, 255, 0.0) 100%);\n\
             border-radius: 999px;\n\
         }}\n\
         scale > trough > slider {{\n\
             backdrop-filter: blur(4px) brightness(1.22);\n\
             background-color: rgba(255, 255, 255, 0.28);\n\
             background-image: radial-gradient(95% 85% at 28% 22%, rgba(255, 255, 255, 0.92) 0%, rgba(255, 255, 255, 0.34) 48%, rgba(20, 24, 34, 0.26) 86%, rgba(255, 255, 255, 0.28) 100%);\n\
             border: 1px solid rgba(255, 255, 255, 0.72);\n\
             border-radius: 999px;\n\
             box-shadow: inset 0 1.5px 1px 0 rgba(255, 255, 255, 0.92), inset -1.5px -2px 3.5px 0 rgba(0, 0, 0, 0.30), inset 0 -1px 0 0 rgba(255, 255, 255, 0.32), 0 2px 6px rgba(0, 0, 0, 0.28);\n\
         {t_knob}\
         }}\n\
         scale > trough > slider:hover, scale > trough > slider:active {{\n\
             transform: scale(1.08);\n\
         }}\n\
         checkbutton > check:checked, checkbutton > radio:checked {{\n\
             background-color: rgba({ar}, {ag}, {ab}, 0.82);\n\
             background-image: linear-gradient(160deg, rgba(255, 255, 255, 0.30) 0%, rgba(255, 255, 255, 0.0) 60%, rgba(0, 0, 0, 0.16) 100%);\n\
             border-color: rgba(255, 255, 255, 0.38);\n\
             box-shadow: inset 0 1px 0.5px 0 rgba(255, 255, 255, 0.52);\n\
         }}\n\
         viewswitcher button:checked, tabbar tab:selected,\n\
         notebook > header > tabs > tab:checked, .linked > button:checked {{\n\
             backdrop-filter: blur(6px) saturate(1.70) brightness(1.16);\n\
             background-color: rgba(255, 255, 255, 0.07);\n\
             background-image: radial-gradient(120% 90% at 16% 10%, rgba(255, 255, 255, {item_dome:.2}) 0%, rgba(255, 255, 255, 0.06) 42%, rgba(255, 255, 255, 0.0) 74%),\n\
                               linear-gradient(142deg, rgba(255, 255, 255, 0.14) 0%, rgba(255, 255, 255, 0.02) 42%, rgba(0, 0, 0, 0.14) 74%, rgba(0, 0, 0, 0.34) 94%, rgba(255, 255, 255, 0.14) 100%);\n\
             box-shadow: inset 0 1.5px 1px 0 rgba(255, 255, 255, {item_top:.2}),\n\
                         inset 1.5px 0 1px 0 rgba(255, 255, 255, {item_left:.2}),\n\
                         inset -2px -2.5px 5px 0 rgba(0, 0, 0, 0.34),\n\
                         inset 0 -1px 0.5px 0 rgba(255, 255, 255, {item_counter:.2}),\n\
                         0 4px 14px rgba(0, 0, 0, 0.22);\n\
         }}\n\
         button.suggested-action, button.pill {{\n\
             background-image: linear-gradient(160deg, rgba(255, 255, 255, 0.22) 0%, rgba(255, 255, 255, 0.02) 48%, rgba(0, 0, 0, 0.16) 100%);\n\
             box-shadow: inset 0 1px 0.5px 0 rgba(255, 255, 255, 0.42), inset -1px -1.5px 2.5px 0 rgba(0, 0, 0, 0.20);\n\
         }}\n\
         dropdown > button {{\n\
             background-color: rgba(255, 255, 255, 0.07);\n\
             background-image: linear-gradient(160deg, rgba(255, 255, 255, 0.12) 0%, rgba(255, 255, 255, 0.01) 52%, rgba(0, 0, 0, 0.18) 100%);\n\
             border: 1px solid rgba(255, 255, 255, {card_border:.2});\n\
             box-shadow: inset 0 1px 0.5px 0 rgba(255, 255, 255, {card_top:.2}), inset -1.5px -1.5px 3px 0 rgba(0, 0, 0, 0.24);\n\
         {t_fast}\
         }}\n\
         entry:focus-within, searchentry:focus-within {{\n\
             box-shadow: inset 0 1px 0.5px 0 rgba(255, 255, 255, 0.34), inset 0 0 0 1px rgba({ar}, {ag}, {ab}, 0.58);\n\
         }}\n\
         .card, .boxed-list {{\n\
             background-color: rgba(255, 255, 255, 0.045);\n\
             background-image: linear-gradient(158deg, rgba(255, 255, 255, 0.09) 0%, rgba(255, 255, 255, 0.01) 46%, rgba(0, 0, 0, 0.12) 100%);\n\
             border: 1px solid rgba(255, 255, 255, {card_border:.2});\n\
             box-shadow: inset 0 1px 0.5px 0 rgba(255, 255, 255, {card_top:.2}), inset -1px -1.5px 3px 0 rgba(0, 0, 0, 0.18), inset 0 -1px 0 0 rgba(255, 255, 255, 0.08);\n\
         }}\n\
         tooltip.background, toast {{\n\
             backdrop-filter: blur(2px) saturate(1.50) brightness(1.06);\n\
             background-color: rgba(16, 19, 26, {menu_op:.2});\n\
             background-image: radial-gradient(125% 88% at 14% 7%, rgba(255, 255, 255, {dome_a:.2}) 0%, rgba(255, 255, 255, {dome_mid:.2}) 34%, rgba(255, 255, 255, 0.0) 68%),\n\
                               linear-gradient(138deg, rgba(255, 255, 255, 0.14) 0%, rgba(255, 255, 255, 0.0) 36%, rgba(0, 0, 0, 0.08) 66%, rgba(0, 0, 0, 0.34) 93%, rgba(255, 255, 255, 0.20) 100%);\n\
             border-radius: 14px;\n\
             border: 1px solid rgba(255, 255, 255, {rim_border:.2});\n\
             box-shadow: inset 0 1.5px 1px 0 rgba(255, 255, 255, {rim_top:.2}), inset 1.5px 0 1px 0 rgba(255, 255, 255, {rim_left:.2}), inset -2px -3px 6px 0 rgba(0, 0, 0, 0.36), inset 0 -1px 0.5px 0 rgba(255, 255, 255, {rim_counter:.2});\n\
             color: #ffffff;\n\
         }}\n\
         scrollbar slider {{\n\
             background-color: rgba(255, 255, 255, 0.22);\n\
             background-image: linear-gradient(90deg, rgba(255, 255, 255, 0.24) 0%, rgba(255, 255, 255, 0.06) 60%, rgba(0, 0, 0, 0.14) 100%);\n\
             border-radius: 999px;\n\
             border: none;\n\
             box-shadow: inset 0 0 0 1px rgba(255, 255, 255, 0.16);\n\
         }}\n\
         scrollbar slider:hover {{\n\
             background-color: rgba(255, 255, 255, 0.34);\n\
         }}\n",
        accent = pal.accent,
        accent_fg = pal.accent_fg,
        fg_primary = pal.fg_primary,
    )
}

/// Generates GTK3-compatible WWDC25 Clear 3D Liquid Glass CSS (no GTK4-only selectors or `transform`).
pub fn render_gtk3_css(pal: &RivetPalette) -> String {
    let [vr, vg, vb] = pal.bg_void_rgb;
    let [rr, rg, rb] = pal.bg_rail_rgb;
    let [sr, sg, sb] = pal.bg_surface_rgb;
    let [ar, ag, ab] = pal.accent_rgb;
    let (window_op, sidebar_op, dialog_op, menu_op) = pal.surface_opacities();
    let spec = pal.glass_specular.clamp(0.2, 1.6);

    let rim_border = (0.18 * spec).min(0.42);
    let rim_top = (0.50 * spec).min(0.82);
    let rim_left = (0.24 * spec).min(0.50);
    let rim_counter = (0.16 * spec).min(0.36);
    let dome_a = (0.22 * spec).min(0.42);
    let item_top = (0.50 * spec).min(0.80);
    let item_dome = (0.24 * spec).min(0.44);

    let t_fast = if pal.animated {
        "    transition: background-color 155ms cubic-bezier(0.22, 1.0, 0.36, 1.0), box-shadow 155ms cubic-bezier(0.22, 1.0, 0.36, 1.0);\n"
    } else {
        ""
    };

    format!(
        "/* Generated automatically by Rivet System-Wide Apple WWDC25 Clear 3D Liquid Glass (GTK3) */\n\
         @define-color accent_color {accent};\n\
         @define-color accent_bg_color {accent};\n\
         @define-color accent_fg_color {accent_fg};\n\
         @define-color theme_bg_color rgba({vr}, {vg}, {vb}, {window_op:.2});\n\
         @define-color theme_fg_color {fg_primary};\n\
         @define-color theme_base_color rgba({vr}, {vg}, {vb}, {window_op:.2});\n\
         @define-color theme_text_color {fg_primary};\n\
         @define-color theme_selected_bg_color rgba({ar}, {ag}, {ab}, 0.34);\n\
         @define-color theme_selected_fg_color #ffffff;\n\
         @define-color window_bg_color rgba({vr}, {vg}, {vb}, {window_op:.2});\n\
         @define-color window_fg_color {fg_primary};\n\
         @define-color view_bg_color rgba({vr}, {vg}, {vb}, {window_op:.2});\n\
         @define-color view_fg_color {fg_primary};\n\
         @define-color headerbar_bg_color rgba({rr}, {rg}, {rb}, {sidebar_op:.2});\n\
         @define-color sidebar_bg_color rgba({rr}, {rg}, {rb}, {sidebar_op:.2});\n\
         @define-color popover_bg_color rgba(20, 22, 29, {menu_op:.2});\n\
         @define-color dialog_bg_color rgba({sr}, {sg}, {sb}, {dialog_op:.2});\n\n\
         headerbar {{\n\
             background-color: transparent;\n\
             border: none;\n\
             box-shadow: none;\n\
         }}\n\
         menu, .menu, .csd.popup, popover.background > contents, popover > contents {{\n\
             background-color: rgba(20, 22, 29, {menu_op:.2});\n\
             background-image: linear-gradient(142deg, rgba(255, 255, 255, {dome_a:.2}) 0%, rgba(255, 255, 255, 0.04) 36%, rgba(8, 10, 14, 0.10) 70%, rgba(0, 0, 0, 0.24) 94%, rgba(255, 255, 255, 0.07) 100%);\n\
             border-radius: 16px;\n\
             border: 1px solid rgba(255, 255, 255, {rim_border:.2});\n\
             box-shadow: inset 0 1px 0 0 rgba(255, 255, 255, {rim_top:.2}),\n\
                         inset 1px 0 0 0 rgba(255, 255, 255, {rim_left:.2}),\n\
                         inset -1px -2px 4px 0 rgba(0, 0, 0, 0.28),\n\
                         inset 0 -1px 0 0 rgba(255, 255, 255, {rim_counter:.2}),\n\
                         0 10px 24px rgba(0, 0, 0, 0.20);\n\
             color: #f7f8fc;\n\
         }}\n\
         menuitem, modelbutton {{\n\
             border-radius: 10px;\n\
             color: #f7f8fc;\n\
         {t_fast}\
         }}\n\
         menuitem:hover, menuitem:selected, modelbutton:hover, modelbutton:selected {{\n\
             background-color: rgba(255, 255, 255, 0.14);\n\
             background-image: linear-gradient(142deg, rgba(255, 255, 255, {item_dome:.2}) 0%, rgba(255, 255, 255, 0.04) 42%, rgba(0, 0, 0, 0.14) 74%, rgba(0, 0, 0, 0.26) 94%, rgba(255, 255, 255, 0.10) 100%);\n\
             color: #ffffff;\n\
             box-shadow: inset 0 1px 0 0 rgba(255, 255, 255, {item_top:.2}), inset -1px -1px 2px 0 rgba(0, 0, 0, 0.22);\n\
         }}\n\
         row:selected, treeview.view:selected, iconview:selected {{\n\
             background-color: rgba(255, 255, 255, 0.10);\n\
             background-image: linear-gradient(142deg, rgba(255, 255, 255, {item_dome:.2}) 0%, rgba(255, 255, 255, 0.04) 42%, rgba(0, 0, 0, 0.14) 74%, rgba(0, 0, 0, 0.26) 94%, rgba(255, 255, 255, 0.10) 100%);\n\
             color: #ffffff;\n\
             box-shadow: inset 0 1px 0 0 rgba(255, 255, 255, {item_top:.2}), inset -1px -1px 3px 0 rgba(0, 0, 0, 0.24);\n\
         }}\n\
         switch {{\n\
             background-color: rgba(255, 255, 255, 0.08);\n\
             border: 1px solid rgba(255, 255, 255, 0.14);\n\
             border-radius: 999px;\n\
         }}\n\
         switch:checked {{\n\
             background-color: rgba({ar}, {ag}, {ab}, 0.62);\n\
             border-color: rgba(255, 255, 255, 0.26);\n\
         }}\n\
         switch slider, scale slider {{\n\
             background-image: linear-gradient(145deg, rgba(255, 255, 255, 0.94) 0%, rgba(212, 220, 238, 0.78) 65%, rgba(162, 170, 192, 0.68) 100%);\n\
             border: 1px solid rgba(255, 255, 255, 0.52);\n\
             border-radius: 999px;\n\
             box-shadow: inset 0 1px 0 0 rgba(255, 255, 255, 0.85), 0 1px 4px rgba(0, 0, 0, 0.26);\n\
         }}\n\
         notebook > header > tabs > tab:checked {{\n\
             background-color: rgba(255, 255, 255, 0.12);\n\
             box-shadow: inset 0 1px 0 0 rgba(255, 255, 255, {item_top:.2});\n\
         }}\n\
         tooltip.background, tooltip {{\n\
             background-color: rgba(20, 22, 29, {menu_op:.2});\n\
             border-radius: 12px;\n\
             border: 1px solid rgba(255, 255, 255, {rim_border:.2});\n\
             box-shadow: inset 0 1px 0 0 rgba(255, 255, 255, {rim_top:.2});\n\
             color: #f7f8fc;\n\
         }}\n\
         scrollbar slider {{\n\
             background-color: rgba(255, 255, 255, 0.22);\n\
             border-radius: 999px;\n\
         }}\n",
        accent = pal.accent,
        accent_fg = pal.accent_fg,
        fg_primary = pal.fg_primary,
    )
}

fn apply_qt_and_kde(
    config_dir: &Path,
    pal: &RivetPalette,
    font_family: &str,
) -> Result<(), String> {
    let qt_scheme = render_qt_color_scheme(pal);
    let qt_qss = render_qt_qss(pal);
    let font = if font_family.trim().is_empty() {
        "Inter"
    } else {
        font_family.trim()
    };

    for qt_dir_name in ["qt5ct", "qt6ct"] {
        let base = config_dir.join(qt_dir_name);
        let scheme_path = base.join("colors").join("rivet-amoled.conf");
        let qss_path = base.join("qss").join("rivet-liquid-glass.qss");
        atomic_write(&scheme_path, &qt_scheme)?;
        atomic_write(&qss_path, &qt_qss)?;
        let conf = format!(
            "# Generated automatically by Rivet System-Wide Theming\n\
             [Appearance]\n\
             style=Fusion\n\
             icon_theme=breeze\n\
             custom_palette=true\n\
             color_scheme_path={}\n\
             standard_dialogs=default\n\n\
             [Interface]\n\
             stylesheets={}\n\n\
             [Fonts]\n\
             general=\"{font},10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1\"\n",
            scheme_path.display(),
            qss_path.display(),
        );
        atomic_write(&base.join(format!("{qt_dir_name}.conf")), &conf)?;
    }

    let kde = render_kdeglobals(pal);
    atomic_write(&config_dir.join("kdeglobals"), &kde)?;
    Ok(())
}

pub fn render_qt_qss(pal: &RivetPalette) -> String {
    let [vr, vg, vb] = pal.bg_void_rgb;
    let (window_op, _sidebar_op, _dialog_op, menu_op) = pal.surface_opacities();
    let spec = pal.glass_specular.clamp(0.2, 1.6);
    let bg_a = (window_op * 255.0).round() as u8;
    let menu_a = (menu_op * 255.0).round() as u8;
    let menu_top_a = ((menu_op + 0.12).min(0.85) * 255.0).round() as u8;
    let menu_bot_a = ((menu_op + 0.08).min(0.85) * 255.0).round() as u8;
    let rim_a = ((0.18 * spec).min(0.42) * 255.0).round() as u8;
    let sel_top_a = ((0.22 * spec).min(0.42) * 255.0).round() as u8;
    format!(
        "/* Generated automatically by Rivet Apple WWDC25 Clear 3D Liquid Glass Theming */\n\
         QMainWindow, QDialog {{\n\
             background-color: rgba({vr}, {vg}, {vb}, {bg_a});\n\
             color: {fg};\n\
         }}\n\
         QMenu, QToolTip {{\n\
             background-color: qlineargradient(x1:0, y1:0, x2:1, y2:1, stop:0 rgba(255, 255, 255, 48), stop:0.35 rgba(22, 24, 31, {menu_top_a}), stop:0.82 rgba(12, 14, 19, {menu_a}), stop:1 rgba(6, 7, 11, {menu_bot_a}));\n\
             color: #f7f8fc;\n\
             border: 1px solid rgba(255, 255, 255, {rim_a});\n\
             border-radius: 14px;\n\
             padding: 5px;\n\
         }}\n\
         QMenu::item {{\n\
             border-radius: 9px;\n\
             padding: 6px 14px;\n\
         }}\n\
         QMenu::item:selected {{\n\
             background-color: qlineargradient(x1:0, y1:0, x2:1, y2:1, stop:0 rgba(255, 255, 255, {sel_top_a}), stop:0.45 rgba(255, 255, 255, 16), stop:0.82 rgba(0, 0, 0, 42), stop:1 rgba(255, 255, 255, 24));\n\
             color: #ffffff;\n\
             border: 1px solid rgba(255, 255, 255, {rim_a});\n\
             border-radius: 9px;\n\
         }}\n\
         QListView::item:hover, QTreeView::item:hover, QTableView::item:hover {{\n\
             background-color: rgba(255, 255, 255, 14);\n\
             border-radius: 8px;\n\
         }}\n\
         QListView::item:selected, QTreeView::item:selected, QTableView::item:selected {{\n\
             background-color: qlineargradient(x1:0, y1:0, x2:1, y2:1, stop:0 rgba(255, 255, 255, {sel_top_a}), stop:0.45 rgba(255, 255, 255, 14), stop:0.82 rgba(0, 0, 0, 42), stop:1 rgba(255, 255, 255, 22));\n\
             color: #ffffff;\n\
             border: 1px solid rgba(255, 255, 255, {rim_a});\n\
             border-radius: 9px;\n\
         }}\n\
         QTabBar::tab:selected {{\n\
             background-color: qlineargradient(x1:0, y1:0, x2:1, y2:1, stop:0 rgba(255, 255, 255, {sel_top_a}), stop:0.45 rgba(255, 255, 255, 14), stop:0.82 rgba(0, 0, 0, 40), stop:1 rgba(255, 255, 255, 22));\n\
             color: #ffffff;\n\
             border: 1px solid rgba(255, 255, 255, {rim_a});\n\
             border-radius: 9px;\n\
         }}\n\
         QFrame[frameShape=\"4\"], QFrame[frameShape=\"5\"] {{\n\
             color: rgba(255, 255, 255, 22);\n\
         }}\n\
         QLineEdit, QTextEdit, QPlainTextEdit, QSpinBox, QComboBox {{\n\
             background-color: rgba(255, 255, 255, 18);\n\
             color: {fg};\n\
             border: 1px solid rgba(255, 255, 255, 28);\n\
             border-radius: 10px;\n\
             padding: 6px 10px;\n\
         }}\n\
         QLineEdit:focus, QTextEdit:focus, QPlainTextEdit:focus, QComboBox:focus {{\n\
             border: 1px solid {accent};\n\
         }}\n\
         QPushButton {{\n\
             background-color: qlineargradient(x1:0, y1:0, x2:1, y2:1, stop:0 rgba(255, 255, 255, 34), stop:0.55 rgba(255, 255, 255, 16), stop:1 rgba(0, 0, 0, 28));\n\
             color: {fg};\n\
             border: 1px solid rgba(255, 255, 255, 38);\n\
             border-radius: 10px;\n\
             padding: 6px 14px;\n\
         }}\n\
         QPushButton:hover {{\n\
             background-color: qlineargradient(x1:0, y1:0, x2:1, y2:1, stop:0 rgba(255, 255, 255, 52), stop:0.55 rgba(255, 255, 255, 26), stop:1 rgba(0, 0, 0, 24));\n\
         }}\n\
         QPushButton:pressed {{\n\
             background-color: {accent};\n\
             color: {accent_fg};\n\
         }}\n\
         QSlider::groove:horizontal {{\n\
             background: rgba(255, 255, 255, 26);\n\
             height: 5px;\n\
             border-radius: 2px;\n\
         }}\n\
         QSlider::sub-page:horizontal {{\n\
             background: {accent};\n\
             border-radius: 2px;\n\
         }}\n\
         QSlider::handle:horizontal {{\n\
             background: qradialgradient(cx:0.32, cy:0.26, radius:0.85, stop:0 rgba(255, 255, 255, 250), stop:0.6 rgba(224, 232, 246, 210), stop:1 rgba(162, 170, 192, 185));\n\
             border: 1px solid rgba(255, 255, 255, 145);\n\
             width: 16px;\n\
             height: 16px;\n\
             margin: -6px 0;\n\
             border-radius: 8px;\n\
         }}\n\
         QToolButton {{\n\
             background-color: transparent;\n\
             border: none;\n\
             border-radius: 8px;\n\
             padding: 4px;\n\
         }}\n\
         QToolButton:hover {{\n\
             background-color: rgba(255, 255, 255, 24);\n\
         }}\n\
         QScrollBar:vertical {{\n\
             background: transparent;\n\
             width: 8px;\n\
             margin: 2px;\n\
         }}\n\
         QScrollBar::handle:vertical {{\n\
             background: rgba(255, 255, 255, 56);\n\
             border-radius: 4px;\n\
             min-height: 24px;\n\
         }}\n\
         QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical {{\n\
             height: 0px;\n\
         }}\n",
        fg = pal.fg_primary,
        accent = pal.accent,
        accent_fg = pal.accent_fg,
    )
}

pub fn render_qt_color_scheme(pal: &RivetPalette) -> String {
    let active = format!(
        "#ff{fg}, #ff{surf}, #ff{elev}, #ff{elev}, #ff{void}, #ff{rail}, #ff{fg}, #ff{fg}, \
         #ff{fg}, #ff{void}, #ff{void}, #ff{void}, #ff{acc}, #ff{acc_fg}, #ff{acc}, #ff{acc_h}, \
         #ff{rail}, #ff{fg}, #ff{surf}, #ff{fg}, #80{muted}",
        fg = strip_hash(&pal.fg_primary),
        surf = strip_hash(&pal.bg_surface),
        elev = strip_hash(&pal.bg_elevated),
        void = strip_hash(&pal.bg_void),
        rail = strip_hash(&pal.bg_rail),
        acc = strip_hash(&pal.accent),
        acc_fg = strip_hash(&pal.accent_fg),
        acc_h = strip_hash(&pal.accent_hover),
        muted = strip_hash(&pal.fg_muted),
    );
    let disabled = format!(
        "#ff{muted}, #ff{surf}, #ff{elev}, #ff{elev}, #ff{void}, #ff{rail}, #ff{muted}, #ff{muted}, \
         #ff{muted}, #ff{void}, #ff{void}, #ff{void}, #ff{elev}, #ff{muted}, #ff{acc}, #ff{acc_h}, \
         #ff{rail}, #ff{muted}, #ff{surf}, #ff{muted}, #80{muted}",
        surf = strip_hash(&pal.bg_surface),
        elev = strip_hash(&pal.bg_elevated),
        void = strip_hash(&pal.bg_void),
        rail = strip_hash(&pal.bg_rail),
        acc = strip_hash(&pal.accent),
        acc_h = strip_hash(&pal.accent_hover),
        muted = strip_hash(&pal.fg_muted),
    );
    format!(
        "[ColorScheme]\n\
         active_colors={active}\n\
         disabled_colors={disabled}\n\
         inactive_colors={active}\n"
    )
}

fn render_kdeglobals(pal: &RivetPalette) -> String {
    let [ar, ag, ab] = pal.accent_rgb;
    let [vr, vg, vb] = pal.bg_void_rgb;
    let [rr, rg, rb] = pal.bg_rail_rgb;
    let [sr, sg, sb] = pal.bg_surface_rgb;
    format!(
        "# Generated automatically by Rivet System-Wide Theming\n\
         [General]\n\
         ColorScheme=RivetGlass\n\
         AccentColor={ar},{ag},{ab}\n\n\
         [Colors:Window]\n\
         BackgroundNormal={vr},{vg},{vb}\n\
         BackgroundAlternate={rr},{rg},{rb}\n\
         ForegroundNormal=245,245,248\n\
         ForegroundInactive=162,164,178\n\
         DecorationFocus={ar},{ag},{ab}\n\
         DecorationHover={ar},{ag},{ab}\n\n\
         [Colors:View]\n\
         BackgroundNormal={vr},{vg},{vb}\n\
         BackgroundAlternate={sr},{sg},{sb}\n\
         ForegroundNormal=245,245,248\n\
         ForegroundInactive=162,164,178\n\
         DecorationFocus={ar},{ag},{ab}\n\
         DecorationHover={ar},{ag},{ab}\n\n\
         [Colors:Selection]\n\
         BackgroundNormal={ar},{ag},{ab}\n\
         ForegroundNormal=5,5,7\n\n\
         [Colors:Button]\n\
         BackgroundNormal={sr},{sg},{sb}\n\
         BackgroundAlternate={rr},{rg},{rb}\n\
         ForegroundNormal=245,245,248\n\
         DecorationFocus={ar},{ag},{ab}\n\
         DecorationHover={ar},{ag},{ab}\n"
    )
}

fn apply_terminals(config_dir: &Path, pal: &RivetPalette) -> Result<(), String> {
    // 1. Kitty (translucent glass + live accent)
    let kitty_dir = config_dir.join("kitty");
    let kitty_theme = format!(
        "# Generated automatically by Rivet System-Wide Theming\n\
         foreground              {fg}\n\
         background              {bg}\n\
         background_opacity      {op:.2}\n\
         dynamic_background_opacity yes\n\
         selection_foreground    {acc_fg}\n\
         selection_background    {acc}\n\
         cursor                  {acc}\n\
         cursor_text_color       {acc_fg}\n\
         url_color               {acc}\n\
         active_tab_foreground   {acc_fg}\n\
         active_tab_background   {acc}\n\
         inactive_tab_foreground {muted}\n\
         inactive_tab_background {rail}\n\
         tab_bar_background      {bg}\n\
         active_border_color     {acc}\n\
         inactive_border_color   {elev}\n\
         color0  #0a0a0f\n\
         color8  #3a3c4a\n\
         color1  #e06c75\n\
         color9  #f08089\n\
         color2  #6fa88d\n\
         color10 #84bfa3\n\
         color3  #d9a66b\n\
         color11 #ebbc83\n\
         color4  {acc}\n\
         color12 {acc_h}\n\
         color5  #9a89c9\n\
         color13 #b2a3de\n\
         color6  #6aaeb8\n\
         color14 #84c5cf\n\
         color7  #d4d6e0\n\
         color15 #f5f5f8\n",
        fg = pal.fg_primary,
        bg = pal.bg_void,
        op = pal.opacity,
        acc = pal.accent,
        acc_h = pal.accent_hover,
        acc_fg = pal.accent_fg,
        muted = pal.fg_muted,
        rail = pal.bg_rail,
        elev = pal.bg_elevated,
    );
    atomic_write(&kitty_dir.join("rivet-theme.conf"), &kitty_theme)?;

    let kitty_conf = kitty_dir.join("kitty.conf");
    let existing = fs::read_to_string(&kitty_conf).unwrap_or_default();
    if !existing.contains("include rivet-theme.conf") {
        let updated = if existing.is_empty() {
            "include rivet-theme.conf\n".to_string()
        } else {
            format!("{}\ninclude rivet-theme.conf\n", existing.trim_end())
        };
        atomic_write(&kitty_conf, &updated)?;
    }
    // Live-reload any open Kitty terminal instances
    let _ = Command::new("pkill")
        .args(["-USR1", "-x", "kitty"])
        .status();

    // 2. Foot (translucent glass + live accent)
    let foot_dir = config_dir.join("foot");
    let foot_theme = format!(
        "# Generated automatically by Rivet System-Wide Theming\n\
         [colors]\n\
         alpha={op:.2}\n\
         background={bg}\n\
         foreground={fg}\n\
         selection-foreground={acc_fg}\n\
         selection-background={acc}\n\
         regular0=0a0a0f\n\
         regular1=e06c75\n\
         regular2=6fa88d\n\
         regular3=d9a66b\n\
         regular4={acc}\n\
         regular5=9a89c9\n\
         regular6=6aaeb8\n\
         regular7=d4d6e0\n\
         bright0=3a3c4a\n\
         bright1=f08089\n\
         bright2=84bfa3\n\
         bright3=ebbc83\n\
         bright4={acc_h}\n\
         bright5=b2a3de\n\
         bright6=84c5cf\n\
         bright7=f5f5f8\n",
        op = pal.opacity,
        bg = strip_hash(&pal.bg_void),
        fg = strip_hash(&pal.fg_primary),
        acc = strip_hash(&pal.accent),
        acc_h = strip_hash(&pal.accent_hover),
        acc_fg = strip_hash(&pal.accent_fg),
    );
    atomic_write(&foot_dir.join("rivet-theme.ini"), &foot_theme)?;

    Ok(())
}

fn apply_btop(config_dir: &Path, pal: &RivetPalette) -> Result<(), String> {
    // Empty main_bg lets terminal transparency shine through!
    let btop_theme = format!(
        "# Generated automatically by Rivet System-Wide Theming\n\
         theme[main_bg]=\"\"\n\
         theme[main_fg]=\"{fg}\"\n\
         theme[title]=\"{fg}\"\n\
         theme[hi_fg]=\"{acc}\"\n\
         theme[selected_bg]=\"{acc_soft}\"\n\
         theme[selected_fg]=\"{acc}\"\n\
         theme[inactive_fg]=\"{muted}\"\n\
         theme[proc_misc]=\"{acc}\"\n\
         theme[cpu_box]=\"{elev}\"\n\
         theme[mem_box]=\"{elev}\"\n\
         theme[net_box]=\"{elev}\"\n\
         theme[proc_box]=\"{elev}\"\n\
         theme[div_line]=\"{elev}\"\n\
         theme[temp_start]=\"#6fa88d\"\n\
         theme[temp_mid]=\"{acc}\"\n\
         theme[temp_end]=\"#e06c75\"\n\
         theme[cpu_start]=\"{acc_soft}\"\n\
         theme[cpu_mid]=\"{acc}\"\n\
         theme[cpu_end]=\"{acc_h}\"\n\
         theme[free_start]=\"#6fa88d\"\n\
         theme[free_mid]=\"#6fa88d\"\n\
         theme[free_end]=\"#84bfa3\"\n\
         theme[cached_start]=\"{acc}\"\n\
         theme[cached_mid]=\"{acc}\"\n\
         theme[cached_end]=\"{acc_h}\"\n\
         theme[available_start]=\"{acc}\"\n\
         theme[available_mid]=\"{acc}\"\n\
         theme[available_end]=\"{acc_h}\"\n\
         theme[used_start]=\"{acc}\"\n\
         theme[used_mid]=\"{acc_h}\"\n\
         theme[used_end]=\"#e06c75\"\n",
        fg = pal.fg_primary,
        acc = pal.accent,
        acc_h = pal.accent_hover,
        acc_soft = pal.accent_soft,
        muted = pal.fg_muted,
        elev = pal.bg_elevated,
    );
    atomic_write(&config_dir.join("btop/themes/rivet.theme"), &btop_theme)
}

fn apply_hyprland_colors(config_dir: &Path, pal: &RivetPalette) -> Result<(), String> {
    let spec = pal.glass_specular.clamp(0.2, 1.6);
    let a1 = ((0x54 as f64 * spec).round() as u32).clamp(0x18, 0x99);
    let a2 = ((0x12 as f64 * spec).round() as u32).clamp(0x06, 0x33);
    let a3 = ((0x0a as f64 * spec).round() as u32).clamp(0x04, 0x22);
    let a4 = ((0x30 as f64 * spec).round() as u32).clamp(0x10, 0x66);
    let i1 = ((0x22 as f64 * spec).round() as u32).clamp(0x0c, 0x44);
    let i2 = ((0x08 as f64 * spec).round() as u32).clamp(0x04, 0x18);
    let i3 = ((0x14 as f64 * spec).round() as u32).clamp(0x08, 0x2c);
    let hypr_colors = format!(
        "# Generated automatically by Rivet System-Wide Theming\n\
         $rivet_bg = rgb({bg})\n\
         $rivet_surface = rgb({surf})\n\
         $rivet_fg = rgb({fg})\n\
         $rivet_accent = rgb({acc})\n\
         $rivet_accent_hover = rgb({acc_h})\n\
         $rivet_opacity = {op:.2}\n\
         $rivet_glass_border_active = rgba(ffffff{a1:02x}) rgba(ffffff{a2:02x}) rgba(ffffff{a3:02x}) rgba(ffffff{a4:02x}) 45deg\n\
         $rivet_glass_border_inactive = rgba(ffffff{i1:02x}) rgba(ffffff{i2:02x}) rgba(ffffff{i3:02x}) 45deg\n",
        bg = strip_hash(&pal.bg_void),
        surf = strip_hash(&pal.bg_surface),
        fg = strip_hash(&pal.fg_primary),
        acc = strip_hash(&pal.accent),
        acc_h = strip_hash(&pal.accent_hover),
        op = pal.opacity,
    );
    atomic_write(&config_dir.join("hypr/rivet-colors.conf"), &hypr_colors)
}

fn atomic_write(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("rivet.tmp");
    fs::write(&tmp, content).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

fn strip_hash(hex: &str) -> &str {
    hex.strip_prefix('#').unwrap_or(hex)
}

fn fmt_hex(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn hex_to_u8(hex: &str, fallback: [u8; 3]) -> [u8; 3] {
    let (r, g, b) = parse_hex_rgb(
        hex,
        (
            fallback[0] as f64 / 255.0,
            fallback[1] as f64 / 255.0,
            fallback[2] as f64 / 255.0,
        ),
    );
    [
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
    ]
}

fn blend_rgb(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let mix =
        |x: u8, y: u8| ((x as f64 * t + y as f64 * (1.0 - t)).round()).clamp(0.0, 255.0) as u8;
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
}

fn lift_rgb(c: [u8; 3], amount: f64) -> [u8; 3] {
    let lift = |v: u8| ((v as f64 + (255.0 - v as f64) * amount).round()).clamp(0.0, 255.0) as u8;
    [lift(c[0]), lift(c[1]), lift(c[2])]
}

/// Hue-preserving HSL calibration matching Rivet's UI surfaces (never washes crimson to salmon).
pub fn calibrate_wallpaper_accent(r: u8, g: u8, b: u8) -> [u8; 3] {
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let l = (max + min) * 0.5;
    if delta < 0.04 {
        return [184, 186, 198];
    }
    let s = delta / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
    let mut h = if (max - rf).abs() < 1e-6 {
        ((gf - bf) / delta) % 6.0
    } else if (max - gf).abs() < 1e-6 {
        (bf - rf) / delta + 2.0
    } else {
        (rf - gf) / delta + 4.0
    };
    if h < 0.0 {
        h += 6.0;
    }
    let target_s = (s * 1.35).clamp(0.54, 0.84);
    let target_l = l.clamp(0.46, 0.62);
    let (rr, gg, bb) = hsl_to_rgb(h * 60.0, target_s, target_l);
    [
        (rr * 255.0).round() as u8,
        (gg * 255.0).round() as u8,
        (bb * 255.0).round() as u8,
    ]
}

fn hsl_to_rgb(h_deg: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h_deg / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;
    let (r1, g1, b1) = match h_deg as u32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (
        (r1 + m).clamp(0.0, 1.0),
        (g1 + m).clamp(0.0, 1.0),
        (b1 + m).clamp(0.0, 1.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_derives_tinted_surfaces_and_readable_accent_fg() {
        let bright = RivetPalette::from_rgb_with_opacity([240, 220, 120], 0.85);
        assert_ne!(bright.bg_void, "#000000");
        assert_eq!(bright.accent_fg, "#050507");
        assert!((bright.opacity - 0.85).abs() < 1e-6);

        let deep = RivetPalette::from_rgb_with_opacity([160, 40, 50], 0.82);
        assert_eq!(deep.accent_fg, "#ffffff");
    }

    #[test]
    fn gtk_and_qt_renderers_contain_accent_and_translucent_bg() {
        let pal = RivetPalette::from_rgb_with_opacity([217, 119, 69], 0.86);
        let gtk4 = render_gtk4_css(&pal);
        assert!(gtk4.contains("@define-color accent_color #d97745;"));
        assert!(gtk4.contains("0.54)")); // grounded yet visibly refracted window canvas
        assert!(gtk4.contains("0.34)")); // clear glass sidebar
        assert!(gtk4.contains("0.24)")); // crystal-clear right-click glass menu
        assert!(gtk4.contains("gridview > child:selected"));
        assert!(gtk4.contains("@keyframes rivetGlassBloom"));
        assert!(gtk4.contains("backdrop-filter:"));
        assert!(gtk4.contains("window.csd"));
        assert!(!gtk4.contains("@media"));

        let gtk3 = render_gtk3_css(&pal);
        assert!(gtk3.contains("@define-color accent_color #d97745;"));
        assert!(gtk3.contains("menuitem:hover"));
        assert!(!gtk3.contains("gridview"));
        assert!(!gtk3.contains("transform:"));
        assert!(!gtk3.contains("backdrop-filter"));

        let qss = render_qt_qss(&pal);
        assert!(qss.contains("QMenu::item:selected"));
        assert!(qss.contains("QListView::item:selected"));

        let qt = render_qt_color_scheme(&pal);
        assert!(qt.contains("[ColorScheme]"));
        assert!(qt.contains("#ffd97745"));
    }
}
