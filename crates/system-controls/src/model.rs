use rivet_core::state::{ControlTileId, ControlWidget, ControlsLayoutState};
use rivet_services::system_controls::{
    AppAudioStream, BtDeviceInfo, PowerAction, SystemControlSnapshot, WifiNetworkInfo,
};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const GRID_COLS: usize = 4;
pub const NIGHT_LIGHT_MIN_K: u16 = 2200;
pub const NIGHT_LIGHT_MAX_K: u16 = 6000;
pub const NIGHT_LIGHT_PRESETS: &[u16] = &[2700, 3400, 4200, 5000];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlacedWidget {
    pub widget: ControlWidget,
    pub col: usize,
    pub row: usize,
}

/// Deterministic 4-column bento grid packer: places each widget in the first
/// `(col, row)` slot where its `col_span × row_span` fits with zero overlaps.
pub fn pack_widgets(widgets: &[ControlWidget]) -> (Vec<PlacedWidget>, usize) {
    let mut occupied: Vec<[bool; GRID_COLS]> = Vec::new();
    let mut placed = Vec::with_capacity(widgets.len());

    for &w in widgets {
        let cw = (w.col_span as usize).clamp(1, GRID_COLS);
        let rh = (w.row_span as usize).clamp(1, 3);

        let mut row = 0usize;
        'search: loop {
            while occupied.len() < row + rh {
                occupied.push([false; GRID_COLS]);
            }
            for col in 0..=(GRID_COLS - cw) {
                let fits = (0..rh).all(|dr| (0..cw).all(|dc| !occupied[row + dr][col + dc]));
                if fits {
                    for dr in 0..rh {
                        for dc in 0..cw {
                            occupied[row + dr][col + dc] = true;
                        }
                    }
                    placed.push(PlacedWidget {
                        widget: ControlWidget::new(w.id, cw as u8, rh as u8),
                        col,
                        row,
                    });
                    break 'search;
                }
            }
            row += 1;
        }
    }

    let total_rows = occupied
        .iter()
        .rposition(|r| r.iter().any(|&b| b))
        .map(|idx| idx + 1)
        .unwrap_or(0);
    (placed, total_rows)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailDrawer {
    Wifi,
    Bluetooth,
    AudioMixer,
}

#[derive(Clone, Debug)]
pub struct ControlsModel {
    pub wifi_enabled: bool,
    pub wifi_ssid: Option<String>,
    pub bt_enabled: bool,
    pub bt_device: Option<String>,
    pub night_light: bool,
    pub active_floating: bool,
    pub volume_percent: u8,
    pub volume_muted: bool,
    pub mic_muted: bool,
    pub power_profile: String,
    pub caffeine: bool,
    pub dnd: bool,
    pub tablet_mode: bool,
    pub screen_recording: bool,
    pub voice_recording: bool,
    pub brightness_percent: u8,
    pub battery_percent: u8,
    pub battery_charging: bool,
    pub power_expanded: bool,
    pub confirm_power: Option<PowerAction>,
    pub edit_mode: bool,
    pub active_drawer: Option<DetailDrawer>,
    pub drawer_loading: bool,
    pub wifi_networks: Vec<WifiNetworkInfo>,
    pub wifi_status: Option<String>,
    pub wifi_password_ssid: Option<String>,
    pub bt_devices: Vec<BtDeviceInfo>,
    pub audio_streams: Vec<AppAudioStream>,
    pub layout: ControlsLayoutState,
    pub accent_rgb: (f64, f64, f64),
    tile_holds: HashMap<ControlTileId, Instant>,
    vol_hold_until: Option<Instant>,
    bright_hold_until: Option<Instant>,
}

