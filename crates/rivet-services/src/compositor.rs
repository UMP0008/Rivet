use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::mpsc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompositorEvent {
    WorkspaceChanged { id: i32, name: String },
    FocusedMonitorChanged { name: String, workspace_name: String },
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
        "focusedmon" => {
            let (mon, ws) = payload.split_once(',')?;
            Some(CompositorEvent::FocusedMonitorChanged {
                name: mon.trim().to_string(),
                workspace_name: ws.trim().to_string(),
            })
        }
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub struct HyprlandBackend {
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
        let event_socket = runtime_dir.join("hypr").join(sig).join(".socket2.sock");
        Some(Self { event_socket })
    }

    pub fn spawn_event_stream(&self, tx: mpsc::Sender<CompositorEvent>) {
        let path = self.event_socket.clone();
        tokio::spawn(async move {
            let Ok(stream) = UnixStream::connect(&path).await else {
                eprintln!(
                    "Rivet: could not connect to Hyprland event socket at {}",
                    path.display()
                );
                return;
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
                                break;
                            }
                        }
                    }
                    Err(err) => {
                        eprintln!("Rivet: Hyprland event stream read error: {err}");
                        break;
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hyprland_workspace_and_focusedmon_events() {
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
            None
        );
        assert_eq!(parse_hyprland_event_line("malformed-no-delim"), None);
    }
}
