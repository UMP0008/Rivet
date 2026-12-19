use rivet_services::compositor::WindowInfo;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub struct DockAppGroup {
    pub class_key: String,
    pub display_name: String,
    pub windows: Vec<WindowInfo>,
    pub is_active: bool,
    pub accent_rgb: (f64, f64, f64),
}

/// Running-applications-only dock model (PRD §8):
/// - Active application ALWAYS occupies the exact center slot.
/// - Other running applications flank symmetrically on left and right, honoring drag-to-reorder.
/// - No pinned favourites (favourites live in the Application Finder).
#[derive(Clone, Debug, Default)]
pub struct DockModel {
    pub slots: Vec<DockAppGroup>,
    pub active_class: Option<String>,
    pub hovered_class: Option<String>,
    pub drop_target_class: Option<String>,
    pub open: bool,
    pub hovered_surface: bool,
    /// Persistent user drag-to-reorder preference for flanking app classes.
    custom_order: Vec<String>,
}

impl DockModel {
    pub fn update_windows(
        &mut self,
        windows: Vec<WindowInfo>,
        mut resolve_accent: impl FnMut(&str) -> (f64, f64, f64),
    ) {
        let mut by_class: HashMap<String, Vec<WindowInfo>> = HashMap::new();
        for win in windows {
            let key = normalize_class(&win.class);
            if key.is_empty() {
                continue;
            }
            by_class.entry(key).or_default().push(win);
        }

        // Sort each app's windows by most-recently-focused first (focus_history_id ascending).
        for list in by_class.values_mut() {
            list.sort_by_key(|w| w.focus_history_id);
        }

        // Active application is the one holding the lowest focus_history_id (0 = currently focused).
        let active_key = by_class
            .iter()
            .filter_map(|(k, wins)| wins.first().map(|w| (k.clone(), w.focus_history_id)))
            .min_by_key(|(_, fh)| *fh)
            .map(|(k, _)| k);
        self.active_class = active_key.clone();

        // Maintain custom_order for running classes (append newly opened apps, drop closed ones).
        self.custom_order.retain(|k| by_class.contains_key(k));
        let mut new_keys: Vec<String> = by_class
            .keys()
            .filter(|k| !self.custom_order.contains(*k))
            .cloned()
            .collect();
        new_keys.sort();
        self.custom_order.extend(new_keys);

        let mut make_group = |key: &str, is_active: bool| -> Option<DockAppGroup> {
            let wins = by_class.remove(key)?;
            let display_name = pretty_class_name(
                wins.first()
                    .map(|w| w.class.as_str())
                    .unwrap_or(key),
            );
            let accent_rgb = resolve_accent(key);
            Some(DockAppGroup {
                class_key: key.to_string(),
                display_name,
                windows: wins,
                is_active,
                accent_rgb,
            })
        };

        let active_group = active_key
            .as_deref()
            .and_then(|k| make_group(k, true));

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
    /// and immediately rebuilds slot symmetry.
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
            |_| (0.2, 0.8, 0.4),
        );

        assert_eq!(model.slots.len(), 3);
        // Active app ("spotify") must be in exact center index 1.
        assert_eq!(model.slots[1].class_key, "spotify");
        assert!(model.slots[1].is_active);
        // Kitty groups both windows sorted by focus history.
        let kitty = model.slots.iter().find(|s| s.class_key == "kitty").unwrap();
        assert_eq!(kitty.windows.len(), 2);
        assert_eq!(kitty.windows[0].title, "shell 1");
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
            |_| (0.5, 0.5, 0.9),
        );
        assert_eq!(model.slots[1].class_key, "spotify");

        // Now "code" becomes active (focusHistoryID = 0).
        model.update_windows(
            vec![
                win("0x1", "kitty", "term", 2),
                win("0x2", "spotify", "song", 1),
                win("0x3", "code", "editor", 0),
            ],
            |_| (0.5, 0.5, 0.9),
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
            |_| (0.4, 0.6, 0.9),
        );
        assert_eq!(model.slots[0].class_key, "alpha");
        assert_eq!(model.slots[1].class_key, "center");
        assert_eq!(model.slots[2].class_key, "zeta");

        assert!(model.reorder_app("alpha", "zeta"));
        assert_eq!(model.slots[0].class_key, "zeta");
        assert_eq!(model.slots[1].class_key, "center");
        assert_eq!(model.slots[2].class_key, "alpha");
    }
}
