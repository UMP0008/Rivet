use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RegionId {
    AppFinder,
    DynamicIsland,
    WallpaperSwitcher,
    Dock,
    SystemControls,
    Overview,
    DesktopWidgets,
    Welcome,
    Pet,
    AnimeSpace,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum IpcRequest {
    Ping,
    Status,
    ToggleRegion(RegionId),
    OpenRegion(RegionId),
    CloseRegion(RegionId),
    CloseAll,
    ReloadConfig,
    Notify {
        app_name: String,
        summary: String,
        body: String,
    },
    IslandWorkspace {
        id: i32,
        name: String,
    },
    IslandCharge {
        percent: u8,
        plugged: bool,
    },
    IslandMedia {
        title: String,
        artist: String,
    },
    IslandClear,
    WindowToggleTile,
    WorkspaceToggleTile,
    LockScreen,
    SetWallpaper {
        path: String,
    },
    ToggleScreenRecord {
        region: bool,
        with_audio: bool,
    },
    ToggleVoiceRecord,
    StopRecording,
    StartTimer {
        secs: u64,
        label: String,
    },
    CancelTimer,
    SudoExec {
        title: String,
        program: String,
        args: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum IpcResponse {
    Pong,
    Ok,
    Status { visible_regions: Vec<RegionId> },
    Error { message: String },
}

pub fn encode_line<T: Serialize>(value: &T) -> serde_json::Result<String> {
    let mut line = serde_json::to_string(value)?;
    line.push('\n');
    Ok(line)
}

pub fn decode_line<T: for<'de> Deserialize<'de>>(line: &str) -> serde_json::Result<T> {
    serde_json::from_str(line.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn island_ipc_requests_round_trip() {
        for req in [
            IpcRequest::Notify {
                app_name: "Mail".into(),
                summary: "New message".into(),
                body: "Hello".into(),
            },
            IpcRequest::IslandWorkspace {
                id: 3,
                name: "3".into(),
            },
            IpcRequest::IslandCharge {
                percent: 72,
                plugged: true,
            },
            IpcRequest::IslandMedia {
                title: "Softly".into(),
                artist: "Karan Aujla".into(),
            },
            IpcRequest::IslandClear,
        ] {
            let line = encode_line(&req).unwrap();
            let decoded: IpcRequest = decode_line(&line).unwrap();
            assert_eq!(decoded, req);
        }
    }

    #[test]
    fn ipc_request_and_response_round_trip_single_json_line() {
        let line = encode_line(&IpcRequest::ToggleRegion(RegionId::AppFinder)).unwrap();
        assert!(line.ends_with('\n'));
        let req: IpcRequest = decode_line(&line).unwrap();
        assert_eq!(req, IpcRequest::ToggleRegion(RegionId::AppFinder));

        let resp_line = encode_line(&IpcResponse::Status {
            visible_regions: vec![RegionId::AppFinder],
        })
        .unwrap();
        let resp: IpcResponse = decode_line(&resp_line).unwrap();
        assert_eq!(
            resp,
            IpcResponse::Status {
                visible_regions: vec![RegionId::AppFinder]
            }
        );
    }
}
