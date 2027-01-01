use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeybindCategory {
    RivetShell,
    Capture,
    Custom,
}

impl KeybindCategory {
    pub fn title(self) -> &'static str {
        match self {
            Self::RivetShell => "Rivet Shell",
            Self::Capture => "Screenshot & Recording",
            Self::Custom => "Custom Shortcuts",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeybindEntry {
    pub id: String,
    pub label: String,
    pub category: KeybindCategory,
    /// Modifier list using canonical Hyprland names: `SUPER`, `CTRL`, `ALT`, `SHIFT`.
    pub mods: Vec<String>,
    /// Hyprland keysym (e.g. `Tab`, `W`, `L`, `Print`, `Return`, `Q`).
    pub key: String,
    /// Shell command executed when triggered.
    pub command: String,
    pub enabled: bool,
    /// If true, triggers on key release (e.g. single-key Super tap).
    pub release: bool,
}

impl Default for KeybindEntry {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            category: KeybindCategory::Custom,
            mods: Vec::new(),
            key: String::new(),
            command: String::new(),
            enabled: true,
            release: false,
        }
    }
}

impl KeybindEntry {
    /// Returns a canonical lookup key for duplicate/conflict detection.
    pub fn combo_signature(&self) -> String {
        let mut mods: Vec<String> = self
            .mods
            .iter()
            .map(|m| m.trim().to_ascii_uppercase())
            .filter(|m| !m.is_empty())
            .collect();
        mods.sort();
        mods.dedup();
        let k = self.key.trim().to_ascii_lowercase();
        let rel = if self.release { ":rel" } else { "" };
        if mods.is_empty() {
            format!("{k}{rel}")
        } else {
            format!("{}+{k}{rel}", mods.join("+"))
        }
    }

    /// Human-readable display label (e.g. `"Super + Alt + W"`).
    pub fn display_combo(&self) -> String {
        if self.key.trim().is_empty() {
            return "Unassigned".into();
        }
        let mut parts: Vec<String> = self
            .mods
            .iter()
            .map(|m| pretty_mod(m))
            .filter(|m| !m.is_empty())
            .collect();
        parts.push(pretty_key(&self.key));
        let mut s = parts.join(" + ");
        if self.release {
            s.push_str(" (tap)");
        }
        s
    }

    /// Hyprland Lua combo string (e.g. `"SUPER + ALT + W"`).
    pub fn hypr_lua_combo(&self) -> String {
        let mut parts: Vec<String> = self
            .mods
            .iter()
            .map(|m| m.trim().to_ascii_uppercase())
            .filter(|m| !m.is_empty())
            .collect();
        parts.push(self.key.trim().to_string());
        parts.join(" + ")
    }
}

fn pretty_mod(m: &str) -> String {
    match m.trim().to_ascii_uppercase().as_str() {
        "SUPER" | "MOD4" => "Super".into(),
        "CTRL" | "CONTROL" => "Ctrl".into(),
        "ALT" | "MOD1" => "Alt".into(),
        "SHIFT" => "Shift".into(),
        other => other.to_string(),
    }
}

