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
    Logout,
    Suspend,
    Reboot,
    PowerOff,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNetworkInfo {
    pub ssid: String,
    pub signal: u8,
    pub secured: bool,
    pub active: bool,
    pub saved: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BtDeviceInfo {
    pub mac: String,
    pub name: String,
    pub connected: bool,
    pub battery: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppAudioStream {
    pub id: u32,
    pub name: String,
    pub volume: u8,
    pub muted: bool,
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
    pub mic_muted: bool,
    pub power_profile: String,
    pub brightness_percent: u8,
    pub wifi_networks: Option<Vec<WifiNetworkInfo>>,
    pub wifi_status: Option<String>,
    pub bt_devices: Option<Vec<BtDeviceInfo>>,
    pub audio_streams: Option<Vec<AppAudioStream>>,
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
            mic_muted: false,
            power_profile: "balanced".into(),
            brightness_percent: 70,
            wifi_networks: None,
            wifi_status: None,
            bt_devices: None,
            audio_streams: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SystemControlCommand {
    Refresh,
    ToggleWifi(bool),
    ScanWifi {
        rescan: bool,
    },
    ConnectWifi {
        ssid: String,
        password: Option<String>,
    },
    DisconnectWifi(String),
    ToggleBluetooth(bool),
    ScanBluetooth,
    ToggleBtDevice {
        mac: String,
        connect: bool,
    },
    ScanAudioStreams,
    SetAppStreamVolume {
        id: u32,
        percent: u8,
    },
    ToggleAppStreamMute(u32),
    ToggleNightLight(bool, u16),
    SetNightLightTemp(u16),
    ToggleFloating,
    SetVolume(u8),
    ToggleMute,
    ToggleMicMute,
    CyclePowerProfile,
    TakeScreenshot,
    ToggleScreenRecord,
    ToggleVoiceRecord,
    OpenWallpapers,
    OpenPowerMenu,
    OpenSettings,
    ToggleTabletMode(bool),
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
        while let Some(mut cmd) = cmd_rx.recv().await {
            // Coalesce bursty slider drag commands so we only execute the latest value
            // instead of building a laggy subprocess queue that snaps the slider backward.
            if matches!(
                cmd,
                SystemControlCommand::SetVolume(_)
                    | SystemControlCommand::SetBrightness(_)
                    | SystemControlCommand::SetNightLightTemp(_)
            ) {
                while let Ok(next) = cmd_rx.try_recv() {
                    if std::mem::discriminant(&next) == std::mem::discriminant(&cmd) {
                        cmd = next;
                    } else {
                        // Execute the coalesced slider command first, then handle `next`.
                        execute_single_cmd(cmd, sys_conn.as_ref(), hypr.as_ref(), &snap_tx).await;
                        cmd = next;
                    }
                }
            }
            execute_single_cmd(cmd, sys_conn.as_ref(), hypr.as_ref(), &snap_tx).await;
        }
    });
}

async fn execute_single_cmd(
    cmd: SystemControlCommand,
    sys_conn: Option<&Connection>,
    hypr: Option<&HyprlandBackend>,
    snap_tx: &mpsc::Sender<SystemControlSnapshot>,
) {
    match cmd {
        SystemControlCommand::Refresh => {
            let snap = query_snapshot(sys_conn, hypr).await;
            let _ = snap_tx.send(snap).await;
        }
        SystemControlCommand::ToggleWifi(enable) => {
            set_wifi_enabled(sys_conn, enable).await;
            if enable {
                tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                let snap = query_snapshot(sys_conn, hypr).await;
                let _ = snap_tx.send(snap).await;
            }
        }
        SystemControlCommand::ScanWifi { rescan } => {
            let tx = snap_tx.clone();
            let conn = sys_conn.cloned();
            let hypr_c = hypr.cloned();
            tokio::spawn(async move {
                let nets = scan_wifi_networks(rescan).await;
                let mut snap = query_snapshot(conn.as_ref(), hypr_c.as_ref()).await;
                snap.wifi_networks = Some(nets);
                snap.wifi_status = Some(String::new());
                let _ = tx.send(snap).await;
            });
        }
        SystemControlCommand::ConnectWifi { ssid, mut password } => {
            let tx = snap_tx.clone();
            let conn = sys_conn.cloned();
            let hypr_c = hypr.cloned();
            tokio::spawn(async move {
                let status_msg = connect_wifi_network(&ssid, password.as_deref()).await;
                if let Some(ref mut pw) = password {
                    crate::auth::zeroize_string(pw);
                }
                let nets = scan_wifi_networks(false).await;
                let mut snap = query_snapshot(conn.as_ref(), hypr_c.as_ref()).await;
                snap.wifi_networks = Some(nets);
                snap.wifi_status = Some(status_msg);
                let _ = tx.send(snap).await;
            });
        }
        SystemControlCommand::DisconnectWifi(ssid) => {
            let tx = snap_tx.clone();
            let conn = sys_conn.cloned();
            let hypr_c = hypr.cloned();
            tokio::spawn(async move {
                let status_msg = disconnect_wifi_network(&ssid).await;
                let nets = scan_wifi_networks(false).await;
                let mut snap = query_snapshot(conn.as_ref(), hypr_c.as_ref()).await;
                snap.wifi_networks = Some(nets);
                snap.wifi_status = Some(status_msg);
                let _ = tx.send(snap).await;
            });
        }
        SystemControlCommand::ToggleBluetooth(enable) => {
            set_bluetooth_enabled(sys_conn, enable).await;
            if enable {
                tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                let snap = query_snapshot(sys_conn, hypr).await;
                let _ = snap_tx.send(snap).await;
            }
        }
        SystemControlCommand::ScanBluetooth => {
            let devs = scan_bt_devices().await;
            let mut snap = query_snapshot(sys_conn, hypr).await;
            snap.bt_devices = Some(devs);
            let _ = snap_tx.send(snap).await;
        }
        SystemControlCommand::ToggleBtDevice { mac, connect } => {
            let verb = if connect { "connect" } else { "disconnect" };
            let _ = Command::new("bluetoothctl")
                .args([verb, &mac])
                .kill_on_drop(true)
                .status()
                .await;
            let devs = scan_bt_devices().await;
            let mut snap = query_snapshot(sys_conn, hypr).await;
            snap.bt_devices = Some(devs);
            let _ = snap_tx.send(snap).await;
        }
        SystemControlCommand::ScanAudioStreams => {
            let streams = scan_audio_streams().await;
            let mut snap = query_snapshot(sys_conn, hypr).await;
            snap.audio_streams = Some(streams);
            let _ = snap_tx.send(snap).await;
        }
        SystemControlCommand::SetAppStreamVolume { id, percent } => {
            let pct = format!("{}%", percent.min(100));
            let _ = Command::new("pactl")
                .args(["set-sink-input-volume", &id.to_string(), &pct])
                .kill_on_drop(true)
                .status()
                .await;
            let streams = scan_audio_streams().await;
            let mut snap = query_snapshot(sys_conn, hypr).await;
            snap.audio_streams = Some(streams);
            let _ = snap_tx.send(snap).await;
        }
        SystemControlCommand::ToggleAppStreamMute(id) => {
            let _ = Command::new("pactl")
                .args(["set-sink-input-mute", &id.to_string(), "toggle"])
                .kill_on_drop(true)
                .status()
                .await;
            let streams = scan_audio_streams().await;
            let mut snap = query_snapshot(sys_conn, hypr).await;
            snap.audio_streams = Some(streams);
            let _ = snap_tx.send(snap).await;
        }
        SystemControlCommand::ToggleNightLight(enable, temp_k) => {
            execute_hub_command(HubCommand::SetNightLightTemp {
                enabled: enable,
                temp_k,
            })
            .await;
        }
        SystemControlCommand::SetNightLightTemp(temp_k) => {
            execute_hub_command(HubCommand::SetNightLightTemp {
                enabled: true,
                temp_k,
            })
            .await;
        }
        SystemControlCommand::ToggleFloating => {
            if let Some(h) = hypr {
                let _ = h.toggle_workspace_tiling().await;
            }
        }
        SystemControlCommand::SetVolume(pct) => {
            execute_hub_command(HubCommand::SetVolume(pct)).await;
        }
        SystemControlCommand::ToggleMute => {
            execute_hub_command(HubCommand::ToggleMute).await;
        }
        SystemControlCommand::ToggleMicMute => {
            let _ = Command::new("wpctl")
                .args(["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"])
                .kill_on_drop(true)
                .status()
                .await;
        }
        SystemControlCommand::CyclePowerProfile => {
            cycle_power_profile().await;
        }
        SystemControlCommand::TakeScreenshot => {
            spawn_screenshot();
        }
        SystemControlCommand::ToggleScreenRecord | SystemControlCommand::ToggleVoiceRecord => {}
        SystemControlCommand::OpenWallpapers
        | SystemControlCommand::OpenPowerMenu
        | SystemControlCommand::OpenSettings
        | SystemControlCommand::ToggleTabletMode(_) => {}
        SystemControlCommand::SetBrightness(pct) => {
            execute_hub_command(HubCommand::SetBrightness(pct)).await;
        }
        SystemControlCommand::Power(action) => {
            execute_power_action(action).await;
        }
    }
}

async fn query_snapshot(
    sys_conn: Option<&Connection>,
    hypr: Option<&HyprlandBackend>,
) -> SystemControlSnapshot {
    let (
        (vol, bl),
        (wifi_enabled, wifi_ssid),
        (bt_enabled, bt_device),
        night_light,
        active_floating,
        mic_muted,
        power_profile,
    ) = tokio::join!(
        read_initial_hub_levels(),
        query_wifi_state(sys_conn),
        query_bluetooth_state(sys_conn),
        is_hyprsunset_running(),
        async {
            if let Some(h) = hypr {
                h.query_workspace_floating().await
            } else {
                false
            }
        },
        query_mic_muted(),
        query_power_profile(),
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
        mic_muted,
        power_profile,
        brightness_percent,
        wifi_networks: None,
        wifi_status: None,
        bt_devices: None,
        audio_streams: None,
    }
}

fn split_nmcli_terse(line: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&next) = chars.peek()
                && (next == ':' || next == '\\')
            {
                cur.push(chars.next().unwrap());
                continue;
            }
            cur.push(c);
        } else if c == ':' {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    parts.push(cur);
    parts
}

