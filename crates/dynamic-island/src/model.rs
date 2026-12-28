use rivet_core::state::ClockStyle;
use rivet_services::audio_viz::VIZ_BANDS;
use rivet_services::lyrics::SyncedLyrics;
use rivet_services::notifications::NotificationUrgency;
use rivet_services::osd::{OsdEvent, OsdKind};
use rivet_services::recorder::RecordingKind;
use rivet_services::system_controls::PowerAction;
use rivet_services::weather::WeatherSnapshot;

pub const WORKSPACE_HOLD_MS: u64 = 1_650;
pub const OSD_HOLD_MS: u64 = 1_650;
pub const CHARGING_HOLD_MS: u64 = 3_600;
pub const NOTIFICATION_HOLD_MS: u64 = 5_000;
pub const CRITICAL_NOTIFICATION_HOLD_MS: u64 = 8_500;
pub const TEAR_OFF_MS: u64 = 240;
pub const EXPAND_RESIST_MS: u64 = 65;
pub const RETRACT_COLLAPSE_MS: u64 = 220;
pub const RETRACT_ABSORB_MS: u64 = 230;
pub const DISMISS_COLLAPSE_MS: u64 = 165;
pub const DISMISS_ABSORB_MS: u64 = 175;
pub const TOTAL_RETRACT_MS: u64 = RETRACT_COLLAPSE_MS + RETRACT_ABSORB_MS;
pub const TOTAL_DISMISS_MS: u64 = DISMISS_COLLAPSE_MS + DISMISS_ABSORB_MS;
pub const MAX_VISIBLE_NOTIFICATIONS: usize = 4;
pub const MAX_COLLECTED_DOTS: usize = 5;
pub const COLLECTED_DOT_HOLD_MS: u64 = 20_000;
pub const MAX_ACTIVITIES: usize = 4;
pub const DEFAULT_ACTIVITY_TTL_MS: u64 = 90_000;
pub const MIN_ACTIVITY_TTL_MS: u64 = 5_000;
pub const MAX_ACTIVITY_TTL_MS: u64 = 3_600_000;
pub const ACTIVITY_END_HOLD_MS: u64 = 2_400;
pub const MAX_ACTIVITY_ID_CHARS: usize = 48;
pub const MAX_ACTIVITY_TITLE_CHARS: usize = 64;
pub const MAX_ACTIVITY_DETAIL_CHARS: usize = 140;
pub const MAX_ACTIVITY_QUESTION_CHARS: usize = 140;
pub const MAX_ACTIVITY_ACTION_CHARS: usize = 32;
pub const MAX_ACTIVITY_ACTIONS: usize = 4;
pub const DEFAULT_ACTIVITY_ASK_TIMEOUT_SECS: u64 = 60;
pub const MIN_ACTIVITY_ASK_TIMEOUT_SECS: u64 = 1;
pub const MAX_ACTIVITY_ASK_TIMEOUT_SECS: u64 = 300;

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
pub struct TimerSlot {
    pub label: String,
    pub total_ms: u64,
    pub ends_at_ms: u64,
    pub paused_remaining_ms: Option<u64>,
}

impl TimerSlot {
    pub fn remaining_ms(&self, now_ms: u64) -> u64 {
        self.paused_remaining_ms
            .unwrap_or_else(|| self.ends_at_ms.saturating_sub(now_ms))
    }

    pub fn progress_ratio(&self, now_ms: u64) -> f64 {
        if self.total_ms == 0 {
            return 0.0;
        }
        (self.remaining_ms(now_ms) as f64 / self.total_ms as f64).clamp(0.0, 1.0)
    }

