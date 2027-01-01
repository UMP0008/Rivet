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
    pub glass_thickness: f64,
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
        pal.glass_thickness = theme_cfg.glass_thickness.clamp(6.0, 44.0);
        pal
    }

    pub fn from_rgb(rgb: [u8; 3]) -> Self {
        Self::from_rgb_with_opacity(rgb, 0.86)
    }

    pub fn from_rgb_with_opacity([r, g, b]: [u8; 3], opacity: f64) -> Self {
        let opacity = opacity.clamp(0.60, 0.98);
        let accent = fmt_hex(r, g, b);
        let hover = lift_rgb([r, g, b], 0.14);
        // Solid neutral matte graphite bases (zero glass/tint bleed on app backgrounds)
        let bg_void_rgb = [20, 21, 26]; // #14151a
        let bg_rail_rgb = [26, 27, 34]; // #1a1b22
        let bg_surface_rgb = [28, 30, 38]; // #1c1e26
        let bg_elev_rgb = [37, 39, 49]; // #252731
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
            glass_thickness: 24.0,
            animated: true,
        }
    }

    /// Keeps main windows, sidebars, and dialogs 100% solid matte (`1.0`) while floating
    /// right-click menus/popovers remain crystal-clear (`0.14 > 0.10` `popups_ignorealpha`)
    /// so Hyprland's curved Snell-like border refraction shines unobstructed.
    fn surface_opacities(&self) -> (f64, f64, f64, f64) {
        let menu_op = match self.glass_preset {
            GlassMaterialPreset::Clear => 0.14,
            GlassMaterialPreset::Balanced => 0.26,
            GlassMaterialPreset::Frosted => 0.44,
        };
        (1.0, 1.0, 1.0, menu_op)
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
/// Coalesces overlapping requests so rapid setting changes never race or overwrite newer themes.
pub fn sync_system_themes_with_motion_async(
    theme_cfg: ThemeConfig,
    wallpaper_rgb: Option<[u8; 3]>,
    animation_mode: AnimationMode,
) {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    static THEME_SYNC_GEN: AtomicU64 = AtomicU64::new(0);
    static THEME_SYNC_LOCK: Mutex<()> = Mutex::new(());

    let my_gen = THEME_SYNC_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        let _guard = THEME_SYNC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if THEME_SYNC_GEN.load(Ordering::SeqCst) != my_gen {
            return;
        }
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
         gtk-font-name={font} 10\n\
         gtk-decoration-layout=icon:maximize,close\n"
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
    let _ = Command::new("gsettings")
        .args([
            "set",
            "org.gnome.desktop.wm.preferences",
            "button-layout",
            "icon:maximize,close",
        ])
        .status();
    Ok(())
}

pub fn render_gtk_css(pal: &RivetPalette) -> String {
    render_gtk4_css(pal)
}

/// Generates GTK4 / libadwaita solid matte chrome with WWDC25 Clear 3D Liquid Glass overlays.
///
/// Design invariants:
/// - Main window canvases, sidebars, headerbars, and cards are 100% solid matte (zero glass).
/// - Zero `window, .background` rule so `rivet-shell` layer-shell overlays remain transparent.
/// - Zero resting boxes/borders on headerbar icons, window controls, or flat buttons.
/// - Floating menus/popovers and interactive elements (selections, hover, active, checked,
///   switches, sliders) reveal crystal-clear 3D Liquid Glass with uniform concentric radii
///   (`18px` outer/cards, `12px` inner controls/rows, `9px` nested segments, `999px` droplets).
pub fn render_gtk4_css(pal: &RivetPalette) -> String {
    let [vr, vg, vb] = pal.bg_void_rgb;
    let [rr, rg, rb] = pal.bg_rail_rgb;
    let [sr, sg, sb] = pal.bg_surface_rgb;
    let [ar, ag, ab] = pal.accent_rgb;
    let (_window_op, _sidebar_op, _dialog_op, menu_op) = pal.surface_opacities();
    let spec = pal.glass_specular.clamp(0.2, 1.6);
    let f_top = (0.16 * spec).min(0.30);
    let f_side = (0.08 * spec).min(0.16);
    let d_hi = (0.24 * spec).min(0.40);
    let d_rim = (0.16 * spec).min(0.30);
    let d_inset = (0.34 * spec).min(0.52);
    let inner_tir = (0.22 * spec).min(0.38);
    let knob_tir = (0.56 * spec).min(0.80);

    let keyframes = if pal.animated {
        "@keyframes rivetGlassBloom {\n\
             0%   { opacity: 0.0; transform: scale(0.94); }\n\
             65%  { opacity: 1.0; transform: scale(1.008); }\n\
             100% { opacity: 1.0; transform: scale(1.0); }\n\
         }\n"
    } else {
        ""
    };
    let menu_anim = if pal.animated {
        "    animation: rivetGlassBloom 190ms cubic-bezier(0.22, 1.0, 0.36, 1.0);\n"
    } else {
        ""
    };
    let t_fast = if pal.animated {
        "    transition: background-color 165ms cubic-bezier(0.22, 1.0, 0.36, 1.0), box-shadow 175ms cubic-bezier(0.22, 1.0, 0.36, 1.0), transform 145ms cubic-bezier(0.22, 1.0, 0.36, 1.0);\n"
    } else {
        ""
    };
    let t_knob = if pal.animated {
        "    transition: transform 185ms cubic-bezier(0.22, 1.18, 0.36, 1.0), box-shadow 175ms cubic-bezier(0.22, 1.0, 0.36, 1.0);\n"
    } else {
        ""
    };
    let t_switch = if pal.animated {
        "    transition: background-color 200ms cubic-bezier(0.22, 1.0, 0.36, 1.0), box-shadow 200ms cubic-bezier(0.22, 1.0, 0.36, 1.0);\n"
    } else {
        ""
    };

    // Borderless hollow curved meniscus with subtle inner-accent TIR edge coupling (zero white lines).
    let clear_glass_3d = format!(
        "    backdrop-filter: blur(1.5px) contrast(1.10) saturate(1.50) brightness(1.07);\n\
             border: none;\n\
             background-color: rgba(255, 255, 255, 0.045);\n\
             background-image: radial-gradient(100% 100% at 50% 44%, rgba(255, 255, 255, 0.0) 60%, rgba({ar}, {ag}, {ab}, {inner_tir:.2}) 92%, rgba(0, 0, 0, 0.16) 100%);\n\
             box-shadow: inset 0 0 12px -4px rgba({ar}, {ag}, {ab}, {inner_tir:.2}),\n\
                         inset 0 5px 10px -5px rgba(255, 255, 255, {f_top:.2}),\n\
                         inset 0 -6px 12px -4px rgba(0, 0, 0, 0.58),\n\
                         inset 4px 0 9px -5px rgba(255, 255, 255, {f_side:.2}),\n\
                         inset -4px 0 9px -5px rgba(0, 0, 0, 0.36),\n\
                         0 8px 22px -3px rgba(0, 0, 0, 0.58),\n\
                         0 2px 5px rgba(0, 0, 0, 0.40);\n"
    );

    let clear_glass_tight = format!(
        "    backdrop-filter: blur(1.5px) contrast(1.10) saturate(1.50) brightness(1.07);\n\
             border: none;\n\
             background-color: rgba(255, 255, 255, 0.055);\n\
             background-image: radial-gradient(100% 100% at 50% 44%, rgba(255, 255, 255, 0.0) 58%, rgba({ar}, {ag}, {ab}, {inner_tir:.2}) 92%, rgba(0, 0, 0, 0.16) 100%);\n\
             box-shadow: inset 0 0 10px -4px rgba({ar}, {ag}, {ab}, {inner_tir:.2}),\n\
                         inset 0 4px 9px -4px rgba(255, 255, 255, {f_top:.2}),\n\
                         inset 0 -5px 10px -4px rgba(0, 0, 0, 0.52),\n\
                         inset 3px 0 8px -4px rgba(255, 255, 255, {f_side:.2}),\n\
                         inset -3px 0 8px -4px rgba(0, 0, 0, 0.32),\n\
                         0 3px 8px rgba(0, 0, 0, 0.46),\n\
                         0 1px 2px rgba(0, 0, 0, 0.32);\n"
    );

    let clear_glass_active = format!(
        "    backdrop-filter: blur(1.5px) contrast(1.12) saturate(1.55) brightness(1.10);\n\
             border: none;\n\
             background-color: rgba(255, 255, 255, 0.075);\n\
             box-shadow: inset 0 5px 10px -5px rgba(255, 255, 255, {d_hi:.2}),\n\
                         inset 0 -4px 9px -4px rgba(0, 0, 0, 0.48),\n\
                         0 2px 5px rgba(0, 0, 0, 0.38);\n\
             transform: scale(0.98);\n"
    );

    format!(
        "/* Generated automatically by Rivet Solid Matte + Apple WWDC25 Clear 3D Liquid Glass */\n\
         @define-color accent_color {accent};\n\
         @define-color accent_bg_color {accent};\n\
         @define-color accent_fg_color {accent_fg};\n\
         @define-color window_bg_color rgb({vr}, {vg}, {vb});\n\
         @define-color window_fg_color {fg_primary};\n\
         @define-color view_bg_color rgb({vr}, {vg}, {vb});\n\
         @define-color view_fg_color {fg_primary};\n\
         @define-color headerbar_bg_color rgb({rr}, {rg}, {rb});\n\
         @define-color headerbar_fg_color {fg_primary};\n\
         @define-color headerbar_border_color transparent;\n\
         @define-color headerbar_backdrop_color rgb({rr}, {rg}, {rb});\n\
         @define-color headerbar_shade_color transparent;\n\
         @define-color sidebar_bg_color rgb({rr}, {rg}, {rb});\n\
         @define-color sidebar_fg_color {fg_primary};\n\
         @define-color sidebar_backdrop_color rgb({rr}, {rg}, {rb});\n\
         @define-color sidebar_shade_color transparent;\n\
         @define-color card_bg_color rgb({sr}, {sg}, {sb});\n\
         @define-color card_fg_color {fg_primary};\n\
         @define-color card_shade_color transparent;\n\
         @define-color popover_bg_color rgba(10, 12, 18, {menu_op:.2});\n\
         @define-color popover_fg_color {fg_primary};\n\
         @define-color dialog_bg_color rgb({sr}, {sg}, {sb});\n\
         @define-color dialog_fg_color {fg_primary};\n\
         @define-color shade_color rgba(0, 0, 0, 0.16);\n\n\
         {keyframes}\
         /* ── Solid Matte Chrome (zero glass on backgrounds, zero resting icon boxes) ── */\n\
         headerbar {{\n\
             background-color: rgb({rr}, {rg}, {rb});\n\
             border: none;\n\
             box-shadow: inset 0 -1px 0 0 rgba(255, 255, 255, 0.065);\n\
         }}\n\
         windowcontrols button {{\n\
             border: none;\n\
             box-shadow: none;\n\
             background: transparent;\n\
         }}\n\
         .navigation-sidebar, .sidebar-pane {{\n\
             background-color: rgb({rr}, {rg}, {rb});\n\
             background-image: none;\n\
             border-right: 1px solid rgba(255, 255, 255, 0.065);\n\
         }}\n\
         headerbar button, button.flat, menubutton > button {{\n\
             border-radius: 12px;\n\
         {t_fast}\
         }}\n\
         headerbar button:hover, headerbar button:checked,\n\
         button.flat:hover, button.flat:checked,\n\
         menubutton > button:hover, menubutton > button:checked {{\n\
         {clear_glass_3d}\
         }}\n\
         headerbar button:active, button.flat:active, menubutton > button:active {{\n\
         {clear_glass_active}\
         }}\n\n\
         /* ── Right-Click Context Menus & Popovers (Clear 3D Liquid Glass, Border-Only Refraction) ── */\n\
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
             backdrop-filter: blur(0.5px) saturate(1.18) brightness(1.02);\n\
             background-color: rgba(10, 12, 18, {menu_op:.2});\n\
             background-image: radial-gradient(110% 100% at 50% 42%, rgba(255, 255, 255, 0.0) 64%, rgba({ar}, {ag}, {ab}, {inner_tir:.2}) 93%, rgba(0, 0, 0, 0.16) 100%);\n\
             margin: 0;\n\
             padding: 6px;\n\
             border-radius: 18px;\n\
             border: none;\n\
             box-shadow: inset 0 0 14px -5px rgba({ar}, {ag}, {ab}, {inner_tir:.2}),\n\
                         inset 0 6px 12px -6px rgba(255, 255, 255, {f_top:.2}),\n\
                         inset 0 -7px 14px -5px rgba(0, 0, 0, 0.56),\n\
                         inset 5px 0 10px -6px rgba(255, 255, 255, {f_side:.2}),\n\
                         inset -5px 0 10px -6px rgba(0, 0, 0, 0.34);\n\
             color: #ffffff;\n\
         {menu_anim}\
         }}\n\
         popover.menu modelbutton, popover modelbutton, popover.menu > contents button {{\n\
             border-radius: 12px;\n\
             margin: 1px 0;\n\
             padding: 6px 10px;\n\
             color: #ffffff;\n\
             text-shadow: 0 1px 2px rgba(0, 0, 0, 0.72);\n\
         {t_fast}\
         }}\n\
         popover.menu modelbutton > accelerator, popover modelbutton > accelerator {{\n\
             color: rgba(244, 247, 255, 0.86);\n\
             text-shadow: 0 1px 2px rgba(0, 0, 0, 0.66);\n\
         }}\n\
         popover.menu modelbutton:hover, popover.menu modelbutton:selected, popover.menu modelbutton:focus,\n\
         popover modelbutton:hover, popover modelbutton:selected, popover modelbutton:focus,\n\
         popover.menu > contents button:hover, popover.menu > contents button:focus {{\n\
         {clear_glass_tight}\
             color: #ffffff;\n\
         }}\n\
         popover.menu modelbutton:active, popover modelbutton:active, popover.menu > contents button:active {{\n\
         {clear_glass_active}\
             color: #ffffff;\n\
         }}\n\
         popover separator {{\n\
             background-color: rgba(255, 255, 255, 0.14);\n\
             min-height: 1px;\n\
             margin: 4px 10px;\n\
         }}\n\n\
         /* ── 3D Clear Liquid Glass Selections (zero layout shift) ── */\n\
         gridview > child, listview > row, columnview > listview > row,\n\
         .navigation-sidebar > row, listbox > row, flowbox > flowboxchild {{\n\
             border-radius: 12px;\n\
         {t_fast}\
         }}\n\
         gridview > child:hover:not(:selected), listview > row:hover:not(:selected),\n\
         columnview > listview > row:hover:not(:selected), .navigation-sidebar > row:hover:not(:selected),\n\
         listbox > row:hover:not(:selected), flowbox > flowboxchild:hover:not(:selected) {{\n\
             background-color: rgba(255, 255, 255, 0.03);\n\
             box-shadow: inset 0 4px 8px -5px rgba(255, 255, 255, 0.12),\n\
                         inset 0 -4px 8px -4px rgba(0, 0, 0, 0.38),\n\
                         0 4px 12px rgba(0, 0, 0, 0.32);\n\
         }}\n\
         gridview > child:selected, listview > row:selected,\n\
         columnview > listview > row:selected, .navigation-sidebar > row:selected,\n\
         listbox > row:selected, flowbox > flowboxchild:selected {{\n\
         {clear_glass_3d}\
             color: #ffffff;\n\
         }}\n\
         selection, entry > text > selection, textview text selection, label > selection {{\n\
             background-color: rgba({ar}, {ag}, {ab}, 0.34);\n\
             color: #ffffff;\n\
         }}\n\n\
         /* ── 3D Clear Liquid Glass Droplets & Active Controls ── */\n\
         switch {{\n\
             background-color: rgba(255, 255, 255, 0.07);\n\
             border: 1px solid rgba(255, 255, 255, 0.12);\n\
             border-radius: 999px;\n\
             box-shadow: inset 0 1.5px 3.5px 0 rgba(0, 0, 0, 0.38), inset 0 -0.5px 0 0 rgba(255, 255, 255, 0.12);\n\
         {t_switch}\
         }}\n\
         switch:checked {{\n\
             background-color: rgba({ar}, {ag}, {ab}, 0.72);\n\
             background-image: linear-gradient(180deg, rgba(255, 255, 255, 0.16) 0%, rgba(255, 255, 255, 0.0) 50%, rgba(0, 0, 0, 0.18) 100%);\n\
             border-color: rgba(255, 255, 255, 0.26);\n\
             box-shadow: inset 0 1px 0.5px 0 rgba(255, 255, 255, 0.38), inset 0 -1px 2px 0 rgba(0, 0, 0, 0.24);\n\
         }}\n\
         switch > slider {{\n\
             backdrop-filter: blur(1px) contrast(1.14) saturate(1.60) brightness(1.12);\n\
             background-color: rgba(255, 255, 255, 0.12);\n\
             background-image: radial-gradient(90% 90% at 38% 34%, rgba(255, 255, 255, {d_hi:.2}) 0%, rgba(255, 255, 255, 0.02) 48%, rgba(255, 255, 255, {d_rim:.2}) 86%, rgba(0, 0, 0, 0.24) 100%);\n\
             border: none;\n\
             border-radius: 999px;\n\
             box-shadow: inset 0 3px 5px -2px rgba(255, 255, 255, {d_inset:.2}), inset 0 -3px 5px -2px rgba(0, 0, 0, 0.48), 0 3px 8px rgba(0, 0, 0, 0.52);\n\
         {t_knob}\
         }}\n\
         switch:checked > slider {{\n\
             box-shadow: inset 0 0 6px -1px rgba({ar}, {ag}, {ab}, {knob_tir:.2}), inset 0 3px 5px -2px rgba(255, 255, 255, {d_inset:.2}), inset 0 -3px 5px -2px rgba(0, 0, 0, 0.44), 0 3px 8px rgba(0, 0, 0, 0.52);\n\
         }}\n\
         switch:active > slider {{\n\
             transform: scaleX(1.16) scaleY(0.94);\n\
         }}\n\
         scale > trough {{\n\
             background-color: rgba(255, 255, 255, 0.10);\n\
             border: none;\n\
             min-height: 4px;\n\
             min-width: 4px;\n\
             border-radius: 999px;\n\
             box-shadow: inset 0 1px 2px 0 rgba(0, 0, 0, 0.36);\n\
         }}\n\
         scale > trough > highlight {{\n\
             background-color: rgba({ar}, {ag}, {ab}, 0.86);\n\
             background-image: linear-gradient(180deg, rgba(255, 255, 255, 0.20) 0%, rgba(255, 255, 255, 0.0) 100%);\n\
             border-radius: 999px;\n\
         }}\n\
         scale > trough > slider {{\n\
             backdrop-filter: blur(1px) contrast(1.14) saturate(1.60) brightness(1.12);\n\
             background-color: rgba(255, 255, 255, 0.14);\n\
             background-image: radial-gradient(88% 82% at 38% 28%, rgba(255, 255, 255, 0.42) 0%, rgba(255, 255, 255, 0.04) 48%, rgba({ar}, {ag}, {ab}, 0.24) 84%, rgba(0, 0, 0, 0.22) 100%);\n\
             border: none;\n\
             min-width: 14px;\n\
             min-height: 12px;\n\
             margin: -4px 0px;\n\
             border-radius: 999px;\n\
             box-shadow: inset 0 0 4px -1px rgba({ar}, {ag}, {ab}, {knob_tir:.2}), inset 0 2px 3px -1px rgba(255, 255, 255, 0.48), inset 0 -2px 3px -1px rgba(0, 0, 0, 0.42), 0 2px 6px rgba(0, 0, 0, 0.48);\n\
         {t_knob}\
         }}\n\
         scale.vertical > trough > slider {{\n\
             min-width: 12px;\n\
             min-height: 14px;\n\
             margin: 0px -4px;\n\
         }}\n\
         scale > trough > slider:hover {{\n\
             transform: scale(1.14);\n\
         }}\n\
         scale > trough > slider:active {{\n\
             transform: scaleX(1.22) scaleY(0.92);\n\
         }}\n\
         checkbutton > check:checked, checkbutton > radio:checked {{\n\
             background-color: rgba({ar}, {ag}, {ab}, 0.84);\n\
             background-image: linear-gradient(160deg, rgba(255, 255, 255, 0.24) 0%, rgba(255, 255, 255, 0.0) 58%, rgba(0, 0, 0, 0.18) 100%);\n\
             border-color: rgba(255, 255, 255, 0.36);\n\
             box-shadow: inset 0 1px 0.5px 0 rgba(255, 255, 255, 0.52);\n\
         }}\n\
         viewswitcher button, tabbar tab, notebook > header > tabs > tab, .linked > button {{\n\
             border-radius: 9px;\n\
         {t_fast}\
         }}\n\
         viewswitcher button:checked, tabbar tab:selected,\n\
         notebook > header > tabs > tab:checked, .linked > button:checked {{\n\
         {clear_glass_tight}\
             color: #ffffff;\n\
         }}\n\
         viewswitcher button:active, tabbar tab:active,\n\
         notebook > header > tabs > tab:active, .linked > button:active {{\n\
         {clear_glass_active}\
         }}\n\
         button.suggested-action, button.pill {{\n\
             background-image: linear-gradient(160deg, rgba(255, 255, 255, 0.20) 0%, rgba(255, 255, 255, 0.0) 48%, rgba(0, 0, 0, 0.16) 100%);\n\
             box-shadow: inset 0 1px 0.5px 0 rgba(255, 255, 255, 0.42), inset -1px -1.5px 2.5px 0 rgba(0, 0, 0, 0.20);\n\
         }}\n\
         dropdown > button {{\n\
             background-color: #252731;\n\
             background-image: none;\n\
             border: 1px solid rgba(255, 255, 255, 0.075);\n\
             border-radius: 12px;\n\
             box-shadow: none;\n\
         {t_fast}\
         }}\n\
         dropdown > button:hover, dropdown > button:checked {{\n\
         {clear_glass_3d}\
             border-color: transparent;\n\
         }}\n\
         dropdown > button:active {{\n\
         {clear_glass_active}\
             border-color: transparent;\n\
         }}\n\
         entry:focus-within, searchentry:focus-within {{\n\
             box-shadow: inset 0 1px 0.5px 0 rgba(255, 255, 255, 0.30), inset 0 0 0 1px rgba({ar}, {ag}, {ab}, 0.62);\n\
         }}\n\
         .card, .boxed-list {{\n\
             background-color: rgb({sr}, {sg}, {sb});\n\
             background-image: none;\n\
             border: 1px solid rgba(255, 255, 255, 0.065);\n\
             border-radius: 18px;\n\
             box-shadow: none;\n\
         }}\n\
         tooltip.background, toast {{\n\
             backdrop-filter: blur(0.5px) saturate(1.18) brightness(1.02);\n\
             background-color: rgba(10, 12, 18, {menu_op:.2});\n\
             background-image: none;\n\
             border-radius: 14px;\n\
             border: none;\n\
             box-shadow: none;\n\
             color: #ffffff;\n\
         }}\n\
         scrollbar,\n\
         scrollbar.vertical,\n\
         scrollbar.horizontal,\n\
         scrollbar.overlay-indicator,\n\
         scrollbar.overlay-indicator.vertical,\n\
         scrollbar.overlay-indicator.horizontal,\n\
         scrollbar.overlay-indicator.hovering,\n\
         scrollbar.overlay-indicator.dragging,\n\
         scrollbar > range > trough,\n\
         scrollbar.vertical > range > trough,\n\
         scrollbar.horizontal > range > trough,\n\
         scrollbar.overlay-indicator > range > trough,\n\
         scrollbar.overlay-indicator.vertical > range > trough,\n\
         scrollbar.overlay-indicator.horizontal > range > trough,\n\
         scrollbar.overlay-indicator.hovering > range > trough,\n\
         scrollbar.overlay-indicator.dragging > range > trough,\n\
         scrollbar.overlay-indicator.vertical:not(.hovering) > range > trough,\n\
         scrollbar.overlay-indicator.horizontal:not(.hovering) > range > trough {{\n\
             background-color: transparent;\n\
             background-image: none;\n\
             border: none;\n\
             outline: none;\n\
             outline-offset: 0;\n\
             box-shadow: none;\n\
             padding: 0;\n\
             margin: 0;\n\
             min-width: 0;\n\
             min-height: 0;\n\
         }}\n\
         scrollbar.vertical > range > trough > slider,\n\
         scrollbar.overlay-indicator.vertical > range > trough > slider,\n\
         scrollbar.overlay-indicator.vertical:not(.hovering) > range > trough > slider,\n\
         scrollbar.overlay-indicator.vertical:not(.dragging):not(.hovering) > range > trough > slider {{\n\
             background-color: rgba(255, 255, 255, 0.24);\n\
             background-image: none;\n\
             background-clip: border-box;\n\
             border: none;\n\
             outline: none;\n\
             outline-offset: 0;\n\
             box-shadow: none;\n\
             border-radius: 999px;\n\
             min-width: 3px;\n\
             min-height: 22px;\n\
             margin: 3px 3px;\n\
             padding: 0;\n\
         }}\n\
         scrollbar.vertical.hovering > range > trough > slider,\n\
         scrollbar.vertical.dragging > range > trough > slider,\n\
         scrollbar.overlay-indicator.vertical.hovering > range > trough > slider,\n\
         scrollbar.overlay-indicator.vertical.dragging > range > trough > slider,\n\
         scrollbar.vertical > range > trough > slider:hover,\n\
         scrollbar.vertical > range > trough > slider:active,\n\
         scrollbar.overlay-indicator.vertical > range > trough > slider:hover,\n\
         scrollbar.overlay-indicator.vertical > range > trough > slider:active {{\n\
             min-width: 4px;\n\
             min-height: 22px;\n\
             margin: 3px 3px;\n\
             border: none;\n\
             outline: none;\n\
             outline-offset: 0;\n\
             background-color: rgba(255, 255, 255, 0.44);\n\
             background-image: none;\n\
             box-shadow: none;\n\
         }}\n\
         scrollbar.horizontal > range > trough > slider,\n\
         scrollbar.overlay-indicator.horizontal > range > trough > slider,\n\
         scrollbar.overlay-indicator.horizontal:not(.hovering) > range > trough > slider,\n\
         scrollbar.overlay-indicator.horizontal:not(.dragging):not(.hovering) > range > trough > slider {{\n\
             background-color: rgba(255, 255, 255, 0.24);\n\
             background-image: none;\n\
             background-clip: border-box;\n\
             border: none;\n\
             outline: none;\n\
             outline-offset: 0;\n\
             box-shadow: none;\n\
             border-radius: 999px;\n\
             min-height: 3px;\n\
             min-width: 22px;\n\
             margin: 3px 3px;\n\
             padding: 0;\n\
         }}\n\
         scrollbar.horizontal.hovering > range > trough > slider,\n\
         scrollbar.horizontal.dragging > range > trough > slider,\n\
         scrollbar.overlay-indicator.horizontal.hovering > range > trough > slider,\n\
         scrollbar.overlay-indicator.horizontal.dragging > range > trough > slider,\n\
         scrollbar.horizontal > range > trough > slider:hover,\n\
         scrollbar.horizontal > range > trough > slider:active,\n\
         scrollbar.overlay-indicator.horizontal > range > trough > slider:hover,\n\
         scrollbar.overlay-indicator.horizontal > range > trough > slider:active {{\n\
             min-height: 4px;\n\
             min-width: 22px;\n\
             margin: 3px 3px;\n\
             border: none;\n\
             outline: none;\n\
             outline-offset: 0;\n\
             background-color: rgba(255, 255, 255, 0.44);\n\
             background-image: none;\n\
             box-shadow: none;\n\
         }}\n",
        accent = pal.accent,
        accent_fg = pal.accent_fg,
        fg_primary = pal.fg_primary,
    )
}