fn pretty_key(k: &str) -> String {
    match k.trim() {
        "SUPER_L" | "Super_L" => "Super".into(),
        "Return" => "Enter".into(),
        "BackSpace" => "Backspace".into(),
        "space" => "Space".into(),
        other if other.len() == 1 => other.to_ascii_uppercase(),
        other => other.to_string(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeybindsConfig {
    pub binds: Vec<KeybindEntry>,
}

impl Default for KeybindsConfig {
    fn default() -> Self {
        let bin = |name: &str| {
            std::env::var_os("HOME")
                .map(|h| format!("{}/.local/bin/{name}", PathBuf::from(h).display()))
                .unwrap_or_else(|| name.to_string())
        };
        let rivetctl = bin("rivetctl");
        let shot = bin("rivet-screenshot");

        Self {
            binds: vec![
                KeybindEntry {
                    id: "app-finder".into(),
                    label: "Toggle Application Finder".into(),
                    category: KeybindCategory::RivetShell,
                    mods: vec!["SUPER".into(), "SHIFT".into()],
                    key: "A".into(),
                    command: format!("{rivetctl} toggle app-finder"),
                    enabled: true,
                    release: false,
                },
                KeybindEntry {
                    id: "overview".into(),
                    label: "Toggle Workspace Overview".into(),
                    category: KeybindCategory::RivetShell,
                    mods: vec!["SUPER".into()],
                    key: "Tab".into(),
                    command: format!("{rivetctl} toggle overview"),
                    enabled: true,
                    release: false,
                },
                KeybindEntry {
                    id: "wallpaper-switcher".into(),
                    label: "Toggle Wallpaper Switcher".into(),
                    category: KeybindCategory::RivetShell,
                    mods: vec!["SUPER".into(), "ALT".into()],
                    key: "W".into(),
                    command: format!("{rivetctl} toggle wallpaper"),
                    enabled: true,
                    release: false,
                },
                KeybindEntry {
                    id: "system-controls".into(),
                    label: "Toggle System Controls".into(),
                    category: KeybindCategory::RivetShell,
                    mods: vec!["SUPER".into(), "ALT".into()],
                    key: "C".into(),
                    command: format!("{rivetctl} toggle controls"),
                    enabled: true,
                    release: false,
                },
                KeybindEntry {
                    id: "lock-screen".into(),
                    label: "Lock Screen".into(),
                    category: KeybindCategory::RivetShell,
                    mods: vec!["SUPER".into()],
                    key: "L".into(),
                    command: format!("{rivetctl} lock"),
                    enabled: true,
                    release: false,
                },
                KeybindEntry {
                    id: "companion-pet".into(),
                    label: "Toggle Mira Companion".into(),
                    category: KeybindCategory::RivetShell,
                    mods: vec!["SUPER".into(), "ALT".into()],
                    key: "P".into(),
                    command: format!("{rivetctl} toggle pet"),
                    enabled: true,
                    release: false,
                },
                KeybindEntry {
                    id: "screenshot-region".into(),
                    label: "Region Screenshot".into(),
                    category: KeybindCategory::Capture,
                    mods: vec!["SUPER".into(), "SHIFT".into()],
                    key: "S".into(),
                    command: shot.clone(),
                    enabled: true,
                    release: false,
                },
                KeybindEntry {
                    id: "screenshot-full".into(),
                    label: "Full Screen Screenshot".into(),
                    category: KeybindCategory::Capture,
                    mods: vec!["SHIFT".into()],
                    key: "Print".into(),
                    command: format!("{shot} --full"),
                    enabled: true,
                    release: false,
                },
                KeybindEntry {
                    id: "record-screen".into(),
                    label: "Toggle Screen Recording".into(),
                    category: KeybindCategory::Capture,
                    mods: vec!["SUPER".into(), "ALT".into()],
                    key: "R".into(),
                    command: format!("{rivetctl} record screen"),
                    enabled: true,
                    release: false,
                },
                KeybindEntry {
                    id: "record-region".into(),
                    label: "Toggle Region Recording".into(),
                    category: KeybindCategory::Capture,
                    mods: vec!["SUPER".into(), "ALT".into(), "SHIFT".into()],
                    key: "R".into(),
                    command: format!("{rivetctl} record screen --region"),
                    enabled: true,
                    release: false,
                },
                KeybindEntry {
                    id: "record-voice".into(),
                    label: "Toggle Voice Recording".into(),
                    category: KeybindCategory::Capture,
                    mods: vec!["SUPER".into(), "ALT".into()],
                    key: "V".into(),
                    command: format!("{rivetctl} record voice"),
                    enabled: true,
                    release: false,
                },
            ],
        }
    }
}

impl KeybindsConfig {
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("rivet").join("keybinds.toml"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::default_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        if let Ok(raw) = std::fs::read_to_string(path)
            && let Ok(cfg) = toml::from_str::<Self>(&raw)
            && !cfg.binds.is_empty()
        {
            return cfg;
        }
        Self::default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::default_path().ok_or_else(|| "HOME not set".to_string())?;
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
        }
        let body = toml::to_string_pretty(self).map_err(|e| format!("serialize failed: {e}"))?;
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("keybinds.toml");
        let tmp = path.with_file_name(format!(".{fname}.{}.{seq}.tmp", std::process::id()));
        if let Err(e) = std::fs::write(&tmp, body) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("write failed: {e}"));
        }
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("rename failed: {e}"));
        }
        Ok(())
    }

    /// Returns a map of `bind.id -> conflicting bind label` for any duplicate enabled combos.
    pub fn find_conflicts(&self) -> HashMap<String, String> {
        let mut by_sig: HashMap<String, Vec<&KeybindEntry>> = HashMap::new();
        for b in &self.binds {
            if !b.enabled || b.key.trim().is_empty() {
                continue;
            }
            by_sig.entry(b.combo_signature()).or_default().push(b);
        }
        let mut conflicts = HashMap::new();
        for group in by_sig.values() {
            if group.len() > 1 {
                for b in group {
                    if let Some(other) = group.iter().find(|o| o.id != b.id) {
                        conflicts.insert(b.id.clone(), other.label.clone());
                    }
                }
            }
        }
        conflicts
    }

    /// Generates a self-contained Hyprland Lua keybinds file (`rivet-keybinds.lua`).
    pub fn render_hyprland_lua(&self) -> String {
        let mut out = String::from(
            "-- Auto-generated by Rivet Settings (Keybinds). Edits here will be overwritten.\n\n",
        );
        for b in &self.binds {
            if !b.enabled || b.key.trim().is_empty() || b.command.trim().is_empty() {
                continue;
            }
            let combo = escape_lua(&b.hypr_lua_combo());
            let cmd = escape_lua(b.command.trim());
            if b.release {
                out.push_str(&format!(
                    "hl.bind(\"{combo}\", hl.dsp.exec_cmd(\"{cmd}\"), {{ release = true }})\n"
                ));
            } else {
                out.push_str(&format!(
                    "hl.bind(\"{combo}\", hl.dsp.exec_cmd(\"{cmd}\"))\n"
                ));
            }
        }
        out
    }

    /// Generates a self-contained standard Hyprland conf file (`rivet-keybinds.conf`).
    pub fn render_hyprland_conf(&self) -> String {
        let mut out = String::from(
            "# Auto-generated by Rivet Settings (Keybinds). Edits here will be overwritten.\n\n",
        );
        for b in &self.binds {
            if !b.enabled || b.key.trim().is_empty() || b.command.trim().is_empty() {
                continue;
            }
            let kw = if b.release { "bindr" } else { "bind" };
            let mods = b
                .mods
                .iter()
                .map(|m| m.trim().to_ascii_uppercase())
                .filter(|m| !m.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let key = b.key.trim();
            let cmd = b.command.trim();
            out.push_str(&format!("{kw} = {mods}, {key}, exec, {cmd}\n"));
        }
        out
    }
}

