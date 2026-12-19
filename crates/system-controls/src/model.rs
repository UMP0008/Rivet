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
    pub brightness_percent: u8,
    pub battery_percent: u8,
    pub battery_charging: bool,
    pub power_expanded: bool,
    pub confirm_power: Option<PowerAction>,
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
            brightness_percent: 70,
            battery_percent: 100,
            battery_charging: false,
            power_expanded: false,
            confirm_power: None,
            accent_rgb: (0.42, 0.72, 1.0),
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

    /// Handles clicking one of the 4 inline power actions.
    /// `Lock` and `Suspend` execute immediately; `Reboot` and `PowerOff` require a second tap.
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
        // First click arms confirmation.
        assert_eq!(model.request_power_action(PowerAction::Reboot), None);
        assert_eq!(model.confirm_power, Some(PowerAction::Reboot));
        // Second click fires.
        assert_eq!(
            model.request_power_action(PowerAction::Reboot),
            Some(PowerAction::Reboot)
        );
        assert_eq!(model.confirm_power, None);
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
