use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::mpsc;
use zbus::names::BusName;
use zbus::proxy::CacheProperties;
use zbus::zvariant::{OwnedValue, Value};

const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
const DBUS_TIMEOUT: Duration = Duration::from_millis(800);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaPlaybackStatus {
    Playing,
    Paused,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaSnapshot {
    pub bus_name: String,
    pub title: String,
    pub artist: String,
    pub art_path: Option<String>,
    pub duration_ms: u64,
    pub position_ms: u64,
    pub status: MediaPlaybackStatus,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MediaCommand {
    PlayPause,
    Next,
    Previous,
    /// Seek to a normalized fraction `0.0..=1.0` of the track's total duration.
    SeekRatio(f64),
}

/// Spawns a reactive MPRIS2 watcher over the session D-Bus that emits live `MediaSnapshot`
/// updates and executes `MediaCommand`s from the interactive notch.
pub fn spawn_mpris_watcher(
    tx: mpsc::Sender<Option<MediaSnapshot>>,
    mut cmd_rx: mpsc::Receiver<MediaCommand>,
) {
    tokio::spawn(async move {
        let Ok(conn) = zbus::Connection::session().await else {
            return;
        };

        let mut active_bus: Option<String> = None;
        let mut last_duration_ms: u64 = 0;

        let rule_props = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.DBus.Properties")
            .ok()
            .and_then(|b| b.member("PropertiesChanged").ok())
            .and_then(|b| b.path(MPRIS_PATH).ok())
            .map(|b| b.build());
        let rule_names = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.DBus")
            .ok()
            .and_then(|b| b.member("NameOwnerChanged").ok())
            .map(|b| b.build());

        if let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn).await {
            if let Some(ref r) = rule_props {
                let _ = dbus.add_match_rule(r.clone()).await;
            }
            if let Some(ref r) = rule_names {
                let _ = dbus.add_match_rule(r.clone()).await;
            }
        }

        let mut stream = zbus::MessageStream::from(&conn);

        // Initial discovery pass.
        if let Some(snap) = pick_best_player(&conn).await {
            active_bus = Some(snap.bus_name.clone());
            last_duration_ms = snap.duration_ms;
            let _ = tx.send(Some(snap)).await;
        }

        // Light 2.5s fallback sync while a player is active (D-Bus PropertiesChanged handles
        // instant updates; this only catches silent browser tab closes).
        let mut sync_interval = tokio::time::interval(Duration::from_millis(2_500));
        sync_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                Some(cmd) = cmd_rx.recv() => {
                    let target = match active_bus.clone() {
                        Some(b) => Some(b),
                        None => pick_best_player(&conn).await.map(|s| s.bus_name),
                    };
                    if let Some(ref bus) = target {
                        let _ = tokio::time::timeout(
                            DBUS_TIMEOUT,
                            execute_media_command(&conn, bus, cmd, last_duration_ms),
                        ).await;
                        tokio::time::sleep(Duration::from_millis(80)).await;
                        let snap = pick_best_player(&conn).await;
                        active_bus = snap.as_ref().map(|s| s.bus_name.clone());
                        last_duration_ms = snap.as_ref().map(|s| s.duration_ms).unwrap_or(0);
                        let _ = tx.send(snap).await;
                    }
                }
                maybe_msg = stream.next() => {
                    let Some(Ok(msg)) = maybe_msg else {
                        continue;
                    };
                    let hdr = msg.header();
                    let is_mpris_path = hdr.path().is_some_and(|p| p.as_str() == MPRIS_PATH);
                    let is_name_owner = hdr.member().is_some_and(|m| m.as_str() == "NameOwnerChanged");
                    if is_mpris_path || is_name_owner {
                        let snap = pick_best_player(&conn).await;
                        let changed = snap.is_some() || active_bus.is_some();
                        active_bus = snap.as_ref().map(|s| s.bus_name.clone());
                        last_duration_ms = snap.as_ref().map(|s| s.duration_ms).unwrap_or(0);
                        if changed {
                            let _ = tx.send(snap).await;
                        }
                    }
                }
                _ = sync_interval.tick(), if active_bus.is_some() => {
                    let snap = pick_best_player(&conn).await;
                    active_bus = snap.as_ref().map(|s| s.bus_name.clone());
                    last_duration_ms = snap.as_ref().map(|s| s.duration_ms).unwrap_or(0);
                    let _ = tx.send(snap).await;
                }
            }
        }
    });
}

