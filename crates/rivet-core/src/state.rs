use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const MAX_RECENT: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FinderState {
    pub favourites: Vec<String>,
    pub recent: Vec<String>,
}

impl FinderState {
    pub fn load() -> Self {
        let Some(path) = default_state_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(content) = fs::read_to_string(path) else {
            return Self::default();
        };
        Self::parse(&content)
    }

    pub fn save(&self) -> io::Result<()> {
        let Some(path) = default_state_path() else {
            return Ok(());
        };
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_name = format!(
            "{}.tmp",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("finder-state")
        );
        let tmp_path = path.with_file_name(tmp_name);
        fs::write(&tmp_path, self.serialize())?;
        fs::rename(&tmp_path, path)
    }

    pub fn is_favourite(&self, app_id: &str) -> bool {
        self.favourites.iter().any(|id| id == app_id)
    }

    /// Toggles favourite status and returns the new state (`true` if now favourited).
    pub fn toggle_favourite(&mut self, app_id: &str) -> bool {
        if let Some(pos) = self.favourites.iter().position(|id| id == app_id) {
            self.favourites.remove(pos);
            false
        } else {
            self.favourites.push(app_id.to_string());
            true
        }
    }

    pub fn record_launch(&mut self, app_id: &str) {
        self.recent.retain(|id| id != app_id);
        self.recent.insert(0, app_id.to_string());
        self.recent.truncate(MAX_RECENT);
    }

    fn parse(content: &str) -> Self {
        let mut state = Self::default();
        for line in content.lines() {
            let line = line.trim();
            if let Some(id) = line.strip_prefix("fav:") {
                let id = id.trim();
                if !id.is_empty() && !state.is_favourite(id) {
                    state.favourites.push(id.to_string());
                }
            } else if let Some(id) = line.strip_prefix("recent:") {
                let id = id.trim();
                if !id.is_empty()
                    && state.recent.len() < MAX_RECENT
                    && !state.recent.iter().any(|r| r == id)
                {
                    state.recent.push(id.to_string());
                }
            }
        }
        state
    }

    fn serialize(&self) -> String {
        let mut out = String::new();
        for id in &self.favourites {
            out.push_str("fav:");
            out.push_str(id);
            out.push('\n');
        }
        for id in &self.recent {
            out.push_str("recent:");
            out.push_str(id);
            out.push('\n');
        }
        out
    }
}

