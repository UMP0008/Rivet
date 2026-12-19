use futures_util::StreamExt;
use tokio::sync::mpsc;
use zbus::Connection;
use zbus::fdo::PropertiesProxy;
use zbus::names::InterfaceName;

/// UPower Device.State values: 1 = Charging, 4 = FullyCharged, 5 = PendingCharge.
pub fn is_upower_charging_state(state: u32) -> bool {
    matches!(state, 1 | 4 | 5)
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
        if let Err(err) = run_upower_loop(tx).await {
            eprintln!("Rivet: UPower watcher unavailable: {err}");
        }
    });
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
    let init_pct = initial
        .get("Percentage")
        .and_then(|v| f64::try_from(v).ok())
        .map(|p| p.round().clamp(0.0, 100.0) as u8)
        .unwrap_or(0);
    let init_state = initial
        .get("State")
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);

    let mut tracker = PowerTracker::new(init_pct, is_upower_charging_state(init_state));
    let mut current_pct = init_pct;
    let mut current_charging = is_upower_charging_state(init_state);

    // Emit initial battery & plug state immediately on startup.
    let _ = tx
        .send(PowerEvent::BatteryUpdated {
            percent: current_pct,
            charging: current_charging,
        })
        .await;

    let mut stream = props.receive_properties_changed().await?;
    while let Some(signal) = stream.next().await {
        let Ok(args) = signal.args() else {
            continue;
        };
        if args.interface_name != device_iface {
            continue;
        }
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

        if let Some(ev) = tracker.update(current_pct, current_charging)
            && tx.send(ev).await.is_err()
        {
            break;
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
