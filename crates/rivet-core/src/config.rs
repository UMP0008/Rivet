use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnimationMode {
    #[default]
    Full,
    Reduced,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlassMaterialPreset {
    #[default]
    Clear,
    Balanced,
    Frosted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub use_wallpaper_accent: bool,
    pub accent_color: String,
    pub font_family: String,
    pub corner_radius: f64,
    pub panel_opacity: f64,
    pub system_theme_sync: bool,
    pub system_opacity: f64,
    pub glass_preset: GlassMaterialPreset,
    pub glass_refraction: f64,
    pub glass_specular: f64,
    pub glass_thickness: f64,
    pub sync_gtk: bool,
    pub sync_qt: bool,
    pub sync_terminals: bool,
    pub sync_btop: bool,
    pub sync_hyprland: bool,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            use_wallpaper_accent: true,
            accent_color: "#d97745".to_string(),
            font_family: "Inter".to_string(),
            corner_radius: 16.0,
            panel_opacity: 0.96,
            system_theme_sync: true,
            system_opacity: 0.86,
            glass_preset: GlassMaterialPreset::Clear,
            glass_refraction: 1.0,
            glass_specular: 1.0,
            glass_thickness: 24.0,
            sync_gtk: true,
            sync_qt: true,
            sync_terminals: true,
            sync_btop: true,
            sync_hyprland: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotchConfig {
    pub font_family: String,
    pub clock_font_family: String,
    pub clock_style: String,
    pub clock_color: String,
    pub clock_size_scale: f64,
    pub visualizer_color: String,
    pub visualizer_sensitivity: f64,
    pub notification_dot_timeout_secs: u64,
    pub show_system_resources: bool,
    pub show_connectivity_icons: bool,
    pub show_lyrics_on_hover: bool,
    pub auto_hide: bool,
}

impl Default for NotchConfig {
    fn default() -> Self {
        Self {
            font_family: "Inter".to_string(),
            clock_font_family: "Inter Display".to_string(),
            clock_style: "modern".to_string(),
            clock_color: "#f2f2f7".to_string(),
            clock_size_scale: 1.0,
            visualizer_color: "#ffffff".to_string(),
            visualizer_sensitivity: 1.0,
            notification_dot_timeout_secs: 25,
            show_system_resources: true,
            show_connectivity_icons: true,
            show_lyrics_on_hover: true,
            auto_hide: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockScreenStyle {
    #[default]
    LiquidGlass,
    Plain,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LockScreenConfig {
    pub style: LockScreenStyle,
    pub clock_rounded: bool,
    pub glass_refraction: f64,
    pub glass_rim_opacity: f64,
    pub glass_thickness: f64,
    pub plain_card_opacity: f64,
    pub font_family: String,
    pub clock_font_family: String,
    pub clock_color: String,
    pub clock_size: f64,
    pub date_color: String,
    pub accent_color: String,
    pub scrim_opacity: f64,
    pub show_media_player: bool,
    pub show_lyrics: bool,
    pub show_account_pill: bool,
    pub show_brand_mark: bool,
    pub greeting: String,
    pub aod_enabled: bool,
    pub aod_timeout_secs: u64,
}

impl Default for LockScreenConfig {
    fn default() -> Self {
        Self {
            style: LockScreenStyle::LiquidGlass,
            clock_rounded: true,
            glass_refraction: 1.0,
            glass_rim_opacity: 1.0,
            glass_thickness: 14.0,
            plain_card_opacity: 0.42,
            font_family: "Inter".to_string(),
            clock_font_family: "Inter Display".to_string(),
            clock_color: "#f7f7fa".to_string(),
            clock_size: 116.0,
            date_color: "#d2d2dc".to_string(),
            accent_color: "#d97745".to_string(),
            scrim_opacity: 0.42,
            show_media_player: true,
            show_lyrics: true,
            show_account_pill: true,
            show_brand_mark: true,
            greeting: String::new(),
            aod_enabled: true,
            aod_timeout_secs: 20,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockConfig {
    pub icon_size: f64,
    pub active_scale: f64,
    pub auto_hide: bool,
    pub show_running_dots: bool,
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            icon_size: 44.0,
            active_scale: 1.22,
            auto_hide: true,
            show_running_dots: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppFinderConfig {
    pub font_family: String,
    pub columns: u32,
    pub accent_glow: bool,
}

impl Default for AppFinderConfig {
    fn default() -> Self {
        Self {
            font_family: "Inter".to_string(),
            columns: 4,
            accent_glow: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputConfig {
    pub touch_ripple_enabled: bool,
    pub touch_ripple_color: String,
    pub gestures_enabled: bool,
    pub two_finger_back: bool,
    pub touch_transform: u8,
    pub touch_offset_x: f64,
    pub touch_offset_y: f64,
    pub hinge_offset_deg: f64,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            touch_ripple_enabled: true,
            touch_ripple_color: "#ffffff".to_string(),
            gestures_enabled: true,
            two_finger_back: true,
            touch_transform: 0,
            touch_offset_x: 0.0,
            touch_offset_y: 0.0,
            hinge_offset_deg: -1.8,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RivetConfig {
    pub animation_mode: AnimationMode,
    pub high_contrast: bool,
    pub ui_scale: f64,
    pub edge_dwell_ms: u32,
    pub preferred_monitor: Option<String>,
    pub theme: ThemeConfig,
    pub notch: NotchConfig,
    pub lock_screen: LockScreenConfig,
    pub dock: DockConfig,
    pub app_finder: AppFinderConfig,
    pub input: InputConfig,
}

impl Default for RivetConfig {
    fn default() -> Self {
        Self {
            animation_mode: AnimationMode::Full,
            high_contrast: false,
            ui_scale: 1.0,
            edge_dwell_ms: 140,
            preferred_monitor: None,
            theme: ThemeConfig::default(),
            notch: NotchConfig::default(),
            lock_screen: LockScreenConfig::default(),
            dock: DockConfig::default(),
            app_finder: AppFinderConfig::default(),
            input: InputConfig::default(),
        }
    }
}

impl RivetConfig {
    pub fn parse_or_default(toml_str: &str) -> (Self, Option<String>) {
        match toml::from_str::<Self>(toml_str) {
            Ok(mut cfg) => {
                cfg.clamp_values();
                (cfg, None)
            }
            Err(err) => (
                Self::default(),
                Some(format!("invalid rivet config, using defaults: {err}")),
            ),
        }
    }

    pub fn clamp_values(&mut self) {
        self.ui_scale = self.ui_scale.clamp(0.75, 2.0);
        self.edge_dwell_ms = self.edge_dwell_ms.clamp(20, 1000);
        self.theme.corner_radius = self.theme.corner_radius.clamp(0.0, 32.0);
        self.theme.panel_opacity = self.theme.panel_opacity.clamp(0.5, 1.0);
        self.theme.system_opacity = self.theme.system_opacity.clamp(0.60, 0.98);
        self.theme.glass_refraction = self.theme.glass_refraction.clamp(0.0, 1.6);
        self.theme.glass_specular = self.theme.glass_specular.clamp(0.2, 1.6);
        self.theme.glass_thickness = self.theme.glass_thickness.clamp(6.0, 44.0);
        self.notch.clock_size_scale = self.notch.clock_size_scale.clamp(0.75, 1.4);
        self.notch.visualizer_sensitivity = self.notch.visualizer_sensitivity.clamp(0.4, 2.5);
        self.notch.notification_dot_timeout_secs =
            self.notch.notification_dot_timeout_secs.clamp(5, 300);
        self.lock_screen.clock_size = self.lock_screen.clock_size.clamp(64.0, 150.0);
        self.lock_screen.glass_thickness = self.lock_screen.glass_thickness.clamp(6.0, 32.0);
        self.lock_screen.scrim_opacity = self.lock_screen.scrim_opacity.clamp(0.0, 0.85);
        self.lock_screen.aod_timeout_secs = self.lock_screen.aod_timeout_secs.clamp(5, 180);
        self.dock.icon_size = self.dock.icon_size.clamp(32.0, 64.0);
        self.dock.active_scale = self.dock.active_scale.clamp(1.0, 1.45);
        self.app_finder.columns = self.app_finder.columns.clamp(3, 6);
        self.input.touch_transform = self.input.touch_transform.min(3);
        self.input.touch_offset_x = self.input.touch_offset_x.clamp(-40.0, 40.0);
        self.input.touch_offset_y = self.input.touch_offset_y.clamp(-40.0, 40.0);
        self.input.hinge_offset_deg = self.input.hinge_offset_deg.clamp(-25.0, 25.0);
    }

    pub fn load() -> Self {
        let Some(path) = default_config_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(content) = fs::read_to_string(path) else {
            return Self::default();
        };
        let (cfg, warn) = Self::parse_or_default(&content);
        if let Some(msg) = warn {
            eprintln!("Rivet: {msg}");
        }
        cfg
    }

    /// Atomically persists the configuration to `~/.config/rivet/config.toml`.
    pub fn save(&self) -> Result<(), String> {
        let Some(path) = default_config_path() else {
            return Err("could not determine config path".to_string());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let body = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        atomic_write_file(&path, &body).map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn atomic_write_file(path: &Path, content: &str) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.toml");
    let tmp = path.with_file_name(format!(".{fname}.{}.{seq}.tmp", std::process::id()));
    if let Err(e) = fs::write(&tmp, content) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Parses `#RRGGBB` or `RRGGBB` into normalized `(r, g, b)` floats in `0.0..=1.0`.
/// Falls back to `fallback` if invalid.
pub fn parse_hex_rgb(hex: &str, fallback: (f64, f64, f64)) -> (f64, f64, f64) {
    let s = hex.trim().trim_start_matches('#');
    if s.len() != 6 {
        return fallback;
    }
    let Ok(r) = u8::from_str_radix(&s[0..2], 16) else {
        return fallback;
    };
    let Ok(g) = u8::from_str_radix(&s[2..4], 16) else {
        return fallback;
    };
    let Ok(b) = u8::from_str_radix(&s[4..6], 16) else {
        return fallback;
    };
    (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0)
}

pub fn default_config_path() -> Option<PathBuf> {
    if let Some(config_home) = std::env::var_os("XDG_CONFIG_HOME")
        && !config_home.is_empty()
    {
        return Some(PathBuf::from(config_home).join("rivet/config.toml"));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".config/rivet/config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_toml_falls_back_to_defaults_with_warning() {
        let (cfg, warn) = RivetConfig::parse_or_default("animation_mode = [broken");
        assert_eq!(cfg.animation_mode, AnimationMode::Full);
        assert_eq!(cfg.edge_dwell_ms, 140);
        assert!(!cfg.high_contrast);
        assert!(warn.is_some());
    }

    #[test]
    fn parses_valid_toml_overrides() {
        let (cfg, warn) = RivetConfig::parse_or_default(
            "animation_mode = \"reduced\"\nhigh_contrast = true\nedge_dwell_ms = 200\n\
             [notch]\nclock_color = \"#d97745\"\nclock_font_family = \"JetBrains Mono\"\n\
             [lock_screen]\nclock_size = 96.0\nshow_lyrics = false\n",
        );
        assert!(warn.is_none());
        assert_eq!(cfg.animation_mode, AnimationMode::Reduced);
        assert!(cfg.high_contrast);
        assert_eq!(cfg.edge_dwell_ms, 200);
        assert_eq!(cfg.notch.clock_color, "#d97745");
        assert_eq!(cfg.notch.clock_font_family, "JetBrains Mono");
        assert_eq!(cfg.lock_screen.clock_size, 96.0);
        assert!(!cfg.lock_screen.show_lyrics);
    }

    #[test]
    fn parses_hex_rgb_cleanly() {
        let (r, g, b) = parse_hex_rgb("#d97745", (1.0, 1.0, 1.0));
        assert!((r - 0xD9 as f64 / 255.0).abs() < 0.001);
        assert!((g - 0x77 as f64 / 255.0).abs() < 0.001);
        assert!((b - 0x45 as f64 / 255.0).abs() < 0.001);
        assert_eq!(parse_hex_rgb("bad", (0.2, 0.3, 0.4)), (0.2, 0.3, 0.4));
    }

    #[test]
    fn lock_screen_style_roundtrips_and_defaults() {
        let (default_cfg, warn) =
            RivetConfig::parse_or_default("[lock_screen]\nclock_size = 90.0\n");
        assert!(warn.is_none());
        assert_eq!(default_cfg.lock_screen.style, LockScreenStyle::LiquidGlass);
        assert!(default_cfg.lock_screen.clock_rounded);
        assert!((default_cfg.lock_screen.glass_refraction - 1.0).abs() < 1e-6);
        assert!((default_cfg.lock_screen.glass_rim_opacity - 1.0).abs() < 1e-6);
        assert!((default_cfg.lock_screen.glass_thickness - 14.0).abs() < 1e-6);
        assert!((default_cfg.lock_screen.plain_card_opacity - 0.42).abs() < 1e-6);

        let mut plain_cfg = default_cfg.clone();
        plain_cfg.lock_screen.style = LockScreenStyle::Plain;
        plain_cfg.lock_screen.clock_rounded = false;
        plain_cfg.lock_screen.plain_card_opacity = 0.55;
        let encoded = toml::to_string(&plain_cfg).expect("serialize config");
        let (decoded, warn2) = RivetConfig::parse_or_default(&encoded);
        assert!(warn2.is_none());
        assert_eq!(decoded.lock_screen.style, LockScreenStyle::Plain);
        assert!(!decoded.lock_screen.clock_rounded);
        assert!((decoded.lock_screen.plain_card_opacity - 0.55).abs() < 1e-6);

        plain_cfg.lock_screen.style = LockScreenStyle::LiquidGlass;
        let encoded_glass = toml::to_string(&plain_cfg).expect("serialize glass config");
        let (decoded_glass, warn3) = RivetConfig::parse_or_default(&encoded_glass);
        assert!(warn3.is_none());
        assert_eq!(
            decoded_glass.lock_screen.style,
            LockScreenStyle::LiquidGlass
        );
    }

    #[test]
    fn theme_glass_material_roundtrips_and_defaults() {
        let (legacy, warn) = RivetConfig::parse_or_default("[theme]\nsystem_opacity = 0.88\n");
        assert!(warn.is_none());
        assert_eq!(legacy.theme.glass_preset, GlassMaterialPreset::Clear);
        assert!((legacy.theme.glass_refraction - 1.0).abs() < 1e-6);
        assert!((legacy.theme.glass_specular - 1.0).abs() < 1e-6);
        assert!((legacy.theme.glass_thickness - 24.0).abs() < 1e-6);

        let mut custom = legacy;
        custom.theme.glass_preset = GlassMaterialPreset::Balanced;
        custom.theme.glass_refraction = 1.35;
        custom.theme.glass_specular = 0.85;
        custom.theme.glass_thickness = 30.0;
        custom.clamp_values();
        let encoded = toml::to_string(&custom).expect("serialize theme config");
        let (decoded, warn2) = RivetConfig::parse_or_default(&encoded);
        assert!(warn2.is_none());
        assert_eq!(decoded.theme.glass_preset, GlassMaterialPreset::Balanced);
        assert!((decoded.theme.glass_refraction - 1.35).abs() < 1e-6);
        assert!((decoded.theme.glass_specular - 0.85).abs() < 1e-6);
        assert!((decoded.theme.glass_thickness - 30.0).abs() < 1e-6);
    }
}
