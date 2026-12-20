//! Persistent layout & state model for Rivet Custom Desktop Widgets.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesktopWidgetKind {
    Clock,
    Weather,
    Media,
    Calendar,
    Notes,
    Telemetry,
}

impl DesktopWidgetKind {
    pub const ALL: &'static [Self] = &[
        Self::Clock,
        Self::Weather,
        Self::Media,
        Self::Calendar,
        Self::Notes,
        Self::Telemetry,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Clock => "Clock",
            Self::Weather => "Weather",
            Self::Media => "Now Playing",
            Self::Calendar => "Calendar",
            Self::Notes => "Notes",
            Self::Telemetry => "System",
        }
    }

    pub fn dimensions(self, size: WidgetSize) -> (f64, f64) {
        match (self, size) {
            (Self::Clock, WidgetSize::Small) => (210.0, 96.0),
            (Self::Clock, WidgetSize::Medium) => (276.0, 122.0),
            (Self::Clock, WidgetSize::Large) => (348.0, 152.0),

            (Self::Weather, WidgetSize::Small) => (196.0, 92.0),
            (Self::Weather, WidgetSize::Medium) => (256.0, 114.0),
            (Self::Weather, WidgetSize::Large) => (310.0, 134.0),

            (Self::Media, WidgetSize::Small) => (268.0, 82.0),
            (Self::Media, WidgetSize::Medium) => (328.0, 96.0),
            (Self::Media, WidgetSize::Large) => (388.0, 112.0),

            (Self::Calendar, WidgetSize::Small) => (224.0, 206.0),
            (Self::Calendar, WidgetSize::Medium) => (256.0, 232.0),
            (Self::Calendar, WidgetSize::Large) => (292.0, 260.0),

            (Self::Notes, WidgetSize::Small) => (230.0, 136.0),
            (Self::Notes, WidgetSize::Medium) => (284.0, 174.0),
            (Self::Notes, WidgetSize::Large) => (340.0, 224.0),

            (Self::Telemetry, WidgetSize::Small) => (208.0, 88.0),
            (Self::Telemetry, WidgetSize::Medium) => (264.0, 108.0),
            (Self::Telemetry, WidgetSize::Large) => (320.0, 126.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WidgetSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl WidgetSize {
    pub fn next(self) -> Self {
        match self {
            Self::Small => Self::Medium,
            Self::Medium => Self::Large,
            Self::Large => Self::Small,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Small => "S",
            Self::Medium => "M",
            Self::Large => "L",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlacedDesktopWidget {
    pub id: u64,
    pub kind: DesktopWidgetKind,
    pub x: f64,
    pub y: f64,
    pub size: WidgetSize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopWidgetsLayout {
    pub enabled: bool,
    pub widgets: Vec<PlacedDesktopWidget>,
    pub note_text: String,
    next_id: u64,
}

impl Default for DesktopWidgetsLayout {
    fn default() -> Self {
        Self {
            enabled: true,
            widgets: vec![
                PlacedDesktopWidget {
                    id: 1,
                    kind: DesktopWidgetKind::Clock,
                    x: 48.0,
                    y: 72.0,
                    size: WidgetSize::Medium,
                },
                PlacedDesktopWidget {
                    id: 2,
                    kind: DesktopWidgetKind::Weather,
                    x: 48.0,
                    y: 212.0,
                    size: WidgetSize::Medium,
                },
            ],
            note_text: "Right-click any widget to edit layout or add more.".to_string(),
            next_id: 3,
        }
    }
}

impl DesktopWidgetsLayout {
    pub fn load() -> Self {
        let Some(path) = state_path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = state_path() else {
            return Err("no state path".to_string());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let body = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, body).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn add_widget(&mut self, kind: DesktopWidgetKind, mon_w: f64, mon_h: f64) -> u64 {
        let id = self.next_id.max(
            self.widgets
                .iter()
                .map(|w| w.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1),
        );
        self.next_id = id + 1;
        let (w, h) = kind.dimensions(WidgetSize::Medium);
        let offset = (self.widgets.len() as f64 * 28.0) % 240.0;
        let x = ((mon_w * 0.5 - w * 0.5 + offset).clamp(24.0, (mon_w - w - 24.0).max(24.0))
            / 12.0)
            .round()
            * 12.0;
        let y = ((mon_h * 0.25 + offset).clamp(64.0, (mon_h - h - 96.0).max(64.0)) / 12.0).round()
            * 12.0;
        self.widgets.push(PlacedDesktopWidget {
            id,
            kind,
            x,
            y,
            size: WidgetSize::Medium,
        });
        id
    }

    pub fn remove_widget(&mut self, id: u64) -> bool {
        let before = self.widgets.len();
        self.widgets.retain(|w| w.id != id);
        self.widgets.len() != before
    }

    pub fn cycle_size(&mut self, id: u64) -> bool {
        if let Some(w) = self.widgets.iter_mut().find(|w| w.id == id) {
            w.size = w.size.next();
            return true;
        }
        false
    }
}

fn state_path() -> Option<PathBuf> {
    if let Some(state_home) = std::env::var_os("XDG_STATE_HOME")
        && !state_home.is_empty()
    {
        return Some(PathBuf::from(state_home).join("rivet/desktop-widgets.json"));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".local/state/rivet/desktop-widgets.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_resizes_and_removes_widgets() {
        let mut layout = DesktopWidgetsLayout::default();
        let initial = layout.widgets.len();
        let id = layout.add_widget(DesktopWidgetKind::Calendar, 1920.0, 1080.0);
        assert_eq!(layout.widgets.len(), initial + 1);
        assert!(layout.cycle_size(id));
        assert_eq!(
            layout.widgets.iter().find(|w| w.id == id).unwrap().size,
            WidgetSize::Large
        );
        assert!(layout.remove_widget(id));
        assert_eq!(layout.widgets.len(), initial);
    }
}
