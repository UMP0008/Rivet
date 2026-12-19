use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RegionId {
    AppFinder,
    DynamicIsland,
    Dock,
    SystemControls,
    Overview,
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
