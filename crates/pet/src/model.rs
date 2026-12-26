use serde::{Deserialize, Deserializer, Serialize};
use std::path::PathBuf;

/// Original Rivet desktop companion identity.
/// Legacy saved states (`"robin"`, `"nami"`) deserialize cleanly to `Rivet`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PetCharacter {
    #[default]
    Rivet,
}

impl<'de> Deserialize<'de> for PetCharacter {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let _ = String::deserialize(deserializer)?;
        Ok(Self::Rivet)
    }
}

impl PetCharacter {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rivet => "Mira",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PetMood {
    Idle,
    Happy,
    Curious,
    Shy,
    Surprised,
    Angry,
    Vibing,
    Sleepy,
}

impl PetMood {
    /// Cycles preview moods on right-click (`None` = automatic reactive behavior).
    pub fn next_preview(current: Option<Self>) -> Option<Self> {
        match current {
            None => Some(Self::Happy),
            Some(Self::Happy) => Some(Self::Curious),
            Some(Self::Curious) => Some(Self::Shy),
            Some(Self::Shy) => Some(Self::Surprised),
            Some(Self::Surprised) => Some(Self::Angry),
            Some(Self::Angry) => Some(Self::Sleepy),
            Some(Self::Sleepy) => Some(Self::Vibing),
            Some(Self::Vibing) => None,
            Some(Self::Idle) => None,
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "idle" | "normal" => Some(Self::Idle),
            "happy" | "joy" | "smile" => Some(Self::Happy),
            "curious" | "thinking" => Some(Self::Curious),
            "shy" | "blush" | "flustered" => Some(Self::Shy),
            "surprised" | "shocked" | "wow" => Some(Self::Surprised),
            "angry" | "annoyed" | "mad" | "pout" => Some(Self::Angry),
            "sleepy" | "tired" => Some(Self::Sleepy),
            "vibing" | "excited" | "music" => Some(Self::Vibing),
            _ => None,
        }
    }

    pub fn preview_line(self) -> &'static str {
        match self {
            Self::Idle => "Just chilling~",
            Self::Happy => "Nice to see you again~",
            Self::Curious => "Hm? Need something?",
            Self::Shy => "W-wait, don't stare like that...",
            Self::Surprised => "Whoa, really?!",
            Self::Angry => "Hey! Watch it, okay?",
            Self::Sleepy => "Getting a little sleepy... Zz",
            Self::Vibing => "Ooh, this track hits!!",
        }
    }
}

/// Three-stage blink phase for smooth, natural eyelid motion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlinkPhase {
    Open,
    Half,
    Closed,
}

/// Deterministic pseudo-random blink controller with natural intervals and occasional double-blinks.
#[derive(Clone, Debug)]
pub struct BlinkController {
    next_blink_at: f64,
    blink_start: Option<f64>,
    double_blink: bool,
    seed: u64,
}

impl BlinkController {
    pub fn new() -> Self {
        Self {
            next_blink_at: 3.1,
            blink_start: None,
            double_blink: false,
            seed: 0x5EED_CAFE_1234_5678,
        }
    }

    fn next_unit(&mut self) -> f64 {
        // Simple xorshift64* for lightweight deterministic jitter (no rand crate needed).
        let mut x = self.seed;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.seed = x;
        let val = x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11;
        (val as f64) / ((1u64 << 53) as f64)
    }

    pub fn update(&mut self, t: f64, suppress: bool) -> BlinkPhase {
        if suppress {
            self.blink_start = None;
            return BlinkPhase::Open;
        }

        if let Some(start) = self.blink_start {
            let dt = t - start;
            // Single blink duration: 0.16s (half 0..0.035, closed 0.035..0.115, half 0.115..0.16)
            if dt < 0.035 {
                return BlinkPhase::Half;
            } else if dt < 0.115 {
                return BlinkPhase::Closed;
            } else if dt < 0.16 {
                return BlinkPhase::Half;
            } else {
                self.blink_start = None;
                if self.double_blink {
                    self.double_blink = false;
                    self.next_blink_at = t + 0.14;
                } else {
                    let interval = 2.6 + self.next_unit() * 2.9;
                    self.next_blink_at = t + interval;
                    self.double_blink = self.next_unit() < 0.20;
                }
                return BlinkPhase::Open;
            }
        }

        if t >= self.next_blink_at {
            self.blink_start = Some(t);
            return BlinkPhase::Half;
        }

        BlinkPhase::Open
    }
}

impl Default for BlinkController {
    fn default() -> Self {
        Self::new()
    }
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
            character: PetCharacter::Rivet,
            x: 1640,
            y: 780,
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
    fn migrates_legacy_character_states_to_rivet() {
        let robin: PetState =
            serde_json::from_str(r#"{"enabled":true,"character":"robin","x":120,"y":240}"#)
                .expect("legacy robin state should deserialize");
        assert_eq!(robin.character, PetCharacter::Rivet);
        assert_eq!((robin.x, robin.y), (120, 240));

        let nami: PetState =
            serde_json::from_str(r#"{"enabled":false,"character":"nami","x":50,"y":60}"#)
                .expect("legacy nami state should deserialize");
        assert_eq!(nami.character, PetCharacter::Rivet);
        assert!(!nami.enabled);
    }

    #[test]
    fn blink_controller_transitions_smoothly() {
        let mut blink = BlinkController::new();
        assert_eq!(blink.update(0.5, false), BlinkPhase::Open);
        assert_eq!(blink.update(3.11, false), BlinkPhase::Half);
        assert_eq!(blink.update(3.16, false), BlinkPhase::Closed);
        assert_eq!(blink.update(3.24, false), BlinkPhase::Half);
        assert_eq!(blink.update(3.30, false), BlinkPhase::Open);
        assert_eq!(blink.update(3.16, true), BlinkPhase::Open);
    }

    #[test]
    fn preview_mood_cycle_wraps_to_auto() {
        let m1 = PetMood::next_preview(None);
        assert_eq!(m1, Some(PetMood::Happy));
        let m2 = PetMood::next_preview(m1);
        assert_eq!(m2, Some(PetMood::Curious));
        let m3 = PetMood::next_preview(m2);
        assert_eq!(m3, Some(PetMood::Shy));
        let m4 = PetMood::next_preview(m3);
        assert_eq!(m4, Some(PetMood::Surprised));
        let m5 = PetMood::next_preview(m4);
        assert_eq!(m5, Some(PetMood::Angry));
        let m6 = PetMood::next_preview(m5);
        assert_eq!(m6, Some(PetMood::Sleepy));
        let m7 = PetMood::next_preview(m6);
        assert_eq!(m7, Some(PetMood::Vibing));
        assert_eq!(PetMood::next_preview(m7), None);
    }
}
