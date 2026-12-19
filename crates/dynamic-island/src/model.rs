pub const WORKSPACE_HOLD_MS: u64 = 1_650;
pub const CHARGING_HOLD_MS: u64 = 3_600;
pub const NOTIFICATION_HOLD_MS: u64 = 4_600;
pub const TEAR_OFF_MS: u64 = 240;
pub const RETRACT_COLLAPSE_MS: u64 = 220;
pub const RETRACT_ABSORB_MS: u64 = 280;
pub const TOTAL_RETRACT_MS: u64 = RETRACT_COLLAPSE_MS + RETRACT_ABSORB_MS;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationPhase {
    /// Droplet tearing off from the notch before expanding.
    TearingOff,
    /// Expanded notification card (iOS app-open morph complete).
    Expanded,
    /// Collapsing back from card into circular dot (iOS app-close morph).
    CollapsingToDot,
    /// Circular dot gliding back and re-absorbing into the notch.
    AbsorbingIntoNotch,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NotificationToast {
    pub seq: u64,
    pub app_name: String,
    pub summary: String,
    pub body: String,
    pub accent_rgb: (f64, f64, f64),
    pub presentation: NotificationPresentation,
    pub started_at_ms: u64,
    pub expires_at_ms: u64,
    pub retract_started_at_ms: Option<u64>,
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

#[derive(Clone, Debug, Default)]
pub struct IslandState {
    pub persistent_media: Option<MediaSummary>,
    pub transient_primary: Option<PrimaryActivity>,
    /// Newest at index 0 (pushes older notifications down); FIFO expiry starts retraction on oldest first.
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
        accent_rgb: (f64, f64, f64),
        now_ms: u64,
    ) {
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
                app_name,
                summary,
                body,
                accent_rgb,
                presentation,
                started_at_ms: now_ms,
                expires_at_ms: now_ms.saturating_add(NOTIFICATION_HOLD_MS),
                retract_started_at_ms: None,
            },
        );
        // FIFO cap: begin smooth retraction on overflowed oldest notifications.
        for extra in self.notifications.iter_mut().skip(MAX_VISIBLE_NOTIFICATIONS) {
            extra.retract_started_at_ms.get_or_insert(now_ms);
        }
    }

    pub fn clear_all(&mut self) {
        self.persistent_media = None;
        self.transient_primary = None;
        self.notifications.clear();
    }

    /// Advances FIFO lifecycle: oldest expired notifications smoothly collapse to dot -> re-absorb
    /// into the notch before being removed, while strictly preserving `persistent_media`.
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
            for notif in self.notifications.iter_mut().rev() {
                if notif.retract_started_at_ms.is_none() && now_ms >= notif.expires_at_ms {
                    notif.retract_started_at_ms = Some(now_ms);
                }
            }
        }
        self.notifications.retain(|n| !n.is_fully_retracted(now_ms));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_while_media_active_uses_side_emergence_and_preserves_media_after_expiry() {
        let mut state = IslandState::default();
        state.set_media("Softly".into(), "Karan Aujla".into());
        state.push_notification(
            "Mail".into(),
            "Invoice".into(),
            "Paid".into(),
            (0.2, 0.8, 0.3),
            1_000,
        );

        let notif = &state.notifications[0];
        assert_eq!(notif.presentation, NotificationPresentation::SideEmergence);
        assert!(state.persistent_media.is_some());

        // Trigger retraction at expiry, then verify full removal after TOTAL_RETRACT_MS.
        state.expire_at(5_700);
        assert_eq!(
            state.notifications[0].phase(5_750),
            NotificationPhase::CollapsingToDot
        );
        assert_eq!(
            state.notifications[0].phase(5_700 + RETRACT_COLLAPSE_MS + 10),
            NotificationPhase::AbsorbingIntoNotch
        );
        state.expire_at(5_700 + TOTAL_RETRACT_MS + 10);
        assert!(state.notifications.is_empty());

        let media = state.persistent_media.as_ref().expect("media preserved");
        assert_eq!(media.title, "Softly");
    }

    #[test]
    fn notifications_push_older_down_and_expire_fifo() {
        let mut state = IslandState::default();
        state.push_notification("A".into(), "First".into(), "".into(), (0.2, 0.8, 0.3), 1_000);
        state.push_notification("B".into(), "Second".into(), "".into(), (0.1, 0.5, 1.0), 2_500);

        assert_eq!(state.notifications.len(), 2);
        assert_eq!(state.notifications[0].summary, "Second");
        assert_eq!(state.notifications[1].summary, "First");

        // At t = 5_700, "First" begins retracting while "Second" remains expanded.
        state.expire_at(5_700);
        assert!(state.notifications[1].retract_started_at_ms.is_some());
        assert!(state.notifications[0].retract_started_at_ms.is_none());

        // Once retraction finishes, "First" is gone and "Second" stays.
        state.expire_at(5_700 + TOTAL_RETRACT_MS + 10);
        assert_eq!(state.notifications.len(), 1);
        assert_eq!(state.notifications[0].summary, "Second");
    }

    #[test]
    fn notification_while_idle_uses_standalone_vanta_dot_to_pill() {
        let mut state = IslandState::default();
        state.push_notification("Chat".into(), "Hi".into(), "Ping".into(), (0.2, 0.8, 0.3), 500);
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