async fn execute_media_command(
    conn: &zbus::Connection,
    bus_name: &str,
    cmd: MediaCommand,
    duration_ms: u64,
) {
    let Ok(dest) = BusName::try_from(bus_name) else {
        return;
    };
    match cmd {
        MediaCommand::PlayPause => {
            let _ = conn
                .call_method(Some(dest), MPRIS_PATH, Some(PLAYER_IFACE), "PlayPause", &())
                .await;
        }
        MediaCommand::Next => {
            let _ = conn
                .call_method(Some(dest), MPRIS_PATH, Some(PLAYER_IFACE), "Next", &())
                .await;
        }
        MediaCommand::Previous => {
            let _ = conn
                .call_method(Some(dest), MPRIS_PATH, Some(PLAYER_IFACE), "Previous", &())
                .await;
        }
        MediaCommand::SeekRatio(ratio) => {
            if duration_ms == 0 {
                return;
            }
            let target_us = ((ratio.clamp(0.0, 1.0) * duration_ms as f64) * 1_000.0) as i64;
            if let Ok(proxy) = bare_player_proxy(conn, dest.clone()).await {
                if let Ok(meta) = proxy
                    .get_property::<HashMap<String, OwnedValue>>("Metadata")
                    .await
                    && let Some(track_id_val) = meta.get("mpris:trackid")
                {
                    let maybe_path = match &**track_id_val {
                        Value::ObjectPath(p) => Some(p.clone()),
                        Value::Str(s) => zbus::zvariant::ObjectPath::try_from(s.as_str()).ok(),
                        _ => None,
                    };
                    if let Some(track_id) = maybe_path {
                        let _ = conn
                            .call_method(
                                Some(dest),
                                MPRIS_PATH,
                                Some(PLAYER_IFACE),
                                "SetPosition",
                                &(track_id, target_us),
                            )
                            .await;
                        return;
                    }
                }
                if let Ok(cur_us) = proxy.get_property::<i64>("Position").await {
                    let delta = target_us - cur_us;
                    let _ = conn
                        .call_method(
                            Some(dest),
                            MPRIS_PATH,
                            Some(PLAYER_IFACE),
                            "Seek",
                            &(delta,),
                        )
                        .await;
                }
            }
        }
    }
}

async fn bare_player_proxy<'a>(
    conn: &'a zbus::Connection,
    dest: BusName<'a>,
) -> zbus::Result<zbus::Proxy<'a>> {
    zbus::proxy::Builder::new(conn)
        .destination(dest)?
        .path(MPRIS_PATH)?
        .interface(PLAYER_IFACE)?
        .cache_properties(CacheProperties::No)
        .build()
        .await
}

async fn pick_best_player(conn: &zbus::Connection) -> Option<MediaSnapshot> {
    let dbus = tokio::time::timeout(DBUS_TIMEOUT, zbus::fdo::DBusProxy::new(conn))
        .await
        .ok()?
        .ok()?;
    let names = tokio::time::timeout(DBUS_TIMEOUT, dbus.list_names())
        .await
        .ok()?
        .ok()?;

    let mut best: Option<(u32, MediaSnapshot)> = None;
    for name in names {
        let s = name.as_str();
        if !s.starts_with(MPRIS_PREFIX) {
            continue;
        }
        let Some(snap) = tokio::time::timeout(DBUS_TIMEOUT, read_player_snapshot(conn, s))
            .await
            .ok()
            .flatten()
        else {
            continue;
        };
        let mut score = match snap.status {
            MediaPlaybackStatus::Playing => 100,
            MediaPlaybackStatus::Paused => 10,
            MediaPlaybackStatus::Stopped => 0,
        };
        if snap.art_path.is_some() {
            score += 40;
        }
        if !snap.artist.trim().is_empty() {
            score += 20;
        }
        if snap.duration_ms > 0 {
            score += 5;
        }
        if best
            .as_ref()
            .is_none_or(|(best_score, _)| score > *best_score)
        {
            best = Some((score, snap));
        }
    }
    best.map(|(_, snap)| snap)
}

