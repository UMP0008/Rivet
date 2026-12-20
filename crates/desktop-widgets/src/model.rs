//! Persistent layout & full per-widget customization model for Rivet Desktop Widgets.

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
    Custom,
}

impl DesktopWidgetKind {
    pub const ALL: &'static [Self] = &[
        Self::Clock,
        Self::Weather,
        Self::Media,
        Self::Calendar,
        Self::Notes,
        Self::Telemetry,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Clock => "Clock",
            Self::Weather => "Weather",
            Self::Media => "Now Playing",
            Self::Calendar => "Calendar",
            Self::Notes => "Notes",
            Self::Telemetry => "System",
            Self::Custom => "Custom",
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

            (Self::Custom, WidgetSize::Small) => (220.0, 100.0),
            (Self::Custom, WidgetSize::Medium) => (288.0, 132.0),
            (Self::Custom, WidgetSize::Large) => (360.0, 176.0),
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WidgetAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WidgetStyle {
    /// Custom width override (`None` uses preset size).
    pub custom_w: Option<f64>,
    /// Custom height override (`None` uses preset size).
    pub custom_h: Option<f64>,
    /// Background surface hex color.
    pub bg_color: String,
    /// Enable two-tone linear gradient background.
    pub bg_gradient_enabled: bool,
    /// Second gradient stop hex color.
    pub bg_color_2: String,
    /// Gradient angle in degrees (`0..=360`).
    pub bg_gradient_angle: f64,
    /// Background opacity (`0.0` = completely transparent floating text, `1.0` = solid OLED).
    pub bg_opacity: f64,
    /// Corner radius (`0.0..=36.0`).
    pub corner_radius: f64,
    /// Inner content padding (`6.0..=40.0`).
    pub padding: f64,
    /// Optional border stroke thickness (`0.0..=6.0`, default `0.0` borderless).
    pub border_width: f64,
    /// Optional border stroke hex color.
    pub border_color: String,
    /// Optional border opacity (`0.0..=1.0`).
    pub border_opacity: f64,
    /// Subtle drop shadow depth (`0.0..=1.0`).
    pub shadow_strength: f64,
    /// Font family override (`"Inter"` default).
    pub font_family: String,
    /// Font weight (`"Light"`, `"Normal"`, `"Medium"`, `"SemiBold"`, `"Bold"`).
    pub font_weight: String,
    /// Typography scale (`0.7..=1.8`).
    pub font_scale: f64,
    /// Letter spacing in px (`-2.0..=8.0`).
    pub letter_spacing: f64,
    /// Multi-line spacing factor (`0.9..=2.0`).
    pub line_height: f64,
    /// Primary text hex color.
    pub text_color: String,
    /// Primary text opacity (`0.2..=1.0`).
    pub text_opacity: f64,
    /// Optional per-widget accent color (`None` = follow wallpaper accent).
    pub accent_override: Option<String>,
    /// Horizontal alignment for Custom / Notes / Clock widgets.
    pub align: WidgetAlign,
    /// Custom widget header title.
    pub custom_title: String,
    /// Custom widget body template supporting `{time}`, `{time24}`, `{date}`, `{temp}`,
    /// `{weather}`, `{city}`, `{cpu}`, `{ram}`, `{battery}`, `{song}`, `{artist}`.
    pub custom_body: String,
}

impl Default for WidgetStyle {
    fn default() -> Self {
        Self {
            custom_w: None,
            custom_h: None,
            bg_color: "#09090c".to_string(),
            bg_gradient_enabled: false,
            bg_color_2: "#161622".to_string(),
            bg_gradient_angle: 135.0,
            bg_opacity: 0.84,
            corner_radius: 20.0,
            padding: 18.0,
            border_width: 0.0,
            border_color: "#ffffff".to_string(),
            border_opacity: 0.18,
            shadow_strength: 0.0,
            font_family: "Inter".to_string(),
            font_weight: "Bold".to_string(),
            font_scale: 1.0,
            letter_spacing: 0.0,
            line_height: 1.25,
            text_color: "#f7f7fa".to_string(),
            text_opacity: 0.98,
            accent_override: None,
            align: WidgetAlign::Left,
            custom_title: "Custom Widget".to_string(),
            custom_body: "{time} · {temp} {weather}\nCPU {cpu} · RAM {ram}".to_string(),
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
    #[serde(default)]
    pub style: WidgetStyle,
}

impl PlacedDesktopWidget {
    pub fn effective_dimensions(&self) -> (f64, f64) {
        let (dw, dh) = self.kind.dimensions(self.size);
        let w = self.style.custom_w.unwrap_or(dw).clamp(140.0, 680.0);
        let h = self.style.custom_h.unwrap_or(dh).clamp(64.0, 520.0);
        (w, h)
    }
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
                    style: WidgetStyle::default(),
                },
                PlacedDesktopWidget {
                    id: 2,
                    kind: DesktopWidgetKind::Weather,
                    x: 48.0,
                    y: 212.0,
                    size: WidgetSize::Medium,
                    style: WidgetStyle::default(),
                },
            ],
            note_text: "Right-click any widget to edit layout or open Widget Maker.".to_string(),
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
            style: WidgetStyle::default(),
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
            w.style.custom_w = None;
            w.style.custom_h = None;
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
        let id = layout.add_widget(DesktopWidgetKind::Custom, 1920.0, 1080.0);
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