/// Generates GTK3-compatible solid matte chrome + WWDC25 Clear 3D Liquid Glass overlays
/// (no GTK4-only selectors, `backdrop-filter`, or `transform`).
pub fn render_gtk3_css(pal: &RivetPalette) -> String {
    let [vr, vg, vb] = pal.bg_void_rgb;
    let [rr, rg, rb] = pal.bg_rail_rgb;
    let [sr, sg, sb] = pal.bg_surface_rgb;
    let [ar, ag, ab] = pal.accent_rgb;
    let (_window_op, _sidebar_op, _dialog_op, menu_op) = pal.surface_opacities();
    let spec = pal.glass_specular.clamp(0.2, 1.6);
    let _ = spec;

    let t_fast = if pal.animated {
        "    transition: background-color 155ms cubic-bezier(0.22, 1.0, 0.36, 1.0), box-shadow 155ms cubic-bezier(0.22, 1.0, 0.36, 1.0);\n"
    } else {
        ""
    };

    format!(
        "/* Generated automatically by Rivet Solid Matte + Apple WWDC25 Clear 3D Liquid Glass (GTK3) */\n\
         @define-color accent_color {accent};\n\
         @define-color accent_bg_color {accent};\n\
         @define-color accent_fg_color {accent_fg};\n\
         @define-color theme_bg_color rgb({vr}, {vg}, {vb});\n\
         @define-color theme_fg_color {fg_primary};\n\
         @define-color theme_base_color rgb({vr}, {vg}, {vb});\n\
         @define-color theme_text_color {fg_primary};\n\
         @define-color theme_selected_bg_color rgba({ar}, {ag}, {ab}, 0.34);\n\
         @define-color theme_selected_fg_color #ffffff;\n\
         @define-color window_bg_color rgb({vr}, {vg}, {vb});\n\
         @define-color window_fg_color {fg_primary};\n\
         @define-color view_bg_color rgb({vr}, {vg}, {vb});\n\
         @define-color view_fg_color {fg_primary};\n\
         @define-color headerbar_bg_color rgb({rr}, {rg}, {rb});\n\
         @define-color sidebar_bg_color rgb({rr}, {rg}, {rb});\n\
         @define-color popover_bg_color rgba(10, 12, 18, {menu_op:.2});\n\
         @define-color dialog_bg_color rgb({sr}, {sg}, {sb});\n\n\
         headerbar {{\n\
             background-color: rgb({rr}, {rg}, {rb});\n\
             border: none;\n\
             box-shadow: inset 0 -1px 0 0 rgba(255, 255, 255, 0.065);\n\
         }}\n\
         menu, .menu, .csd.popup, popover.background > contents, popover > contents {{\n\
             background-color: rgba(10, 12, 18, {menu_op:.2});\n\
             background-image: none;\n\
             border-radius: 18px;\n\
             border: none;\n\
             box-shadow: inset 0 5px 10px -5px rgba(255, 255, 255, 0.14), inset 0 -6px 12px -4px rgba(0, 0, 0, 0.46);\n\
             color: #ffffff;\n\
         }}\n\
         menuitem, modelbutton {{\n\
             border-radius: 12px;\n\
             color: #f7f8fc;\n\
         {t_fast}\
         }}\n\
         menuitem:hover, menuitem:selected, modelbutton:hover, modelbutton:selected {{\n\
             background-color: rgba(255, 255, 255, 0.055);\n\
             background-image: radial-gradient(100% 100% at 50% 44%, rgba(255, 255, 255, 0.0) 58%, rgba({ar}, {ag}, {ab}, 0.20) 92%, rgba(0, 0, 0, 0.16) 100%);\n\
             color: #ffffff;\n\
             border: none;\n\
             box-shadow: inset 0 0 10px -4px rgba({ar}, {ag}, {ab}, 0.24), inset 0 4px 9px -4px rgba(255, 255, 255, 0.16), inset 0 -5px 10px -4px rgba(0, 0, 0, 0.52), 0 3px 8px rgba(0, 0, 0, 0.46);\n\
         }}\n\
         row:selected, treeview.view:selected, iconview:selected {{\n\
             border-radius: 12px;\n\
             background-color: rgba(255, 255, 255, 0.045);\n\
             background-image: radial-gradient(100% 100% at 50% 44%, rgba(255, 255, 255, 0.0) 60%, rgba({ar}, {ag}, {ab}, 0.20) 92%, rgba(0, 0, 0, 0.16) 100%);\n\
             color: #ffffff;\n\
             border: none;\n\
             box-shadow: inset 0 0 12px -4px rgba({ar}, {ag}, {ab}, 0.24), inset 0 5px 10px -5px rgba(255, 255, 255, 0.16), inset 0 -6px 12px -4px rgba(0, 0, 0, 0.58), 0 8px 22px -3px rgba(0, 0, 0, 0.58);\n\
         }}\n\
         switch {{\n\
             background-color: rgba(255, 255, 255, 0.07);\n\
             border: none;\n\
             border-radius: 999px;\n\
         }}\n\
         switch:checked {{\n\
             background-color: rgba({ar}, {ag}, {ab}, 0.72);\n\
             border: none;\n\
         }}\n\
         switch slider {{\n\
             background-color: rgba(255, 255, 255, 0.12);\n\
             background-image: radial-gradient(90% 90% at 38% 34%, rgba(255, 255, 255, 0.24) 0%, rgba(255, 255, 255, 0.02) 48%, rgba(255, 255, 255, 0.16) 86%, rgba(0, 0, 0, 0.24) 100%);\n\
             border: none;\n\
             border-radius: 999px;\n\
             box-shadow: inset 0 3px 5px -2px rgba(255, 255, 255, 0.34), inset 0 -3px 5px -2px rgba(0, 0, 0, 0.48), 0 3px 8px rgba(0, 0, 0, 0.52);\n\
         }}\n\
         scale trough {{\n\
             background-color: rgba(255, 255, 255, 0.10);\n\
             border: none;\n\
             min-height: 4px;\n\
             min-width: 4px;\n\
             border-radius: 999px;\n\
             box-shadow: inset 0 1px 2px 0 rgba(0, 0, 0, 0.36);\n\
         }}\n\
         scale highlight {{\n\
             background-color: rgba({ar}, {ag}, {ab}, 0.86);\n\
             border-radius: 999px;\n\
         }}\n\
         scale slider {{\n\
             background-color: rgba(255, 255, 255, 0.14);\n\
             background-image: radial-gradient(88% 82% at 38% 28%, rgba(255, 255, 255, 0.42) 0%, rgba(255, 255, 255, 0.04) 48%, rgba({ar}, {ag}, {ab}, 0.24) 84%, rgba(0, 0, 0, 0.22) 100%);\n\
             border: none;\n\
             min-width: 14px;\n\
             min-height: 12px;\n\
             margin: -4px 0px;\n\
             border-radius: 999px;\n\
             box-shadow: inset 0 2px 3px -1px rgba(255, 255, 255, 0.48), inset 0 -2px 3px -1px rgba(0, 0, 0, 0.42), 0 2px 6px rgba(0, 0, 0, 0.48);\n\
         }}\n\
         notebook > header > tabs > tab:checked {{\n\
             border-radius: 9px;\n\
             background-color: rgba(255, 255, 255, 0.055);\n\
             border: none;\n\
             box-shadow: inset 0 4px 9px -4px rgba(255, 255, 255, 0.16), inset 0 -5px 10px -4px rgba(0, 0, 0, 0.52), 0 3px 8px rgba(0, 0, 0, 0.46);\n\
         }}\n\
         tooltip.background, tooltip {{\n\
             background-color: rgba(10, 12, 18, {menu_op:.2});\n\
             border-radius: 14px;\n\
             border: none;\n\
             box-shadow: none;\n\
             color: #ffffff;\n\
         }}\n\
         scrollbar, scrollbar trough {{\n\
             background-color: transparent;\n\
             background-image: none;\n\
             border: none;\n\
             box-shadow: none;\n\
         }}\n\
         scrollbar.vertical slider {{\n\
             background-color: rgba(255, 255, 255, 0.24);\n\
             border: none;\n\
             box-shadow: none;\n\
             border-radius: 999px;\n\
             min-width: 3px;\n\
             min-height: 24px;\n\
             margin: 2px 3px;\n\
         }}\n\
         scrollbar.vertical slider:hover {{\n\
             min-width: 5px;\n\
             background-color: rgba(255, 255, 255, 0.44);\n\
         }}\n\
         scrollbar.horizontal slider {{\n\
             background-color: rgba(255, 255, 255, 0.24);\n\
             border: none;\n\
             box-shadow: none;\n\
             border-radius: 999px;\n\
             min-height: 3px;\n\
             min-width: 24px;\n\
             margin: 3px 2px;\n\
         }}\n\
         scrollbar.horizontal slider:hover {{\n\
             min-height: 5px;\n\
             background-color: rgba(255, 255, 255, 0.44);\n\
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
    let (_window_op, _sidebar_op, _dialog_op, menu_op) = pal.surface_opacities();
    let menu_a = (menu_op * 255.0).round() as u8;
    format!(
        "/* Generated automatically by Rivet Solid Matte + Borderless Snell's Law Liquid Glass */\n\
         QMainWindow, QDialog {{\n\
             background-color: rgb({vr}, {vg}, {vb});\n\
             color: {fg};\n\
         }}\n\
         QMenu, QToolTip {{\n\
             background-color: rgba(10, 12, 18, {menu_a});\n\
             color: #ffffff;\n\
             border: none;\n\
             border-radius: 18px;\n\
             padding: 6px;\n\
         }}\n\
         QMenu::item {{\n\
             border-radius: 12px;\n\
             padding: 6px 14px;\n\
         }}\n\
         QMenu::item:selected {{\n\
             background-color: rgba(255, 255, 255, 16);\n\
             color: #ffffff;\n\
             border: none;\n\
             border-radius: 12px;\n\
         }}\n\
         QListView::item:hover, QTreeView::item:hover, QTableView::item:hover {{\n\
             background-color: rgba(255, 255, 255, 10);\n\
             border-radius: 12px;\n\
         }}\n\
         QListView::item:selected, QTreeView::item:selected, QTableView::item:selected {{\n\
             background-color: rgba(255, 255, 255, 14);\n\
             color: #ffffff;\n\
             border: none;\n\
             border-radius: 12px;\n\
         }}\n\
         QTabBar::tab:selected {{\n\
             background-color: rgba(255, 255, 255, 14);\n\
             color: #ffffff;\n\
             border: none;\n\
             border-radius: 9px;\n\
         }}\n\
         QFrame[frameShape=\"4\"], QFrame[frameShape=\"5\"] {{\n\
             color: rgba(255, 255, 255, 12);\n\
         }}\n\
         QLineEdit, QTextEdit, QPlainTextEdit, QSpinBox, QComboBox {{\n\
             background-color: #14151b;\n\
             color: {fg};\n\
             border: 1px solid rgba(255, 255, 255, 12);\n\
             border-radius: 12px;\n\
             padding: 6px 10px;\n\
         }}\n\
         QLineEdit:focus, QTextEdit:focus, QPlainTextEdit:focus, QComboBox:focus {{\n\
             border: 1px solid {accent};\n\
         }}\n\
         QPushButton {{\n\
             background-color: #252731;\n\
             color: {fg};\n\
             border: none;\n\
             border-radius: 12px;\n\
             padding: 6px 14px;\n\
         }}\n\
         QPushButton:hover {{\n\
             background-color: rgba(255, 255, 255, 16);\n\
             border: none;\n\
         }}\n\\
         QPushButton:pressed {{\n\
             background-color: {accent};\n\
             color: {accent_fg};\n\
         }}\n\
         QSlider::groove:horizontal {{\n\
             background: rgba(255, 255, 255, 26);\n\
             height: 4px;\n\
             border-radius: 2px;\n\
         }}\n\
         QSlider::sub-page:horizontal {{\n\
             background: {accent};\n\
             border-radius: 2px;\n\
         }}\n\
         QSlider::handle:horizontal {{\n\
             background: qradialgradient(cx:0.38, cy:0.28, radius:0.86, stop:0 rgba(255, 255, 255, 195), stop:0.48 rgba(255, 255, 255, 22), stop:0.86 rgba(220, 230, 248, 95), stop:1 rgba(0, 0, 0, 62));\n\
             border: none;\n\
             width: 14px;\n\
             height: 12px;\n\
             margin: -4px 0;\n\
             border-radius: 6px;\n\
         }}\n\
         QSlider::groove:vertical {{\n\
             background: rgba(255, 255, 255, 26);\n\
             width: 4px;\n\
             border-radius: 2px;\n\
         }}\n\
         QSlider::add-page:vertical {{\n\
             background: {accent};\n\
             border-radius: 2px;\n\
         }}\n\
         QSlider::handle:vertical {{\n\
             background: qradialgradient(cx:0.38, cy:0.28, radius:0.86, stop:0 rgba(255, 255, 255, 195), stop:0.48 rgba(255, 255, 255, 22), stop:0.86 rgba(220, 230, 248, 95), stop:1 rgba(0, 0, 0, 62));\n\
             border: none;\n\
             width: 12px;\n\
             height: 14px;\n\
             margin: 0 -4px;\n\
             border-radius: 6px;\n\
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
             width: 5px;\n\
             margin: 2px 1px;\n\
         }}\n\
         QScrollBar::handle:vertical {{\n\
             background: rgba(255, 255, 255, 58);\n\
             border-radius: 2px;\n\
             min-height: 24px;\n\
         }}\n\
         QScrollBar::handle:vertical:hover {{\n\
             background: rgba(255, 255, 255, 112);\n\
         }}\n\
         QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical {{\n\
             height: 0px;\n\
         }}\n\
         QScrollBar:horizontal {{\n\
             background: transparent;\n\
             height: 5px;\n\
             margin: 1px 2px;\n\
         }}\n\
         QScrollBar::handle:horizontal {{\n\
             background: rgba(255, 255, 255, 58);\n\
             border-radius: 2px;\n\
             min-width: 24px;\n\
         }}\n\
         QScrollBar::handle:horizontal:hover {{\n\
             background: rgba(255, 255, 255, 112);\n\
         }}\n\
         QScrollBar::add-line:horizontal, QScrollBar::sub-line:horizontal {{\n\
             width: 0px;\n\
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
    let a1 = ((0x10 as f64 * spec).round() as u32).clamp(0x06, 0x20);
    let a2 = ((0x06 as f64 * spec).round() as u32).clamp(0x02, 0x10);
    let a3 = ((0x06 as f64 * spec).round() as u32).clamp(0x02, 0x10);
    let a4 = ((0x0c as f64 * spec).round() as u32).clamp(0x04, 0x1a);
    let i1 = ((0x08 as f64 * spec).round() as u32).clamp(0x04, 0x14);
    let i2 = ((0x04 as f64 * spec).round() as u32).clamp(0x02, 0x0a);
    let i3 = ((0x06 as f64 * spec).round() as u32).clamp(0x02, 0x0e);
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
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("rivet");
    let tmp = path.with_file_name(format!(".{fname}.{}.{seq}.tmp", std::process::id()));
    if let Err(e) = fs::write(&tmp, content) {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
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
        assert!(gtk4.contains("@define-color window_bg_color rgb(20, 21, 26);"));
        assert!(gtk4.contains("@define-color sidebar_bg_color rgb(26, 27, 34);"));
        assert!(gtk4.contains("0.14)")); // ultra-clear hollow drop menu
        assert!(gtk4.contains("border: none;"));
        assert!(!gtk4.contains("inset 0 0 0 1px rgba(255, 255, 255, 0.34)"));
        assert!(gtk4.contains("gridview > child:selected"));
        assert!(gtk4.contains("@keyframes rivetGlassBloom"));
        assert!(gtk4.contains("backdrop-filter:"));
        assert!(gtk4.contains("min-width: 14px;"));
        assert!(gtk4.contains("min-height: 12px;"));
        assert!(gtk4.contains("min-width: 3px;"));
        assert!(!gtk4.contains("window.csd"));
        assert!(!gtk4.contains("@media"));

        let gtk3 = render_gtk3_css(&pal);
        assert!(gtk3.contains("@define-color accent_color #d97745;"));
        assert!(gtk3.contains("menuitem:hover"));
        assert!(gtk3.contains("min-width: 14px;"));
        assert!(gtk3.contains("min-height: 12px;"));
        assert!(gtk3.contains("min-width: 3px;"));
        assert!(!gtk3.contains("gridview"));
        assert!(!gtk3.contains("transform:"));
        assert!(!gtk3.contains("backdrop-filter"));

        let qss = render_qt_qss(&pal);
        assert!(qss.contains("QMenu::item:selected"));
        assert!(qss.contains("QListView::item:selected"));
        assert!(qss.contains("QSlider::handle:horizontal"));
        assert!(qss.contains("width: 14px;"));

        let qt = render_qt_color_scheme(&pal);
        assert!(qt.contains("[ColorScheme]"));
        assert!(qt.contains("#ffd97745"));
    }
}
