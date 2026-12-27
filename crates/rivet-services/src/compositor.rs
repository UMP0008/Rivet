use serde::Deserialize;
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::mpsc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub address: String,
    pub class: String,
    pub title: String,
    pub workspace_id: i32,
    pub workspace_name: String,
    pub focus_history_id: i32,
    pub mapped: bool,
    pub floating: bool,
    pub fullscreen: i32,
    pub at: [i32; 2],
    pub size: [i32; 2],
}

impl WindowInfo {
    pub fn is_minimized(&self) -> bool {
        self.workspace_name == "special:minimized"
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowRect {
    pub address: String,
    pub class: String,
    pub title: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceInfo {
    pub id: i32,
    pub name: String,
    pub window_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompositorEvent {
    WorkspaceChanged { id: i32, name: String },
    FocusedMonitorChanged { name: String, workspace_name: String },
    WindowsChanged,
}

pub fn parse_hyprland_event_line(line: &str) -> Option<CompositorEvent> {
    let trimmed = line.trim();
    let (event, payload) = trimmed.split_once(">>")?;
    match event {
        "workspacev2" => {
            let (id_str, name) = payload.split_once(',')?;
            let id = id_str.trim().parse::<i32>().ok()?;
            Some(CompositorEvent::WorkspaceChanged {
                id,
                name: name.trim().to_string(),
            })
        }
        "workspace" => {
            let name = payload.trim();
            if name.is_empty() {
                return None;
            }
            let id = name.parse::<i32>().unwrap_or(0);
            Some(CompositorEvent::WorkspaceChanged {
                id,
                name: name.to_string(),
            })
        }
        "focusedmon" | "focusedmonv2" => {
            let (mon, ws) = payload.split_once(',')?;
            Some(CompositorEvent::FocusedMonitorChanged {
                name: mon.trim().to_string(),
                workspace_name: ws.trim().to_string(),
            })
        }
        "openwindow"
        | "closewindow"
        | "activewindow"
        | "activewindowv2"
        | "windowtitle"
        | "windowtitlev2"
        | "movewindow"
        | "movewindowv2"
        | "createworkspace"
        | "createworkspacev2"
        | "destroyworkspace"
        | "destroyworkspacev2"
        | "moveworkspace"
        | "moveworkspacev2"
        | "fullscreen"
        | "changefloatingmode"
        | "minimized"
        | "pin"
        | "urgent"
        | "togglegroup"
        | "moveintogroup"
        | "moveoutofgroup" => Some(CompositorEvent::WindowsChanged),
        _ => None,
    }
}

#[derive(Deserialize)]
struct RawWorkspace {
    #[serde(default)]
    id: i32,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct RawClient {
    address: String,
    #[serde(default)]
    mapped: bool,
    #[serde(default)]
    class: String,
    #[serde(default)]
    title: String,
    workspace: RawWorkspace,
    #[serde(rename = "focusHistoryID", default)]
    focus_history_id: i32,
    #[serde(default)]
    floating: bool,
    #[serde(default)]
    fullscreen: i32,
    #[serde(default)]
    at: [i32; 2],
    #[serde(default)]
    size: [i32; 2],
}

pub fn parse_hyprland_clients_json(raw: &str) -> Vec<WindowInfo> {
    let Ok(clients) = serde_json::from_str::<Vec<RawClient>>(raw) else {
        return Vec::new();
    };
    clients
        .into_iter()
        .filter(|c| c.mapped && !c.class.trim().is_empty())
        .map(|c| WindowInfo {
            address: c.address,
            class: c.class,
            title: c.title,
            workspace_id: c.workspace.id,
            workspace_name: c.workspace.name,
            focus_history_id: c.focus_history_id,
            mapped: c.mapped,
            floating: c.floating,
            fullscreen: c.fullscreen,
            at: c.at,
            size: c.size,
        })
        .collect()
}

#[derive(Deserialize)]
struct RawWorkspaceEntry {
    #[serde(default)]
    id: i32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    windows: usize,
}

pub fn parse_hyprland_workspaces_json(raw: &str) -> Vec<WorkspaceInfo> {
    let Ok(mut ws) = serde_json::from_str::<Vec<RawWorkspaceEntry>>(raw) else {
        return Vec::new();
    };
    ws.retain(|w| w.id > 0);
    ws.sort_by_key(|w| w.id);
    ws.into_iter()
        .map(|w| WorkspaceInfo {
            id: w.id,
            name: w.name,
            window_count: w.windows,
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct HyprlandBackend {
    cmd_socket: PathBuf,
    event_socket: PathBuf,
}

impl HyprlandBackend {
    pub fn from_env() -> Option<Self> {
        let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
        if sig.is_empty() {
            return None;
        }
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let dir = runtime_dir.join("hypr").join(sig);
        Some(Self {
            cmd_socket: dir.join(".socket.sock"),
            event_socket: dir.join(".socket2.sock"),
        })
    }

    async fn send_cmd(&self, command: &str) -> Option<String> {
        let mut stream = UnixStream::connect(&self.cmd_socket).await.ok()?;
        stream.write_all(command.as_bytes()).await.ok()?;
        let mut buf = Vec::with_capacity(4096);
        stream.read_to_end(&mut buf).await.ok()?;
        String::from_utf8(buf).ok()
    }

    /// Returns mapped window bounding rectangles on the active workspace, ordered
    /// front-to-back by Hyprland's `focusHistoryID` so hover hit-testing picks the
    /// topmost window.
    pub async fn query_active_workspace_window_rects(&self) -> Vec<WindowRect> {
        let (active_ws, mut clients) = tokio::join!(
            self.query_active_workspace_id(),
            self.query_raw_clients(),
        );
        clients.retain(|c| c.workspace.id == active_ws && c.size[0] > 0 && c.size[1] > 0);
        clients.sort_by_key(|c| c.focus_history_id);
        clients
            .into_iter()
            .map(|c| WindowRect {
                address: c.address,
                class: c.class,
                title: c.title,
                x: c.at[0],
                y: c.at[1],
                width: c.size[0],
                height: c.size[1],
            })
            .collect()
    }

    pub async fn query_clients(&self) -> Vec<WindowInfo> {
        self.send_cmd("j/clients")
            .await
            .map(|raw| parse_hyprland_clients_json(&raw))
            .unwrap_or_default()
    }

    pub async fn focus_window(&self, address: &str) {
        if !is_valid_hypr_address(address) {
            return;
        }
        let cmd = format!(r#"dispatch hl.dsp.focus({{ window = "address:{address}" }})"#);
        let _ = self.send_cmd(&cmd).await;
        let _ = self
            .send_cmd("dispatch hl.dsp.window.bring_to_top()")
            .await;
    }

    /// Moves a window cleanly to `special:minimized` without switching the active workspace.
    pub async fn minimize_window(&self, address: &str) {
        if !is_valid_hypr_address(address) {
            return;
        }
        let cmd = format!(
            r#"dispatch hl.dsp.window.move({{ workspace = "special:minimized", window = "address:{address}", silent = true }})"#
        );
        let _ = self.send_cmd(&cmd).await;
    }

    /// Moves a specific window silently to the target workspace (used by Overview drag-and-drop).
    pub async fn move_window_to_workspace(&self, address: &str, workspace_id: i32) {
        if !is_valid_hypr_address(address) {
            return;
        }
        let target = workspace_id.max(1);
        let cmd = format!(
            r#"dispatch hl.dsp.window.move({{ workspace = {target}, window = "address:{address}", silent = true }})"#
        );
        let _ = self.send_cmd(&cmd).await;
    }

    /// Silently minimizes the currently focused window to `special:minimized`.
    pub async fn minimize_active_window(&self) {
        let _ = self
            .send_cmd(
                r#"dispatch hl.dsp.window.move({ workspace = "special:minimized", silent = true })"#,
            )
            .await;
    }

    /// Switches workspace relatively while preventing runaway empty workspace creation:
    /// always allows workspaces `1..=max(4, highest_occupied + 1)` and clamps cleanly.
    pub async fn switch_workspace_relative(&self, delta: i32) {
        let (active_ws, clients) =
            tokio::join!(self.query_active_workspace_id(), self.query_clients());
        let highest_occupied = clients
            .iter()
            .filter(|w| !w.is_minimized() && w.workspace_id > 0)
            .map(|w| w.workspace_id)
            .max()
            .unwrap_or(1);
        let max_allowed = (highest_occupied + 1).max(4);
        let target = (active_ws + delta).clamp(1, max_allowed);
        if target != active_ws {
            self.switch_workspace(target).await;
        }
    }

    /// Restores a minimized window onto the active workspace (or switches to another workspace
    /// if the window lives there), focuses it, and brings it cleanly to the front.
    pub async fn restore_or_focus_window(&self, address: &str) {
        if !is_valid_hypr_address(address) {
            return;
        }
        let (clients, active_ws) =
            tokio::join!(self.query_clients(), self.query_active_workspace_id());
        if let Some(win) = clients.iter().find(|w| w.address == address) {
            if win.is_minimized() {
                let move_cmd = format!(
                    r#"dispatch hl.dsp.window.move({{ workspace = {active_ws}, window = "address:{address}", silent = true }})"#
                );
                let _ = self.send_cmd(&move_cmd).await;
            } else if win.workspace_id > 0 && win.workspace_id != active_ws {
                self.switch_workspace(win.workspace_id).await;
            }
        }
        self.focus_window(address).await;
    }

    async fn query_raw_clients(&self) -> Vec<RawClient> {
        self.send_cmd("j/clients")
            .await
            .and_then(|raw| serde_json::from_str::<Vec<RawClient>>(&raw).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.mapped && !c.class.trim().is_empty())
            .collect()
    }

    async fn query_active_window_address(&self) -> Option<String> {
        #[derive(serde::Deserialize)]
        struct ActiveAddr {
            #[serde(default)]
            address: String,
        }
        self.send_cmd("j/activewindow")
            .await
            .and_then(|raw| serde_json::from_str::<ActiveAddr>(&raw).ok())
            .map(|a| a.address)
            .filter(|a| !a.is_empty())
    }

    async fn unmaximize_window(&self, address: &str) {
        self.focus_window(address).await;
        let _ = self
            .send_cmd("dispatch hl.dsp.window.fullscreen_state({ internal = 0, client = 0 })")
            .await;
    }

    async fn unmaximize_workspace(&self, workspace_id: i32) {
        let clients = self.query_raw_clients().await;
        for c in clients {
            if c.workspace.id == workspace_id && c.fullscreen != 0 {
                self.unmaximize_window(&c.address).await;
            }
        }
    }

    pub async fn query_active_window_floating(&self) -> bool {
        #[derive(serde::Deserialize)]
        struct ActiveWin {
            #[serde(default)]
            floating: bool,
        }
        self.send_cmd("j/activewindow")
            .await
            .and_then(|raw| serde_json::from_str::<ActiveWin>(&raw).ok())
            .is_some_and(|w| w.floating)
    }

    /// Returns `true` if the active workspace is currently in floating mode
    /// (any mapped window on the workspace is floating, or the workspace is empty).
    pub async fn query_workspace_floating(&self) -> bool {
        let active_ws = self.query_active_workspace_id().await;
        let clients: Vec<RawClient> = self
            .query_raw_clients()
            .await
            .into_iter()
            .filter(|w| w.workspace.id == active_ws)
            .collect();
        if clients.is_empty() {
            return true;
        }
        clients.iter().any(|w| w.floating)
    }

    pub async fn toggle_active_floating(&self) {
        let active_addr = self.query_active_window_address().await;
        let active_ws = self.query_active_workspace_id().await;
        let was_floating = self.query_active_window_floating().await;
        if let Some(ref addr) = active_addr {
            if !is_valid_hypr_address(addr) {
                return;
            }
            if was_floating {
                // Unmaximize any covering window on this workspace so Hyprland dwindle
                // immediately arranges all tiled windows side-by-side.
                self.unmaximize_workspace(active_ws).await;
                let cmd = format!(
                    r#"dispatch hl.dsp.window.float({{ action = "tile", window = "address:{addr}" }})"#
                );
                let _ = self.send_cmd(&cmd).await;
                self.focus_window(addr).await;
            } else {
                let cmd = format!(
                    r#"dispatch hl.dsp.window.float({{ action = "float", window = "address:{addr}" }})"#
                );
                let _ = self.send_cmd(&cmd).await;
            }
        } else {
            let _ = self
                .send_cmd(r#"dispatch hl.dsp.window.float({ action = "toggle" })"#)
                .await;
        }
    }

    pub async fn query_workspaces(&self) -> Vec<WorkspaceInfo> {
        self.send_cmd("j/workspaces")
            .await
            .map(|raw| parse_hyprland_workspaces_json(&raw))
            .unwrap_or_default()
    }

    pub async fn try_query_active_workspace_id(&self) -> Option<i32> {
        self.send_cmd("j/activeworkspace")
            .await
            .and_then(|raw| serde_json::from_str::<RawWorkspace>(&raw).ok())
            .map(|w| w.id)
            .filter(|&id| id > 0)
    }

    pub async fn query_active_workspace_id(&self) -> i32 {
        self.try_query_active_workspace_id().await.unwrap_or(1)
    }

    pub async fn switch_workspace(&self, id: i32) {
        let cmd = format!("dispatch hl.dsp.focus({{ workspace = {id} }})");
        let _ = self.send_cmd(&cmd).await;
    }

    pub async fn close_window(&self, address: &str) {
        let cmd = format!(r#"dispatch hl.dsp.window.close({{ window = "address:{address}" }})"#);
        let _ = self.send_cmd(&cmd).await;
    }

    pub async fn toggle_window_floating(&self, address: &str) {
        let clients = self.query_raw_clients().await;
        if let Some(target) = clients.iter().find(|c| c.address == address) {
            if target.floating {
                self.unmaximize_workspace(target.workspace.id).await;
                let cmd = format!(
                    r#"dispatch hl.dsp.window.float({{ action = "tile", window = "address:{address}" }})"#
                );
                let _ = self.send_cmd(&cmd).await;
                self.focus_window(address).await;
            } else {
                if target.fullscreen != 0 {
                    self.unmaximize_window(address).await;
                }
                let cmd = format!(
                    r#"dispatch hl.dsp.window.float({{ action = "float", window = "address:{address}" }})"#
                );
                let _ = self.send_cmd(&cmd).await;
            }
        } else {
            self.focus_window(address).await;
            let _ = self
                .send_cmd(r#"dispatch hl.dsp.window.float({ action = "toggle" })"#)
                .await;
        }
    }

    /// Sends a universal "Go Back" (`Alt + Left`) shortcut to the active window.
    pub async fn send_back_shortcut(&self) {
        let _ = self
            .send_cmd(r#"dispatch hl.dsp.send_shortcut({ mods = "ALT", key = "Left" })"#)
            .await;
    }

    /// Toggles tiling across all mapped windows on the active workspace:
    /// prefers Hyprland's native `_G.rivetToggleWorkspaceMode(false)` so the per-workspace
    /// auto-tiling state and `rivet-floating-first` window rule stay 100% in sync across
    /// System Controls, Overview, and `Super + Alt + Shift + T`.
    /// Falls back to explicit `action = "tile"` / `action = "float"` per window address.
    pub async fn toggle_workspace_tiling(&self) -> bool {
        if let Some(reply) = self
            .send_cmd(
                "eval if type(_G.rivetToggleWorkspaceMode) == 'function' then _G.rivetToggleWorkspaceMode(false) else error('missing') end",
            )
            .await
            && reply.trim() == "ok"
        {
            return self.query_workspace_floating().await;
        }

        let active_ws = self.query_active_workspace_id().await;
        let orig_focus = self.query_active_window_address().await;
        let clients: Vec<RawClient> = self
            .query_raw_clients()
            .await
            .into_iter()
            .filter(|w| w.workspace.id == active_ws)
            .collect();
        if clients.is_empty() {
            return false;
        }
        let any_floating = clients.iter().any(|w| w.floating);
        let any_fullscreen = clients.iter().any(|w| w.fullscreen != 0);

        if any_floating || any_fullscreen {
            // Switch entire workspace into clean side-by-side tiled layout
            for w in &clients {
                if w.fullscreen != 0 {
                    self.unmaximize_window(&w.address).await;
                }
            }
            for w in &clients {
                let cmd = format!(
                    r#"dispatch hl.dsp.window.float({{ action = "tile", window = "address:{}" }})"#,
                    w.address
                );
                let _ = self.send_cmd(&cmd).await;
            }
            if let Some(ref addr) = orig_focus {
                self.focus_window(addr).await;
            }
            false
        } else {
            // All windows are already tiled & unmaximized -> float all
            for w in &clients {
                let cmd = format!(
                    r#"dispatch hl.dsp.window.float({{ action = "float", window = "address:{}" }})"#,
                    w.address
                );
                let _ = self.send_cmd(&cmd).await;
            }
            if let Some(ref addr) = orig_focus {
                self.focus_window(addr).await;
            }
            true
        }
    }

    pub fn spawn_event_stream(&self, tx: mpsc::Sender<CompositorEvent>) {
        let path = self.event_socket.clone();
        tokio::spawn(async move {
            loop {
                let Ok(stream) = UnixStream::connect(&path).await else {
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    continue;
                };
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                let mut last_ws: Option<(i32, String)> = None;

                loop {
                    line.clear();
                    match reader.read_line(&mut line).await {
                        Ok(0) => break,
                        Ok(_) => {
                            if let Some(ev) = parse_hyprland_event_line(&line) {
                                if let CompositorEvent::WorkspaceChanged { id, ref name } = ev {
                                    if last_ws.as_ref() == Some(&(id, name.clone())) {
                                        continue;
                                    }
                                    last_ws = Some((id, name.clone()));
                                }
                                if tx.send(ev).await.is_err() {
                                    return;
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            }
        });
    }
}

/// Validates that a Hyprland window address is strictly `0x` followed by 1..=20 hex digits,
/// preventing Lua dispatch string injection when interpolating into `hl.dsp.*` commands.
pub fn is_valid_hypr_address(address: &str) -> bool {
    let Some(hex) = address.strip_prefix("0x") else {
        return false;
    };
    !hex.is_empty() && hex.len() <= 20 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_hyprland_window_addresses_strictly() {
        assert!(is_valid_hypr_address("0x55a1b2c3d4e5"));
        assert!(is_valid_hypr_address("0x1a2B"));
        assert!(!is_valid_hypr_address(""));
        assert!(!is_valid_hypr_address("55a1b2c3"));
        assert!(!is_valid_hypr_address("0x"));
        assert!(!is_valid_hypr_address(r#"0x1234", os.execute("id")"#));
        assert!(!is_valid_hypr_address("0x1234\n"));
    }

    #[test]
    fn parses_hyprland_workspace_focusedmon_and_window_events() {
        assert_eq!(
            parse_hyprland_event_line("workspacev2>>3,code\n"),
            Some(CompositorEvent::WorkspaceChanged {
                id: 3,
                name: "code".into(),
            })
        );
        assert_eq!(
            parse_hyprland_event_line("workspace>>2"),
            Some(CompositorEvent::WorkspaceChanged {
                id: 2,
                name: "2".into(),
            })
        );
        assert_eq!(
            parse_hyprland_event_line("focusedmon>>eDP-1,4"),
            Some(CompositorEvent::FocusedMonitorChanged {
                name: "eDP-1".into(),
                workspace_name: "4".into(),
            })
        );
        assert_eq!(
            parse_hyprland_event_line("openwindow>>abc,1,kitty,hi"),
            Some(CompositorEvent::WindowsChanged)
        );
        assert_eq!(
            parse_hyprland_event_line("activewindowv2>>55c1e4eed740"),
            Some(CompositorEvent::WindowsChanged)
        );
        assert_eq!(parse_hyprland_event_line("malformed-no-delim"), None);
    }

    #[test]
    fn parses_hyprland_clients_json_and_filters_unmapped() {
        let raw = r#"[
            {"address":"0x1","mapped":true,"class":"kitty","title":"zsh","workspace":{"id":1,"name":"1"},"focusHistoryID":0},
            {"address":"0x2","mapped":false,"class":"hidden","title":"x","workspace":{"id":1,"name":"1"},"focusHistoryID":2},
            {"address":"0x3","mapped":true,"class":"Brave-origin","title":"Tab","workspace":{"address":"special:minimized","type":"special","name":"special:minimized"},"focusHistoryID":1}
        ]"#;
        let wins = parse_hyprland_clients_json(raw);
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].class, "kitty");
        assert!(wins[1].is_minimized());
    }
}
