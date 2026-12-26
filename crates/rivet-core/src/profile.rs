use crate::config::RivetConfig;
use crate::keybinds::KeybindsConfig;
use crate::state::ThemeState;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// A portable, shareable Rivet Theme Profile (`.toml`) bundling shell config,
/// theme accent/wallpaper state, and custom keybinds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RivetProfile {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub config: RivetConfig,
    #[serde(default)]
    pub theme: ThemeState,
    #[serde(default)]
    pub keybinds: Option<KeybindsConfig>,
}

impl RivetProfile {
    pub fn capture_current(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: "Exported Rivet profile".into(),
            config: RivetConfig::load(),
            theme: ThemeState::load(),
            keybinds: Some(KeybindsConfig::load()),
        }
    }

    pub fn apply(&self) -> Result<(), String> {
        let mut cfg = self.config.clone();
        cfg.clamp_values();
        cfg.save()?;
        self.theme.save().map_err(|e| e.to_string())?;
        if let Some(ref kb) = self.keybinds {
            kb.save()?;
        }
        Ok(())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let content =
            toml::to_string_pretty(self).map_err(|e| format!("failed to encode profile: {e}"))?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("failed to create dir: {e}"))?;
        }
        fs::write(path, content).map_err(|e| format!("failed to write profile: {e}"))
    }

    pub fn load_from(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path).map_err(|e| format!("failed to read profile: {e}"))?;
        let mut profile: Self =
            toml::from_str(&raw).map_err(|e| format!("invalid rivet profile: {e}"))?;
        profile.config.clamp_values();
        Ok(profile)
    }

    /// Built-in curated One UI / AMOLED presets for 1-click switching.
    pub fn builtin_presets() -> Vec<Self> {
        let mut amoled = RivetConfig::default();
        amoled.theme.use_wallpaper_accent = false;
        amoled.theme.accent_color = "#66adff".into();
        amoled.theme.corner_radius = 18.0;
        amoled.notch.clock_style = "modern".into();
        amoled.notch.clock_color = "#f2f2f7".into();

        let mut cobalt = RivetConfig::default();
        cobalt.theme.use_wallpaper_accent = false;
        cobalt.theme.accent_color = "#4b7bff".into();
        cobalt.theme.corner_radius = 22.0;
        cobalt.notch.clock_style = "dual_tone".into();
        cobalt.notch.clock_color = "#eef2ff".into();

        let mut amber = RivetConfig::default();
        amber.theme.use_wallpaper_accent = false;
        amber.theme.accent_color = "#e5894b".into();
        amber.theme.corner_radius = 16.0;
        amber.notch.clock_style = "editorial".into();
        amber.notch.clock_color = "#fff5eb".into();

        let mut mono = RivetConfig::default();
        mono.theme.use_wallpaper_accent = false;
        mono.theme.accent_color = "#e6e6eb".into();
        mono.theme.corner_radius = 14.0;
        mono.notch.clock_style = "pro24".into();
        mono.notch.clock_color = "#ffffff".into();

        vec![
            Self {
                name: "AMOLED Midnight".into(),
                description: "Pure black surfaces with crisp sky-blue accents".into(),
                config: amoled,
                theme: ThemeState {
                    active_wallpaper: None,
                    accent_rgb: Some([102, 173, 255]),
                    ..ThemeState::default()
                },
                keybinds: None,
            },
            Self {
                name: "One UI Cobalt".into(),
                description: "Soft pill geometry with vibrant cobalt dual-tone clock".into(),
                config: cobalt,
                theme: ThemeState {
                    active_wallpaper: None,
                    accent_rgb: Some([75, 123, 255]),
                    ..ThemeState::default()
                },
                keybinds: None,
            },
            Self {
                name: "Warm Amber".into(),
                description: "Terracotta warmth with editorial light typography".into(),
                config: amber,
                theme: ThemeState {
                    active_wallpaper: None,
                    accent_rgb: Some([229, 137, 75]),
                    ..ThemeState::default()
                },
                keybinds: None,
            },
            Self {
                name: "Minimal Mono".into(),
                description: "High-contrast monochrome with 24-hour studio clock".into(),
                config: mono,
                theme: ThemeState {
                    active_wallpaper: None,
                    accent_rgb: Some([230, 230, 235]),
                    ..ThemeState::default()
                },
                keybinds: None,
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_presets_roundtrip_toml() {
        let presets = RivetProfile::builtin_presets();
        assert_eq!(presets.len(), 4);
        let encoded = toml::to_string_pretty(&presets[1]).expect("encode");
        let decoded: RivetProfile = toml::from_str(&encoded).expect("decode");
        assert_eq!(decoded.name, "One UI Cobalt");
        assert_eq!(decoded.config.theme.accent_color, "#4b7bff");
        assert_eq!(decoded.theme.accent_rgb, Some([75, 123, 255]));
    }
}
