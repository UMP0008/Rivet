use rivet_core::state::PinnedDockApp;
use rivet_services::compositor::WindowInfo;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub struct DockAppGroup {
    pub class_key: String,
    pub desktop_id: Option<String>,
    pub icon_hint: Option<String>,
    pub display_name: String,
    pub windows: Vec<WindowInfo>,
    pub is_active: bool,
    pub is_pinned: bool,
    pub accent_rgb: (f64, f64, f64),
}

impl DockAppGroup {
    pub fn is_running(&self) -> bool {
        !self.windows.is_empty()
    }
}

/// Context-aware dock model with pinned favourites:
/// - Active running application occupies the exact center slot.
/// - Other running applications and pinned favourites flank symmetrically, honoring drag-to-reorder.
#[derive(Clone, Debug, Default)]
pub struct DockModel {
    pub slots: Vec<DockAppGroup>,
    pub pinned: Vec<PinnedDockApp>,
    pub active_class: Option<String>,
    pub active_workspace_id: Option<i32>,
    pub hovered_class: Option<String>,
    pub drop_target_class: Option<String>,
    pub open: bool,
    pub hovered_surface: bool,
    pub picker_open: bool,
    pub picker_scroll: f64,
    /// Persistent user drag-to-reorder preference for flanking app classes.
    custom_order: Vec<String>,
    /// Cached latest compositor windows so pin/unpin rebuilds immediately.
    last_windows: Vec<WindowInfo>,
}

impl DockModel {
    pub fn set_pinned(
        &mut self,
        pinned: Vec<PinnedDockApp>,
        resolve_accent: impl FnMut(&str, Option<&str>) -> (f64, f64, f64),
    ) {
        self.pinned = pinned;
        for p in &self.pinned {
            if !self.custom_order.contains(&p.class_key) {
                self.custom_order.push(p.class_key.clone());
            }
        }
        self.rebuild_slots(resolve_accent);
    }

    pub fn is_pinned(&self, class_key: &str) -> bool {
        let norm = normalize_class(class_key);
        self.pinned
            .iter()
            .any(|p| classes_match(&p.class_key, &norm))
    }

    pub fn pin_app(
        &mut self,
        app: PinnedDockApp,
        resolve_accent: impl FnMut(&str, Option<&str>) -> (f64, f64, f64),
    ) -> bool {
        let norm = normalize_class(&app.class_key);
        if self.pinned.iter().any(|p| {
            classes_match(&p.class_key, &norm)
                || (p.desktop_id.is_some() && p.desktop_id == app.desktop_id)
        }) {
            return false;
        }
        let mut entry = app;
        entry.class_key = norm.clone();
        if !self.custom_order.contains(&norm) {
            self.custom_order.push(norm);
        }
        self.pinned.push(entry);
        self.rebuild_slots(resolve_accent);
        true
    }

    pub fn unpin_app(
        &mut self,
        class_key: &str,
        resolve_accent: impl FnMut(&str, Option<&str>) -> (f64, f64, f64),
    ) -> bool {
        let norm = normalize_class(class_key);
        let before = self.pinned.len();
        self.pinned.retain(|p| !classes_match(&p.class_key, &norm));
        if self.pinned.len() == before {
            return false;
        }
        self.rebuild_slots(resolve_accent);
        true
    }

    pub fn update_windows(
        &mut self,
        windows: Vec<WindowInfo>,
        resolve_accent: impl FnMut(&str, Option<&str>) -> (f64, f64, f64),
    ) {
        self.last_windows = windows;
        self.rebuild_slots(resolve_accent);
    }