fn default_state_path() -> Option<PathBuf> {
    if let Some(state_home) = std::env::var_os("XDG_STATE_HOME")
        && !state_home.is_empty()
    {
        return Some(PathBuf::from(state_home).join("rivet/finder-state"));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".local/state/rivet/finder-state"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClockStyle {
    #[default]
    Modern,
    DualTone,
    Editorial,
    Pro24,
}

impl ClockStyle {
    pub fn next(self) -> Self {
        match self {
            Self::Modern => Self::DualTone,
            Self::DualTone => Self::Editorial,
            Self::Editorial => Self::Pro24,
            Self::Pro24 => Self::Modern,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Modern => "Modern",
            Self::DualTone => "Dual Tone",
            Self::Editorial => "Editorial",
            Self::Pro24 => "24H Pro",
        }
    }

    pub fn from_str_id(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "dual-tone" | "dualtone" | "dual" => Self::DualTone,
            "editorial" => Self::Editorial,
            "pro24" | "24h" | "mono" => Self::Pro24,
            _ => Self::Modern,
        }
    }

    pub fn as_str_id(self) -> &'static str {
        match self {
            Self::Modern => "modern",
            Self::DualTone => "dual-tone",
            Self::Editorial => "editorial",
            Self::Pro24 => "pro24",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ThemeState {
    pub active_wallpaper: Option<String>,
    pub accent_rgb: Option<[u8; 3]>,
    pub clock_style: ClockStyle,
}

impl ThemeState {
    pub fn load() -> Self {
        let Some(path) = default_theme_state_path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let Some(path) = default_theme_state_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_path = path.with_file_name("theme-state.json.tmp");
        let data = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        fs::write(&tmp_path, data)?;
        fs::rename(&tmp_path, path)
    }
}

fn default_theme_state_path() -> Option<PathBuf> {
    if let Some(state_home) = std::env::var_os("XDG_STATE_HOME")
        && !state_home.is_empty()
    {
        return Some(PathBuf::from(state_home).join("rivet/theme-state.json"));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".local/state/rivet/theme-state.json"))
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PinnedDockApp {
    pub class_key: String,
    pub desktop_id: Option<String>,
    pub display_name: String,
    pub icon_hint: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DockState {
    pub pinned: Vec<PinnedDockApp>,
}

impl DockState {
    pub fn load() -> Self {
        let Some(path) = default_dock_state_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let Some(path) = default_dock_state_path() else {
            return Ok(());
        };
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_path = path.with_file_name("dock-state.json.tmp");
        let data = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        fs::write(&tmp_path, data)?;
        fs::rename(&tmp_path, path)
    }
}

fn default_dock_state_path() -> Option<PathBuf> {
    if let Some(state_home) = std::env::var_os("XDG_STATE_HOME")
        && !state_home.is_empty()
    {
        return Some(PathBuf::from(state_home).join("rivet/dock-state.json"));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".local/state/rivet/dock-state.json"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ControlTileId {
    Wifi,
    Bluetooth,
    NightLight,
    WindowMode,
    MuteAudio,
    MicMute,
    PowerProfile,
    Caffeine,
    DoNotDisturb,
    TabletMode,
    Screenshot,
    ScreenRecord,
    VoiceRecord,
    Wallpapers,
    VolumeSlider,
    BrightnessSlider,
    NightLightSlider,
}

impl ControlTileId {
    pub const ALL: &'static [ControlTileId] = &[
        Self::Wifi,
        Self::Bluetooth,
        Self::NightLight,
        Self::WindowMode,
        Self::MuteAudio,
        Self::MicMute,
        Self::PowerProfile,
        Self::Caffeine,
        Self::DoNotDisturb,
        Self::TabletMode,
        Self::Screenshot,
        Self::ScreenRecord,
        Self::VoiceRecord,
        Self::Wallpapers,
        Self::VolumeSlider,
        Self::BrightnessSlider,
        Self::NightLightSlider,
    ];

    pub fn is_slider(self) -> bool {
        matches!(
            self,
            Self::VolumeSlider | Self::BrightnessSlider | Self::NightLightSlider
        )
    }

    pub fn default_span(self) -> (u8, u8) {
        match self {
            Self::Wifi | Self::Bluetooth => (2, 1),
            Self::VolumeSlider | Self::BrightnessSlider | Self::NightLightSlider => (4, 1),
            _ => (1, 1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ControlWidget {
    pub id: ControlTileId,
    pub col_span: u8,
    pub row_span: u8,
}

impl ControlWidget {
    pub fn new(id: ControlTileId, col_span: u8, row_span: u8) -> Self {
        Self {
            id,
            col_span: col_span.clamp(1, 4),
            row_span: row_span.clamp(1, 3),
        }
    }
}

fn default_night_light_temp() -> u16 {
    4200
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ControlsLayoutState {
    pub widgets: Vec<ControlWidget>,
    #[serde(default = "default_night_light_temp")]
    pub night_light_temp: u16,
}

impl Default for ControlsLayoutState {
    fn default() -> Self {
        Self {
            widgets: vec![
                ControlWidget::new(ControlTileId::Wifi, 2, 1),
                ControlWidget::new(ControlTileId::Bluetooth, 2, 1),
                ControlWidget::new(ControlTileId::NightLight, 1, 1),
                ControlWidget::new(ControlTileId::WindowMode, 1, 1),
                ControlWidget::new(ControlTileId::PowerProfile, 1, 1),
                ControlWidget::new(ControlTileId::Wallpapers, 1, 1),
                ControlWidget::new(ControlTileId::VolumeSlider, 4, 1),
                ControlWidget::new(ControlTileId::BrightnessSlider, 4, 1),
            ],
            night_light_temp: default_night_light_temp(),
        }
    }
}

impl ControlsLayoutState {
    pub fn load() -> Self {
        let Some(path) = default_controls_layout_path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let Some(path) = default_controls_layout_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_path = path.with_file_name("controls-layout.json.tmp");
        let data = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        fs::write(&tmp_path, data)?;
        fs::rename(&tmp_path, path)
    }
}

fn default_controls_layout_path() -> Option<PathBuf> {
    if let Some(state_home) = std::env::var_os("XDG_STATE_HOME")
        && !state_home.is_empty()
    {
        return Some(PathBuf::from(state_home).join("rivet/controls-layout.json"));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".local/state/rivet/controls-layout.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn toggles_favourites_without_duplicates() {
        let mut state = FinderState::default();
        assert!(!state.is_favourite("a.desktop"));
        assert!(state.toggle_favourite("a.desktop"));
        assert!(state.is_favourite("a.desktop"));
        assert!(!state.toggle_favourite("a.desktop"));
        assert!(!state.is_favourite("a.desktop"));
    }

    #[test]
    fn recent_orders_most_recent_first_and_caps_length() {
        let mut state = FinderState::default();
        for i in 0..10 {
            state.record_launch(&format!("app-{i}.desktop"));
        }
        assert_eq!(state.recent.len(), MAX_RECENT);
        assert_eq!(state.recent[0], "app-9.desktop");

        state.record_launch("app-5.desktop");
        assert_eq!(state.recent[0], "app-5.desktop");
        assert_eq!(state.recent.len(), MAX_RECENT);
    }

    #[test]
    fn round_trips_through_disk() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir()
            .join(format!("rivet-state-test-{nanos}"))
            .join("finder-state");

        let mut state = FinderState::default();
        state.toggle_favourite("kitty.desktop");
        state.toggle_favourite("firefox.desktop");
        state.record_launch("firefox.desktop");
        state.record_launch("code.desktop");

        state.save_to(&path).unwrap();
        let loaded = FinderState::load_from(&path);
        assert_eq!(loaded, state);

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn atomic_save_leaves_no_tmp_file_and_preserves_round_trip() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rivet-core-atomic-state-test-{nanos}"));
        let path = dir.join("finder-state");
        let mut state = FinderState::default();
        state.toggle_favourite("kitty.desktop");
        state.record_launch("firefox.desktop");
        state.save_to(&path).unwrap();
        assert!(!dir.join("finder-state.tmp").exists());
        assert_eq!(FinderState::load_from(&path), state);
        let _ = fs::remove_dir_all(dir);
    }
}
