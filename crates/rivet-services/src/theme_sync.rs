//! System-Wide AMOLED Theme Sync engine for Rivet.
//!
//! Synchronizes Rivet's pure-AMOLED (`#000000`) tonal palette and live accent color
//! (wallpaper-extracted or custom) across GTK3, GTK4/libadwaita, Qt5/Qt6/KDE, Kitty,
//! Foot, btop, and Hyprland using atomic writes and non-blocking live reloads.

use rivet_core::config::{ThemeConfig, parse_hex_rgb};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Accent-tinted translucent palette derived from the active Rivet accent.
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
}

/// Summary of which system targets were updated during a sync pass.
#[derive(Clone, Debug, Default)]
pub struct ThemeSyncReport {
    pub synced_targets: Vec<&'static str>,
    pub errors: Vec<String>,
}

impl RivetPalette {
    /// Builds an accent-tinted translucent palette from either the wallpaper's extracted RGB or
    /// the user's custom accent hex depending on `theme_cfg.use_wallpaper_accent`.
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
        Self::from_rgb_with_opacity(rgb, theme_cfg.system_opacity)
    }

    pub fn from_rgb(rgb: [u8; 3]) -> Self {
        Self::from_rgb_with_opacity(rgb, 0.86)
    }

    pub fn from_rgb_with_opacity([r, g, b]: [u8; 3], opacity: f64) -> Self {
        let opacity = opacity.clamp(0.60, 1.0);
        let accent = fmt_hex(r, g, b);
        let hover = lift_rgb([r, g, b], 0.14);
        // Subtle accent-tinted dark glass tones (never harsh flat #000000)
        let bg_void_rgb = blend_rgb([r, g, b], [14, 15, 20], 0.05);
        let bg_rail_rgb = blend_rgb([r, g, b], [20, 21, 28], 0.07);
        let bg_surface_rgb = blend_rgb([r, g, b], [27, 28, 37], 0.09);
        let bg_elev_rgb = blend_rgb([r, g, b], [37, 38, 49], 0.11);
        let soft = blend_rgb([r, g, b], bg_surface_rgb, 0.26);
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
            fg_primary: "#f5f5f8".to_string(),
            fg_muted: "#a2a4b2".to_string(),
            accent,
            accent_hover: fmt_hex(hover[0], hover[1], hover[2]),
            accent_soft: fmt_hex(soft[0], soft[1], soft[2]),
            accent_fg: accent_fg.to_string(),
            accent_rgb: [r, g, b],
            opacity,
        }
    }
}

/// Synchronizes all enabled system targets under `$HOME/.config` atomically.
pub fn sync_system_themes(
    theme_cfg: &ThemeConfig,
    wallpaper_rgb: Option<[u8; 3]>,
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
    let pal = RivetPalette::resolve(theme_cfg, wallpaper_rgb);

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
    std::thread::spawn(move || {
        let _ = sync_system_themes(&theme_cfg, wallpaper_rgb);
    });
}