    pub fn rebuild_slots(
        &mut self,
        mut resolve_accent: impl FnMut(&str, Option<&str>) -> (f64, f64, f64),
    ) {
        let mut by_class: HashMap<String, Vec<WindowInfo>> = HashMap::new();
        for win in &self.last_windows {
            let raw_key = normalize_class(&win.class);
            if raw_key.is_empty() {
                continue;
            }
            // If this running window matches a pinned favourite, merge under the pinned class_key
            // so the dock never shows duplicate icons for the same app.
            let canonical = self
                .pinned
                .iter()
                .find(|p| classes_match(&p.class_key, &raw_key))
                .map(|p| p.class_key.clone())
                .unwrap_or(raw_key);
            by_class.entry(canonical).or_default().push(win.clone());
        }

        // Sort each app's windows by most-recently-focused first (focus_history_id ascending).
        for list in by_class.values_mut() {
            list.sort_by_key(|w| w.focus_history_id);
        }

        // Active application is the non-minimized running app on the CURRENT workspace
        // holding the lowest focus_history_id. Switching to another workspace makes apps
        // from previous workspaces inactive so clicking them focuses/switches instead of minimizing.
        let active_key = by_class
            .iter()
            .filter_map(|(k, wins)| {
                wins.iter()
                    .find(|w| {
                        !w.is_minimized()
                            && self
                                .active_workspace_id
                                .is_none_or(|ws_id| w.workspace_id == ws_id)
                    })
                    .map(|w| (k.clone(), w.focus_history_id))
            })
            .min_by_key(|(_, fh)| *fh)
            .map(|(k, _)| k);
        self.active_class = active_key.clone();

        // Maintain custom_order: keep pinned apps + running apps, append newly opened apps.
        let pinned_keys: Vec<String> = self.pinned.iter().map(|p| p.class_key.clone()).collect();
        self.custom_order
            .retain(|k| by_class.contains_key(k) || pinned_keys.contains(k));
        for pk in &pinned_keys {
            if !self.custom_order.contains(pk) {
                self.custom_order.push(pk.clone());
            }
        }
        let mut new_running: Vec<String> = by_class
            .keys()
            .filter(|k| !self.custom_order.contains(*k))
            .cloned()
            .collect();
        new_running.sort();
        self.custom_order.extend(new_running);

        let pinned_map: HashMap<String, PinnedDockApp> = self
            .pinned
            .iter()
            .map(|p| (p.class_key.clone(), p.clone()))
            .collect();

        let mut make_group = |key: &str, is_active: bool| -> Option<DockAppGroup> {
            let wins = by_class.remove(key).unwrap_or_default();
            let pin = pinned_map.get(key);
            if wins.is_empty() && pin.is_none() {
                return None;
            }
            let display_name = pin.map(|p| p.display_name.clone()).unwrap_or_else(|| {
                pretty_class_name(wins.first().map(|w| w.class.as_str()).unwrap_or(key))
            });
            let icon_hint = pin.map(|p| p.icon_hint.clone());
            let desktop_id = pin.and_then(|p| p.desktop_id.clone());
            let accent_rgb = resolve_accent(key, icon_hint.as_deref());
            Some(DockAppGroup {
                class_key: key.to_string(),
                desktop_id,
                icon_hint,
                display_name,
                windows: wins,
                is_active,
                is_pinned: pin.is_some(),
                accent_rgb,
            })
        };

        let active_group = active_key.as_deref().and_then(|k| make_group(k, true));

        let mut flanks: Vec<DockAppGroup> = self
            .custom_order
            .iter()
            .filter(|k| active_key.as_deref() != Some(k.as_str()))
            .filter_map(|k| make_group(k, false))
            .collect();

        // Place active application in the exact center slot, flanked symmetrically on left and right.
        let mut slots = Vec::with_capacity(flanks.len() + usize::from(active_group.is_some()));
        let left_count = flanks.len() / 2;
        let right_flanks = flanks.split_off(left_count);
        slots.extend(flanks);
        if let Some(center) = active_group {
            slots.push(center);
        }
        slots.extend(right_flanks);

        self.slots = slots;

        if let Some(ref hov) = self.hovered_class
            && !self.slots.iter().any(|s| &s.class_key == hov)
        {
            self.hovered_class = None;
        }
    }

    pub fn active_accent(&self) -> (f64, f64, f64) {
        self.slots
            .iter()
            .find(|s| s.is_active)
            .map(|s| s.accent_rgb)
            .unwrap_or((0.92, 0.92, 0.96))
    }