async fn run_nmcli_timeout(
    args: &[&str],
    timeout_secs: u64,
) -> Result<std::process::Output, String> {
    let fut = Command::new("nmcli").args(args).kill_on_drop(true).output();
    match tokio::time::timeout(std::time::Duration::from_secs(timeout_secs), fut).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(_)) => Err("nmcli unavailable".into()),
        Err(_) => Err("Wi-Fi operation timed out".into()),
    }
}

async fn list_saved_wifi_ssids() -> std::collections::HashSet<String> {
    let mut saved = std::collections::HashSet::new();
    let Ok(out) = run_nmcli_timeout(&["-t", "-f", "NAME,TYPE", "connection", "show"], 4).await
    else {
        return saved;
    };
    if !out.status.success() {
        return saved;
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let fields = split_nmcli_terse(line);
        if fields.len() >= 2 && fields[1] == "802-11-wireless" && !fields[0].is_empty() {
            saved.insert(fields[0].clone());
        }
    }
    saved
}

async fn disconnect_wifi_network(ssid: &str) -> String {
    if let Ok(out) = run_nmcli_timeout(&["--wait", "6", "connection", "down", "id", ssid], 8).await
        && out.status.success()
    {
        return format!("Disconnected from {ssid}");
    }
    // Fallback: profile name may differ from SSID (e.g. "Auto MyWifi"); disconnect active wireless UUID.
    if let Ok(out) = run_nmcli_timeout(
        &["-t", "-f", "UUID,TYPE", "connection", "show", "--active"],
        4,
    )
    .await
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let fields = split_nmcli_terse(line);
            if fields.len() >= 2
                && fields[1] == "802-11-wireless"
                && !fields[0].is_empty()
                && let Ok(down) = run_nmcli_timeout(
                    &["--wait", "6", "connection", "down", "uuid", &fields[0]],
                    8,
                )
                .await
                && down.status.success()
            {
                return format!("Disconnected from {ssid}");
            }
        }
    }
    format!("Could not disconnect {ssid}")
}