fn escape_lua(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_conflicting_enabled_keybinds() {
        let mut cfg = KeybindsConfig::default();
        cfg.binds.push(KeybindEntry {
            id: "dup".into(),
            label: "Duplicate Overview".into(),
            category: KeybindCategory::Custom,
            mods: vec!["SUPER".into()],
            key: "Tab".into(),
            command: "kitty".into(),
            enabled: true,
            release: false,
        });
        let conflicts = cfg.find_conflicts();
        assert!(conflicts.contains_key("overview"));
        assert!(conflicts.contains_key("dup"));
    }

    #[test]
    fn renders_valid_hyprland_lua_and_conf() {
        let cfg = KeybindsConfig {
            binds: vec![
                KeybindEntry {
                    id: "term".into(),
                    label: "Terminal".into(),
                    category: KeybindCategory::Custom,
                    mods: vec!["SUPER".into()],
                    key: "Return".into(),
                    command: "kitty".into(),
                    enabled: true,
                    release: false,
                },
                KeybindEntry {
                    id: "disabled".into(),
                    label: "Disabled".into(),
                    category: KeybindCategory::Custom,
                    mods: vec!["SUPER".into()],
                    key: "X".into(),
                    command: "false".into(),
                    enabled: false,
                    release: false,
                },
            ],
        };
        let lua = cfg.render_hyprland_lua();
        assert!(lua.contains("hl.bind(\"SUPER + Return\", hl.dsp.exec_cmd(\"kitty\"))"));
        assert!(!lua.contains("Disabled"));

        let conf = cfg.render_hyprland_conf();
        assert!(conf.contains("bind = SUPER, Return, exec, kitty"));
        assert!(!conf.contains("false"));
    }
}