    /// Reorders a dragged app class to the position of `target_class` in `custom_order`
    /// (and updates `pinned` order accordingly) while keeping the active app centered.
    pub fn reorder_app(&mut self, dragged_class: &str, target_class: &str) -> bool {
        if dragged_class == target_class {
            return false;
        }
        let Some(from_idx) = self.custom_order.iter().position(|k| k == dragged_class) else {
            return false;
        };
        let Some(to_idx) = self.custom_order.iter().position(|k| k == target_class) else {
            return false;
        };
        let moved = self.custom_order.remove(from_idx);
        self.custom_order.insert(to_idx, moved);

        // Keep persisted `pinned` order aligned with `custom_order`.
        self.pinned.sort_by_key(|p| {
            self.custom_order
                .iter()
                .position(|k| k == &p.class_key)
                .unwrap_or(usize::MAX)
        });

        // Rebuild slot order immediately while keeping active app centered.
        let mut map: HashMap<String, DockAppGroup> = self
            .slots
            .drain(..)
            .map(|g| (g.class_key.clone(), g))
            .collect();
        let active_key = self.active_class.clone();
        let active_group = active_key.as_deref().and_then(|k| map.remove(k));
        let mut flanks: Vec<DockAppGroup> = self
            .custom_order
            .iter()
            .filter(|k| active_key.as_deref() != Some(k.as_str()))
            .filter_map(|k| map.remove(k))
            .collect();
        let left_count = flanks.len() / 2;
        let right_flanks = flanks.split_off(left_count);
        self.slots.extend(flanks);
        if let Some(center) = active_group {
            self.slots.push(center);
        }
        self.slots.extend(right_flanks);
        true
    }
}

