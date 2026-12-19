use crate::compositor::HyprlandBackend;
use crate::osd::{HubCommand, execute_hub_command, read_initial_hub_levels};
use std::collections::HashMap;
use std::process::Stdio;
use tokio::process::Command;
use tokio::sync::mpsc;
use zbus::Connection;
use zbus::names::BusName;
use zbus::proxy::CacheProperties;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Lock,
    Suspend,
    Reboot,
    PowerOff,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemControlSnapshot {
    pub wifi_enabled: bool,
    pub wifi_ssid: Option<String>,
    pub bt_enabled: bool,
    pub bt_device: Option<String>,
    pub night_light: bool,
    pub active_floating: bool,
    pub volume_percent: u8,
    pub volume_muted: bool,
    pub brightness_percent: u8,
}

impl Default for SystemControlSnapshot {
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
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemControlCommand {
    Refresh,
    ToggleWifi(bool),
    ToggleBluetooth(bool),
    ToggleNightLight(bool),
    ToggleFloating,
    SetVolume(u8),
    ToggleMute,
    SetBrightness(u8),
    Power(PowerAction),
}

/// Spawns an event-driven worker that executes System Controls commands and queries
/// live hardware state ONLY on-demand (zero idle polling, 0.0% idle CPU).
pub fn spawn_system_controls_worker(
    mut cmd_rx: mpsc::Receiver<SystemControlCommand>,
    snap_tx: mpsc::Sender<SystemControlSnapshot>,
    hypr: Option<HyprlandBackend>,
) {
    tokio::spawn(async move {
        let sys_conn = Connection::system().await.ok();
        while let Some(cmd) = cmd_rx.recv().await {
            match cmd {
                SystemControlCommand::Refresh => {
                    let snap = query_snapshot(sys_conn.as_ref(), hypr.as_ref()).await;
                    let _ = snap_tx.send(snap).await;
                }
                SystemControlCommand::ToggleWifi(enable) => {
                    set_wifi_enabled(sys_conn.as_ref(), enable).await;
                    let snap = query_snapshot(sys_conn.as_ref(), hypr.as_ref()).await;
                    let _ = snap_tx.send(snap).await;
                }
                SystemControlCommand::ToggleBluetooth(enable) => {
                    set_bluetooth_enabled(sys_conn.as_ref(), enable).await;
                    let snap = query_snapshot(sys_conn.as_ref(), hypr.as_ref()).await;
                    let _ = snap_tx.send(snap).await;
                }
                SystemControlCommand::ToggleNightLight(enable) => {
                    execute_hub_command(HubCommand::SetNightLight(enable)).await;
                    let snap = query_snapshot(sys_conn.as_ref(), hypr.as_ref()).await;
                    let _ = snap_tx.send(snap).await;
                }
                SystemControlCommand::ToggleFloating => {
                    if let Some(ref h) = hypr {
                        h.toggle_active_floating().await;
                    }
                    let snap = query_snapshot(sys_conn.as_ref(), hypr.as_ref()).await;
                    let _ = snap_tx.send(snap).await;
                }
                SystemControlCommand::SetVolume(pct) => {
                    execute_hub_command(HubCommand::SetVolume(pct)).await;
                }
                SystemControlCommand::ToggleMute => {
                    execute_hub_command(HubCommand::ToggleMute).await;
                    let snap = query_snapshot(sys_conn.as_ref(), hypr.as_ref()).await;
                    let _ = snap_tx.send(snap).await;
                }
                SystemControlCommand::SetBrightness(pct) => {
                    execute_hub_command(HubCommand::SetBrightness(pct)).await;
                }
                SystemControlCommand::Power(action) => {
                    execute_power_action(action).await;
                }
            }
        }
    });
}

async fn query_snapshot(
    sys_conn: Option<&Connection>,
    hypr: Option<&HyprlandBackend>,
) -> SystemControlSnapshot {
    let ((vol, bl), (wifi_enabled, wifi_ssid), (bt_enabled, bt_device), night_light, active_floating) = tokio::join!(
        read_initial_hub_levels(),
        query_wifi_state(sys_conn),
        query_bluetooth_state(sys_conn),
        is_hyprsunset_running(),
        async {
            if let Some(h) = hypr {
                h.query_active_window_floating().await
            } else {
                false
            }
        }
    );

    let (volume_percent, volume_muted) = vol.unwrap_or((50, false));
    let brightness_percent = bl.unwrap_or(70);

    SystemControlSnapshot {
        wifi_enabled,
        wifi_ssid,
        bt_enabled,
        bt_device,
        night_light,
        active_floating,
        volume_percent,
        volume_muted,
        brightness_percent,
    }
}

async fn query_wifi_state(conn: Option<&Connection>) -> (bool, Option<String>) {
    let Some(conn) = conn else {
        return (false, None);
    };
    let Ok(nm_dest) = BusName::try_from("org.freedesktop.NetworkManager") else {
        return (false, None);
    };
    let Ok(nm): zbus::Result<zbus::Proxy<'_>> = zbus::proxy::Builder::new(conn)
        .destination(nm_dest.clone())
        .and_then(|b| b.path("/org/freedesktop/NetworkManager"))
        .and_then(|b| b.interface("org.freedesktop.NetworkManager"))
        .map(|b| b.cache_properties(CacheProperties::No))
        .expect("static NM bus params")
        .build()
        .await
    else {
        return (false, None);
    };

    let enabled = nm.get_property::<bool>("WirelessEnabled").await.unwrap_or(false);
    if !enabled {
        return (false, None);
    }

    let active_paths: Vec<OwnedObjectPath> = nm
        .get_property("ActiveConnections")
        .await
        .unwrap_or_default();
    for path in active_paths {
        let Ok(builder) = zbus::proxy::Builder::new(conn)
            .destination(nm_dest.clone())
            .and_then(|b| b.path(path.as_str()))
            .and_then(|b| b.interface("org.freedesktop.NetworkManager.Connection.Active"))
        else {
            continue;
        };
        let Ok(ac): zbus::Result<zbus::Proxy<'_>> =
            builder.cache_properties(CacheProperties::No).build().await
        else {
            continue;
        };
        let conn_type = ac.get_property::<String>("Type").await.unwrap_or_default();
        let state = ac.get_property::<u32>("State").await.unwrap_or(0);
        if conn_type == "802-11-wireless"
            && state == 2
            && let Ok(id) = ac.get_property::<String>("Id").await
            && !id.trim().is_empty()
        {
            return (true, Some(id));
        }
    }
    (true, None)
}

async fn set_wifi_enabled(conn: Option<&Connection>, enable: bool) {
    if let Some(conn) = conn
        && let Ok(nm_dest) = BusName::try_from("org.freedesktop.NetworkManager")
        && let Ok(builder) = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(conn)
            .destination(nm_dest)
            .and_then(|b| b.path("/org/freedesktop/NetworkManager"))
            .and_then(|b| b.interface("org.freedesktop.NetworkManager"))
        && let Ok(nm) = builder.cache_properties(CacheProperties::No).build().await
        && nm.set_property("WirelessEnabled", enable).await.is_ok()
    {
        return;
    }
    let _ = Command::new("nmcli")
        .args(["radio", "wifi", if enable { "on" } else { "off" }])
        .kill_on_drop(true)
        .status()
        .await;
}

type ManagedObjects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

async fn query_bluetooth_state(conn: Option<&Connection>) -> (bool, Option<String>) {
    let Some(conn) = conn else {
        return (false, None);
    };
    let Ok(bluez_dest) = BusName::try_from("org.bluez") else {
        return (false, None);
    };
    let Ok(builder) = zbus::proxy::Builder::new(conn)
        .destination(bluez_dest)
        .and_then(|b| b.path("/"))
        .and_then(|b| b.interface("org.freedesktop.DBus.ObjectManager"))
    else {
        return (false, None);
    };
    let Ok(om): zbus::Result<zbus::Proxy<'_>> =
        builder.cache_properties(CacheProperties::No).build().await
    else {
        return (false, None);
    };
    let Ok(objects) = om.call::<_, _, ManagedObjects>("GetManagedObjects", &()).await else {
        return (false, None);
    };

    let mut powered = false;
    let mut connected_name: Option<String> = None;
    for ifaces in objects.values() {
        if let Some(adapter) = ifaces.get("org.bluez.Adapter1")
            && let Some(val) = adapter.get("Powered")
            && let Value::Bool(p) = &**val
        {
            powered |= *p;
        }
        if let Some(dev) = ifaces.get("org.bluez.Device1")
            && let Some(val) = dev.get("Connected")
            && let Value::Bool(true) = &**val
            && connected_name.is_none()
        {
            let name = dev
                .get("Alias")
                .or_else(|| dev.get("Name"))
                .and_then(|v| match &**v {
                    Value::Str(s) => Some(s.as_str().to_string()),
                    _ => None,
                });
            connected_name = name.or_else(|| Some("Connected".into()));
        }
    }
    (powered, if powered { connected_name } else { None })
}

async fn set_bluetooth_enabled(conn: Option<&Connection>, enable: bool) {
    if let Some(conn) = conn
        && let Ok(bluez_dest) = BusName::try_from("org.bluez")
        && let Ok(builder) = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(conn)
            .destination(bluez_dest)
            .and_then(|b| b.path("/org/bluez/hci0"))
            .and_then(|b| b.interface("org.bluez.Adapter1"))
        && let Ok(adapter) = builder.cache_properties(CacheProperties::No).build().await
        && adapter.set_property("Powered", enable).await.is_ok()
    {
        return;
    }
    let _ = Command::new("bluetoothctl")
        .args(["power", if enable { "on" } else { "off" }])
        .kill_on_drop(true)
        .status()
        .await;
}

async fn is_hyprsunset_running() -> bool {
    Command::new("pgrep")
        .args(["-x", "hyprsunset"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status()
        .await
        .is_ok_and(|s| s.success())
}

async fn execute_power_action(action: PowerAction) {
    match action {
        PowerAction::Lock => {
            if Command::new("hyprlock")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_err()
            {
                let _ = Command::new("loginctl")
                    .arg("lock-session")
                    .kill_on_drop(true)
                    .status()
                    .await;
            }
        }
        PowerAction::Suspend => {
            let _ = Command::new("systemctl")
                .arg("suspend")
                .kill_on_drop(true)
                .status()
                .await;
        }
        PowerAction::Reboot => {
            let _ = Command::new("systemctl")
                .arg("reboot")
                .kill_on_drop(true)
                .status()
                .await;
        }
        PowerAction::PowerOff => {
            let _ = Command::new("systemctl")
                .arg("poweroff")
                .kill_on_drop(true)
                .status()
                .await;
        }
    }
}