impl Default for ControlsModel {
    fn default() -> Self {
        Self {
            wifi_enabled: true,
            wifi_ssid: None,
            bt_enabled: false,
            bt_device: None,
            night_light: false,
            active_floating: false,
            volume_percent: 50,
            volume_muted: false,
            mic_muted: false,
            power_profile: "balanced".into(),
            caffeine: false,
            dnd: false,
            tablet_mode: false,
            screen_recording: false,
            voice_recording: false,
            brightness_percent: 70,
            battery_percent: 100,
            battery_charging: false,
            power_expanded: false,
            confirm_power: None,
            edit_mode: false,
            active_drawer: None,
            drawer_loading: false,
            wifi_networks: Vec::new(),
            wifi_status: None,
            wifi_password_ssid: None,
            bt_devices: Vec::new(),
            audio_streams: Vec::new(),
            layout: ControlsLayoutState::default(),
            accent_rgb: (0.32, 0.56, 0.94),
            tile_holds: HashMap::new(),
            vol_hold_until: None,
            bright_hold_until: None,
        }
    }
}

impl ControlsModel {
    pub fn hold_tile(&mut self, id: ControlTileId, ms: u64) {
        self.tile_holds
            .insert(id, Instant::now() + Duration::from_millis(ms));
    }

    pub fn hold_volume(&mut self, ms: u64) {
        self.vol_hold_until = Some(Instant::now() + Duration::from_millis(ms));
    }

    pub fn hold_brightness(&mut self, ms: u64) {
        self.bright_hold_until = Some(Instant::now() + Duration::from_millis(ms));
    }

    pub fn is_volume_held(&self) -> bool {
        self.vol_hold_until.is_some_and(|t| Instant::now() < t)
    }

    pub fn is_brightness_held(&self) -> bool {
        self.bright_hold_until.is_some_and(|t| Instant::now() < t)
    }

    fn is_tile_held(&self, id: ControlTileId) -> bool {
        self.tile_holds
            .get(&id)
            .is_some_and(|&t| Instant::now() < t)
    }

    pub fn apply_snapshot(&mut self, snap: SystemControlSnapshot) {
        if !self.is_tile_held(ControlTileId::Wifi) {
            self.wifi_enabled = snap.wifi_enabled;
        }
        if self.wifi_enabled {
            self.wifi_ssid = snap.wifi_ssid;
        } else {
            self.wifi_ssid = None;
        }
        if !self.is_tile_held(ControlTileId::Bluetooth) {
            self.bt_enabled = snap.bt_enabled;
        }
        if self.bt_enabled {
            self.bt_device = snap.bt_device;
        } else {
            self.bt_device = None;
        }
        if !self.is_tile_held(ControlTileId::NightLight) {
            self.night_light = snap.night_light;
        }
        if !self.is_tile_held(ControlTileId::WindowMode) {
            self.active_floating = snap.active_floating;
        }
        if !self.is_volume_held() && !self.is_tile_held(ControlTileId::MuteAudio) {
            self.volume_percent = snap.volume_percent.min(100);
            self.volume_muted = snap.volume_muted;
        }
        if !self.is_tile_held(ControlTileId::MicMute) {
            self.mic_muted = snap.mic_muted;
        }
        if !self.is_tile_held(ControlTileId::PowerProfile) {
            self.power_profile = snap.power_profile;
        }
        if !self.is_brightness_held() {
            self.brightness_percent = snap.brightness_percent.clamp(2, 100);
        }
        if let Some(nets) = snap.wifi_networks {
            self.wifi_networks = nets;
            self.drawer_loading = false;
        }
        if let Some(status) = snap.wifi_status {
            self.wifi_status = Some(status);
        }
        if let Some(devs) = snap.bt_devices {
            self.bt_devices = devs;
            self.drawer_loading = false;
        }
        if let Some(streams) = snap.audio_streams {
            self.audio_streams = streams;
            self.drawer_loading = false;
        }
    }

    pub fn set_battery(&mut self, percent: u8, charging: bool) {
        self.battery_percent = percent.min(100);
        self.battery_charging = charging;
    }

