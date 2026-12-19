use rivet_core::state::{ControlTileId, ControlsLayoutState, SizePreset};
use rivet_services::system_controls::{PowerAction, SystemControlSnapshot};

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
    pub brightness_percent: u8,
    pub battery_percent: u8,
    pub battery_charging: bool,
    pub power_expanded: bool,
    pub confirm_power: Option<PowerAction>,
    pub edit_mode: bool,
    pub layout: ControlsLayoutState,
    pub accent_rgb: (f64, f64, f64),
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
            brightness_percent: 70,
            battery_percent: 100,
            battery_charging: false,
            power_expanded: false,
            confirm_power: None,
            edit_mode: false,
            layout: ControlsLayoutState::default(),
            accent_rgb: (0.32, 0.56, 0.94),
        }
    }
}

impl ControlsModel {
    pub fn apply_snapshot(&mut self, snap: SystemControlSnapshot) {
        self.wifi_enabled = snap.wifi_enabled;
        self.wifi_ssid = snap.wifi_ssid;
        self.bt_enabled = snap.bt_enabled;
        self.bt_device = snap.bt_device;
        self.night_light = snap.night_light;
        self.active_floating = snap.active_floating;
        self.volume_percent = snap.volume_percent.min(100);
        self.volume_muted = snap.volume_muted;
        self.mic_muted = snap.mic_muted;
        self.power_profile = snap.power_profile;
        self.brightness_percent = snap.brightness_percent.clamp(2, 100);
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
            ControlTileId::Screenshot | ControlTileId::Wallpapers => false,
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
            ControlTileId::Screenshot => "Capture",
            ControlTileId::Wallpapers => "Wallpaper",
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
                    "4200K".into()
                } else {
                    "Off".into()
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
            ControlTileId::Screenshot => "Region".into(),
            ControlTileId::Wallpapers => "Switch".into(),
        }
    }

    pub fn available_tiles(&self) -> Vec<ControlTileId> {
        ControlTileId::ALL
            .iter()
            .copied()
            .filter(|t| !self.layout.tiles.contains(t))
            .collect()
    }

    pub fn add_tile(&mut self, tile: ControlTileId) -> bool {
        if self.layout.tiles.contains(&tile) {
            return false;
        }
        self.layout.tiles.push(tile);
        true
    }

    pub fn remove_tile(&mut self, tile: ControlTileId) -> bool {
        let before = self.layout.tiles.len();
        self.layout.tiles.retain(|t| *t != tile);
        self.layout.tiles.len() != before
    }

    pub fn reorder_tile(&mut self, dragged: ControlTileId, target: ControlTileId) -> bool {
        if dragged == target {
            return false;
        }
        let Some(from) = self.layout.tiles.iter().position(|t| *t == dragged) else {
            return false;
        };
        let Some(to) = self.layout.tiles.iter().position(|t| *t == target) else {
            return false;
        };
        let item = self.layout.tiles.remove(from);
        self.layout.tiles.insert(to, item);
        true
    }

    pub fn set_icon_size(&mut self, preset: SizePreset) {
        self.layout.icon_size = preset;
    }

    pub fn set_slider_size(&mut self, preset: SizePreset) {
        self.layout.slider_size = preset;
    }

    pub fn request_power_action(&mut self, action: PowerAction) -> Option<PowerAction> {
        match action {
            PowerAction::Lock | PowerAction::Suspend => {
                self.confirm_power = None;
                self.power_expanded = false;
                Some(action)
            }
            PowerAction::Reboot | PowerAction::PowerOff => {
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
    fn lock_and_suspend_trigger_immediately_while_reboot_and_poweroff_confirm() {
        let mut model = ControlsModel {
            power_expanded: true,
            ..Default::default()
        };

        assert_eq!(
            model.request_power_action(PowerAction::Lock),
            Some(PowerAction::Lock)
        );
        assert!(!model.power_expanded);

        model.power_expanded = true;
        assert_eq!(model.request_power_action(PowerAction::Reboot), None);
        assert_eq!(model.confirm_power, Some(PowerAction::Reboot));
        assert_eq!(
            model.request_power_action(PowerAction::Reboot),
            Some(PowerAction::Reboot)
        );
        assert_eq!(model.confirm_power, None);
    }

    #[test]
    fn edit_mode_add_remove_and_reorder_tiles_cleanly() {
        let mut model = ControlsModel::default();
        assert!(model.remove_tile(ControlTileId::Wallpapers));
        assert!(model.available_tiles().contains(&ControlTileId::Wallpapers));
        assert!(model.add_tile(ControlTileId::Caffeine));
        assert!(model.layout.tiles.contains(&ControlTileId::Caffeine));
        assert!(model.reorder_tile(ControlTileId::Bluetooth, ControlTileId::Wifi));
        assert_eq!(model.layout.tiles[0], ControlTileId::Bluetooth);
        assert_eq!(model.layout.tiles[1], ControlTileId::Wifi);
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
