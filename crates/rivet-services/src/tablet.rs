//! 360° Convertible Hinge Angle & Tablet Mode Monitor.
//! Fuses the calibrated IIO `accel_3d` pitch angle (calibrated at 90° and 180°)
//! with the hardware `SW_TABLET_MODE` evdev switch (`Intel Virtual Switches`) so:
//! - Laptop Mode (`SW_TABLET_MODE == 0`) reads cleanly in `0°..=180°` with zero false Tablet Mode triggers.
//! - Tablet Mode (`SW_TABLET_MODE == 1`) locks Tablet Mode ON (disabling built-in keyboard/touchpad
//!   and enabling the on-screen keyboard) and maps angles cleanly into `181°..=360°`.

use std::fs::{self, File};
use std::io::Read;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::time::{Duration, sleep};

const EV_SW: u16 = 0x05;
const SW_TABLET_MODE: u16 = 0x01;
/// Calibration offset measured on Dell 360° (`accel_3d` reads 91.9° at true 90°).
const CALIBRATION_OFFSET_DEG: f64 = -1.8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabletEvent {
    /// Emitted only while the hinge angle is actively changing (`0..=360` degrees).
    AngleChanged { degrees: u16, tablet_mode: bool },
    /// Emitted when entering or exiting Tablet Mode.
    TabletModeChanged(bool),
}

