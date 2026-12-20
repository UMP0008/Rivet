use rivet_core::state::ClockStyle;
use rivet_services::audio_viz::VIZ_BANDS;
use rivet_services::lyrics::SyncedLyrics;
use rivet_services::osd::{OsdEvent, OsdKind};
use rivet_services::recorder::RecordingKind;
use rivet_services::system_controls::PowerAction;
use rivet_services::weather::WeatherSnapshot;

pub const WORKSPACE_HOLD_MS: u64 = 1_650;
pub const OSD_HOLD_MS: u64 = 1_650;
pub const CHARGING_HOLD_MS: u64 = 3_600;
pub const NOTIFICATION_HOLD_MS: u64 = 4_600;
pub const TEAR_OFF_MS: u64 = 300;
pub const RETRACT_COLLAPSE_MS: u64 = 320;
pub const RETRACT_ABSORB_MS: u64 = 320;
pub const TOTAL_RETRACT_MS: u64 = RETRACT_COLLAPSE_MS + RETRACT_ABSORB_MS;
pub const MAX_VISIBLE_NOTIFICATIONS: usize = 4;
pub const MAX_COLLECTED_DOTS: usize = 5;
pub const COLLECTED_DOT_HOLD_MS: u64 = 18_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatteryColorTier {
    CriticalRed,
    WarmAmber,
    VibrantEmerald,
}

impl BatteryColorTier {
    pub fn rgb(self) -> (f64, f64, f64) {
        match self {
            Self::CriticalRed => (1.0, 0.271, 0.227),      // #FF453A
            Self::WarmAmber => (1.0, 0.624, 0.039),        // #FF9F0A
            Self::VibrantEmerald => (0.196, 0.843, 0.294), // #32D74B
        }
    }
}

