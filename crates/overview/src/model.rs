use rivet_services::compositor::{WindowInfo, WorkspaceInfo};

#[derive(Clone, Debug)]
pub struct OverviewModel {
    pub open: bool,
    pub active_workspace_id: i32,
    pub workspaces: Vec<WorkspaceInfo>,
    pub all_windows: Vec<WindowInfo>,
    pub accent_rgb: (f64, f64, f64),
}

impl Default for OverviewModel {
    fn default() -> Self {
        Self {
            open: false,
            active_workspace_id: 1,
            workspaces: vec![WorkspaceInfo {
                id: 1,
                name: "1".into(),
                window_count: 0,
            }],
            all_windows: Vec::new(),
            accent_rgb: (0.35, 0.58, 0.96),
        }
    }
}

impl OverviewModel {
    pub fn set_accent_rgb(&mut self, rgb: [u8; 3]) {
        self.accent_rgb = (
            rgb[0] as f64 / 255.0,
            rgb[1] as f64 / 255.0,
            rgb[2] as f64 / 255.0,
        );
    }

    pub fn update_state(
        &mut self,
        active_ws: i32,
        mut workspaces: Vec<WorkspaceInfo>,
        windows: Vec<WindowInfo>,
    ) {
        self.active_workspace_id = active_ws.max(1);
        workspaces.retain(|w| w.id > 0);

        // Always provide predictable baseline workspaces 1..=4 (plus active & any occupied workspace)
        // and compute exact live window counts directly from `windows`.
        let max_needed = workspaces
            .iter()
            .map(|w| w.id)
            .chain(
                windows
                    .iter()
                    .filter(|w| !w.is_minimized() && w.workspace_id > 0)
                    .map(|w| w.workspace_id),
            )
            .max()
            .unwrap_or(1)
            .max(self.active_workspace_id)
            .max(4);

        for id in 1..=4.min(max_needed) {
            if !workspaces.iter().any(|w| w.id == id) {
                workspaces.push(WorkspaceInfo {
                    id,
                    name: id.to_string(),
                    window_count: 0,
                });
            }
        }
        if !workspaces.iter().any(|w| w.id == self.active_workspace_id) {
            workspaces.push(WorkspaceInfo {
                id: self.active_workspace_id,
                name: self.active_workspace_id.to_string(),
                window_count: 0,
            });
        }
        for w in &windows {
            if !w.is_minimized()
                && w.workspace_id > 0
                && !workspaces.iter().any(|ws| ws.id == w.workspace_id)
            {
                workspaces.push(WorkspaceInfo {
                    id: w.workspace_id,
                    name: w.workspace_id.to_string(),
                    window_count: 0,
                });
            }
        }
        for ws in &mut workspaces {
            ws.window_count = windows
                .iter()
                .filter(|w| !w.is_minimized() && w.workspace_id == ws.id)
                .count();
        }
        workspaces.sort_by_key(|w| w.id);
        self.workspaces = workspaces;
        self.all_windows = windows;
    }

    /// Returns all mapped non-minimized windows on the currently active workspace, most-recently-focused first.
    pub fn active_workspace_windows(&self) -> Vec<&WindowInfo> {
        let mut wins: Vec<&WindowInfo> = self
            .all_windows
            .iter()
            .filter(|w| !w.is_minimized() && w.workspace_id == self.active_workspace_id)
            .collect();
        wins.sort_by_key(|w| w.focus_history_id);
        wins
    }

    /// Returns all currently minimized windows (`special:minimized`), most-recently-focused first.
    pub fn minimized_windows(&self) -> Vec<&WindowInfo> {
        let mut wins: Vec<&WindowInfo> = self
            .all_windows
            .iter()
            .filter(|w| w.is_minimized())
            .collect();
        wins.sort_by_key(|w| w.focus_history_id);
        wins
    }

    /// Returns `true` if any window on the active workspace is currently floating.
    pub fn active_workspace_has_floating(&self) -> bool {
        self.active_workspace_windows().iter().any(|w| w.floating)
    }

    /// Computes the next positive empty workspace ID for the `+` pill.
    pub fn next_empty_workspace_id(&self) -> i32 {
        let max_id = self
            .workspaces
            .iter()
            .map(|w| w.id)
            .max()
            .unwrap_or(1)
            .max(self.active_workspace_id);
        for candidate in 1..=max_id {
            if !self.workspaces.iter().any(|w| w.id == candidate) {
                return candidate;
            }
        }
        max_id + 1
    }

    pub fn adjacent_workspace_id(&self, delta: i32) -> i32 {
        let Some(pos) = self
            .workspaces
            .iter()
            .position(|w| w.id == self.active_workspace_id)
        else {
            return (self.active_workspace_id + delta).max(1);
        };
        if delta < 0 {
            if pos > 0 {
                self.workspaces[pos - 1].id
            } else {
                self.workspaces[0].id
            }
        } else if pos + 1 < self.workspaces.len() {
            self.workspaces[pos + 1].id
        } else {
            self.next_empty_workspace_id()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(addr: &str, ws: i32, fh: i32, floating: bool) -> WindowInfo {
        WindowInfo {
            address: addr.into(),
            class: "kitty".into(),
            title: format!("win {addr}"),
            workspace_id: ws,
            workspace_name: ws.to_string(),
            focus_history_id: fh,
            mapped: true,
            floating,
            fullscreen: 0,
            at: [0, 0],
            size: [1280, 720],
        }
    }

    #[test]
    fn filters_windows_by_active_workspace_and_orders_by_focus_history() {
        let mut model = OverviewModel::default();
        model.update_state(
            2,
            vec![
                WorkspaceInfo {
                    id: 1,
                    name: "1".into(),
                    window_count: 1,
                },
                WorkspaceInfo {
                    id: 2,
                    name: "2".into(),
                    window_count: 2,
                },
            ],
            vec![
                win("0x1", 1, 2, false),
                win("0x2", 2, 1, true),
                win("0x3", 2, 0, false),
            ],
        );

        let active = model.active_workspace_windows();
        assert_eq!(active.len(), 2);
        assert_eq!(active[0].address, "0x3");
        assert_eq!(active[1].address, "0x2");
        assert!(model.active_workspace_has_floating());
        assert_eq!(model.next_empty_workspace_id(), 5);
    }

    #[test]
    fn adjacent_workspace_steps_cleanly_between_workspaces_and_creates_new() {
        let mut model = OverviewModel::default();
        model.update_state(
            1,
            vec![
                WorkspaceInfo {
                    id: 1,
                    name: "1".into(),
                    window_count: 1,
                },
                WorkspaceInfo {
                    id: 3,
                    name: "3".into(),
                    window_count: 1,
                },
            ],
            vec![],
        );
        assert_eq!(model.adjacent_workspace_id(1), 2);
        assert_eq!(model.next_empty_workspace_id(), 5);
    }
}