/// Spawns the calibrated 360° hinge angle & hardware `SW_TABLET_MODE` monitor.
pub fn spawn_tablet_monitor(tx: mpsc::UnboundedSender<TabletEvent>) {
    let hw_tablet = Arc::new(AtomicBool::new(false));
    let has_hw_switch = spawn_sw_tablet_watcher(hw_tablet.clone(), tx.clone());

    tokio::spawn(async move {
        let Some(sensor) = detect_hinge_sensor() else {
            return;
        };

        let mut last_tablet = hw_tablet.load(Ordering::Relaxed);
        let mut last_deg = read_calibrated_degrees(&sensor, last_tablet).unwrap_or(110);
        let mut last_emitted_deg = last_deg;
        let mut stable_ticks: u32 = 0;

        loop {
            let interval_ms = if stable_ticks > 10 { 400 } else { 150 };
            sleep(Duration::from_millis(interval_ms)).await;

            let tablet_mode = if has_hw_switch {
                hw_tablet.load(Ordering::Relaxed)
            } else {
                let raw = read_calibrated_degrees(&sensor, last_tablet).unwrap_or(last_deg);
                if last_tablet { raw > 165 } else { raw > 185 }
            };

            if tablet_mode != last_tablet {
                last_tablet = tablet_mode;
                if tx.send(TabletEvent::TabletModeChanged(tablet_mode)).is_err() {
                    break;
                }
            }

            let Some(raw_deg) = read_calibrated_degrees(&sensor, tablet_mode) else {
                continue;
            };
            // Smooth minor vibration jitter
            let deg = ((last_deg as i32 * 2 + raw_deg as i32) / 3).clamp(0, 360) as u16;
            last_deg = deg;

            if deg.abs_diff(last_emitted_deg) >= 6 {
                stable_ticks = 0;
                last_emitted_deg = deg;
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

/// Finds `/dev/input/event*` advertising `SW_TABLET_MODE` (`capabilities/sw` bit 1)
/// and watches `EV_SW` events on a dedicated blocking thread (0% idle CPU).
fn spawn_sw_tablet_watcher(
    hw_tablet: Arc<AtomicBool>,
    tx: mpsc::UnboundedSender<TabletEvent>,
) -> bool {
    let Some(ev_path) = find_tablet_switch_device() else {
        return false;
    };
    let Ok(mut file) = File::open(&ev_path) else {
        return false;
    };

    // Always start in Laptop Mode on launch so a stale/inverted intel-vbtn SW bit
    // can never trap the user in Tablet Mode on startup; only react to real transitions.
    hw_tablet.store(false, Ordering::Relaxed);
    let _ = query_sw_tablet_state(file.as_raw_fd());

    std::thread::spawn(move || {
        // Linux `struct input_event` on 64-bit is 24 bytes:
        // [0..16] timeval, [16..18] type (u16), [18..20] code (u16), [20..24] value (i32)
        let mut buf = [0u8; 24];
        while file.read_exact(&mut buf).is_ok() {
            let ev_type = u16::from_ne_bytes([buf[16], buf[17]]);
            let ev_code = u16::from_ne_bytes([buf[18], buf[19]]);
            let ev_val = i32::from_ne_bytes([buf[20], buf[21], buf[22], buf[23]]);
            if ev_type == EV_SW && ev_code == SW_TABLET_MODE {
                let active = ev_val != 0;
                let prev = hw_tablet.swap(active, Ordering::Relaxed);
                if prev != active {
                    let _ = tx.send(TabletEvent::TabletModeChanged(active));
                    let _ = tx.send(TabletEvent::AngleChanged {
                        degrees: if active { 225 } else { 135 },
                        tablet_mode: active,
                    });
                }
            }
        }
    });

    true
}

fn find_tablet_switch_device() -> Option<PathBuf> {
    let entries = fs::read_dir("/sys/class/input").ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("event") {
            continue;
        }
        let sw_path = entry.path().join("device/capabilities/sw");
        let Ok(raw) = fs::read_to_string(sw_path) else {
            continue;
        };
        let last_word = raw.split_whitespace().last().unwrap_or("0");
        if let Ok(bits) = u64::from_str_radix(last_word, 16)
            && (bits & (1 << SW_TABLET_MODE)) != 0
        {
            return Some(PathBuf::from("/dev/input").join(name_str));
        }
    }
    None
}

fn query_sw_tablet_state(fd: i32) -> Option<bool> {
    // EVIOCGSW(len) = _IOC(_IOC_READ, 'E', 0x1b, len) -> for len=8: 0x8008_451b
    const EVIOCGSW_8: libc_ioctl_req = 0x8008_451b;
    let mut bits = [0u8; 8];
    let rc = unsafe { ioctl(fd, EVIOCGSW_8, bits.as_mut_ptr()) };
    if rc < 0 {
        return None;
    }
    Some((bits[0] & (1 << SW_TABLET_MODE)) != 0)
}

#[allow(non_camel_case_types)]
type libc_ioctl_req = std::ffi::c_ulong;

unsafe extern "C" {
    fn ioctl(fd: std::ffi::c_int, request: libc_ioctl_req, ...) -> std::ffi::c_int;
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

fn read_calibrated_degrees(sensor: &HingeSensor, tablet_mode: bool) -> Option<u16> {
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

    // Calibrated against Dell 360°:
    //  90° upright: y ≈ -10.0, z ≈  0.0 -> 90°
    // 180° flat:    y ≈   0.0, z ≈ -10.0 -> 180°
    let rad = (-z).atan2(-y);
    let mut deg = 90.0 + rad.to_degrees() + CALIBRATION_OFFSET_DEG;
    if deg < 0.0 {
        deg += 360.0;
    }

    if tablet_mode {
        // When hardware SW_TABLET_MODE is active, map flat face-up (~180° gravity) to 360°
        // and keep readings in the physical tablet range (181°..=360°).
        let mapped = if deg <= 185.0 {
            (360.0 - (180.0 - deg).abs()).clamp(181.0, 360.0)
        } else {
            deg.clamp(181.0, 360.0)
        };
        Some(mapped.round() as u16)
    } else {
        // In laptop mode, clamp cleanly to 0°..=180°
        let mapped = if deg > 270.0 {
            0.0
        } else {
            deg.clamp(0.0, 180.0)
        };
        Some(mapped.round() as u16)
    }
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
                && (name.contains("at-translated-set-2-keyboard")
                    || name.contains("keyd-virtual-keyboard"))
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
