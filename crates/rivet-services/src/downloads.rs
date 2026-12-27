//! Event-driven browser & app download/transfer progress watcher.
//!
//! Listens for standard `com.canonical.Unity.LauncherEntry.Update` signals over the
//! session D-Bus (emitted by Brave, Chromium, Firefox, Dolphin, Steam, torrent clients,
//! etc.) and enriches browser downloads with the active `.crdownload` / `.part` filename
//! and byte size from `~/Downloads`. Zero polling when idle.

use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::mpsc;
use zbus::zvariant::{OwnedValue, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadProgressEvent {
    Updated {
        id: String,
        title: String,
        detail: String,
        progress: u8,
    },
    Finished {
        id: String,
        detail: Option<String>,
    },
}

struct TrackedEntry {
    last_pct: u8,
    last_sent: Instant,
    last_filename: Option<String>,
}

/// Spawns a zero-polling D-Bus listener for `com.canonical.Unity.LauncherEntry.Update` signals.
pub fn spawn_download_watcher(tx: mpsc::Sender<DownloadProgressEvent>) {
    tokio::spawn(async move {
        let Ok(conn) = zbus::Connection::session().await else {
            return;
        };

        let Ok(rule) = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("com.canonical.Unity.LauncherEntry")
            .and_then(|b| b.member("Update"))
            .map(|b| b.build())
        else {
            return;
        };

        let Ok(mut stream) = zbus::MessageStream::for_match_rule(rule, &conn, Some(64)).await
        else {
            return;
        };

        let mut active: HashMap<String, TrackedEntry> = HashMap::new();

        while let Some(Ok(msg)) = stream.next().await {
            let Ok((app_uri, props)) = msg
                .body()
                .deserialize::<(String, HashMap<String, OwnedValue>)>()
            else {
                continue;
            };

            let visible = props
                .get("progress-visible")
                .and_then(value_as_bool)
                .unwrap_or(false);
            let progress_f = props.get("progress").and_then(value_as_f64);

            let (act_id, title, is_browser) = classify_launcher_uri(&app_uri);
            let now = Instant::now();

            if visible {
                let pct = progress_f
                    .map(|p| (p.clamp(0.0, 1.0) * 100.0).round() as u8)
                    .unwrap_or(0);

                // Throttle bursts while still reacting immediately to new entries or >=1% jumps.
                let should_emit = match active.get(&act_id) {
                    None => true,
                    Some(prev) => {
                        prev.last_pct != pct
                            || now.duration_since(prev.last_sent) >= Duration::from_millis(650)
                    }
                };
                if !should_emit {
                    continue;
                }

                let (detail, filename) = if is_browser {
                    match peek_active_browser_download() {
                        Some((name, bytes)) => {
                            (format!("{name} · {}", format_bytes(bytes)), Some(name))
                        }
                        None => ("Downloading…".into(), None),
                    }
                } else {
                    ("In progress…".into(), None)
                };

                active.insert(
                    act_id.clone(),
                    TrackedEntry {
                        last_pct: pct,
                        last_sent: now,
                        last_filename: filename.or_else(|| {
                            active
                                .get(&act_id)
                                .and_then(|prev| prev.last_filename.clone())
                        }),
                    },
                );

                if tx
                    .send(DownloadProgressEvent::Updated {
                        id: act_id,
                        title,
                        detail,
                        progress: pct,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            } else if let Some(prev) = active.remove(&act_id) {
                let detail = prev
                    .last_filename
                    .map(|name| format!("Saved {name}"))
                    .or_else(|| Some("Complete".into()));
                if tx
                    .send(DownloadProgressEvent::Finished { id: act_id, detail })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    });
}

fn value_as_bool(v: &OwnedValue) -> Option<bool> {
    match &**v {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

fn value_as_f64(v: &OwnedValue) -> Option<f64> {
    match &**v {
        Value::F64(f) => Some(*f),
        Value::U32(u) => Some(*u as f64),
        Value::I32(i) => Some(*i as f64),
        _ => None,
    }
}

/// Maps a `com.canonical.Unity.LauncherEntry` URI (e.g. `application://brave-browser.desktop`)
/// into `(activity_id, display_title, is_browser)`.
pub fn classify_launcher_uri(uri: &str) -> (String, String, bool) {
    let raw = uri
        .trim()
        .strip_prefix("application://")
        .unwrap_or(uri.trim());
    let stem = raw.strip_suffix(".desktop").unwrap_or(raw);
    let lower = stem.to_ascii_lowercase();

    if lower.contains("brave") {
        return ("dl-brave".into(), "Brave Download".into(), true);
    }
    if lower.contains("firefox") {
        return ("dl-firefox".into(), "Firefox Download".into(), true);
    }
    if lower.contains("chromium") || lower.contains("google-chrome") || lower.contains("chrome") {
        return ("dl-chromium".into(), "Chrome Download".into(), true);
    }
    if lower.contains("zen") {
        return ("dl-zen".into(), "Zen Download".into(), true);
    }
    if lower.contains("vivaldi") {
        return ("dl-vivaldi".into(), "Vivaldi Download".into(), true);
    }
    if lower.contains("dolphin") {
        return ("dl-dolphin".into(), "Dolphin Transfer".into(), false);
    }
    if lower.contains("nautilus") || lower.contains("files") {
        return ("dl-files".into(), "File Transfer".into(), false);
    }
    if lower.contains("steam") {
        return ("dl-steam".into(), "Steam Download".into(), false);
    }
    if lower.contains("qbittorrent") || lower.contains("transmission") {
        return ("dl-torrent".into(), "Torrent Download".into(), false);
    }

    let short = stem.rsplit('.').next().unwrap_or(stem);
    let slug: String = short
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(28)
        .collect();
    let id = if slug.is_empty() {
        "dl-app".to_string()
    } else {
        format!("dl-{}", slug.to_ascii_lowercase())
    };
    let mut chars = short.chars();
    let pretty = match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => "Download".into(),
    };
    (id, pretty, false)
}

fn downloads_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_DOWNLOAD_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads")))
}

/// Peeks `~/Downloads` for the most recently modified active browser partial file
/// (`.crdownload`, `.part`, `.download`) and returns `(clean_filename, current_bytes)`.
fn peek_active_browser_download() -> Option<(String, u64)> {
    let dir = downloads_dir()?;
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(SystemTime, String, u64)> = None;

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(clean) = strip_partial_download_suffix(&name) else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(prev_t, _, _)| mtime > *prev_t) {
            best = Some((mtime, clean, meta.len()));
        }
    }

    best.map(|(_, name, bytes)| (name, bytes))
}

pub fn strip_partial_download_suffix(filename: &str) -> Option<String> {
    for suffix in [".crdownload", ".part", ".download"] {
        if let Some(base) = filename.strip_suffix(suffix)
            && !base.is_empty()
        {
            return Some(base.to_string());
        }
    }
    None
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_launcher_uris() {
        assert_eq!(
            classify_launcher_uri("application://brave-browser.desktop"),
            ("dl-brave".into(), "Brave Download".into(), true)
        );
        assert_eq!(
            classify_launcher_uri("application://org.kde.dolphin.desktop"),
            ("dl-dolphin".into(), "Dolphin Transfer".into(), false)
        );
        assert_eq!(
            classify_launcher_uri("application://steam.desktop"),
            ("dl-steam".into(), "Steam Download".into(), false)
        );
    }

    #[test]
    fn strips_browser_partial_suffixes_and_formats_sizes() {
        assert_eq!(
            strip_partial_download_suffix("archlinux-2026.iso.crdownload"),
            Some("archlinux-2026.iso".into())
        );
        assert_eq!(
            strip_partial_download_suffix("video.mp4.part"),
            Some("video.mp4".into())
        );
        assert_eq!(strip_partial_download_suffix("readme.txt"), None);
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(42 * 1024), "42 KB");
        assert_eq!(format_bytes(15 * 1024 * 1024), "15.0 MB");
    }
}
