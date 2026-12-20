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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RivetConfig {
    pub animation_mode: AnimationMode,
    pub high_contrast: bool,
    pub ui_scale: f64,
    pub edge_dwell_ms: u32,
}

impl Default for RivetConfig {
    fn default() -> Self {
        Self {
            animation_mode: AnimationMode::Full,
            high_contrast: false,
            ui_scale: 1.0,
            edge_dwell_ms: 140,
        }
    }
}

impl RivetConfig {
    pub fn parse_or_default(toml_str: &str) -> (Self, Option<String>) {
        match toml::from_str::<Self>(toml_str) {
            Ok(mut cfg) => {
                cfg.ui_scale = cfg.ui_scale.clamp(0.75, 2.0);
                cfg.edge_dwell_ms = cfg.edge_dwell_ms.clamp(20, 1000);
                (cfg, None)
            }
            Err(err) => (
                Self::default(),
                Some(format!("invalid rivet config, using defaults: {err}")),
            ),
        }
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
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, body).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        Ok(())
    }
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
            "animation_mode = \"reduced\"\nhigh_contrast = true\nedge_dwell_ms = 200\n",
        );
        assert!(warn.is_none());
        assert_eq!(cfg.animation_mode, AnimationMode::Reduced);
        assert!(cfg.high_contrast);
        assert_eq!(cfg.edge_dwell_ms, 200);
    }
}
