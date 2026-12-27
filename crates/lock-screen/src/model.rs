//! Pure state model for Rivet's Lock Screen (Phase 7).

use rivet_services::auth::zeroize_string;
use rivet_services::connectivity::ConnectivityEvent;
use rivet_services::lyrics::LyricLine;
use rivet_services::media::{MediaPlaybackStatus, MediaSnapshot};
use std::path::PathBuf;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthPhase {
    /// Clean ambient lock view; starts authenticating the moment the user types or clicks unlock.
    Ambient,
    /// Password entry capsule active.
    Entering,
    /// PAM verification in progress on background worker.
    Verifying,
    /// PAM rejected credentials; shake animation + error message.
    Error,
}

#[derive(Clone, Debug)]
pub struct LockScreenModel {
    pub locked: bool,
    pub auth_phase: AuthPhase,
    pub password: String,
    pub error_message: Option<String>,
    pub error_started_at: Option<Instant>,
    pub username: String,
    pub display_name: String,
    pub hostname: String,
    pub avatar_path: Option<PathBuf>,

    pub wallpaper_path: Option<PathBuf>,
    pub accent_rgb: (f64, f64, f64),

    // Minimal privacy-safe status
    pub wifi_connected: bool,
    pub bluetooth_connected: bool,
    pub battery_percent: Option<u8>,
    pub battery_charging: bool,
    /// Privacy-preserving notification indicators: accent dots only, NEVER private titles/bodies.
    pub notification_dots: Vec<(f64, f64, f64)>,

    // Live music + synced lyrics state
    pub media: Option<MediaSnapshot>,
    pub media_updated_at: Option<Instant>,
    pub lyrics: Vec<LyricLine>,
}

impl Default for LockScreenModel {
    fn default() -> Self {
        let username = rivet_services::auth::current_username();
        let display_name = resolve_display_name(&username);
        let hostname = resolve_hostname();
        let avatar_path = resolve_avatar_path(&username);
        Self {
            locked: false,
            auth_phase: AuthPhase::Ambient,
            password: String::new(),
            error_message: None,
            error_started_at: None,
            username,
            display_name,
            hostname,
            avatar_path,
            wallpaper_path: None,
            accent_rgb: (0.45, 0.65, 0.96),
            wifi_connected: false,
            bluetooth_connected: false,
            battery_percent: None,
            battery_charging: false,
            notification_dots: Vec::new(),
            media: None,
            media_updated_at: None,
            lyrics: Vec::new(),
        }
    }
}

fn resolve_display_name(username: &str) -> String {
    if let Ok(passwd) = std::fs::read_to_string("/etc/passwd") {
        let prefix = format!("{username}:");
        for line in passwd.lines() {
            if let Some(rest) = line.strip_prefix(&prefix) {
                let fields: Vec<&str> = rest.split(':').collect();
                if let Some(gecos) = fields.get(3) {
                    let full = gecos.split(',').next().unwrap_or("").trim();
                    if !full.is_empty() {
                        return full.to_string();
                    }
                }
            }
        }
    }
    username
        .split(['_', '-', '.'])
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn resolve_hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "linux".to_string())
}

fn resolve_avatar_path(username: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        let h = PathBuf::from(home);
        candidates.push(h.join(".face"));
        candidates.push(h.join(".face.icon"));
    }
    candidates.push(PathBuf::from(format!(
        "/var/lib/AccountsService/icons/{username}"
    )));
    candidates.into_iter().find(|p| p.is_file())
}

impl LockScreenModel {
    pub fn set_accent_rgb(&mut self, rgb: [u8; 3]) {
        self.accent_rgb = (
            rgb[0] as f64 / 255.0,
            rgb[1] as f64 / 255.0,
            rgb[2] as f64 / 255.0,
        );
    }

    pub fn on_lock_opened(&mut self) {
        self.locked = true;
        self.auth_phase = AuthPhase::Ambient;
        zeroize_string(&mut self.password);
        self.error_message = None;
        self.error_started_at = None;
    }

    pub fn on_unlocked(&mut self) {
        self.locked = false;
        self.auth_phase = AuthPhase::Ambient;
        zeroize_string(&mut self.password);
        self.error_message = None;
        self.error_started_at = None;
    }

    pub fn push_char(&mut self, ch: char) {
        if self.auth_phase == AuthPhase::Verifying || ch.is_control() {
            return;
        }
        if self.password.len() < 128 {
            self.password.push(ch);
        }
        self.auth_phase = AuthPhase::Entering;
        self.error_message = None;
    }

    pub fn backspace(&mut self) {
        if self.auth_phase == AuthPhase::Verifying {
            return;
        }
        self.password.pop();
        self.error_message = None;
        if self.password.is_empty() {
            self.auth_phase = AuthPhase::Entering;
        }
    }

    pub fn clear_password(&mut self) {
        zeroize_string(&mut self.password);
        self.error_message = None;
    }

