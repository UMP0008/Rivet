pub const WORKSPACE_HOLD_MS: u64 = 1_650;
pub const CHARGING_HOLD_MS: u64 = 3_600;
pub const NOTIFICATION_HOLD_MS: u64 = 5_000;
pub const VANTA_DOT_PHASE_MS: u64 = 280;
pub const MAX_VISIBLE_NOTIFICATIONS: usize = 4;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaSummary {
    pub title: String,
    pub artist: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrimaryActivity {
    WorkspaceSwitch {
        id: i32,
        name: String,
        expires_at_ms: u64,
    },
    Charging {
        percent: u8,
        plugged: bool,
        message: String,
        expires_at_ms: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationPresentation {
    StandaloneDotToPill,
    SideEmergence,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationToast {
    pub seq: u64,
    pub app_name: String,
    pub summary: String,
    pub body: String,
    pub presentation: NotificationPresentation,
    pub started_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Clone, Debug, Default)]
pub struct IslandState {
    pub persistent_media: Option<MediaSummary>,
    pub transient_primary: Option<PrimaryActivity>,
    /// Ordered newest-first (index 0 is at the top; arriving notifications push older ones down).
    /// Expiration is FIFO: oldest notifications (at the bottom) expire and leave first.
    pub notifications: Vec<NotificationToast>,
    pub hovered: bool,
    next_seq: u64,
}

impl IslandState {
    pub fn has_main_activity(&self) -> bool {
        self.transient_primary.is_some() || self.persistent_media.is_some()
    }

    pub fn is_active(&self) -> bool {
        self.has_main_activity() || !self.notifications.is_empty()
    }

    pub fn set_media(&mut self, title: String, artist: String) {
        self.persistent_media = Some(MediaSummary { title, artist });
    }

    pub fn clear_media(&mut self) {
        self.persistent_media = None;
    }

    pub fn on_workspace_switch(&mut self, id: i32, name: String, now_ms: u64) {
        self.transient_primary = Some(PrimaryActivity::WorkspaceSwitch {
            id,
            name,
            expires_at_ms: now_ms.saturating_add(WORKSPACE_HOLD_MS),
        });
    }

    /// Returns `true` if this event represents a fresh charger connection that should shake.
    pub fn on_charging(&mut self, percent: u8, plugged: bool, now_ms: u64) -> bool {
        let clamped = percent.min(100);
        let already_charging = matches!(
            self.transient_primary,
            Some(PrimaryActivity::Charging { plugged: true, .. })
        );
        let message = if !plugged {
            format!("On battery · {clamped}%")
        } else if clamped >= 100 {
            "Fully charged · 100%".into()
        } else {
            format!("Charging · {clamped}%")
        };
        self.transient_primary = Some(PrimaryActivity::Charging {
            percent: clamped,
            plugged,
            message,
            expires_at_ms: now_ms.saturating_add(CHARGING_HOLD_MS),
        });
        plugged && !already_charging
    }

    pub fn push_notification(
        &mut self,
        app_name: String,
        summary: String,
        body: String,
        now_ms: u64,
    ) {
        self.next_seq = self.next_seq.wrapping_add(1);
        let presentation = if self.has_main_activity() {
            NotificationPresentation::SideEmergence
        } else {
            NotificationPresentation::StandaloneDotToPill
        };
        // Insert newest at index 0 so it pushes older notifications downward.
        self.notifications.insert(
            0,
            NotificationToast {
                seq: self.next_seq,
                app_name,
                summary,
                body,
                presentation,
                started_at_ms: now_ms,
                expires_at_ms: now_ms.saturating_add(NOTIFICATION_HOLD_MS),
            },
        );
        // FIFO cap: drop oldest from the tail if stack exceeds limit.
        self.notifications.truncate(MAX_VISIBLE_NOTIFICATIONS);
    }

    pub fn clear_all(&mut self) {
        self.persistent_media = None;
        self.transient_primary = None;
        self.notifications.clear();
    }

    /// Expires finished transient activities while strictly preserving `persistent_media`.
    /// Notifications expire in strict FIFO order (oldest at tail expires first).
    pub fn expire_at(&mut self, now_ms: u64) {
        if let Some(ref primary) = self.transient_primary {
            let expired = match primary {
                PrimaryActivity::WorkspaceSwitch { expires_at_ms, .. }
                | PrimaryActivity::Charging { expires_at_ms, .. } => now_ms >= *expires_at_ms,
            };
            if expired {
                self.transient_primary = None;
            }
        }
        if !self.hovered {
            while let Some(oldest) = self.notifications.last() {
                if now_ms >= oldest.expires_at_ms {
                    self.notifications.pop();
                } else {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_while_media_active_uses_side_emergence_and_preserves_media_after_expiry() {
        let mut state = IslandState::default();
        state.set_media("Softly".into(), "Karan Aujla".into());
        state.push_notification("Mail".into(), "Invoice".into(), "Paid".into(), 1_000);

        let notif = &state.notifications[0];
        assert_eq!(notif.presentation, NotificationPresentation::SideEmergence);
        assert!(state.persistent_media.is_some());

        state.expire_at(6_500);
        assert!(state.notifications.is_empty());
        let media = state.persistent_media.as_ref().expect("media preserved");
        assert_eq!(media.title, "Softly");
    }

    #[test]
    fn notifications_push_older_down_and_expire_fifo() {
        let mut state = IslandState::default();
        state.push_notification("A".into(), "First".into(), "".into(), 1_000);
        state.push_notification("B".into(), "Second".into(), "".into(), 2_500);

        // Newest ("Second") sits at top (index 0) and pushes "First" down to index 1.
        assert_eq!(state.notifications.len(), 2);
        assert_eq!(state.notifications[0].summary, "Second");
        assert_eq!(state.notifications[1].summary, "First");

        // At t = 6_200, "First" (expires at 6_000) expires first (FIFO), "Second" stays.
        state.expire_at(6_200);
        assert_eq!(state.notifications.len(), 1);
        assert_eq!(state.notifications[0].summary, "Second");

        // At t = 7_600, "Second" (expires at 7_500) also expires.
        state.expire_at(7_600);
        assert!(state.notifications.is_empty());
    }

    #[test]
    fn notification_while_idle_uses_standalone_vanta_dot_to_pill() {
        let mut state = IslandState::default();
        state.push_notification("Chat".into(), "Hi".into(), "Ping".into(), 500);
        assert_eq!(
            state.notifications[0].presentation,
            NotificationPresentation::StandaloneDotToPill
        );
    }

    #[test]
    fn rapid_workspace_switches_update_in_place_and_extend_expiry() {
        let mut state = IslandState::default();
        state.on_workspace_switch(1, "1".into(), 1_000);
        state.on_workspace_switch(2, "2".into(), 1_300);
        state.on_workspace_switch(3, "3".into(), 1_600);

        match state.transient_primary.as_ref().unwrap() {
            PrimaryActivity::WorkspaceSwitch {
                id, expires_at_ms, ..
            } => {
                assert_eq!(*id, 3);
                assert!(*expires_at_ms >= 3_200);
            }
            other => panic!("expected workspace switch, got {other:?}"),
        }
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