async fn read_player_snapshot(conn: &zbus::Connection, bus_name: &str) -> Option<MediaSnapshot> {
    let dest = BusName::try_from(bus_name).ok()?;
    let proxy = bare_player_proxy(conn, dest).await.ok()?;

    let status_str = proxy
        .get_property::<String>("PlaybackStatus")
        .await
        .unwrap_or_default();
    let status = match status_str.as_str() {
        "Playing" => MediaPlaybackStatus::Playing,
        "Paused" => MediaPlaybackStatus::Paused,
        _ => MediaPlaybackStatus::Stopped,
    };
    if status == MediaPlaybackStatus::Stopped {
        return None;
    }

    let meta = proxy
        .get_property::<HashMap<String, OwnedValue>>("Metadata")
        .await
        .ok()?;
    let title = extract_string(&meta, "xesam:title").unwrap_or_default();
    if title.trim().is_empty() {
        return None;
    }
    let artist = extract_artist(&meta).unwrap_or_default();
    let art_url = extract_string(&meta, "mpris:artUrl");
    let art_path = match art_url {
        Some(url) => resolve_art_path(&url).await,
        None => None,
    };
    let duration_us = extract_u64(&meta, "mpris:length").unwrap_or(0);
    let pos_us = proxy
        .get_property::<i64>("Position")
        .await
        .unwrap_or(0)
        .max(0) as u64;

    Some(MediaSnapshot {
        bus_name: bus_name.to_string(),
        title,
        artist,
        art_path,
        duration_ms: duration_us / 1_000,
        position_ms: pos_us / 1_000,
        status,
    })
}

fn extract_string(meta: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    let val = meta.get(key)?;
    match &**val {
        Value::Str(s) => Some(s.as_str().to_string()),
        _ => None,
    }
}

fn extract_artist(meta: &HashMap<String, OwnedValue>) -> Option<String> {
    let val = meta.get("xesam:artist")?;
    match &**val {
        Value::Array(arr) => {
            let joined: Vec<String> = arr
                .iter()
                .filter_map(|v| match v {
                    Value::Str(s) => Some(s.as_str().to_string()),
                    _ => None,
                })
                .collect();
            (!joined.is_empty()).then(|| joined.join(", "))
        }
        Value::Str(s) => Some(s.as_str().to_string()),
        _ => None,
    }
}

fn extract_u64(meta: &HashMap<String, OwnedValue>, key: &str) -> Option<u64> {
    let val = meta.get(key)?;
    match &**val {
        Value::U64(n) => Some(*n),
        Value::I64(n) => Some((*n).max(0) as u64),
        Value::U32(n) => Some(*n as u64),
        Value::I32(n) => Some((*n).max(0) as u64),
        _ => None,
    }
}

async fn resolve_art_path(url: &str) -> Option<String> {
    if let Some(path) = url.strip_prefix("file://") {
        return Some(percent_decode_path(path));
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return None;
    }

    let hash = url.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let dir = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("rivet")
        .join("art");
    let dest = dir.join(format!("{hash:016x}.img"));
    if tokio::fs::metadata(&dest).await.is_ok() {
        return Some(dest.to_string_lossy().into_owned());
    }

    let _ = tokio::fs::create_dir_all(&dir).await;
    let status = Command::new("curl")
        .args(["-sS", "-L", "--max-time", "4", "-o"])
        .arg(&dest)
        .arg(url)
        .kill_on_drop(true)
        .status()
        .await
        .ok()?;
    if status.success() {
        Some(dest.to_string_lossy().into_owned())
    } else {
        None
    }
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
