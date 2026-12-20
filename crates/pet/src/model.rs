use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PetCharacter {
    #[default]
    Robin,
    Nami,
}

impl PetCharacter {
    pub fn next(self) -> Self {
        match self {
            Self::Robin => Self::Nami,
            Self::Nami => Self::Robin,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Robin => "Nico Robin",
            Self::Nami => "Nami",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PetMood {
    Idle,
    Happy,
    Vibing,
    Sleepy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PetState {
    pub enabled: bool,
    pub character: PetCharacter,
    pub x: i32,
    pub y: i32,
}

impl Default for PetState {
    fn default() -> Self {
        Self {
            enabled: true,
            character: PetCharacter::Robin,
            x: 1690,
            y: 840,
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
    fn cycles_anime_girl_characters() {
        assert_eq!(PetCharacter::Robin.next(), PetCharacter::Nami);
        assert_eq!(PetCharacter::Nami.next(), PetCharacter::Robin);
        assert_eq!(PetCharacter::Robin.label(), "Nico Robin");
        assert_eq!(PetCharacter::Nami.label(), "Nami");
    }
}