pub fn battery_color_tier(percent: u8) -> BatteryColorTier {
    match percent {
        0..=15 => BatteryColorTier::CriticalRed,
        16..=40 => BatteryColorTier::WarmAmber,
        _ => BatteryColorTier::VibrantEmerald,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaSummary {
    pub title: String,
    pub artist: String,
    pub art_path: Option<String>,
    pub duration_ms: u64,
    pub position_ms: u64,
    pub position_updated_at_ms: u64,
    pub playing: bool,
    pub lyrics: Option<SyncedLyrics>,
    pub viz_bars: [f64; VIZ_BANDS],
}

impl MediaSummary {
    pub fn estimated_position_ms(&self, now_ms: u64) -> u64 {
        let raw = if self.playing {
            self.position_ms
                .saturating_add(now_ms.saturating_sub(self.position_updated_at_ms))
        } else {
            self.position_ms
        };
        if self.duration_ms > 0 {
            raw.min(self.duration_ms)
        } else {
            raw
        }
    }

    pub fn progress_ratio(&self, now_ms: u64) -> f64 {
        if self.duration_ms == 0 {
            return 0.0;
        }
        (self.estimated_position_ms(now_ms) as f64 / self.duration_ms as f64).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceSlot {
    pub id: i32,
    pub name: String,
    pub expires_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChargingSlot {
    pub percent: u8,
    pub plugged: bool,
    pub message: String,
    /// `None` while persistently plugged in (stays visible until unplugged);
    /// `Some(ts)` for transient "On battery" disconnect feedback.
    pub expires_at_ms: Option<u64>,
    /// Liquid wave + shake celebration window on fresh plug-in.
    pub wave_until_ms: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordingSlot {
    pub kind: RecordingKind,
    pub elapsed_secs: u64,
    pub audio_enabled: bool,
    pub level: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OsdSlot {
    pub kind: OsdKind,
    pub percent: u8,
    pub muted: bool,
    pub label: String,
    pub expires_at_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationPresentation {
    StandaloneDotToPill,
    SideEmergence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationPhase {
    TearingOff,
    Expanded,
    CollapsingToDot,
    AbsorbingIntoNotch,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NotificationToast {
    pub seq: u64,
    pub app_name: String,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    pub action_path: Option<String>,
    pub accent_rgb: (f64, f64, f64),
    pub presentation: NotificationPresentation,
    pub started_at_ms: u64,
    pub expires_at_ms: u64,
    pub retract_started_at_ms: Option<u64>,
    pub recalled: bool,
}

impl NotificationToast {
    pub fn phase(&self, now_ms: u64) -> NotificationPhase {
        if let Some(r0) = self.retract_started_at_ms {
            let elapsed = now_ms.saturating_sub(r0);
            if elapsed < RETRACT_COLLAPSE_MS {
                NotificationPhase::CollapsingToDot
            } else {
                NotificationPhase::AbsorbingIntoNotch
            }
        } else if now_ms.saturating_sub(self.started_at_ms) < TEAR_OFF_MS {
            NotificationPhase::TearingOff
        } else {
            NotificationPhase::Expanded
        }
    }

    pub fn is_fully_retracted(&self, now_ms: u64) -> bool {
        self.retract_started_at_ms
            .is_some_and(|r0| now_ms.saturating_sub(r0) >= TOTAL_RETRACT_MS)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CollectedNotification {
    pub seq: u64,
    pub app_name: String,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    pub action_path: Option<String>,
    pub accent_rgb: (f64, f64, f64),
    pub expires_at_ms: u64,
}

/// Compositional notch state: every live activity (media, workspace, charging, OSD,
/// collected dots, active notifications) coexists independently and integrates smoothly
/// into the same unified AMOLED notch instead of overwriting one another.
#[derive(Clone, Debug, Default)]
pub struct IslandState {
    pub persistent_media: Option<MediaSummary>,
    pub workspace: Option<WorkspaceSlot>,
    pub charging: Option<ChargingSlot>,
    pub osd: Option<OsdSlot>,
    pub recording: Option<RecordingSlot>,
    pub notifications: Vec<NotificationToast>,
    pub collected_notifications: Vec<CollectedNotification>,
    /// True when the user hovers the top-middle screen edge while idle to peek at
    /// activities, clock, workspace, battery, and notifications.
    pub peek_open: bool,
    /// True when the user clicks the idle peek notch to expand full details & quick controls.
    pub peek_expanded: bool,
    /// True when the user opens the Power Menu (Lock / Sleep / Reboot / Shut Down) in the notch.
    pub power_menu_open: bool,
    /// Pending confirmation for destructive power actions (Reboot / Shut Down).
    pub power_confirm: Option<PowerAction>,
    /// Do Not Disturb: silently collects incoming notifications as dots without popping cards.
    pub dnd_enabled: bool,
    /// Night Light warm color temperature toggle (`hyprsunset`).
    pub night_light_enabled: bool,
    /// Ambient status remembered for the idle peek/control hub.
    pub ambient_workspace_id: i32,
    pub ambient_workspace_name: String,
    pub ambient_battery_percent: Option<u8>,
    pub ambient_battery_plugged: bool,
    pub ambient_volume_percent: u8,
    pub ambient_volume_muted: bool,
    pub ambient_brightness_percent: u8,
    /// Live accent RGB integrated from the active wallpaper palette (`0.0..=1.0`).
    pub theme_accent_rgb: Option<(f64, f64, f64)>,
    /// Selected modern clock style shown in the idle notch & expanded hub.
    pub clock_style: ClockStyle,
    /// Live local weather shown in the idle notch & expanded hub.
    pub weather: Option<WeatherSnapshot>,
    pub hovered: bool,
    pub pinned_expanded: bool,
    pub hovered_dot_seq: Option<u64>,
    next_seq: u64,
}

impl IslandState {
    pub fn active_slot_count(&self) -> usize {
        usize::from(self.persistent_media.is_some())
            + usize::from(self.workspace.is_some())
            + usize::from(self.charging.is_some())
            + usize::from(self.osd.is_some())
            + usize::from(self.recording.is_some())
    }

    pub fn set_recording(&mut self, kind: RecordingKind, audio_enabled: bool) {
        self.recording = Some(RecordingSlot {
            kind,
            elapsed_secs: 0,
            audio_enabled,
            level: 0.5,
        });
    }

    pub fn update_recording_tick(&mut self, kind: RecordingKind, elapsed_secs: u64, level: f64) {
        if let Some(ref mut slot) = self.recording {
            slot.kind = kind;
            slot.elapsed_secs = elapsed_secs;
            slot.level = level.clamp(0.0, 1.0);
        } else {
            self.recording = Some(RecordingSlot {
                kind,
                elapsed_secs,
                audio_enabled: true,
                level: level.clamp(0.0, 1.0),
            });
        }
    }

    pub fn clear_recording(&mut self) {
        self.recording = None;
    }

    pub fn has_main_activity(&self) -> bool {
        self.active_slot_count() > 0
    }

    pub fn is_active(&self) -> bool {
        self.power_menu_open
            || self.has_main_activity()
            || !self.notifications.is_empty()
            || !self.collected_notifications.is_empty()
            || self.peek_open
    }

    pub fn set_ambient_battery(&mut self, percent: u8, plugged: bool) {
        self.ambient_battery_percent = Some(percent.min(100));
        self.ambient_battery_plugged = plugged;
    }

    pub fn set_ambient_audio(&mut self, percent: u8, muted: bool) {
        self.ambient_volume_percent = percent.min(150);
        self.ambient_volume_muted = muted;
    }

    pub fn set_ambient_brightness(&mut self, percent: u8) {
        self.ambient_brightness_percent = percent.min(100);
    }

    pub fn is_expanded_detail(&self) -> bool {
        self.hovered
    }

    pub fn set_media_simple(&mut self, title: String, artist: String, now_ms: u64) {
        let prev_lyrics = self.persistent_media.as_ref().and_then(|m| {
            if m.title == title && m.artist == artist {
                m.lyrics.clone()
            } else {
                None
            }
        });
        let prev_bars = self
            .persistent_media
            .as_ref()
            .map(|m| m.viz_bars)
            .unwrap_or([0.0; VIZ_BANDS]);
        self.persistent_media = Some(MediaSummary {
            title,
            artist,
            art_path: None,
            duration_ms: 0,
            position_ms: 0,
            position_updated_at_ms: now_ms,
            playing: true,
            lyrics: prev_lyrics,
            viz_bars: prev_bars,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_media_full(
        &mut self,
        title: String,
        artist: String,
        art_path: Option<String>,
        duration_ms: u64,
        position_ms: u64,
        playing: bool,
        now_ms: u64,
    ) {
        let same_track = self
            .persistent_media
            .as_ref()
            .is_some_and(|m| m.title == title && m.artist == artist);
        let prev_lyrics = if same_track {
            self.persistent_media.as_ref().and_then(|m| m.lyrics.clone())
        } else {
            None
        };
        let prev_bars = self
            .persistent_media
            .as_ref()
            .map(|m| m.viz_bars)
            .unwrap_or([0.0; VIZ_BANDS]);

        self.persistent_media = Some(MediaSummary {
            title,
            artist,
            art_path,
            duration_ms,
            position_ms,
            position_updated_at_ms: now_ms,
            playing,
            lyrics: prev_lyrics,
            viz_bars: prev_bars,
        });
    }

    pub fn set_media_lyrics(&mut self, title: &str, artist: &str, lyrics: Option<SyncedLyrics>) {
        if let Some(ref mut media) = self.persistent_media
            && media.title == title
            && media.artist == artist
        {
            media.lyrics = lyrics;
        }
    }

    pub fn set_viz_bars(&mut self, bars: [f64; VIZ_BANDS]) {
        if let Some(ref mut media) = self.persistent_media {
            media.viz_bars = bars;
        }
    }

    pub fn clear_media(&mut self) {
        self.persistent_media = None;
        self.pinned_expanded = false;
    }

    pub fn on_workspace_switch(&mut self, id: i32, name: String, now_ms: u64) {
        self.ambient_workspace_id = id;
        self.ambient_workspace_name = name.clone();
        self.workspace = Some(WorkspaceSlot {
            id,
            name,
            expires_at_ms: now_ms.saturating_add(WORKSPACE_HOLD_MS),
        });
    }

    pub fn on_osd(&mut self, ev: OsdEvent, now_ms: u64) {
        match ev.kind {
            OsdKind::Volume => {
                self.ambient_volume_percent = ev.percent.min(150);
                self.ambient_volume_muted = ev.muted;
            }
            OsdKind::Brightness => {
                self.ambient_brightness_percent = ev.percent.min(100);
            }
            _ => {}
        }
        self.osd = Some(OsdSlot {
            kind: ev.kind,
            percent: ev.percent,
            muted: ev.muted,
            label: ev.label,
            expires_at_ms: now_ms.saturating_add(OSD_HOLD_MS),
        });
    }

    /// Returns `true` if this event represents a fresh charger connection that should shake.
    pub fn on_charging(&mut self, percent: u8, plugged: bool, now_ms: u64) -> bool {
        let clamped = percent.min(100);
        self.ambient_battery_percent = Some(clamped);
        self.ambient_battery_plugged = plugged;
        let already_charging = self.charging.as_ref().is_some_and(|c| c.plugged);
        let message = if !plugged {
            format!("On battery · {clamped}%")
        } else if clamped >= 100 {
            "Fully charged · 100%".into()
        } else {
            format!("Charging · {clamped}%")
        };
        self.charging = Some(ChargingSlot {
            percent: clamped,
            plugged,
            message,
            expires_at_ms: Some(now_ms.saturating_add(if plugged {
                CHARGING_HOLD_MS
            } else {
                2_400
            })),
            wave_until_ms: if plugged {
                now_ms.saturating_add(CHARGING_HOLD_MS)
            } else {
                0
            },
        });
        plugged && !already_charging
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_notification(
        &mut self,
        app_name: String,
        app_icon: String,
        summary: String,
        body: String,
        accent_rgb: (f64, f64, f64),
        now_ms: u64,
    ) {
        self.push_notification_with_path(app_name, app_icon, summary, body, None, accent_rgb, now_ms);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_notification_with_path(
        &mut self,
        app_name: String,
        app_icon: String,
        summary: String,
        body: String,
        action_path: Option<String>,
        accent_rgb: (f64, f64, f64),
        now_ms: u64,
    ) {
        let resolved_path = action_path.or_else(|| extract_existing_path(&body));
        self.next_seq = self.next_seq.wrapping_add(1);
        if self.dnd_enabled {
            self.collected_notifications.insert(
                0,
                CollectedNotification {
                    seq: self.next_seq,
                    app_name,
                    app_icon,
                    summary,
                    body,
                    action_path: resolved_path,
                    accent_rgb,
                    expires_at_ms: now_ms.saturating_add(COLLECTED_DOT_HOLD_MS),
                },
            );
            if self.collected_notifications.len() > MAX_COLLECTED_DOTS {
                self.collected_notifications.truncate(MAX_COLLECTED_DOTS);
            }
            return;
        }
        let presentation = if self.has_main_activity() {
            NotificationPresentation::SideEmergence
        } else {
            NotificationPresentation::StandaloneDotToPill
        };
        self.notifications.insert(
            0,
            NotificationToast {
                seq: self.next_seq,
                app_name,
                app_icon,
                summary,
                body,
                action_path: resolved_path,
                accent_rgb,
                presentation,
                started_at_ms: now_ms,
                expires_at_ms: now_ms.saturating_add(NOTIFICATION_HOLD_MS),
                retract_started_at_ms: None,
                recalled: false,
            },
        );
        for extra in self.notifications.iter_mut().skip(MAX_VISIBLE_NOTIFICATIONS) {
            extra.retract_started_at_ms.get_or_insert(now_ms);
        }
    }

    pub fn recall_collected(&mut self, seq: u64, now_ms: u64) -> bool {
        let Some(pos) = self
            .collected_notifications
            .iter()
            .position(|c| c.seq == seq)
        else {
            return false;
        };
        let collected = self.collected_notifications.remove(pos);
        self.next_seq = self.next_seq.wrapping_add(1);
        let presentation = if self.has_main_activity() {
            NotificationPresentation::SideEmergence
        } else {
            NotificationPresentation::StandaloneDotToPill
        };
        self.notifications.insert(
            0,
            NotificationToast {
                seq: self.next_seq,
                app_name: collected.app_name,
                app_icon: collected.app_icon,
                summary: collected.summary,
                body: collected.body,
                action_path: collected.action_path,
                accent_rgb: collected.accent_rgb,
                presentation,
                started_at_ms: now_ms,
                expires_at_ms: now_ms.saturating_add(NOTIFICATION_HOLD_MS + 1_400),
                retract_started_at_ms: None,
                recalled: true,
            },
        );
        true
    }

    pub fn dismiss_notification(&mut self, seq: u64, now_ms: u64) {
        if let Some(notif) = self.notifications.iter_mut().find(|n| n.seq == seq) {
            notif.recalled = true;
            notif.retract_started_at_ms.get_or_insert(now_ms);
        }
    }

    pub fn clear_collected(&mut self) {
        self.collected_notifications.clear();
        self.hovered_dot_seq = None;
    }

    pub fn clear_all(&mut self) {
        self.persistent_media = None;
        self.workspace = None;
        self.charging = None;
        self.osd = None;
        self.notifications.clear();
        self.collected_notifications.clear();
        self.peek_open = false;
        self.peek_expanded = false;
        self.pinned_expanded = false;
        self.hovered_dot_seq = None;
    }

    pub fn expire_at(&mut self, now_ms: u64) {
        if !self.hovered {
            if self
                .workspace
                .as_ref()
                .is_some_and(|w| now_ms >= w.expires_at_ms)
            {
                self.workspace = None;
            }
            if self
                .charging
                .as_ref()
                .and_then(|c| c.expires_at_ms)
                .is_some_and(|exp| now_ms >= exp)
            {
                self.charging = None;
            }
            if self.osd.as_ref().is_some_and(|o| now_ms >= o.expires_at_ms) {
                self.osd = None;
            }
            for notif in self.notifications.iter_mut().rev() {
                if notif.retract_started_at_ms.is_none() && now_ms >= notif.expires_at_ms {
                    notif.retract_started_at_ms = Some(now_ms);
                }
            }
        }

        let mut remaining = Vec::with_capacity(self.notifications.len());
        for n in self.notifications.drain(..) {
            if n.is_fully_retracted(now_ms) {
                if !n.recalled {
                    self.collected_notifications.insert(
                        0,
                        CollectedNotification {
                            seq: n.seq,
                            app_name: n.app_name,
                            app_icon: n.app_icon,
                            summary: n.summary,
                            body: n.body,
                            action_path: n.action_path,
                            accent_rgb: n.accent_rgb,
                            expires_at_ms: now_ms.saturating_add(COLLECTED_DOT_HOLD_MS),
                        },
                    );
                    if self.collected_notifications.len() > MAX_COLLECTED_DOTS {
                        self.collected_notifications.truncate(MAX_COLLECTED_DOTS);
                    }
                }
            } else {
                remaining.push(n);
            }
        }
        self.notifications = remaining;

        if !self.hovered && !self.collected_notifications.is_empty() {
            self.collected_notifications
                .retain(|c| now_ms < c.expires_at_ms);
            if let Some(hov_seq) = self.hovered_dot_seq
                && !self
                    .collected_notifications
                    .iter()
                    .any(|c| c.seq == hov_seq)
            {
                self.hovered_dot_seq = None;
            }
        }
    }

    /// Returns the earliest `expires_at_ms` among collected notification dots, if any.
    pub fn next_collected_expiry_ms(&self) -> Option<u64> {
        self.collected_notifications
            .iter()
            .map(|c| c.expires_at_ms)
            .min()
    }
}

pub fn extract_existing_path(text: &str) -> Option<String> {
    for token in text.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| matches!(c, '"' | '\'' | '(' | ')' | ',' | '.' | ';'));
        if trimmed.starts_with('/') && std::path::Path::new(trimmed).exists() {
            return Some(trimmed.to_string());
        }
    }
    None
}

pub fn format_time_mm_ss(ms: u64) -> String {
    let total_secs = ms / 1_000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiple_triggers_integrate_simultaneously_without_overwriting() {
        let mut state = IslandState::default();
        state.set_media_simple("Softly".into(), "Karan Aujla".into(), 0);
        state.on_workspace_switch(3, "3".into(), 100);
        state.on_osd(
            OsdEvent {
                kind: OsdKind::Volume,
                percent: 75,
                muted: false,
                label: "75%".into(),
            },
            200,
        );
        state.on_charging(80, true, 300);

        // All 4 live slots coexist simultaneously inside the notch.
        assert_eq!(state.active_slot_count(), 4);
        assert!(state.persistent_media.is_some());
        assert!(state.workspace.is_some());
        assert!(state.osd.is_some());
        assert!(state.charging.is_some());

        // Workspace and OSD expire independently while charging and media remain!
        state.expire_at(2_000);
        assert!(state.workspace.is_none());
        assert!(state.osd.is_none());
        assert!(state.charging.is_some());
        assert!(state.persistent_media.is_some());
    }

    #[test]
    fn notification_absorbs_and_collects_on_notch_then_recalls_cleanly() {
        let mut state = IslandState::default();
        state.set_media_simple("Softly".into(), "Karan Aujla".into(), 0);
        state.push_notification(
            "Spotify".into(),
            "spotify".into(),
            "New release".into(),
            "Album out now".into(),
            (0.11, 0.72, 0.33),
            1_000,
        );

        state.expire_at(5_700);
        assert_eq!(
            state.notifications[0].phase(5_750),
            NotificationPhase::CollapsingToDot
        );
        state.expire_at(5_700 + TOTAL_RETRACT_MS + 10);
        assert!(state.notifications.is_empty());
        assert_eq!(state.collected_notifications.len(), 1);
        let dot_seq = state.collected_notifications[0].seq;

        assert!(state.recall_collected(dot_seq, 7_000));
        assert!(state.collected_notifications.is_empty());
        assert_eq!(state.notifications.len(), 1);
        assert_eq!(
            state.notifications[0].phase(7_050),
            NotificationPhase::TearingOff
        );
        assert!(state.notifications[0].recalled);

        state.expire_at(14_000);
        state.expire_at(14_000 + TOTAL_RETRACT_MS + 10);
        assert!(state.notifications.is_empty());
        assert!(state.collected_notifications.is_empty());
    }

    #[test]
    fn collected_notification_dots_expire_after_timeout() {
        let mut state = IslandState::default();
        state.push_notification(
            "Chat".into(),
            "chat".into(),
            "Ping".into(),
            "Hey".into(),
            (0.2, 0.6, 1.0),
            1_000,
        );

        let absorb_ms = 1_000 + NOTIFICATION_HOLD_MS + TOTAL_RETRACT_MS + 10;
        state.expire_at(1_000 + NOTIFICATION_HOLD_MS);
        state.expire_at(absorb_ms);
        assert_eq!(state.collected_notifications.len(), 1);
        assert_eq!(
            state.next_collected_expiry_ms(),
            Some(absorb_ms + COLLECTED_DOT_HOLD_MS)
        );

        // Still present before timeout.
        state.expire_at(absorb_ms + COLLECTED_DOT_HOLD_MS - 1);
        assert_eq!(state.collected_notifications.len(), 1);

        // Automatically cleared once timeout elapses (when not hovered).
        state.hovered = true;
        state.expire_at(absorb_ms + COLLECTED_DOT_HOLD_MS + 1);
        assert_eq!(state.collected_notifications.len(), 1);

        state.hovered = false;
        state.expire_at(absorb_ms + COLLECTED_DOT_HOLD_MS + 1);
        assert!(state.collected_notifications.is_empty());
        assert_eq!(state.next_collected_expiry_ms(), None);
    }

    #[test]
    fn notifications_push_older_down_and_expire_fifo() {
        let mut state = IslandState::default();
        state.push_notification(
            "A".into(),
            "a".into(),
            "First".into(),
            "".into(),
            (0.2, 0.8, 0.3),
            1_000,
        );
        state.push_notification(
            "B".into(),
            "b".into(),
            "Second".into(),
            "".into(),
            (0.1, 0.5, 1.0),
            2_500,
        );

        assert_eq!(state.notifications.len(), 2);
        assert_eq!(state.notifications[0].summary, "Second");
        assert_eq!(state.notifications[1].summary, "First");

        state.expire_at(5_700);
        assert!(state.notifications[1].retract_started_at_ms.is_some());
        assert!(state.notifications[0].retract_started_at_ms.is_none());

        state.expire_at(5_700 + TOTAL_RETRACT_MS + 10);
        assert_eq!(state.notifications.len(), 1);
        assert_eq!(state.notifications[0].summary, "Second");
        assert_eq!(state.collected_notifications.len(), 1);
        assert_eq!(state.collected_notifications[0].summary, "First");
    }

    #[test]
    fn format_time_formats_clean_mm_ss() {
        assert_eq!(format_time_mm_ss(0), "0:00");
        assert_eq!(format_time_mm_ss(84_000), "1:24");
        assert_eq!(format_time_mm_ss(222_000), "3:42");
    }

    #[test]
    fn battery_color_thresholds_match_spec() {
        assert_eq!(battery_color_tier(10), BatteryColorTier::CriticalRed);
        assert_eq!(battery_color_tier(15), BatteryColorTier::CriticalRed);
        assert_eq!(battery_color_tier(16), BatteryColorTier::WarmAmber);
        assert_eq!(battery_color_tier(40), BatteryColorTier::WarmAmber);
        assert_eq!(battery_color_tier(41), BatteryColorTier::VibrantEmerald);
        assert_eq!(battery_color_tier(100), BatteryColorTier::VibrantEmerald);
    }
}