fn friendly_wifi_error(ssid: &str, stderr: &str) -> String {
    let err = stderr.trim();
    if err.contains("Secrets were required")
        || err.contains("802-11-wireless-security")
        || err.contains("No secrets were provided")
    {
        "Incorrect or missing password".into()
    } else if err.contains("No network with SSID") {
        format!("Network '{ssid}' not in range")
    } else if err.is_empty() {
        format!("Could not connect to {ssid}")
    } else {
        err.lines()
            .next()
            .unwrap_or("Connection failed")
            .to_string()
    }
}

async fn connect_wifi_network(ssid: &str, password: Option<&str>) -> String {
    let ssid = ssid.trim();
    if ssid.is_empty() || ssid.starts_with('-') || ssid.chars().any(|c| c.is_control()) {
        return "Invalid network name".into();
    }

    let saved = list_saved_wifi_ssids().await;

    // If no password supplied and a saved profile exists, bring it up directly.
    if password.is_none() && saved.contains(ssid) {
        match run_nmcli_timeout(&["--wait", "15", "connection", "up", "id", ssid], 18).await {
            Ok(o) if o.status.success() => return format!("Connected to {ssid}"),
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr);
                return friendly_wifi_error(ssid, &err);
            }
            Err(e) => return e,
        }
    }

    // If a new password was provided for an already-saved profile, remove the stale profile first
    // so NetworkManager doesn't reuse stale/broken secrets or create duplicate "<ssid> 1" profiles.
    if password.is_some_and(|p| !p.is_empty()) && saved.contains(ssid) {
        let _ = run_nmcli_timeout(&["connection", "delete", "id", ssid], 5).await;
    }

    let mut args: Vec<&str> = vec!["--wait", "15", "dev", "wifi", "connect", ssid];
    if let Some(pw) = password
        && !pw.is_empty()
    {
        args.push("password");
        args.push(pw);
    }

    let first = run_nmcli_timeout(&args, 18).await;
    match first {
        Ok(o) if o.status.success() => format!("Connected to {ssid}"),
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).to_string();
            // If AP wasn't in NM's cached scan list yet, do one bounded rescan and retry once.
            if err.contains("No network with SSID") {
                let _ = run_nmcli_timeout(&["--wait", "6", "dev", "wifi", "rescan"], 8).await;
                if let Ok(retry) = run_nmcli_timeout(&args, 18).await {
                    if retry.status.success() {
                        return format!("Connected to {ssid}");
                    }
                    return friendly_wifi_error(ssid, &String::from_utf8_lossy(&retry.stderr));
                }
            }
            friendly_wifi_error(ssid, &err)
        }
        Err(e) => e,
    }
}

