use futures_util::StreamExt;
use std::path::Path;
use std::time::Duration;
use tokio::sync::mpsc;
use zbus::Connection;
use zbus::fdo::PropertiesProxy;
use zbus::names::InterfaceName;

/// Canonical battery snapshot read directly from `/sys/class/power_supply/BAT*`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatterySnapshot {
    pub present: bool,
    pub percent: u8,
    pub charging: bool,
    pub status: String,
}

/// Reads the canonical system battery state from `/sys/class/power_supply/BAT*`
/// (sorted deterministically so `BAT0` is preferred over `BAT1`).
/// Every Rivet surface (Dynamic Island, System Controls, Lock Screen, Desktop Widgets,
/// Settings, and Mira) uses this same canonical definition so readings never diverge.
pub fn read_sysfs_battery() -> Option<BatterySnapshot> {
    let base = Path::new("/sys/class/power_supply");
    let mut bats: Vec<std::path::PathBuf> = std::fs::read_dir(base)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("BAT"))
        })
        .collect();
    bats.sort();
    let dir = bats.into_iter().next()?;

    let percent = std::fs::read_to_string(dir.join("capacity"))
        .ok()
        .and_then(|s| s.trim().parse::<u8>().ok())?
        .min(100);
    let status = std::fs::read_to_string(dir.join("status"))
        .ok()
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "Unknown".to_string());
    let charging = matches!(status.as_str(), "Charging" | "Full");

    Some(BatterySnapshot {
        present: true,
        percent,
        charging,
        status,
    })
}

/// UPower Device.State values: 1 = Charging, 4 = FullyCharged.
/// State 5 (`PendingCharge` / sysfs `"Not charging"`) is intentionally NOT treated as actively charging.
pub fn is_upower_charging_state(state: u32) -> bool {
    matches!(state, 1 | 4)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerEvent {
    ChargerConnected { percent: u8 },
    ChargerDisconnected { percent: u8 },
    BatteryUpdated { percent: u8, charging: bool },
}

#[derive(Clone, Debug)]
pub struct PowerTracker {
    percent: u8,
    charging: bool,
}

impl PowerTracker {
    pub fn new(percent: u8, charging: bool) -> Self {
        Self { percent, charging }
    }

    pub fn update(&mut self, percent: u8, charging: bool) -> Option<PowerEvent> {
        let clamped = percent.min(100);
        let was_charging = self.charging;
        let old_percent = self.percent;
        self.percent = clamped;
        self.charging = charging;

        if !was_charging && charging {
            Some(PowerEvent::ChargerConnected { percent: clamped })
        } else if was_charging && !charging {
            Some(PowerEvent::ChargerDisconnected { percent: clamped })
        } else if clamped != old_percent {
            Some(PowerEvent::BatteryUpdated {
                percent: clamped,
                charging,
            })
        } else {
            None
        }
    }
}

pub fn spawn_upower_watcher(tx: mpsc::Sender<PowerEvent>) {
    tokio::spawn(async move {
        if let Err(err) = run_upower_loop(tx.clone()).await {
            eprintln!("Rivet: UPower watcher unavailable ({err}), falling back to sysfs polling");
            run_sysfs_poll_loop(tx).await;
        }
    });
}

async fn run_sysfs_poll_loop(tx: mpsc::Sender<PowerEvent>) {
    let init = read_sysfs_battery();
    let (init_pct, init_chg) = init
        .as_ref()
        .map(|b| (b.percent, b.charging))
        .unwrap_or((100, false));
    let mut tracker = PowerTracker::new(init_pct, init_chg);
    let _ = tx
        .send(PowerEvent::BatteryUpdated {
            percent: init_pct,
            charging: init_chg,
        })
        .await;

    let mut tick = tokio::time::interval(Duration::from_secs(5));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        if let Some(snap) = read_sysfs_battery()
            && let Some(ev) = tracker.update(snap.percent, snap.charging)
            && tx.send(ev).await.is_err()
        {
            break;
        }
    }
}

async fn run_upower_loop(tx: mpsc::Sender<PowerEvent>) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let props = PropertiesProxy::builder(&conn)
        .destination("org.freedesktop.UPower")?
        .path("/org/freedesktop/UPower/devices/DisplayDevice")?
        .build()
        .await?;

    let device_iface = InterfaceName::try_from("org.freedesktop.UPower.Device")?;
    let initial = props.get_all(device_iface.clone()).await?;
    let upower_init_pct = initial
        .get("Percentage")
        .and_then(|v| f64::try_from(v).ok())
        .map(|p| p.round().clamp(0.0, 100.0) as u8)
        .unwrap_or(0);
    let upower_init_state = initial
        .get("State")
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);

    // Prefer canonical sysfs reading when available so all surfaces match Settings & kernel 1:1.
    let (mut current_pct, mut current_charging) = read_sysfs_battery()
        .map(|b| (b.percent, b.charging))
        .unwrap_or((upower_init_pct, is_upower_charging_state(upower_init_state)));

    let mut tracker = PowerTracker::new(current_pct, current_charging);

    // Emit initial battery & plug state immediately on startup.
    let _ = tx
        .send(PowerEvent::BatteryUpdated {
            percent: current_pct,
            charging: current_charging,
        })
        .await;

    let mut stream = props.receive_properties_changed().await?;
    let mut sync_tick = tokio::time::interval(Duration::from_secs(15));
    sync_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            maybe_signal = stream.next() => {
                let Some(signal) = maybe_signal else {
                    break;
                };
                let Ok(args) = signal.args() else {
                    continue;
                };
                if args.interface_name != device_iface {
                    continue;
                }
                if let Some(snap) = read_sysfs_battery() {
                    current_pct = snap.percent;
                    current_charging = snap.charging;
                } else {
                    if let Some(pct_val) = args.changed_properties.get("Percentage")
                        && let Ok(pct) = f64::try_from(pct_val)
                    {
                        current_pct = pct.round().clamp(0.0, 100.0) as u8;
                    }
                    if let Some(state_val) = args.changed_properties.get("State")
                        && let Ok(st) = u32::try_from(state_val)
                    {
                        current_charging = is_upower_charging_state(st);
                    }
                }
                if let Some(ev) = tracker.update(current_pct, current_charging)
                    && tx.send(ev).await.is_err()
                {
                    break;
                }
            }
            _ = sync_tick.tick() => {
                if let Some(snap) = read_sysfs_battery() {
                    current_pct = snap.percent;
                    current_charging = snap.charging;
                    if let Some(ev) = tracker.update(current_pct, current_charging)
                        && tx.send(ev).await.is_err()
                    {
                        break;
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charger_plug_in_fires_once_and_routine_percent_updates_do_not_retrigger_plug_in() {
        let mut tracker = PowerTracker::new(50, false);
        assert_eq!(
            tracker.update(50, true),
            Some(PowerEvent::ChargerConnected { percent: 50 })
        );
        assert_eq!(
            tracker.update(51, true),
            Some(PowerEvent::BatteryUpdated {
                percent: 51,
                charging: true
            })
        );
        assert_eq!(tracker.update(51, true), None);
        assert_eq!(
            tracker.update(51, false),
            Some(PowerEvent::ChargerDisconnected { percent: 51 })
        );
    }
}