    pub fn set_accent_rgb(&mut self, rgb: [u8; 3]) {
        self.accent_rgb = (
            rgb[0] as f64 / 255.0,
            rgb[1] as f64 / 255.0,
            rgb[2] as f64 / 255.0,
        );
    }

    pub fn battery_color(&self) -> (f64, f64, f64) {
        if self.battery_percent <= 20 {
            (1.0, 0.27, 0.23) // #FF453A
        } else if self.battery_percent <= 50 {
            (1.0, 0.62, 0.04) // #FF9F0A
        } else {
            (0.20, 0.84, 0.29) // #32D74B
        }
    }

    pub fn tile_is_active(&self, tile: ControlTileId) -> bool {
        match tile {
            ControlTileId::Wifi => self.wifi_enabled,
            ControlTileId::Bluetooth => self.bt_enabled,
            ControlTileId::NightLight => self.night_light,
            ControlTileId::WindowMode => self.active_floating,
            ControlTileId::MuteAudio => self.volume_muted,
            ControlTileId::MicMute => self.mic_muted,
            ControlTileId::PowerProfile => self.power_profile == "performance",
            ControlTileId::Caffeine => self.caffeine,
            ControlTileId::DoNotDisturb => self.dnd,
            ControlTileId::TabletMode => self.tablet_mode,
            ControlTileId::ScreenRecord => self.screen_recording,
            ControlTileId::VoiceRecord => self.voice_recording,
            ControlTileId::Screenshot
            | ControlTileId::Wallpapers
            | ControlTileId::VolumeSlider
            | ControlTileId::BrightnessSlider
            | ControlTileId::NightLightSlider => false,
        }
    }