async fn scan_wifi_networks(rescan: bool) -> Vec<WifiNetworkInfo> {
    let saved = list_saved_wifi_ssids().await;
    // Always pass explicit `--rescan no` for instant (<25ms) cached lists, or single-pass
    // `--rescan yes` with fallback to `--rescan no` if NetworkManager rate-limits back-to-back rescans.
    let rescan_flag = if rescan { "yes" } else { "no" };
    let list_args = [
        "--wait",
        if rescan { "8" } else { "4" },
        "-t",
        "-f",
        "IN-USE,SSID,SIGNAL,SECURITY",
        "dev",
        "wifi",
        "list",
        "--rescan",
        rescan_flag,
    ];
    let mut out = run_nmcli_timeout(&list_args, if rescan { 10 } else { 5 }).await;
    if rescan && !out.as_ref().is_ok_and(|o| o.status.success()) {
        let fallback_args = [
            "--wait",
            "4",
            "-t",
            "-f",
            "IN-USE,SSID,SIGNAL,SECURITY",
            "dev",
            "wifi",
            "list",
            "--rescan",
            "no",
        ];
        out = run_nmcli_timeout(&fallback_args, 5).await;
    }
    let Ok(out) = out else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let mut best_by_ssid: HashMap<String, WifiNetworkInfo> = HashMap::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let parts = split_nmcli_terse(line);
        if parts.len() < 4 {
            continue;
        }
        let active = parts[0].trim() == "*";
        let ssid = parts[1].trim();
        if ssid.is_empty() {
            continue;
        }
        let signal = parts[2].trim().parse::<u8>().unwrap_or(0).min(100);
        let sec = parts[3].trim();
        let secured = !sec.is_empty() && sec != "--";
        let is_saved = saved.contains(ssid);
        let entry = best_by_ssid
            .entry(ssid.to_string())
            .or_insert_with(|| WifiNetworkInfo {
                ssid: ssid.to_string(),
                signal,
                secured,
                active,
                saved: is_saved,
            });
        if active {
            entry.active = true;
        }
        entry.saved |= is_saved;
        if signal > entry.signal {
            entry.signal = signal;
            entry.secured = secured;
        }
    }
    let mut list: Vec<WifiNetworkInfo> = best_by_ssid.into_values().collect();
    list.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| b.saved.cmp(&a.saved))
            .then_with(|| b.signal.cmp(&a.signal))
    });
    list.truncate(6);
    list
}

