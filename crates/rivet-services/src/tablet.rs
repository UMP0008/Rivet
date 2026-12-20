//! 360° Convertible Hinge Angle & Tablet Mode Monitor.
//! Reads live lid pitch from Linux IIO `accel_3d` / `incli_3d` and hardware
//! `SW_TABLET_MODE` switches, toggling Hyprland built-in keyboard/trackpad
//! disablement automatically when folded past 180°.

use std::fs;
use std::path::{Path, PathBuf};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::time::{Duration, sleep};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabletEvent {
    /// Emitted only while the hinge angle is actively changing (`0..=360` degrees).
    AngleChanged { degrees: u16, tablet_mode: bool },
    /// Emitted when crossing the 180° threshold into or out of Tablet Mode.
    TabletModeChanged(bool),
}

/// Spawns the lightweight 360° hinge angle & tablet mode monitor.
/// Polls IIO sensors cleanly at 250ms only when a supported sensor is detected.
pub fn spawn_tablet_monitor(tx: mpsc::UnboundedSender<TabletEvent>) {
    tokio::spawn(async move {
        let Some(sensor) = detect_hinge_sensor() else {
            return;
        };

        let mut last_deg = read_hinge_degrees(&sensor).unwrap_or(110);
        let mut last_emitted_deg = last_deg;
        let mut tablet_mode = last_deg > 180;
        let mut stable_ticks: u32 = 0;

        loop {
            let interval_ms = if stable_ticks > 12 { 450 } else { 180 };
            sleep(Duration::from_millis(interval_ms)).await;

            let Some(raw_deg) = read_hinge_degrees(&sensor) else {
                continue;
            };
            // Smooth minor sensor jitter (2-tap filter)
            let deg = ((last_deg as i32 * 2 + raw_deg as i32) / 3).clamp(0, 360) as u16;
            last_deg = deg;

            let diff = deg.abs_diff(last_emitted_deg);
            if diff >= 4 {
                stable_ticks = 0;
                last_emitted_deg = deg;

                let next_tablet = if tablet_mode {
                    deg > 170
                } else {
                    deg > 180
                };

                if next_tablet != tablet_mode {
                    tablet_mode = next_tablet;
                    set_builtin_inputs_enabled(!tablet_mode).await;
                    if tx.send(TabletEvent::TabletModeChanged(tablet_mode)).is_err() {
                        break;
                    }
                }

                if tx
                    .send(TabletEvent::AngleChanged {
                        degrees: deg,
                        tablet_mode,
                    })
                    .is_err()
                {
                    break;
                }
            } else {
                stable_ticks = stable_ticks.saturating_add(1);
            }
        }
    });
}

struct HingeSensor {
    accel_dir: PathBuf,
    scale: f64,
}

fn detect_hinge_sensor() -> Option<HingeSensor> {
    let base = Path::new("/sys/bus/iio/devices");
    let entries = fs::read_dir(base).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        let name = fs::read_to_string(p.join("name")).unwrap_or_default();
        if name.trim() == "accel_3d"
            && p.join("in_accel_y_raw").is_file()
            && p.join("in_accel_z_raw").is_file()
        {
            let scale = fs::read_to_string(p.join("in_accel_scale"))
                .ok()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .unwrap_or(0.000009806);
            return Some(HingeSensor {
                accel_dir: p,
                scale,
            });
        }
    }
    None
}

fn read_hinge_degrees(sensor: &HingeSensor) -> Option<u16> {
    let y_raw: f64 = fs::read_to_string(sensor.accel_dir.join("in_accel_y_raw"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let z_raw: f64 = fs::read_to_string(sensor.accel_dir.join("in_accel_z_raw"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let y = y_raw * sensor.scale;
    let z = z_raw * sensor.scale;
    // Map screen accelerometer pitch to 0..360° convertible lid angle:
    // Closed flat = ~0°, upright 90° = y≈-9.8, z≈0; tilted back 120° = y≈-8.5, z≈-4.9;
    // flat 180° = y≈0, z≈-9.8; folded into tablet >180° = y>0, z<0 -> 180..360°.
    let rad = (-z).atan2(-y); // -pi..pi, 0 at 90° upright, +pi/2 at 180° flat
    let mut deg = 90.0 + rad.to_degrees();
    if deg < 0.0 {
        deg += 360.0;
    }
    Some(deg.round().clamp(0.0, 360.0) as u16)
}

/// Disables or re-enables the built-in laptop keyboard & touchpad in Hyprland when
/// entering/exiting 360° Tablet Mode (`> 180°`).
pub async fn set_builtin_inputs_enabled(enabled: bool) {
    let flag = if enabled { "true" } else { "false" };
    let Ok(out) = Command::new("/usr/bin/hyprctl")
        .args(["devices", "-j"])
        .output()
        .await
    else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return;
    };

    let mut targets = Vec::new();
    if let Some(mice) = val.get("mice").and_then(|v| v.as_array()) {
        for m in mice {
            if let Some(name) = m.get("name").and_then(|v| v.as_str())
                && (name.contains("touchpad") || name.starts_with("dll"))
            {
                targets.push(name.to_string());
            }
        }
    }
    if let Some(kbs) = val.get("keyboards").and_then(|v| v.as_array()) {
        for k in kbs {
            if let Some(name) = k.get("name").and_then(|v| v.as_str())
                && (name.contains("at-translated-set-2-keyboard") || name.contains("keyd-virtual-keyboard"))
            {
                targets.push(name.to_string());
            }
        }
    }

    for dev in targets {
        let kw = format!("device[{dev}]:enabled");
        let _ = Command::new("/usr/bin/hyprctl")
            .args(["keyword", &kw, flag])
            .status()
            .await;
    }
}