    pub fn set_auth_error(&mut self, msg: String) {
        zeroize_string(&mut self.password);
        self.auth_phase = AuthPhase::Error;
        self.error_message = Some(msg);
        self.error_started_at = Some(Instant::now());
    }

    pub fn set_battery(&mut self, percent: u8, charging: bool) {
        self.battery_percent = Some(percent);
        self.battery_charging = charging;
    }

    pub fn on_connectivity(&mut self, ev: &ConnectivityEvent) {
        match ev {
            ConnectivityEvent::WifiConnected { .. } => self.wifi_connected = true,
            ConnectivityEvent::WifiDisconnected => self.wifi_connected = false,
            ConnectivityEvent::BluetoothConnected { .. } => self.bluetooth_connected = true,
            ConnectivityEvent::BluetoothDisconnected { .. } => self.bluetooth_connected = false,
        }
    }

    pub fn push_notification_dot(&mut self, accent: (f64, f64, f64)) {
        if self.notification_dots.len() >= 8 {
            self.notification_dots.remove(0);
        }
        self.notification_dots.push(accent);
    }

    pub fn clear_notifications(&mut self) {
        self.notification_dots.clear();
    }

    pub fn has_active_media(&self) -> bool {
        self.media.as_ref().is_some_and(|m| {
            matches!(
                m.status,
                MediaPlaybackStatus::Playing | MediaPlaybackStatus::Paused
            )
        })
    }

    /// Computes live interpolated playback position in milliseconds.
    pub fn current_media_position_ms(&self) -> u64 {
        let Some(ref m) = self.media else {
            return 0;
        };
        let mut pos = m.position_ms;
        if m.status == MediaPlaybackStatus::Playing
            && let Some(ts) = self.media_updated_at
        {
            pos = pos.saturating_add(ts.elapsed().as_millis() as u64);
        }
        if m.duration_ms > 0 {
            pos.min(m.duration_ms)
        } else {
            pos
        }
    }

    /// Returns `(prev_line, active_line, next_line)` for synced lyrics at the current position.
    pub fn active_lyric_window(&self) -> (Option<&str>, Option<&str>, Option<&str>) {
        if self.lyrics.is_empty() {
            return (None, None, None);
        }
        let pos = self.current_media_position_ms();
        let idx = self
            .lyrics
            .partition_point(|l| l.time_ms <= pos)
            .saturating_sub(1);
        let prev = if idx > 0 {
            Some(self.lyrics[idx - 1].text.as_str())
        } else {
            None
        };
        let curr = self.lyrics.get(idx).map(|l| l.text.as_str());
        let next = self.lyrics.get(idx + 1).map(|l| l.text.as_str());
        (prev, curr, next)
    }

    /// Computes horizontal damped shake offset (in px) after a failed password attempt.
    pub fn error_shake_offset_px(&self, now: Instant) -> f64 {
        let Some(start) = self.error_started_at else {
            return 0.0;
        };
        let elapsed = now.duration_since(start).as_secs_f64();
        if elapsed >= 0.42 {
            return 0.0;
        }
        let decay = (-elapsed * 8.5).exp();
        (elapsed * 42.0).sin() * 14.0 * decay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_typing_and_error_zeroizes_cleanly() {
        let mut m = LockScreenModel::default();
        m.on_lock_opened();
        assert_eq!(m.auth_phase, AuthPhase::Ambient);

        m.push_char('a');
        m.push_char('b');
        assert_eq!(m.auth_phase, AuthPhase::Entering);
        assert_eq!(m.password.len(), 2);

        m.backspace();
        assert_eq!(m.password.len(), 1);

        m.set_auth_error("Incorrect password".into());
        assert_eq!(m.auth_phase, AuthPhase::Error);
        assert!(m.password.is_empty());
    }

    #[test]
    fn active_lyric_window_highlights_current_line() {
        let mut m = LockScreenModel {
            media: Some(MediaSnapshot {
                bus_name: "org.mpris.MediaPlayer2.test".into(),
                title: "Song".into(),
                artist: "Artist".into(),
                art_path: None,
                status: MediaPlaybackStatus::Paused,
                position_ms: 12_500,
                duration_ms: 180_000,
            }),
            lyrics: vec![
                LyricLine {
                    time_ms: 5_000,
                    text: "Line one".into(),
                },
                LyricLine {
                    time_ms: 10_000,
                    text: "Line two".into(),
                },
                LyricLine {
                    time_ms: 15_000,
                    text: "Line three".into(),
                },
            ],
            ..Default::default()
        };
        let (p, c, n) = m.active_lyric_window();
        assert_eq!(p, Some("Line one"));
        assert_eq!(c, Some("Line two"));
        assert_eq!(n, Some("Line three"));

        m.clear_notifications();
        m.push_notification_dot((1.0, 0.5, 0.2));
        assert_eq!(m.notification_dots.len(), 1);
    }
}