async fn scan_bt_devices() -> Vec<BtDeviceInfo> {
    let Ok(out) = Command::new("bluetoothctl")
        .args(["devices", "Paired"])
        .kill_on_drop(true)
        .output()
        .await
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let mut list = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(rest) = line.strip_prefix("Device ") {
            let mut parts = rest.splitn(2, ' ');
            if let (Some(mac), Some(name)) = (parts.next(), parts.next()) {
                let mut connected = false;
                let mut battery = None;
                if let Ok(info) = Command::new("bluetoothctl")
                    .args(["info", mac])
                    .kill_on_drop(true)
                    .output()
                    .await
                    && info.status.success()
                {
                    let txt = String::from_utf8_lossy(&info.stdout);
                    connected = txt.contains("Connected: yes");
                    if let Some(bline) = txt.lines().find(|l| l.contains("Battery Percentage:"))
                        && let Some(start) = bline.find('(')
                        && let Some(end) = bline[start + 1..].find(')')
                    {
                        battery = bline[start + 1..start + 1 + end].trim().parse::<u8>().ok();
                    }
                }
                list.push(BtDeviceInfo {
                    mac: mac.to_string(),
                    name: name.trim().to_string(),
                    connected,
                    battery,
                });
            }
        }
    }
    list.sort_by(|a, b| b.connected.cmp(&a.connected).then(a.name.cmp(&b.name)));
    list.truncate(6);
    list
}

async fn query_mic_muted() -> bool {
    let Ok(out) = Command::new("wpctl")
        .args(["get-volume", "@DEFAULT_AUDIO_SOURCE@"])
        .kill_on_drop(true)
        .output()
        .await
    else {
        return false;
    };
    String::from_utf8_lossy(&out.stdout).contains("[MUTED]")
}

async fn query_power_profile() -> String {
    if let Ok(out) = Command::new("powerprofilesctl")
        .arg("get")
        .kill_on_drop(true)
        .output()
        .await
        && out.status.success()
    {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !s.is_empty() {
            return s;
        }
    }
    if let Ok(raw) = std::fs::read_to_string("/sys/firmware/acpi/platform_profile") {
        let s = raw.trim().to_string();
        if !s.is_empty() {
            return s;
        }
    }
    "balanced".into()
}

async fn cycle_power_profile() {
    let cur = query_power_profile().await;
    let next = match cur.as_str() {
        "balanced" => "performance",
        "performance" => "power-saver",
        _ => "balanced",
    };
    let _ = Command::new("powerprofilesctl")
        .args(["set", next])
        .kill_on_drop(true)
        .status()
        .await;
}