pub fn normalize_class(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

/// Matches Hyprland window classes against pinned desktop keys (handles reverse-DNS & common aliases).
pub fn classes_match(a: &str, b: &str) -> bool {
    let a = normalize_class(a);
    let b = normalize_class(b);
    if a == b {
        return true;
    }
    let a_short = a.rsplit('.').next().unwrap_or(&a);
    let b_short = b.rsplit('.').next().unwrap_or(&b);
    if !a_short.is_empty() && a_short == b_short {
        return true;
    }
    let is_vscode = |s: &str, short: &str| {
        matches!(short, "vscode" | "code" | "code-oss" | "visual-studio-code")
            || s.contains("vscode")
            || s == "code"
    };
    if is_vscode(&a, a_short) && is_vscode(&b, b_short) {
        return true;
    }
    if a.starts_with("brave") && b.starts_with("brave") {
        return true;
    }
    false
}

pub fn pretty_class_name(raw: &str) -> String {
    let base = raw.trim().rsplit('.').next().unwrap_or(raw).trim();
    let mut chars = base.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => "App".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(addr: &str, class: &str, title: &str, fh: i32) -> WindowInfo {
        WindowInfo {
            address: addr.into(),
            class: class.into(),
            title: title.into(),
            workspace_id: 1,
            workspace_name: "1".into(),
            focus_history_id: fh,
            mapped: true,
            floating: false,
            fullscreen: 0,
            at: [0, 0],
            size: [1280, 720],
        }
    }

    fn pin(class_key: &str, name: &str) -> PinnedDockApp {
        PinnedDockApp {
            class_key: class_key.into(),
            desktop_id: Some(format!("{class_key}.desktop")),
            display_name: name.into(),
            icon_hint: class_key.into(),
        }
    }

    #[test]
    fn active_app_always_occupies_center_slot_and_groups_multi_windows() {
        let mut model = DockModel::default();
        model.update_windows(
            vec![
                win("0x1", "kitty", "shell 1", 2),
                win("0x2", "spotify", "Music", 0), // active!
                win("0x3", "firefox", "Docs", 1),
                win("0x4", "kitty", "shell 2", 3),
            ],
            |_, _| (0.2, 0.8, 0.4),
        );

        assert_eq!(model.slots.len(), 3);
        assert_eq!(model.slots[1].class_key, "spotify");
        assert!(model.slots[1].is_active);
        let kitty = model.slots.iter().find(|s| s.class_key == "kitty").unwrap();
        assert_eq!(kitty.windows.len(), 2);
        assert_eq!(kitty.windows[0].title, "shell 1");
    }

    #[test]
    fn pinned_apps_remain_visible_when_closed_and_merge_without_duplicates() {
        let mut model = DockModel::default();
        model.pin_app(pin("code", "VS Code"), |_, _| (0.1, 0.5, 0.9));
        model.pin_app(pin("kitty", "Kitty"), |_, _| (0.8, 0.6, 0.3));

        // Both pinned apps appear even with zero running windows.
        assert_eq!(model.slots.len(), 2);
        assert!(model.slots.iter().all(|s| s.is_pinned && !s.is_running()));

        // Running com.microsoft.VSCode merges cleanly into the pinned "code" slot.
        model.update_windows(
            vec![win("0x10", "com.microsoft.VSCode", "Rivet", 0)],
            |_, _| (0.1, 0.5, 0.9),
        );
        assert_eq!(model.slots.len(), 2);
        let code_slot = model.slots.iter().find(|s| s.class_key == "code").unwrap();
        assert!(code_slot.is_pinned);
        assert!(code_slot.is_active);
        assert_eq!(code_slot.windows.len(), 1);
    }

    #[test]
    fn switching_active_app_moves_newly_active_app_to_center() {
        let mut model = DockModel::default();
        model.update_windows(
            vec![
                win("0x1", "kitty", "term", 1),
                win("0x2", "spotify", "song", 0),
                win("0x3", "code", "editor", 2),
            ],
            |_, _| (0.5, 0.5, 0.9),
        );
        assert_eq!(model.slots[1].class_key, "spotify");

        model.update_windows(
            vec![
                win("0x1", "kitty", "term", 2),
                win("0x2", "spotify", "song", 1),
                win("0x3", "code", "editor", 0),
            ],
            |_, _| (0.5, 0.5, 0.9),
        );
        assert_eq!(model.slots[1].class_key, "code");
        assert!(model.slots[1].is_active);
    }

    #[test]
    fn drag_to_reorder_updates_flanking_positions_while_keeping_center_active() {
        let mut model = DockModel::default();
        model.update_windows(
            vec![
                win("0x1", "alpha", "A", 1),
                win("0x2", "center", "C", 0),
                win("0x3", "zeta", "Z", 2),
            ],
            |_, _| (0.4, 0.6, 0.9),
        );
        assert_eq!(model.slots[0].class_key, "alpha");
        assert_eq!(model.slots[1].class_key, "center");
        assert_eq!(model.slots[2].class_key, "zeta");

        assert!(model.reorder_app("alpha", "zeta"));
        assert_eq!(model.slots[0].class_key, "zeta");
        assert_eq!(model.slots[1].class_key, "center");
        assert_eq!(model.slots[2].class_key, "alpha");
    }

    #[test]
    fn app_on_other_workspace_becomes_inactive_when_switching_workspace() {
        let mut model = DockModel::default();
        let mut code = win("0x1", "code", "Code", 0);
        code.workspace_id = 1;
        model.active_workspace_id = Some(1);
        model.update_windows(vec![code.clone()], |_, _| (0.4, 0.6, 1.0));
        assert_eq!(model.active_class.as_deref(), Some("code"));
        assert!(
            model
                .slots
                .iter()
                .any(|s| s.class_key == "code" && s.is_active)
        );

        // Switch to empty workspace 2: VSCode is still open on workspace 1,
        // so it must become inactive in the dock.
        model.active_workspace_id = Some(2);
        model.update_windows(vec![code], |_, _| (0.4, 0.6, 1.0));
        assert_eq!(model.active_class, None);
        assert!(
            model
                .slots
                .iter()
                .any(|s| s.class_key == "code" && !s.is_active)
        );
    }
}