    pub fn is_finished(&self, now_ms: u64) -> bool {
        self.paused_remaining_ms.is_none() && now_ms >= self.ends_at_ms
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveActivityStatus {
    Running,
    Success,
    Failure,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityQuestion {
    pub seq: u64,
    pub prompt: String,
    pub actions: Vec<String>,
    pub expires_at_ms: u64,
    pub ephemeral_activity: bool,
}

impl ActivityQuestion {
    pub fn remaining_secs(&self, now_ms: u64) -> u64 {
        self.expires_at_ms.saturating_sub(now_ms).div_ceil(1_000)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveActivity {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub progress: Option<u8>,
    pub status: LiveActivityStatus,
    pub question: Option<ActivityQuestion>,
    pub started_at_ms: u64,
    pub updated_at_ms: u64,
    pub ttl_ms: u64,
    pub expires_at_ms: u64,
}

impl LiveActivity {
    pub fn progress_ratio(&self) -> Option<f64> {
        self.progress.map(|p| (p.min(100) as f64) / 100.0)
    }

    pub fn elapsed_secs(&self, now_ms: u64) -> u64 {
        now_ms.saturating_sub(self.started_at_ms) / 1_000
    }
}

/// Sanitizes user/script-supplied plain text: replaces control characters/newlines with spaces,
/// collapses leading/trailing whitespace, and truncates safely on a char boundary.
pub fn sanitize_activity_text(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_space = true;
    for ch in raw.chars() {
        let mapped = if ch.is_control() { ' ' } else { ch };
        if mapped.is_whitespace() {
            if !prev_space && out.chars().count() < max_chars {
                out.push(' ');
                prev_space = true;
            }
        } else {
            if out.chars().count() >= max_chars {
                break;
            }
            out.push(mapped);
            prev_space = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Sanitizes an activity ID to safe printable slug characters (`a-zA-Z0-9._-`).
pub fn sanitize_activity_id(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(MAX_ACTIVITY_ID_CHARS)
        .collect()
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
    ExpandResist,
    Expanded,
    CollapsingToDot,
    AbsorbingIntoNotch,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NotificationToast {
    pub seq: u64,
    pub dbus_id: Option<u32>,
    pub app_name: String,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    pub actions: Vec<(String, String)>,
    pub action_path: Option<String>,
    pub urgency: NotificationUrgency,
    pub accent_rgb: (f64, f64, f64),
    pub presentation: NotificationPresentation,
    pub received_at_ms: u64,
    pub started_at_ms: u64,
    pub hold_duration_ms: u64,
    pub expires_at_ms: u64,
    pub paused_remaining_ms: Option<u64>,
    pub retract_started_at_ms: Option<u64>,
    pub dismissed_by_user: bool,
    pub recalled: bool,
}

impl NotificationToast {
    pub fn phase(&self, now_ms: u64) -> NotificationPhase {
        if let Some(r0) = self.retract_started_at_ms {
            let elapsed = now_ms.saturating_sub(r0);
            let collapse_ms = if self.dismissed_by_user {
                DISMISS_COLLAPSE_MS
            } else {
                RETRACT_COLLAPSE_MS
            };
            if elapsed < collapse_ms {
                NotificationPhase::CollapsingToDot
            } else {
                NotificationPhase::AbsorbingIntoNotch
            }
        } else {
            let age = now_ms.saturating_sub(self.started_at_ms);
            if age < TEAR_OFF_MS {
                NotificationPhase::TearingOff
            } else if age < TEAR_OFF_MS + EXPAND_RESIST_MS {
                NotificationPhase::ExpandResist
            } else {
                NotificationPhase::Expanded
            }
        }
    }

    pub fn is_fully_retracted(&self, now_ms: u64) -> bool {
        let Some(r0) = self.retract_started_at_ms else {
            return false;
        };
        let dur = if self.dismissed_by_user {
            TOTAL_DISMISS_MS
        } else {
            TOTAL_RETRACT_MS
        };
        now_ms.saturating_sub(r0) >= dur
    }

    /// Normalized `[0..1]` progress within the current timed phase (`TearingOff`, `ExpandResist`,
    /// `CollapsingToDot`, or `AbsorbingIntoNotch`).
    pub fn phase_progress(&self, now_ms: u64) -> f64 {
        if let Some(r0) = self.retract_started_at_ms {
            let elapsed = now_ms.saturating_sub(r0);
            let (collapse_ms, absorb_ms) = if self.dismissed_by_user {
                (DISMISS_COLLAPSE_MS, DISMISS_ABSORB_MS)
            } else {
                (RETRACT_COLLAPSE_MS, RETRACT_ABSORB_MS)
            };
            if elapsed < collapse_ms {
                (elapsed as f64 / collapse_ms.max(1) as f64).clamp(0.0, 1.0)
            } else {
                (elapsed.saturating_sub(collapse_ms) as f64 / absorb_ms.max(1) as f64)
                    .clamp(0.0, 1.0)
            }
        } else {
            let age = now_ms.saturating_sub(self.started_at_ms);
            if age < TEAR_OFF_MS {
                (age as f64 / TEAR_OFF_MS.max(1) as f64).clamp(0.0, 1.0)
            } else if age < TEAR_OFF_MS + EXPAND_RESIST_MS {
                (age.saturating_sub(TEAR_OFF_MS) as f64 / EXPAND_RESIST_MS.max(1) as f64)
                    .clamp(0.0, 1.0)
            } else {
                1.0
            }
        }
    }

    /// Adaptive card height: compact 64-68px for short notifications, 82px for 2-line bodies,
    /// plus 28px when interactive D-Bus action buttons are present.
    pub fn card_height(&self) -> f64 {
        let body = self.body.trim();
        let base = if body.is_empty() {
            64.0
        } else if body.chars().count() > 42 || body.contains('\n') {
            82.0
        } else {
            68.0
        };
        if self.actions.is_empty() {
            base
        } else {
            base + 28.0
        }
    }

    /// Fraction of display time remaining (`1.0` -> `0.0`) for the slim expiry progress bar.
    pub fn remaining_ratio(&self, now_ms: u64) -> f64 {
        if self.retract_started_at_ms.is_some() || self.hold_duration_ms == 0 {
            return 0.0;
        }
        let rem = self
            .paused_remaining_ms
            .unwrap_or_else(|| self.expires_at_ms.saturating_sub(now_ms));
        (rem as f64 / self.hold_duration_ms as f64).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CollectedNotification {
    pub seq: u64,
    pub dbus_id: Option<u32>,
    pub app_name: String,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    pub actions: Vec<(String, String)>,
    pub action_path: Option<String>,
    pub urgency: NotificationUrgency,
    pub accent_rgb: (f64, f64, f64),
    pub received_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IdleHubTab {
    #[default]
    Now,
    Usage,
    Alerts,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SudoPromptState {
    pub title: String,
    pub command_preview: String,
    pub error: Option<String>,
    pub busy: bool,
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
    pub sudo_prompt: Option<SudoPromptState>,
    pub fullscreen_active: bool,
    pub timer: Option<TimerSlot>,
    pub activities: Vec<LiveActivity>,
    pub notifications: Vec<NotificationToast>,
    pub collected_notifications: Vec<CollectedNotification>,
    /// Persistent history of the last 25 notifications accessible from the expanded Idle Hub.
    pub notification_history: Vec<CollectedNotification>,
    /// Active tab in the expanded Calm Tabbed Idle Notch (`Now`, `Usage`, `Alerts`).
    pub idle_tab: IdleHubTab,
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
    pub hovered_card_seq: Option<u64>,
    next_seq: u64,
}

impl IslandState {
    pub fn visible_media(&self) -> Option<&MediaSummary> {
        if self.fullscreen_active {
            None
        } else {
            self.persistent_media.as_ref()
        }
    }

    pub fn active_slot_count(&self) -> usize {
        usize::from(self.visible_media().is_some())
            + usize::from(self.workspace.is_some())
            + usize::from(self.charging.is_some())
            + usize::from(self.osd.is_some())
            + usize::from(self.recording.is_some())
            + usize::from(self.timer.is_some())
            + usize::from(!self.activities.is_empty())
    }

    /// Returns all active Live Activities in deterministic priority order:
    /// active questions first, then running activities before completed ones,
    /// then most recently updated first.
    pub fn ordered_activities(&self) -> Vec<&LiveActivity> {
        let mut list: Vec<&LiveActivity> = self.activities.iter().collect();
        list.sort_by(|a, b| {
            let a_q = a.question.is_some();
            let b_q = b.question.is_some();
            let a_run = a.status == LiveActivityStatus::Running;
            let b_run = b.status == LiveActivityStatus::Running;
            b_q.cmp(&a_q)
                .then_with(|| b_run.cmp(&a_run))
                .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    }

    /// Returns the highest-priority activity that currently has an interactive question prompt.
    pub fn active_question_activity(&self) -> Option<&LiveActivity> {
        self.ordered_activities()
            .into_iter()
            .find(|a| a.question.is_some())
    }

    /// Returns the highest-priority active Live Activity.
    pub fn primary_activity(&self) -> Option<&LiveActivity> {
        self.ordered_activities().first().copied()
    }

    /// Returns the second-highest-priority Live Activity (shown in the split bubble).
    pub fn secondary_activity(&self) -> Option<&LiveActivity> {
        self.ordered_activities().get(1).copied()
    }

    /// True when two or more Live Activities are active and should render in split-bubble view.
    pub fn has_split_activities(&self) -> bool {
        self.activities.len() >= 2
    }

    /// Promotes the given activity (e.g. clicked from the secondary split bubble) into the
    /// primary notch slot.
    pub fn promote_activity(&mut self, id: &str, now_ms: u64) {
        let max_ts = self
            .activities
            .iter()
            .map(|a| a.updated_at_ms)
            .max()
            .unwrap_or(now_ms);
        let bumped = now_ms.max(max_ts.saturating_add(1));
        if let Some(act) = self.activities.iter_mut().find(|a| a.id == id) {
            act.updated_at_ms = bumped;
            if act.status == LiveActivityStatus::Running {
                act.expires_at_ms = now_ms.saturating_add(act.ttl_ms);
            }
        }
    }

    pub fn start_activity(
        &mut self,
        id: Option<String>,
        title: String,
        detail: Option<String>,
        progress: Option<u8>,
        ttl_secs: Option<u64>,
        now_ms: u64,
    ) -> Result<String, String> {
        let clean_title = sanitize_activity_text(&title, MAX_ACTIVITY_TITLE_CHARS);
        if clean_title.is_empty() {
            return Err("activity title cannot be empty".into());
        }
        let clean_detail = detail
            .as_deref()
            .map(|d| sanitize_activity_text(d, MAX_ACTIVITY_DETAIL_CHARS))
            .unwrap_or_default();
        let clean_id = match id {
            Some(raw) => {
                let s = sanitize_activity_id(&raw);
                if s.is_empty() {
                    return Err(
                        "activity id must contain ASCII letters, digits, '-', '_', or '.'".into(),
                    );
                }
                s
            }
            None => {
                self.next_seq = self.next_seq.wrapping_add(1);
                format!("act-{}", self.next_seq)
            }
        };
        let ttl_ms = ttl_secs
            .map(|s| {
                s.saturating_mul(1_000)
                    .clamp(MIN_ACTIVITY_TTL_MS, MAX_ACTIVITY_TTL_MS)
            })
            .unwrap_or(DEFAULT_ACTIVITY_TTL_MS);
        let progress = progress.map(|p| p.min(100));

        if let Some(existing) = self.activities.iter_mut().find(|a| a.id == clean_id) {
            existing.title = clean_title;
            existing.detail = clean_detail;
            existing.progress = progress;
            existing.status = LiveActivityStatus::Running;
            existing.updated_at_ms = now_ms;
            existing.ttl_ms = ttl_ms;
            existing.expires_at_ms = now_ms.saturating_add(ttl_ms);
            return Ok(clean_id);
        }

        if self.activities.len() >= MAX_ACTIVITIES {
            // Evict the oldest finished activity first, otherwise the stalest running one.
            if let Some(idx) = self
                .activities
                .iter()
                .enumerate()
                .filter(|(_, a)| a.status != LiveActivityStatus::Running)
                .min_by_key(|(_, a)| a.updated_at_ms)
                .map(|(i, _)| i)
                .or_else(|| {
                    self.activities
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, a)| a.updated_at_ms)
                        .map(|(i, _)| i)
                })
            {
                self.activities.remove(idx);
            }
        }

        self.activities.push(LiveActivity {
            id: clean_id.clone(),
            title: clean_title,
            detail: clean_detail,
            progress,
            status: LiveActivityStatus::Running,
            question: None,
            started_at_ms: now_ms,
            updated_at_ms: now_ms,
            ttl_ms,
            expires_at_ms: now_ms.saturating_add(ttl_ms),
        });
        Ok(clean_id)
    }

    pub fn update_activity(
        &mut self,
        id: &str,
        title: Option<String>,
        detail: Option<String>,
        progress: Option<u8>,
        ttl_secs: Option<u64>,
        now_ms: u64,
    ) -> Result<(), String> {
        let clean_id = sanitize_activity_id(id);
        let Some(act) = self.activities.iter_mut().find(|a| a.id == clean_id) else {
            return Err(format!("unknown activity '{id}'"));
        };
        if let Some(t) = title {
            let ct = sanitize_activity_text(&t, MAX_ACTIVITY_TITLE_CHARS);
            if !ct.is_empty() {
                act.title = ct;
            }
        }
        if let Some(d) = detail {
            act.detail = sanitize_activity_text(&d, MAX_ACTIVITY_DETAIL_CHARS);
        }
        if let Some(p) = progress {
            act.progress = Some(p.min(100));
        }
        if let Some(s) = ttl_secs {
            act.ttl_ms = s
                .saturating_mul(1_000)
                .clamp(MIN_ACTIVITY_TTL_MS, MAX_ACTIVITY_TTL_MS);
        }
        act.status = LiveActivityStatus::Running;
        act.updated_at_ms = now_ms;
        act.expires_at_ms = now_ms.saturating_add(act.ttl_ms);
        Ok(())
    }

    pub fn end_activity(
        &mut self,
        id: &str,
        status: LiveActivityStatus,
        detail: Option<String>,
        now_ms: u64,
    ) -> Result<(), String> {
        let clean_id = sanitize_activity_id(id);
        let Some(act) = self.activities.iter_mut().find(|a| a.id == clean_id) else {
            return Err(format!("unknown activity '{id}'"));
        };
        act.status = status;
        if status == LiveActivityStatus::Success && act.progress.is_some() {
            act.progress = Some(100);
        }
        if let Some(d) = detail {
            act.detail = sanitize_activity_text(&d, MAX_ACTIVITY_DETAIL_CHARS);
        }
        act.updated_at_ms = now_ms;
        act.expires_at_ms = now_ms.saturating_add(ACTIVITY_END_HOLD_MS);
        act.question = None;
        Ok(())
    }

    /// Attaches an interactive plain-text question with action buttons to an activity.
    /// If the activity does not yet exist, creates an ephemeral one that auto-removes when
    /// answered or timed out. Returns `(clean_id, question_seq, clamped_timeout_secs)`.
    pub fn ask_activity(
        &mut self,
        id: &str,
        question: String,
        actions: Vec<String>,
        timeout_secs: Option<u64>,
        now_ms: u64,
    ) -> Result<(String, u64, u64), String> {
        let clean_id = sanitize_activity_id(id);
        if clean_id.is_empty() {
            return Err("activity id must contain ASCII letters, digits, '-', '_', or '.'".into());
        }
        let clean_prompt = sanitize_activity_text(&question, MAX_ACTIVITY_QUESTION_CHARS);
        if clean_prompt.is_empty() {
            return Err("question cannot be empty".into());
        }
        let mut clean_actions: Vec<String> = Vec::new();
        for raw in actions {
            let a: String = sanitize_activity_id(&raw)
                .chars()
                .take(MAX_ACTIVITY_ACTION_CHARS)
                .collect();
            if !a.is_empty() && !clean_actions.contains(&a) {
                clean_actions.push(a);
                if clean_actions.len() >= MAX_ACTIVITY_ACTIONS {
                    break;
                }
            }
        }
        if clean_actions.is_empty() {
            return Err("at least one valid --action id is required".into());
        }

        let clamped_secs = timeout_secs
            .unwrap_or(DEFAULT_ACTIVITY_ASK_TIMEOUT_SECS)
            .clamp(MIN_ACTIVITY_ASK_TIMEOUT_SECS, MAX_ACTIVITY_ASK_TIMEOUT_SECS);
        let timeout_ms = clamped_secs.saturating_mul(1_000);
        let q_expires = now_ms.saturating_add(timeout_ms);
        self.next_seq = self.next_seq.wrapping_add(1);
        let q_seq = self.next_seq;

        if let Some(existing) = self.activities.iter_mut().find(|a| a.id == clean_id) {
            existing.question = Some(ActivityQuestion {
                seq: q_seq,
                prompt: clean_prompt,
                actions: clean_actions,
                expires_at_ms: q_expires,
                ephemeral_activity: false,
            });
            existing.status = LiveActivityStatus::Running;
            existing.updated_at_ms = now_ms;
            existing.expires_at_ms = existing
                .expires_at_ms
                .max(q_expires.saturating_add(existing.ttl_ms));
            return Ok((clean_id, q_seq, clamped_secs));
        }

        if self.activities.len() >= MAX_ACTIVITIES
            && let Some(idx) = self
                .activities
                .iter()
                .enumerate()
                .filter(|(_, a)| a.question.is_none())
                .min_by_key(|(_, a)| a.updated_at_ms)
                .map(|(i, _)| i)
        {
            self.activities.remove(idx);
        }

        self.activities.push(LiveActivity {
            id: clean_id.clone(),
            title: clean_id.clone(),
            detail: String::new(),
            progress: None,
            status: LiveActivityStatus::Running,
            question: Some(ActivityQuestion {
                seq: q_seq,
                prompt: clean_prompt,
                actions: clean_actions,
                expires_at_ms: q_expires,
                ephemeral_activity: true,
            }),
            started_at_ms: now_ms,
            updated_at_ms: now_ms,
            ttl_ms: timeout_ms,
            expires_at_ms: q_expires,
        });
        Ok((clean_id, q_seq, clamped_secs))
    }

    /// Clears a matching active question (after user clicks an action or on timeout).
    /// Removes the activity as well if it was created ephemerally for that question.
    pub fn resolve_activity_question(&mut self, id: &str, q_seq: u64, now_ms: u64) -> bool {
        let Some(idx) = self
            .activities
            .iter()
            .position(|a| a.id == id && a.question.as_ref().is_some_and(|q| q.seq == q_seq))
        else {
            return false;
        };
        let ephemeral = self.activities[idx]
            .question
            .as_ref()
            .is_some_and(|q| q.ephemeral_activity);
        self.activities[idx].question = None;
        if ephemeral {
            self.activities.remove(idx);
        } else {
            self.activities[idx].updated_at_ms = now_ms;
            self.activities[idx].expires_at_ms = now_ms.saturating_add(self.activities[idx].ttl_ms);
        }
        true
    }

    pub fn start_timer(&mut self, secs: u64, label: String, now_ms: u64) {
        let total_ms = secs.clamp(1, 86_400).saturating_mul(1_000);
        let clean_label = if label.trim().is_empty() {
            "Timer".into()
        } else {
            label.trim().to_string()
        };
        self.timer = Some(TimerSlot {
            label: clean_label,
            total_ms,
            ends_at_ms: now_ms.saturating_add(total_ms),
            paused_remaining_ms: None,
        });
    }

    pub fn toggle_timer_pause(&mut self, now_ms: u64) {
        if let Some(ref mut t) = self.timer {
            if let Some(rem) = t.paused_remaining_ms.take() {
                t.ends_at_ms = now_ms.saturating_add(rem);
            } else {
                t.paused_remaining_ms = Some(t.ends_at_ms.saturating_sub(now_ms));
            }
        }
    }

    pub fn cancel_timer(&mut self) {
        self.timer = None;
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
        self.sudo_prompt.is_some()
            || self.power_menu_open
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
            self.persistent_media
                .as_ref()
                .and_then(|m| m.lyrics.clone())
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
        self.preview_charging(clamped, plugged, now_ms)
    }

    /// Plays the charging wave toast without overwriting the real ambient battery reading
    /// (used for simulated `rivetctl island charge` previews).
    pub fn preview_charging(&mut self, percent: u8, plugged: bool, now_ms: u64) -> bool {
        let clamped = percent.min(100);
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
        self.push_notification_with_path(
            app_name, app_icon, summary, body, None, accent_rgb, now_ms,
        );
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
        self.push_notification_full(
            None,
            app_name,
            app_icon,
            summary,
            body,
            action_path,
            NotificationUrgency::Normal,
            -1,
            accent_rgb,
            now_ms,
        );
    }

    /// Pushes or replaces (in-place by `dbus_id`) a notification, returning the active `seq` if visible.
    #[allow(clippy::too_many_arguments)]
    pub fn push_notification_full(
        &mut self,
        dbus_id: Option<u32>,
        app_name: String,
        app_icon: String,
        summary: String,
        body: String,
        action_path: Option<String>,
        urgency: NotificationUrgency,
        timeout_ms: i32,
        accent_rgb: (f64, f64, f64),
        now_ms: u64,
    ) -> Option<u64> {
        let resolved_path = action_path.or_else(|| extract_existing_path(&body));
        let hold_ms = resolve_notification_hold_ms(urgency, timeout_ms);

        // In-place update if an active notification shares the same D-Bus ID (replaces_id).
        if let Some(did) = dbus_id
            && did != 0
            && let Some(existing) = self
                .notifications
                .iter_mut()
                .find(|n| n.dbus_id == Some(did) && n.retract_started_at_ms.is_none())
        {
            existing.app_name = app_name;
            existing.app_icon = app_icon;
            existing.summary = summary;
            existing.body = body;
            existing.action_path = resolved_path;
            existing.urgency = urgency;
            existing.accent_rgb = accent_rgb;
            existing.received_at_ms = now_ms;
            existing.hold_duration_ms = hold_ms;
            existing.expires_at_ms = now_ms.saturating_add(hold_ms);
            existing.paused_remaining_ms = if self.hovered { Some(hold_ms) } else { None };
            return Some(existing.seq);
        }

        self.next_seq = self.next_seq.wrapping_add(1);
        let seq = self.next_seq;

        // Record into persistent notification history (last 25 items).
        self.notification_history.insert(
            0,
            CollectedNotification {
                seq,
                dbus_id,
                app_name: app_name.clone(),
                app_icon: app_icon.clone(),
                summary: summary.clone(),
                body: body.clone(),
                action_path: resolved_path.clone(),
                actions: Vec::new(),
                urgency,
                accent_rgb,
                received_at_ms: now_ms,
                expires_at_ms: now_ms.saturating_add(3_600_000),
            },
        );
        if self.notification_history.len() > 25 {
            self.notification_history.truncate(25);
        }

        // Critical notifications bypass Do Not Disturb so urgent alerts are never missed.
        if self.dnd_enabled && urgency != NotificationUrgency::Critical {
            self.collected_notifications.insert(
                0,
                CollectedNotification {
                    seq,
                    dbus_id,
                    app_name,
                    app_icon,
                    summary,
                    body,
                    action_path: resolved_path,
                    actions: Vec::new(),
                    urgency,
                    accent_rgb,
                    received_at_ms: now_ms,
                    expires_at_ms: now_ms.saturating_add(COLLECTED_DOT_HOLD_MS),
                },
            );
            if self.collected_notifications.len() > MAX_COLLECTED_DOTS {
                self.collected_notifications.truncate(MAX_COLLECTED_DOTS);
            }
            return None;
        }
        let presentation = if self.has_main_activity() {
            NotificationPresentation::SideEmergence
        } else {
            NotificationPresentation::StandaloneDotToPill
        };
        self.notifications.insert(
            0,
            NotificationToast {
                seq,
                dbus_id,
                app_name,
                app_icon,
                summary,
                body,
                actions: Vec::new(),
                action_path: resolved_path,
                urgency,
                accent_rgb,
                presentation,
                received_at_ms: now_ms,
                started_at_ms: now_ms,
                hold_duration_ms: hold_ms,
                expires_at_ms: now_ms.saturating_add(hold_ms),
                paused_remaining_ms: if self.hovered { Some(hold_ms) } else { None },
                retract_started_at_ms: None,
                dismissed_by_user: false,
                recalled: false,
            },
        );
        for extra in self
            .notifications
            .iter_mut()
            .skip(MAX_VISIBLE_NOTIFICATIONS)
        {
            extra.retract_started_at_ms.get_or_insert(now_ms);
        }
        Some(seq)
    }

    pub fn close_notification_by_dbus_id(&mut self, dbus_id: u32, now_ms: u64) {
        if dbus_id == 0 {
            return;
        }
        for notif in &mut self.notifications {
            if notif.dbus_id == Some(dbus_id) {
                notif.recalled = true;
                notif.dismissed_by_user = true;
                notif.retract_started_at_ms.get_or_insert(now_ms);
            }
        }
        self.collected_notifications
            .retain(|c| c.dbus_id != Some(dbus_id));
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
        let hold_ms = NOTIFICATION_HOLD_MS + 1_500;
        self.notifications.insert(
            0,
            NotificationToast {
                seq: self.next_seq,
                dbus_id: collected.dbus_id,
                app_name: collected.app_name,
                app_icon: collected.app_icon,
                summary: collected.summary,
                body: collected.body,
                actions: Vec::new(),
                action_path: collected.action_path,
                urgency: collected.urgency,
                accent_rgb: collected.accent_rgb,
                presentation,
                received_at_ms: collected.received_at_ms,
                started_at_ms: now_ms,
                hold_duration_ms: hold_ms,
                expires_at_ms: now_ms.saturating_add(hold_ms),
                paused_remaining_ms: if self.hovered { Some(hold_ms) } else { None },
                retract_started_at_ms: None,
                dismissed_by_user: false,
                recalled: true,
            },
        );
        true
    }

    pub fn dismiss_notification(&mut self, seq: u64, now_ms: u64) {
        if let Some(notif) = self.notifications.iter_mut().find(|n| n.seq == seq) {
            notif.recalled = true;
            notif.dismissed_by_user = true;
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
        self.timer = None;
        self.activities.clear();
        self.idle_tab = IdleHubTab::Now;
        self.peek_open = false;
        self.peek_expanded = false;
        self.pinned_expanded = false;
        self.hovered_dot_seq = None;
        self.hovered_card_seq = None;
    }

    pub fn expire_at(&mut self, now_ms: u64) {
        // Expire any timed-out interactive activity questions first.
        for act in &mut self.activities {
            if act
                .question
                .as_ref()
                .is_some_and(|q| now_ms >= q.expires_at_ms)
            {
                let ephemeral = act.question.as_ref().is_some_and(|q| q.ephemeral_activity);
                act.question = None;
                if ephemeral {
                    act.expires_at_ms = now_ms;
                }
            }
        }
        // Remove stale activities whose owner stopped sending updates, and finished activities
        // whose brief completion badge has elapsed.
        self.activities.retain(|a| now_ms < a.expires_at_ms);

        if let Some(t) = self.timer.as_ref()
            && t.is_finished(now_ms)
        {
            let label = t.label.clone();
            self.timer = None;
            self.push_notification_full(
                None,
                "Rivet Timer".into(),
                "alarm-symbolic".into(),
                format!("{label} Complete"),
                "Your countdown timer has finished.".into(),
                None,
                NotificationUrgency::Normal,
                6_000,
                self.theme_accent_rgb.unwrap_or((0.40, 0.68, 1.0)),
                now_ms,
            );
        }

        if self.hovered {
            // Pause notification countdowns cleanly while hovered so reading never races expiry.
            for notif in &mut self.notifications {
                if notif.retract_started_at_ms.is_none() && notif.paused_remaining_ms.is_none() {
                    notif.paused_remaining_ms = Some(notif.expires_at_ms.saturating_sub(now_ms));
                }
            }
        } else {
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
                if let Some(rem) = notif.paused_remaining_ms.take() {
                    notif.expires_at_ms = now_ms.saturating_add(rem.max(600));
                }
                if notif.retract_started_at_ms.is_none() && now_ms >= notif.expires_at_ms {
                    notif.retract_started_at_ms = Some(now_ms);
                }
            }
        }

        let notch_has_home = self.has_main_activity()
            || self.peek_open
            || self.power_menu_open
            || !self.collected_notifications.is_empty();
        let mut remaining = Vec::with_capacity(self.notifications.len());
        for n in self.notifications.drain(..) {
            if n.is_fully_retracted(now_ms) {
                // Only collect into the notch as an unread dot when the notch is active;
                // standalone top-bezel notifications return cleanly into the top edge.
                if !n.recalled && !n.dismissed_by_user && notch_has_home {
                    self.collected_notifications.insert(
                        0,
                        CollectedNotification {
                            seq: n.seq,
                            dbus_id: n.dbus_id,
                            app_name: n.app_name,
                            app_icon: n.app_icon,
                            summary: n.summary,
                            body: n.body,
                            action_path: n.action_path,
                            actions: n.actions,
                            urgency: n.urgency,
                            accent_rgb: n.accent_rgb,
                            received_at_ms: n.received_at_ms,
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
        let trimmed =
            token.trim_matches(|c: char| matches!(c, '"' | '\'' | '(' | ')' | ',' | '.' | ';'));
        if trimmed.starts_with('/') && std::path::Path::new(trimmed).exists() {
            return Some(trimmed.to_string());
        }
    }
    None
}

pub fn resolve_notification_hold_ms(urgency: NotificationUrgency, timeout_ms: i32) -> u64 {
    if timeout_ms > 0 {
        (timeout_ms as u64).clamp(2_500, 12_000)
    } else if urgency == NotificationUrgency::Critical {
        CRITICAL_NOTIFICATION_HOLD_MS
    } else {
        NOTIFICATION_HOLD_MS
    }
}

pub fn format_relative_age(elapsed_ms: u64) -> String {
    let secs = elapsed_ms / 1_000;
    if secs < 10 {
        "now".into()
    } else if secs < 60 {
        format!("{secs}s")
    } else {
        let mins = secs / 60;
        format!("{mins}m")
    }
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

        state.expire_at(6_100);
        assert_eq!(
            state.notifications[0].phase(6_150),
            NotificationPhase::CollapsingToDot
        );
        state.expire_at(6_100 + TOTAL_RETRACT_MS + 10);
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
        // Active notch collects expired notifications as dots.
        state.set_media_simple("Softly".into(), "Karan Aujla".into(), 0);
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
        state.set_media_simple("Softly".into(), "Karan Aujla".into(), 0);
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

        state.expire_at(6_100);
        assert!(state.notifications[1].retract_started_at_ms.is_some());
        assert!(state.notifications[0].retract_started_at_ms.is_none());

        state.expire_at(6_100 + TOTAL_RETRACT_MS + 10);
        assert_eq!(state.notifications.len(), 1);
        assert_eq!(state.notifications[0].summary, "Second");
        assert_eq!(state.collected_notifications.len(), 1);
        assert_eq!(state.collected_notifications[0].summary, "First");
    }

    #[test]
    fn replaces_notification_in_place_by_dbus_id_and_pauses_on_hover() {
        let mut state = IslandState::default();
        let seq1 = state.push_notification_full(
            Some(99),
            "Downloads".into(),
            "folder".into(),
            "Downloading".into(),
            "40%".into(),
            None,
            NotificationUrgency::Normal,
            4_000,
            (0.2, 0.6, 1.0),
            1_000,
        );
        let seq2 = state.push_notification_full(
            Some(99),
            "Downloads".into(),
            "folder".into(),
            "Downloading".into(),
            "80%".into(),
            None,
            NotificationUrgency::Normal,
            4_000,
            (0.2, 0.6, 1.0),
            2_000,
        );
        assert_eq!(seq1, seq2);
        assert_eq!(state.notifications.len(), 1);
        assert_eq!(state.notifications[0].body, "80%");

        // Hovering pauses the countdown cleanly.
        state.hovered = true;
        state.expire_at(4_000);
        assert_eq!(state.notifications[0].paused_remaining_ms, Some(2_000));
        state.expire_at(9_000);
        assert!(state.notifications[0].retract_started_at_ms.is_none());

        // Unhovering resumes from remaining time instead of instantly disappearing.
        state.hovered = false;
        state.expire_at(9_500);
        assert!(state.notifications[0].retract_started_at_ms.is_none());
        assert_eq!(state.notifications[0].expires_at_ms, 11_500);

        // D-Bus close contracts smoothly into a circle and returns to top/notch.
        state.close_notification_by_dbus_id(99, 10_000);
        assert_eq!(
            state.notifications[0].phase(10_050),
            NotificationPhase::CollapsingToDot
        );
        assert_eq!(
            state.notifications[0].phase(10_000 + DISMISS_COLLAPSE_MS + 10),
            NotificationPhase::AbsorbingIntoNotch
        );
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

    #[test]
    fn live_activity_lifecycle_limits_and_stale_expiry() {
        let mut state = IslandState::default();
        let id = state
            .start_activity(
                Some("build".into()),
                "Building\n<b>Rivet</b>".into(),
                Some("Compiling".into()),
                Some(0),
                Some(10),
                1_000,
            )
            .unwrap();
        assert_eq!(id, "build");
        assert_eq!(
            state.primary_activity().unwrap().title,
            "Building <b>Rivet</b>"
        );
        assert_eq!(state.primary_activity().unwrap().progress, Some(0));

        // Update refreshes TTL and progress.
        state
            .update_activity("build", None, Some("Linking".into()), Some(40), None, 6_000)
            .unwrap();
        assert_eq!(state.primary_activity().unwrap().progress, Some(40));
        assert_eq!(state.primary_activity().unwrap().detail, "Linking");
        assert_eq!(state.primary_activity().unwrap().expires_at_ms, 16_000);

        // Stale owner stops updating -> automatically removed after TTL.
        state.expire_at(16_000);
        assert!(state.activities.is_empty());

        // End shows brief completion badge then removes cleanly.
        state
            .start_activity(
                Some("deploy".into()),
                "Deploying".into(),
                None,
                Some(50),
                None,
                20_000,
            )
            .unwrap();
        state
            .end_activity(
                "deploy",
                LiveActivityStatus::Success,
                Some("Live".into()),
                21_000,
            )
            .unwrap();
        assert_eq!(
            state.primary_activity().unwrap().status,
            LiveActivityStatus::Success
        );
        assert_eq!(state.primary_activity().unwrap().progress, Some(100));
        state.expire_at(21_000 + ACTIVITY_END_HOLD_MS);
        assert!(state.activities.is_empty());

        // Enforces MAX_ACTIVITIES cap.
        for i in 0..=(MAX_ACTIVITIES + 2) {
            state
                .start_activity(
                    Some(format!("job-{i}")),
                    format!("Job {i}"),
                    None,
                    Some(10),
                    None,
                    30_000 + i as u64,
                )
                .unwrap();
        }
        assert_eq!(state.activities.len(), MAX_ACTIVITIES);
    }

    #[test]
    fn multiple_activities_order_split_and_promote_cleanly() {
        let mut state = IslandState::default();
        state
            .start_activity(
                Some("a".into()),
                "Build".into(),
                None,
                Some(20),
                None,
                1_000,
            )
            .unwrap();
        assert!(!state.has_split_activities());
        assert_eq!(state.primary_activity().unwrap().id, "a");
        assert!(state.secondary_activity().is_none());

        state
            .start_activity(
                Some("b".into()),
                "Tests".into(),
                None,
                Some(60),
                None,
                2_000,
            )
            .unwrap();
        assert!(state.has_split_activities());
        // Most recently updated running activity is primary.
        assert_eq!(state.primary_activity().unwrap().id, "b");
        assert_eq!(state.secondary_activity().unwrap().id, "a");

        // Clicking secondary bubble promotes "a" back to primary.
        state.promote_activity("a", 2_500);
        assert_eq!(state.primary_activity().unwrap().id, "a");
        assert_eq!(state.secondary_activity().unwrap().id, "b");

        // Completing "a" moves still-running "b" ahead of finished "a".
        state
            .end_activity("a", LiveActivityStatus::Success, None, 3_000)
            .unwrap();
        assert_eq!(state.primary_activity().unwrap().id, "b");
        assert_eq!(state.secondary_activity().unwrap().id, "a");
    }

    #[test]
    fn activity_question_takes_priority_sanitizes_and_expires() {
        let mut state = IslandState::default();
        state
            .start_activity(
                Some("build".into()),
                "Build".into(),
                None,
                Some(30),
                None,
                1_000,
            )
            .unwrap();
        state
            .start_activity(
                Some("tests".into()),
                "Tests".into(),
                None,
                Some(80),
                None,
                2_000,
            )
            .unwrap();

        // Attaching a question to older "build" immediately promotes it ahead of "tests".
        let (id, seq, secs) = state
            .ask_activity(
                "build",
                "Allow\nrm -rf?".into(),
                vec![
                    "allow".into(),
                    "deny".into(),
                    "allow".into(),
                    "extra1".into(),
                    "extra2".into(),
                    "extra3".into(),
                ],
                Some(20),
                3_000,
            )
            .unwrap();
        assert_eq!(id, "build");
        assert_eq!(secs, 20);
        assert_eq!(state.primary_activity().unwrap().id, "build");
        let q = state
            .active_question_activity()
            .unwrap()
            .question
            .as_ref()
            .unwrap();
        assert_eq!(q.prompt, "Allow rm -rf?");
        assert_eq!(q.actions, vec!["allow", "deny", "extra1", "extra2"]);

        // Resolving clears the question while keeping the persistent "build" activity alive.
        assert!(state.resolve_activity_question("build", seq, 4_000));
        assert!(state.active_question_activity().is_none());
        assert!(state.activities.iter().any(|a| a.id == "build"));

        // Asking on an unknown ID creates an ephemeral activity that disappears on timeout.
        let (eph_id, _eph_seq, eph_secs) = state
            .ask_activity(
                "confirm",
                "Deploy now?".into(),
                vec!["yes".into(), "no".into()],
                Some(5),
                5_000,
            )
            .unwrap();
        assert_eq!(eph_id, "confirm");
        assert_eq!(eph_secs, 5);
        assert!(state.activities.iter().any(|a| a.id == "confirm"));
        state.expire_at(10_000);
        assert!(!state.activities.iter().any(|a| a.id == "confirm"));
    }
}