fn spawn_screenshot() {
    let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) else {
        return;
    };
    let bin = std::path::PathBuf::from(home).join(".local/bin/rivet-screenshot");
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let _ = Command::new(bin)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    });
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

    let enabled = nm
        .get_property::<bool>("WirelessEnabled")
        .await
        .unwrap_or(false);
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
    let Ok(objects) = om
        .call::<_, _, ManagedObjects>("GetManagedObjects", &())
        .await
    else {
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
        PowerAction::Logout => {
            let hypr_ok = Command::new("hyprctl")
                .args(["dispatch", "exit"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await
                .is_ok_and(|s| s.success());
            if !hypr_ok {
                if let Ok(sid) = std::env::var("XDG_SESSION_ID")
                    && !sid.trim().is_empty()
                {
                    let _ = Command::new("loginctl")
                        .args(["terminate-session", sid.trim()])
                        .kill_on_drop(true)
                        .status()
                        .await;
                } else {
                    let user = crate::auth::current_username();
                    let _ = Command::new("loginctl")
                        .args(["terminate-user", &user])
                        .kill_on_drop(true)
                        .status()
                        .await;
                }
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

async fn scan_audio_streams() -> Vec<AppAudioStream> {
    let Ok(out) = Command::new("pactl")
        .args(["list", "sink-inputs"])
        .kill_on_drop(true)
        .output()
        .await
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_pactl_sink_inputs(&String::from_utf8_lossy(&out.stdout))
}

pub fn parse_pactl_sink_inputs(raw: &str) -> Vec<AppAudioStream> {
    let mut streams = Vec::new();
    let mut cur_id: Option<u32> = None;
    let mut cur_name: Option<String> = None;
    let mut cur_vol: u8 = 100;
    let mut cur_muted = false;

    let flush = |streams: &mut Vec<AppAudioStream>,
                 id: &mut Option<u32>,
                 name: &mut Option<String>,
                 vol: &mut u8,
                 muted: &mut bool| {
        if let Some(sid) = id.take() {
            let label = name
                .take()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Stream #{sid}"));
            streams.push(AppAudioStream {
                id: sid,
                name: label,
                volume: (*vol).min(100),
                muted: *muted,
            });
        }
        *vol = 100;
        *muted = false;
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Sink Input #") {
            flush(
                &mut streams,
                &mut cur_id,
                &mut cur_name,
                &mut cur_vol,
                &mut cur_muted,
            );
            cur_id = rest.trim().parse::<u32>().ok();
        } else if let Some(rest) = trimmed.strip_prefix("Mute:") {
            cur_muted = rest.trim().eq_ignore_ascii_case("yes");
        } else if trimmed.starts_with("Volume:") {
            if let Some(pct_pos) = trimmed.find('%') {
                let before = &trimmed[..pct_pos];
                if let Some(digits) = before
                    .rsplit(|c: char| !c.is_ascii_digit())
                    .next()
                    .filter(|d| !d.is_empty())
                    && let Ok(v) = digits.parse::<u16>()
                {
                    cur_vol = v.min(100) as u8;
                }
            }
        } else if let Some(val) = trimmed
            .strip_prefix("application.name = ")
            .or_else(|| trimmed.strip_prefix("node.name = "))
        {
            let clean = val.trim().trim_matches('"').trim();
            if !clean.is_empty() && (cur_name.is_none() || trimmed.starts_with("application.name"))
            {
                cur_name = Some(clean.to_string());
            }
        }
    }
    flush(
        &mut streams,
        &mut cur_id,
        &mut cur_name,
        &mut cur_vol,
        &mut cur_muted,
    );
    streams
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pactl_sink_inputs_cleanly() {
        let sample = r#"Sink Input #42
	Driver: PipeWire
	Mute: no
	Volume: front-left: 49152 /  75% / -7.50 dB,   front-right: 49152 /  75% / -7.50 dB
	Properties:
		application.name = "Firefox"
		node.name = "firefox"

Sink Input #58
	Driver: PipeWire
	Mute: yes
	Volume: front-left: 65536 / 100% / 0.00 dB
	Properties:
		application.name = "Spotify"
"#;
        let parsed = parse_pactl_sink_inputs(sample);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].id, 42);
        assert_eq!(parsed[0].name, "Firefox");
        assert_eq!(parsed[0].volume, 75);
        assert!(!parsed[0].muted);
        assert_eq!(parsed[1].id, 58);
        assert_eq!(parsed[1].name, "Spotify");
        assert!(parsed[1].muted);
    }
}