    pub fn tile_title(&self, tile: ControlTileId) -> &'static str {
        match tile {
            ControlTileId::Wifi => "Wi-Fi",
            ControlTileId::Bluetooth => "Bluetooth",
            ControlTileId::NightLight => "Night Light",
            ControlTileId::WindowMode => "Window",
            ControlTileId::MuteAudio => "Mute",
            ControlTileId::MicMute => "Mic",
            ControlTileId::PowerProfile => "Power",
            ControlTileId::Caffeine => "Awake",
            ControlTileId::DoNotDisturb => "DND",
            ControlTileId::TabletMode => "Tablet",
            ControlTileId::Screenshot => "Capture",
            ControlTileId::ScreenRecord => "Screen Rec",
            ControlTileId::VoiceRecord => "Voice Memo",
            ControlTileId::Wallpapers => "Wallpaper",
            ControlTileId::VolumeSlider => "Volume",
            ControlTileId::BrightnessSlider => "Brightness",
            ControlTileId::NightLightSlider => "Warmth",
        }
    }

    pub fn tile_subtitle(&self, tile: ControlTileId) -> String {
        match tile {
            ControlTileId::Wifi => {
                if !self.wifi_enabled {
                    "Off".into()
                } else {
                    self.wifi_ssid
                        .clone()
                        .unwrap_or_else(|| "Disconnected".into())
                }
            }
            ControlTileId::Bluetooth => {
                if !self.bt_enabled {
                    "Off".into()
                } else {
                    self.bt_device.clone().unwrap_or_else(|| "On".into())
                }
            }
            ControlTileId::NightLight => {
                if self.night_light {
                    format!("{}K", self.night_light_temp())
                } else {
                    format!("Off · {}K", self.night_light_temp())
                }
            }
            ControlTileId::WindowMode => {
                if self.active_floating {
                    "Floating".into()
                } else {
                    "Tiled".into()
                }
            }
            ControlTileId::MuteAudio => {
                if self.volume_muted {
                    "Muted".into()
                } else {
                    format!("{}%", self.volume_percent)
                }
            }
            ControlTileId::MicMute => {
                if self.mic_muted {
                    "Muted".into()
                } else {
                    "Live".into()
                }
            }
            ControlTileId::PowerProfile => match self.power_profile.as_str() {
                "performance" => "Perf".into(),
                "power-saver" => "Saver".into(),
                _ => "Balanced".into(),
            },
            ControlTileId::Caffeine => {
                if self.caffeine {
                    "On".into()
                } else {
                    "Off".into()
                }
            }
            ControlTileId::DoNotDisturb => {
                if self.dnd {
                    "Silent".into()
                } else {
                    "Off".into()
                }
            }
            ControlTileId::TabletMode => {
                if self.tablet_mode {
                    "On".into()
                } else {
                    "Off".into()
                }
            }
            ControlTileId::Screenshot => "Region".into(),
            ControlTileId::ScreenRecord => {
                if self.screen_recording {
                    "Recording".into()
                } else {
                    "MP4".into()
                }
            }
            ControlTileId::VoiceRecord => {
                if self.voice_recording {
                    "Recording".into()
                } else {
                    "WAV".into()
                }
            }
            ControlTileId::Wallpapers => "Switch".into(),
            ControlTileId::VolumeSlider => {
                if self.volume_muted {
                    "Muted".into()
                } else {
                    format!("{}%", self.volume_percent)
                }
            }
            ControlTileId::BrightnessSlider => format!("{}%", self.brightness_percent),
            ControlTileId::NightLightSlider => format!("{}K", self.night_light_temp()),
        }
    }

    pub fn night_light_temp(&self) -> u16 {
        self.layout
            .night_light_temp
            .clamp(NIGHT_LIGHT_MIN_K, NIGHT_LIGHT_MAX_K)
    }

    pub fn set_night_light_temp(&mut self, temp_k: u16) -> u16 {
        let clamped = temp_k.clamp(NIGHT_LIGHT_MIN_K, NIGHT_LIGHT_MAX_K);
        self.layout.night_light_temp = clamped;
        clamped
    }

    /// Cycles to the next curated warmth preset (`2700K` → `3400K` → `4200K` → `5000K`).
    pub fn cycle_night_light_temp(&mut self) -> u16 {
        let cur = self.night_light_temp();
        let next = NIGHT_LIGHT_PRESETS
            .iter()
            .copied()
            .find(|&p| p > cur + 100)
            .unwrap_or(NIGHT_LIGHT_PRESETS[0]);
        self.layout.night_light_temp = next;
        next
    }

    pub fn available_widgets(&self) -> Vec<ControlTileId> {
        ControlTileId::ALL
            .iter()
            .copied()
            .filter(|id| !self.layout.widgets.iter().any(|w| w.id == *id))
            .collect()
    }

    pub fn add_widget(&mut self, id: ControlTileId) -> bool {
        if self.layout.widgets.iter().any(|w| w.id == id) {
            return false;
        }
        let (cw, rh) = id.default_span();
        self.layout.widgets.push(ControlWidget::new(id, cw, rh));
        true
    }

    pub fn remove_widget(&mut self, id: ControlTileId) -> bool {
        let before = self.layout.widgets.len();
        self.layout.widgets.retain(|w| w.id != id);
        self.layout.widgets.len() != before
    }

    pub fn resize_widget(&mut self, id: ControlTileId, col_span: u8, row_span: u8) -> bool {
        let cw = col_span.clamp(1, 4);
        let rh = row_span.clamp(1, 3);
        let Some(w) = self.layout.widgets.iter_mut().find(|w| w.id == id) else {
            return false;
        };
        if w.col_span == cw && w.row_span == rh {
            return false;
        }
        w.col_span = cw;
        w.row_span = rh;
        true
    }

    pub fn reorder_widget(&mut self, dragged: ControlTileId, target: ControlTileId) -> bool {
        if dragged == target {
            return false;
        }
        let Some(from) = self.layout.widgets.iter().position(|w| w.id == dragged) else {
            return false;
        };
        let Some(to) = self.layout.widgets.iter().position(|w| w.id == target) else {
            return false;
        };
        let item = self.layout.widgets.remove(from);
        self.layout.widgets.insert(to, item);
        true
    }

    pub fn request_power_action(&mut self, action: PowerAction) -> Option<PowerAction> {
        match action {
            PowerAction::Lock | PowerAction::Suspend => {
                self.confirm_power = None;
                self.power_expanded = false;
                Some(action)
            }
            PowerAction::Logout | PowerAction::Reboot | PowerAction::PowerOff => {
                if self.confirm_power == Some(action) {
                    self.confirm_power = None;
                    self.power_expanded = false;
                    Some(action)
                } else {
                    self.confirm_power = Some(action);
                    None
                }
            }
        }
    }

    pub fn reset_transient(&mut self) {
        self.power_expanded = false;
        self.confirm_power = None;
        self.edit_mode = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_widgets_places_hero_square_and_vertical_sliders_side_by_side() {
        let widgets = vec![
            ControlWidget::new(ControlTileId::Wifi, 2, 2),
            ControlWidget::new(ControlTileId::VolumeSlider, 1, 2),
            ControlWidget::new(ControlTileId::BrightnessSlider, 1, 2),
        ];
        let (placed, rows) = pack_widgets(&widgets);
        assert_eq!(rows, 2);
        assert_eq!((placed[0].col, placed[0].row), (0, 0));
        assert_eq!((placed[1].col, placed[1].row), (2, 0));
        assert_eq!((placed[2].col, placed[2].row), (3, 0));
    }

    #[test]
    fn edit_mode_add_remove_resize_and_reorder_widgets() {
        let mut model = ControlsModel::default();
        assert!(model.resize_widget(ControlTileId::Wifi, 2, 2));
        assert_eq!(model.layout.widgets[0].col_span, 2);
        assert_eq!(model.layout.widgets[0].row_span, 2);

        assert!(model.remove_widget(ControlTileId::Wallpapers));
        assert!(
            model
                .available_widgets()
                .contains(&ControlTileId::Wallpapers)
        );
        assert!(model.add_widget(ControlTileId::Caffeine));
        assert!(model.reorder_widget(ControlTileId::Bluetooth, ControlTileId::Wifi));
        assert_eq!(model.layout.widgets[0].id, ControlTileId::Bluetooth);
    }

    #[test]
    fn lock_and_suspend_trigger_immediately_while_reboot_and_poweroff_confirm() {
        let mut model = ControlsModel {
            power_expanded: true,
            ..Default::default()
        };
        assert_eq!(
            model.request_power_action(PowerAction::Lock),
            Some(PowerAction::Lock)
        );
        model.power_expanded = true;
        assert_eq!(model.request_power_action(PowerAction::Reboot), None);
        assert_eq!(
            model.request_power_action(PowerAction::Reboot),
            Some(PowerAction::Reboot)
        );
    }

    #[test]
    fn cycles_and_clamps_night_light_temperature() {
        let mut model = ControlsModel::default();
        assert_eq!(model.night_light_temp(), 4200);
        assert_eq!(model.cycle_night_light_temp(), 5000);
        assert_eq!(model.cycle_night_light_temp(), 2700);
        assert_eq!(model.cycle_night_light_temp(), 3400);
        assert_eq!(model.cycle_night_light_temp(), 4200);
        assert_eq!(model.set_night_light_temp(900), NIGHT_LIGHT_MIN_K);
        assert_eq!(model.set_night_light_temp(9000), NIGHT_LIGHT_MAX_K);
    }

    #[test]
    fn battery_color_thresholds_match_spec() {
        let mut m = ControlsModel::default();
        m.set_battery(15, false);
        assert_eq!(m.battery_color(), (1.0, 0.27, 0.23));
        m.set_battery(45, false);
        assert_eq!(m.battery_color(), (1.0, 0.62, 0.04));
        m.set_battery(85, true);
        assert_eq!(m.battery_color(), (0.20, 0.84, 0.29));
    }
}
