use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsdKind {
    Volume,
    MicMute,
    Brightness,
    KeyboardBacklight,
    CapsLock,
    NumLock,
    FnLock,
    MediaPlay,
    MediaPause,
    MediaNext,
    MediaPrev,
    MediaForward,
    MediaRewind,
    Wifi,
    Bluetooth,
    NightLight,
    WindowMode,
    PowerProfile,
    Caffeine,
    DoNotDisturb,
    HingeAngle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OsdEvent {
    pub kind: OsdKind,
    /// `0..=150` for volume (supports boost), `0..=100` for brightness/kbd, `0` or `100` for toggles.
    pub percent: u8,
    /// `true` when muted (Volume/MicMute) or off (CapsLock/NumLock/Kbd).
    pub muted: bool,
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubCommand {
    SetVolume(u8),
    ToggleMute,
    SetBrightness(u8),
    SetNightLight(bool),
    SetNightLightTemp { enabled: bool, temp_k: u16 },
    OpenAppFinder,
}

/// Executes an interactive control command triggered from the expanded idle notch Hub.
pub async fn apply_night_light(enabled: bool, temp_k: u16) {
    let clamped = temp_k.clamp(2200, 6000);
    if enabled {
        // Prefer flicker-free live IPC update when hyprsunset is already running.
        let live_ok = Command::new("/usr/bin/hyprctl")
            .args(["hyprsunset", "temperature", &clamped.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status()
            .await
            .is_ok_and(|s| s.success());
        if !live_ok {
            let _ = Command::new("hyprsunset")
                .args(["-t", &clamped.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    } else {
        let _ = Command::new("pkill")
            .args(["-x", "hyprsunset"])
            .kill_on_drop(true)
            .status()
            .await;
    }
}

/// Reads initial system volume `(percent, muted)` and screen brightness `%` for the idle Hub.
pub async fn read_initial_hub_levels() -> (Option<(u8, bool)>, Option<u8>) {
    let vol = query_wpctl("@DEFAULT_AUDIO_SINK@").await;
    let bl = first_child_dir(Path::new("/sys/class/backlight"))
        .as_deref()
        .and_then(read_sysfs_percent);
    (vol, bl)
}

/// Executes an interactive control command triggered from the expanded idle notch Hub.
pub async fn execute_hub_command(cmd: HubCommand) {
    match cmd {
        HubCommand::SetVolume(pct) => {
            let clamped = pct.min(100);
            let _ = Command::new("wpctl")
                .args(["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{clamped}%")])
                .kill_on_drop(true)
                .status()
                .await;
        }
        HubCommand::ToggleMute => {
            let _ = Command::new("wpctl")
                .args(["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
                .kill_on_drop(true)
                .status()
                .await;
        }
        HubCommand::SetBrightness(pct) => {
            let clamped = pct.clamp(2, 100);
            let _ = Command::new("brightnessctl")
                .args(["set", &format!("{clamped}%")])
                .kill_on_drop(true)
                .status()
                .await;
        }
        HubCommand::SetNightLight(enabled) => {
            apply_night_light(enabled, 4200).await;
        }
        HubCommand::SetNightLightTemp { enabled, temp_k } => {
            apply_night_light(enabled, temp_k).await;
        }
        HubCommand::OpenAppFinder => {}
    }
}

/// Parses `wpctl get-volume` output such as `"Volume: 0.72"` or `"Volume: 0.45 [MUTED]"`.
pub fn parse_wpctl_volume(output: &str) -> Option<(u8, bool)> {
    let trimmed = output.trim();
    let after = trimmed.strip_prefix("Volume:")?.trim();
    let muted = after.contains("[MUTED]");
    let num_str = after.split_whitespace().next()?;
    let val: f64 = num_str.parse().ok()?;
    let percent = (val * 100.0).round().clamp(0.0, 150.0) as u8;
    Some((percent, muted))
}

pub fn ratio_to_percent(cur: u64, max: u64) -> u8 {
    if max == 0 {
        return 0;
    }
    ((cur as f64 / max as f64) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8
}

/// Spawns reactive watchers for hardware/Fn-key actions:
/// - Volume / Mute / Mic Mute via `pactl subscribe` + `wpctl get-volume`
/// - Screen Brightness, Keyboard Backlight, Caps Lock, Num Lock, and Mic Mute LED via sysfs
pub fn spawn_osd_watchers(tx: mpsc::Sender<OsdEvent>) {
    spawn_audio_osd_watcher(tx.clone());
    spawn_sysfs_osd_watcher(tx);
}

fn spawn_audio_osd_watcher(tx: mpsc::Sender<OsdEvent>) {
    tokio::spawn(async move {
        let mut last_sink = query_wpctl("@DEFAULT_AUDIO_SINK@").await;
        let mut last_source_muted = query_wpctl("@DEFAULT_AUDIO_SOURCE@").await.map(|(_, m)| m);

        let Ok(mut child) = Command::new("pactl")
            .arg("subscribe")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
        else {
            return;
        };

        let Some(stdout) = child.stdout.take() else {
            return;
        };
        let mut lines = BufReader::new(stdout).lines();

        while let Ok(Some(line)) = lines.next_line().await {
            if line.contains("Event 'change' on sink ") {
                // Only emit Volume OSD when volume or mute state actually changed
                // (ignore sink RUNNING/IDLE state changes from play/pause or audio streams).
                if let Some(cur) = query_wpctl("@DEFAULT_AUDIO_SINK@").await
                    && last_sink != Some(cur)
                {
                    last_sink = Some(cur);
                    let (percent, muted) = cur;
                    let label = if muted {
                        "Muted".to_string()
                    } else {
                        format!("{percent}%")
                    };
                    let _ = tx
                        .send(OsdEvent {
                            kind: OsdKind::Volume,
                            percent,
                            muted,
                            label,
                        })
                        .await;
                }
            } else if line.contains("Event 'change' on source ")
                && let Some((_, muted)) = query_wpctl("@DEFAULT_AUDIO_SOURCE@").await
                && last_source_muted != Some(muted)
            {
                last_source_muted = Some(muted);
                let _ = tx
                    .send(OsdEvent {
                        kind: OsdKind::MicMute,
                        percent: if muted { 0 } else { 100 },
                        muted,
                        label: if muted {
                            "Mic Muted".to_string()
                        } else {
                            "Mic On".to_string()
                        },
                    })
                    .await;
            }
        }
    });
}

fn spawn_sysfs_osd_watcher(tx: mpsc::Sender<OsdEvent>) {
    tokio::spawn(async move {
        let backlight_dir = first_child_dir(Path::new("/sys/class/backlight"));
        let kbd_dir = find_led_dir("kbd_backlight");
        let caps_paths = find_all_led_brightness("capslock");
        let num_paths = find_all_led_brightness("numlock");
        let mic_led_paths = find_all_led_brightness("micmute");

        if backlight_dir.is_none()
            && kbd_dir.is_none()
            && caps_paths.is_empty()
            && num_paths.is_empty()
            && mic_led_paths.is_empty()
        {
            return;
        }

        let mut last_bl = backlight_dir.as_deref().and_then(read_sysfs_percent);
        let mut last_kbd = kbd_dir.as_deref().and_then(read_kbd_backlight_percent);
        let mut last_caps = read_any_led_on(&caps_paths);
        let mut last_num = read_any_led_on(&num_paths);
        let mut last_mic_led = read_any_led_on(&mic_led_paths);

        let mut check_interval = tokio::time::interval(std::time::Duration::from_millis(450));
        check_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            check_interval.tick().await;

            if let Some(ref dir) = backlight_dir
                && let Some(pct) = read_sysfs_percent(dir)
                && last_bl != Some(pct)
            {
                last_bl = Some(pct);
                let _ = tx
                    .send(OsdEvent {
                        kind: OsdKind::Brightness,
                        percent: pct,
                        muted: false,
                        label: format!("{pct}%"),
                    })
                    .await;
            }

            if let Some(ref dir) = kbd_dir
                && let Some(pct) = read_kbd_backlight_percent(dir)
                && last_kbd != Some(pct)
            {
                last_kbd = Some(pct);
                let label = match pct {
                    0 => "Off".to_string(),
                    1..=55 => "Low".to_string(),
                    _ => "High".to_string(),
                };
                let _ = tx
                    .send(OsdEvent {
                        kind: OsdKind::KeyboardBacklight,
                        percent: pct,
                        muted: pct == 0,
                        label,
                    })
                    .await;
            }

            if !caps_paths.is_empty() {
                let on = read_any_led_on(&caps_paths);
                if on != last_caps {
                    last_caps = on;
                    let _ = tx
                        .send(OsdEvent {
                            kind: OsdKind::CapsLock,
                            percent: if on { 100 } else { 0 },
                            muted: !on,
                            label: if on {
                                "Caps Lock On".to_string()
                            } else {
                                "Caps Lock Off".to_string()
                            },
                        })
                        .await;
                }
            }

            if !num_paths.is_empty() {
                let on = read_any_led_on(&num_paths);
                if on != last_num {
                    last_num = on;
                    let _ = tx
                        .send(OsdEvent {
                            kind: OsdKind::NumLock,
                            percent: if on { 100 } else { 0 },
                            muted: !on,
                            label: if on {
                                "Num Lock On".to_string()
                            } else {
                                "Num Lock Off".to_string()
                            },
                        })
                        .await;
                }
            }

            if !mic_led_paths.is_empty() {
                let muted = read_any_led_on(&mic_led_paths);
                if muted != last_mic_led {
                    last_mic_led = muted;
                    let _ = tx
                        .send(OsdEvent {
                            kind: OsdKind::MicMute,
                            percent: if muted { 0 } else { 100 },
                            muted,
                            label: if muted {
                                "Mic Muted".to_string()
                            } else {
                                "Mic On".to_string()
                            },
                        })
                        .await;
                }
            }
        }
    });
}

async fn query_wpctl(target: &str) -> Option<(u8, bool)> {
    let out = Command::new("wpctl")
        .args(["get-volume", target])
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_wpctl_volume(&String::from_utf8_lossy(&out.stdout))
}

fn first_child_dir(parent: &Path) -> Option<PathBuf> {
    std::fs::read_dir(parent)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.join("brightness").exists() && p.join("max_brightness").exists())
}

fn find_led_dir(substr: &str) -> Option<PathBuf> {
    std::fs::read_dir("/sys/class/leds")
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains(substr))
                && p.join("brightness").exists()
                && p.join("max_brightness").exists()
        })
}

fn find_all_led_brightness(substr: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir("/sys/class/leds") else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains(substr))
        })
        .map(|p| p.join("brightness"))
        .filter(|p| p.exists())
        .collect()
}

fn read_sysfs_percent(dir: &Path) -> Option<u8> {
    let cur: u64 = std::fs::read_to_string(dir.join("brightness"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let max: u64 = std::fs::read_to_string(dir.join("max_brightness"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some(ratio_to_percent(cur, max))
}

fn read_kbd_backlight_percent(dir: &Path) -> Option<u8> {
    let max: u64 = std::fs::read_to_string(dir.join("max_brightness"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    // Prefer brightness_hw_changed on Dell laptops if readable, falling back to brightness.
    let cur: u64 = std::fs::read_to_string(dir.join("brightness_hw_changed"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .or_else(|| {
            std::fs::read_to_string(dir.join("brightness"))
                .ok()
                .and_then(|s| s.trim().parse().ok())
        })?;
    Some(ratio_to_percent(cur, max))
}

fn read_any_led_on(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .is_some_and(|v| v > 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wpctl_volume_and_muted_states() {
        assert_eq!(parse_wpctl_volume("Volume: 0.72\n"), Some((72, false)));
        assert_eq!(
            parse_wpctl_volume("Volume: 0.45 [MUTED]\n"),
            Some((45, true))
        );
        assert_eq!(parse_wpctl_volume("Volume: 1.25"), Some((125, false)));
        assert_eq!(parse_wpctl_volume("invalid"), None);
    }

    #[test]
    fn converts_sysfs_brightness_ratio_to_percent() {
        assert_eq!(ratio_to_percent(347, 937), 37);
        assert_eq!(ratio_to_percent(0, 937), 0);
        assert_eq!(ratio_to_percent(937, 937), 100);
        assert_eq!(ratio_to_percent(10, 0), 0);
    }
}
