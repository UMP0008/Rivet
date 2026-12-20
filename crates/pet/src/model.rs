use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PetSpecies {
    #[default]
    Neko,
    Kitsune,
    Slime,
    Ghost,
}

impl PetSpecies {
    pub fn next(self) -> Self {
        match self {
            Self::Neko => Self::Kitsune,
            Self::Kitsune => Self::Slime,
            Self::Slime => Self::Ghost,
            Self::Ghost => Self::Neko,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Neko => "Neko",
            Self::Kitsune => "Kitsune",
            Self::Slime => "Slime",
            Self::Ghost => "Ghost",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PetAnchor {
    #[default]
    Desktop,
    Notch,
}

impl PetAnchor {
    pub fn toggle(self) -> Self {
        match self {
            Self::Desktop => Self::Notch,
            Self::Notch => Self::Desktop,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PetMood {
    Idle,
    Happy,
    Vibing,
    Sleepy,
    Charging,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PetState {
    pub enabled: bool,
    pub name: String,
    pub species: PetSpecies,
    pub anchor: PetAnchor,
}

impl Default for PetState {
    fn default() -> Self {
        Self {
            enabled: false,
            name: "Kuro".into(),
            species: PetSpecies::Neko,
            anchor: PetAnchor::Desktop,
        }
    }
}

impl PetState {
    fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state"))
            })?;
        Some(base.join("rivet").join("pet-state.json"))
    }

    pub fn load() -> Self {
        let Some(p) = Self::path() else {
            return Self::default();
        };
        std::fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(p) = Self::path() else {
            return;
        };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = p.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(tmp, p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_pet_species_and_anchors() {
        assert_eq!(PetSpecies::Neko.next(), PetSpecies::Kitsune);
        assert_eq!(PetSpecies::Ghost.next(), PetSpecies::Neko);
        assert_eq!(PetAnchor::Desktop.toggle(), PetAnchor::Notch);
        assert_eq!(PetAnchor::Notch.toggle(), PetAnchor::Desktop);
    }
}