fn apply_gtk(config_dir: &Path, pal: &RivetPalette, font_family: &str) -> Result<(), String> {
    let css = render_gtk_css(pal);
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

    for ver in ["gtk-3.0", "gtk-4.0"] {
        let dir = config_dir.join(ver);
        atomic_write(&dir.join("gtk.css"), &css)?;
        atomic_write(&dir.join("settings.ini"), &settings_ini)?;
    }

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
    let [vr, vg, vb] = pal.bg_void_rgb;
    let [rr, rg, rb] = pal.bg_rail_rgb;
    let [sr, sg, sb] = pal.bg_surface_rgb;
    let op = pal.opacity;
    // Clear optical Apple WWDC25 Liquid Glass: luminous transparency + crisp Fresnel sheen
    // matching the lockscreen media player, with zero layout or icon-box changes.
    let clear_op = (op - 0.48).clamp(0.24, 0.48);
    let sidebar_op = (clear_op - 0.08).clamp(0.18, 0.40);
    let card_op = (clear_op - 0.04).clamp(0.20, 0.44);
    let popover_op = (op - 0.24).clamp(0.54, 0.78);
    format!(
        "/* Generated automatically by Rivet System-Wide Apple Clear Liquid Glass Theming */\n\
         @define-color accent_color {accent};\n\
         @define-color accent_bg_color {accent};\n\
         @define-color accent_fg_color {accent_fg};\n\
         @define-color window_bg_color rgba({vr}, {vg}, {vb}, {clear_op:.2});\n\
         @define-color window_fg_color {fg_primary};\n\
         @define-color view_bg_color rgba({vr}, {vg}, {vb}, {clear_op:.2});\n\
         @define-color view_fg_color {fg_primary};\n\
         @define-color headerbar_bg_color rgba({rr}, {rg}, {rb}, {sidebar_op:.2});\n\
         @define-color headerbar_fg_color {fg_primary};\n\
         @define-color headerbar_border_color transparent;\n\
         @define-color headerbar_backdrop_color rgba({vr}, {vg}, {vb}, {sidebar_op:.2});\n\
         @define-color headerbar_shade_color transparent;\n\
         @define-color sidebar_bg_color rgba({rr}, {rg}, {rb}, {sidebar_op:.2});\n\
         @define-color sidebar_fg_color {fg_primary};\n\
         @define-color sidebar_backdrop_color rgba({vr}, {vg}, {vb}, {sidebar_op:.2});\n\
         @define-color sidebar_shade_color transparent;\n\
         @define-color card_bg_color rgba({sr}, {sg}, {sb}, {card_op:.2});\n\
         @define-color card_fg_color {fg_primary};\n\
         @define-color card_shade_color transparent;\n\
         @define-color popover_bg_color rgba({sr}, {sg}, {sb}, {popover_op:.2});\n\
         @define-color popover_fg_color {fg_primary};\n\
         @define-color dialog_bg_color rgba({sr}, {sg}, {sb}, {popover_op:.2});\n\
         @define-color dialog_fg_color {fg_primary};\n\
         @define-color shade_color rgba(0, 0, 0, 0.16);\n\n\
         /* Clear Optical Liquid Glass: seamless chrome, luminous Fresnel rim, zero icon boxes */\n\
         headerbar {{\n\
             background-color: transparent;\n\
             border: none;\n\
             box-shadow: none;\n\
         }}\n\
         .navigation-sidebar, .sidebar-pane {{\n\
             background-image: linear-gradient(165deg, rgba(255, 255, 255, 0.09) 0%, rgba(255, 255, 255, 0.01) 46%, rgba(0, 0, 0, 0.08) 100%);\n\
         }}\n\
         popover > contents, menu, .menu {{\n\
             background-image: linear-gradient(155deg, rgba(255, 255, 255, 0.14) 0%, rgba(255, 255, 255, 0.02) 42%, rgba(0, 0, 0, 0.10) 100%);\n\
             background-color: rgba({sr}, {sg}, {sb}, {popover_op:.2});\n\
             border-radius: 16px;\n\
             border: 1px solid rgba(255, 255, 255, 0.24);\n\
             box-shadow: inset 0 1px 0 0 rgba(255, 255, 255, 0.32), inset 0 -1px 0 0 rgba(255, 255, 255, 0.08), 0 12px 28px rgba(0, 0, 0, 0.22);\n\
         }}\n\
         .card, .boxed-list {{\n\
             background-image: linear-gradient(160deg, rgba(255, 255, 255, 0.10) 0%, rgba(255, 255, 255, 0.02) 52%, rgba(0, 0, 0, 0.06) 100%);\n\
             background-color: rgba(255, 255, 255, 0.06);\n\
             border: 1px solid rgba(255, 255, 255, 0.18);\n\
             box-shadow: inset 0 1px 0 0 rgba(255, 255, 255, 0.24), inset 0 -1px 0 0 rgba(255, 255, 255, 0.06);\n\
         }}\n\
         windowcontrols button {{\n\
             border: none;\n\
             box-shadow: none;\n\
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
    let [sr, sg, sb] = pal.bg_surface_rgb;
    let bg_a = ((pal.opacity - 0.48).clamp(0.24, 0.48) * 255.0).round() as u8;
    let surf_a = ((pal.opacity - 0.24).clamp(0.54, 0.78) * 255.0).round() as u8;
    format!(
        "/* Generated automatically by Rivet Apple Clear Liquid Glass Theming */\n\
         QMainWindow, QDialog {{\n\
             background-color: rgba({vr}, {vg}, {vb}, {bg_a});\n\
             color: {fg};\n\
         }}\n\
         QMenu, QToolTip {{\n\
             background-color: rgba({sr}, {sg}, {sb}, {surf_a});\n\
             color: {fg};\n\
             border: 1px solid rgba(255, 255, 255, 62);\n\
             border-radius: 12px;\n\
             padding: 4px;\n\
         }}\n\
         QMenu::item:selected {{\n\
             background-color: {accent};\n\
             color: {accent_fg};\n\
             border-radius: 8px;\n\
         }}\n\
         QFrame[frameShape=\"4\"], QFrame[frameShape=\"5\"] {{\n\
             color: rgba(255, 255, 255, 22);\n\
         }}\n\
         QLineEdit, QTextEdit, QPlainTextEdit, QSpinBox, QComboBox {{\n\
             background-color: rgba(255, 255, 255, 16);\n\
             color: {fg};\n\
             border: none;\n\
             border-radius: 10px;\n\
             padding: 6px 10px;\n\
         }}\n\
         QLineEdit:focus, QTextEdit:focus, QPlainTextEdit:focus, QComboBox:focus {{\n\
             border: 1px solid {accent};\n\
         }}\n\
         QPushButton {{\n\
             background-color: rgba(255, 255, 255, 16);\n\
             color: {fg};\n\
             border: none;\n\
             border-radius: 10px;\n\
             padding: 6px 14px;\n\
         }}\n\
         QPushButton:hover {{\n\
             background-color: rgba(255, 255, 255, 30);\n\
         }}\n\
         QPushButton:pressed {{\n\
             background-color: {accent};\n\
             color: {accent_fg};\n\
         }}\n\
         QToolButton {{\n\
             background-color: transparent;\n\
             border: none;\n\
             border-radius: 8px;\n\
             padding: 4px;\n\
         }}\n\
         QToolButton:hover {{\n\
             background-color: rgba(255, 255, 255, 20);\n\
         }}\n\
         QScrollBar:vertical {{\n\
             background: transparent;\n\
             width: 8px;\n\
             margin: 2px;\n\
         }}\n\
         QScrollBar::handle:vertical {{\n\
             background: rgba(255, 255, 255, 48);\n\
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
    let hypr_colors = format!(
        "# Generated automatically by Rivet System-Wide Theming\n\
         $rivet_bg = rgb({bg})\n\
         $rivet_surface = rgb({surf})\n\
         $rivet_fg = rgb({fg})\n\
         $rivet_accent = rgb({acc})\n\
         $rivet_accent_hover = rgb({acc_h})\n\
         $rivet_opacity = {op:.2}\n\
         $rivet_glass_border_active = rgba(ffffff78) rgba(ffffff1a) rgba(ffffff12) rgba(ffffff4a) 45deg\n\
         $rivet_glass_border_inactive = rgba(ffffff2e) rgba(ffffff0c) rgba(ffffff1e) 45deg\n",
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
        let pal = RivetPalette::from_rgb_with_opacity([217, 119, 69], 0.84);
        let gtk = render_gtk_css(&pal);
        assert!(gtk.contains("@define-color accent_color #d97745;"));
        assert!(gtk.contains("rgba("));
        assert!(gtk.contains("0.36)"));
        assert!(gtk.contains("0.60)"));

        let qt = render_qt_color_scheme(&pal);
        assert!(qt.contains("[ColorScheme]"));
        assert!(qt.contains("#ffd97745"));
    }
}
