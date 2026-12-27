use rivet_core::ipc::{ActivityStatus, IpcRequest, IpcResponse, RegionId};
use rivet_services::ipc_bus::{default_socket_path, send_request};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

fn parse_region(name: &str) -> Result<RegionId, String> {
    match name {
        "app-finder" | "finder" => Ok(RegionId::AppFinder),
        "dynamic-island" | "island" => Ok(RegionId::DynamicIsland),
        "wallpaper" | "wallpapers" | "wallpaper-switcher" => Ok(RegionId::WallpaperSwitcher),
        "dock" => Ok(RegionId::Dock),
        "system-controls" | "controls" => Ok(RegionId::SystemControls),
        "overview" => Ok(RegionId::Overview),
        "widgets" | "desktop-widgets" => Ok(RegionId::DesktopWidgets),
        "welcome" | "tutorial" => Ok(RegionId::Welcome),
        "pet" => Ok(RegionId::Pet),
        "anime" | "anime-space" => Ok(RegionId::AnimeSpace),
        other => Err(format!("unknown region '{other}'")),
    }
}

fn parse_duration_secs(raw: &str) -> Result<u64, String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return Err("empty timer duration".into());
    }
    if let Ok(secs) = s.parse::<u64>() {
        return Ok(secs.max(1));
    }
    let mut total: u64 = 0;
    let mut num = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
        } else {
            let v = num
                .parse::<u64>()
                .map_err(|_| format!("invalid timer duration '{raw}' (e.g. 25m, 90s, 1h)"))?;
            num.clear();
            match c {
                'h' => total = total.saturating_add(v.saturating_mul(3600)),
                'm' => total = total.saturating_add(v.saturating_mul(60)),
                's' => total = total.saturating_add(v),
                _ => return Err(format!("invalid duration unit '{c}' in '{raw}'")),
            }
        }
    }
    if !num.is_empty() {
        let v = num
            .parse::<u64>()
            .map_err(|_| format!("invalid timer duration '{raw}'"))?;
        total = total.saturating_add(v);
    }
    if total == 0 {
        return Err(format!("timer duration must be > 0 ('{raw}')"));
    }
    Ok(total)
}

fn parse_progress_pct(raw: &str) -> Result<u8, String> {
    let val = raw
        .parse::<u8>()
        .map_err(|_| format!("invalid progress '{raw}' (expected 0..=100)"))?;
    if val > 100 {
        return Err(format!("progress '{val}' out of range (expected 0..=100)"));
    }
    Ok(val)
}

fn parse_activity_args(args: &[&str]) -> Result<IpcRequest, String> {
    match args {
        ["start", rest @ ..] => {
            let mut title: Option<String> = None;
            let mut id: Option<String> = None;
            let mut detail: Option<String> = None;
            let mut progress: Option<u8> = None;
            let mut ttl_secs: Option<u64> = None;

            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--id" => {
                        i += 1;
                        let val = rest
                            .get(i)
                            .ok_or_else(|| "missing value after --id".to_string())?;
                        id = Some((*val).to_string());
                    }
                    "--progress" => {
                        i += 1;
                        let val = rest
                            .get(i)
                            .ok_or_else(|| "missing value after --progress".to_string())?;
                        progress = Some(parse_progress_pct(val)?);
                    }
                    "--detail" => {
                        i += 1;
                        let val = rest
                            .get(i)
                            .ok_or_else(|| "missing value after --detail".to_string())?;
                        detail = Some((*val).to_string());
                    }
                    "--ttl" => {
                        i += 1;
                        let val = rest
                            .get(i)
                            .ok_or_else(|| "missing value after --ttl".to_string())?;
                        ttl_secs = Some(parse_duration_secs(val)?);
                    }
                    flag if flag.starts_with("--") => {
                        return Err(format!("unknown flag '{flag}' for 'activity start'"));
                    }
                    pos => {
                        if title.is_none() {
                            title = Some((*pos).to_string());
                        } else {
                            return Err(format!("unexpected argument '{pos}' for 'activity start'"));
                        }
                    }
                }
                i += 1;
            }

            let title = title.ok_or_else(|| {
                "usage: rivetctl activity start <title> [--id <id>] [--progress <0..100>] [--detail <text>] [--ttl <secs>]"
                    .to_string()
            })?;
            Ok(IpcRequest::ActivityStart {
                id,
                title,
                detail,
                progress,
                ttl_secs,
            })
        }
        ["update", id, rest @ ..] => {
            let mut title: Option<String> = None;
            let mut detail: Option<String> = None;
            let mut progress: Option<u8> = None;
            let mut ttl_secs: Option<u64> = None;

            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--title" => {
                        i += 1;
                        let val = rest
                            .get(i)
                            .ok_or_else(|| "missing value after --title".to_string())?;
                        title = Some((*val).to_string());
                    }
                    "--detail" => {
                        i += 1;
                        let val = rest
                            .get(i)
                            .ok_or_else(|| "missing value after --detail".to_string())?;
                        detail = Some((*val).to_string());
                    }
                    "--progress" => {
                        i += 1;
                        let val = rest
                            .get(i)
                            .ok_or_else(|| "missing value after --progress".to_string())?;
                        progress = Some(parse_progress_pct(val)?);
                    }
                    "--ttl" => {
                        i += 1;
                        let val = rest
                            .get(i)
                            .ok_or_else(|| "missing value after --ttl".to_string())?;
                        ttl_secs = Some(parse_duration_secs(val)?);
                    }
                    other => {
                        return Err(format!("unknown argument '{other}' for 'activity update'"));
                    }
                }
                i += 1;
            }

            Ok(IpcRequest::ActivityUpdate {
                id: (*id).to_string(),
                title,
                detail,
                progress,
                ttl_secs,
            })
        }
        ["end", id, rest @ ..] => {
            let mut status = ActivityStatus::Success;
            let mut detail: Option<String> = None;

            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--status" => {
                        i += 1;
                        let val = rest
                            .get(i)
                            .ok_or_else(|| "missing value after --status".to_string())?;
                        status = match *val {
                            "success" | "ok" => ActivityStatus::Success,
                            "failure" | "fail" | "error" => ActivityStatus::Failure,
                            _ => {
                                return Err(format!(
                                    "invalid --status '{val}' (expected success|failure)"
                                ));
                            }
                        };
                    }
                    "--detail" => {
                        i += 1;
                        let val = rest
                            .get(i)
                            .ok_or_else(|| "missing value after --detail".to_string())?;
                        detail = Some((*val).to_string());
                    }
                    other => {
                        return Err(format!("unknown argument '{other}' for 'activity end'"));
                    }
                }
                i += 1;
            }

            Ok(IpcRequest::ActivityEnd {
                id: (*id).to_string(),
                status,
                detail,
            })
        }
        ["ask", id, question, rest @ ..] => {
            let mut actions: Vec<String> = Vec::new();
            let mut timeout_secs: Option<u64> = None;

            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--action" => {
                        i += 1;
                        let val = rest
                            .get(i)
                            .ok_or_else(|| "missing value after --action".to_string())?;
                        actions.push((*val).to_string());
                    }
                    "--timeout" => {
                        i += 1;
                        let val = rest
                            .get(i)
                            .ok_or_else(|| "missing value after --timeout".to_string())?;
                        timeout_secs = Some(parse_duration_secs(val)?);
                    }
                    other => {
                        return Err(format!("unknown argument '{other}' for 'activity ask'"));
                    }
                }
                i += 1;
            }

            if actions.is_empty() {
                return Err(
                    "usage: rivetctl activity ask <id> <question> --action <id> [--action <id> ...] [--timeout <secs>]"
                        .into(),
                );
            }
            if actions.len() > 4 {
                return Err("activity ask supports at most 4 --action buttons".into());
            }

            Ok(IpcRequest::ActivityAsk {
                id: (*id).to_string(),
                question: (*question).to_string(),
                actions,
                timeout_secs,
            })
        }
        _ => Err(
            "usage: rivetctl activity <start <title> [--id <id>] [--progress <0..100>] [--detail <text>]|update <id> [--progress <0..100>] [--detail <text>]|end <id> [--status success|failure]|ask <id> <question> --action <id> ... [--timeout <secs>]>"
                .into(),
        ),
    }
}

pub fn parse_cli_args(args: &[&str]) -> Result<IpcRequest, String> {
    match args {
        ["ping"] => Ok(IpcRequest::Ping),
        ["status"] => Ok(IpcRequest::Status),
        ["close-all"] => Ok(IpcRequest::CloseAll),
        ["reload"] => Ok(IpcRequest::ReloadConfig),
        ["toggle", region] => Ok(IpcRequest::ToggleRegion(parse_region(region)?)),
        ["open", region] => Ok(IpcRequest::OpenRegion(parse_region(region)?)),
        ["close", region] => Ok(IpcRequest::CloseRegion(parse_region(region)?)),
        ["notify", "--app", app, summary] => Ok(IpcRequest::Notify {
            app_name: (*app).into(),
            summary: (*summary).into(),
            body: String::new(),
        }),
        ["notify", "--app", app, summary, body] => Ok(IpcRequest::Notify {
            app_name: (*app).into(),
            summary: (*summary).into(),
            body: (*body).into(),
        }),
        ["notify", summary] => Ok(IpcRequest::Notify {
            app_name: "Rivet".into(),
            summary: (*summary).into(),
            body: String::new(),
        }),
        ["notify", summary, body] => Ok(IpcRequest::Notify {
            app_name: "Rivet".into(),
            summary: (*summary).into(),
            body: (*body).into(),
        }),
        ["island", "charge", pct] => {
            let percent = pct
                .parse::<u8>()
                .map_err(|_| format!("invalid battery percent '{pct}' (expected 0..=100)"))?;
            Ok(IpcRequest::IslandCharge {
                percent: percent.min(100),
                plugged: true,
            })
        }
        ["island", "workspace", id_str] => {
            let id = id_str.parse::<i32>().unwrap_or(0);
            Ok(IpcRequest::IslandWorkspace {
                id,
                name: (*id_str).into(),
            })
        }
        ["island", "workspace", id_str, name] => {
            let id = id_str.parse::<i32>().unwrap_or(0);
            Ok(IpcRequest::IslandWorkspace {
                id,
                name: (*name).into(),
            })
        }
        ["island", "media", title, artist] => Ok(IpcRequest::IslandMedia {
            title: (*title).into(),
            artist: (*artist).into(),
        }),
        ["island", "clear"] => Ok(IpcRequest::IslandClear),
        ["window", "toggle-tile"] => Ok(IpcRequest::WindowToggleTile),
        ["workspace", "toggle-tile"] => Ok(IpcRequest::WorkspaceToggleTile),
        ["lock"] => Ok(IpcRequest::LockScreen),
        ["wallpaper", "set", path] => Ok(IpcRequest::SetWallpaper {
            path: (*path).into(),
        }),
        ["record", "screen"] => Ok(IpcRequest::ToggleScreenRecord {
            region: false,
            with_audio: true,
        }),
        ["record", "screen", "--region"] => Ok(IpcRequest::ToggleScreenRecord {
            region: true,
            with_audio: true,
        }),
        ["record", "screen", "--no-audio"] => Ok(IpcRequest::ToggleScreenRecord {
            region: false,
            with_audio: false,
        }),
        ["record", "voice"] => Ok(IpcRequest::ToggleVoiceRecord),
        ["record", "stop"] => Ok(IpcRequest::StopRecording),
        ["timer", "cancel"] | ["timer", "stop"] => Ok(IpcRequest::CancelTimer),
        ["timer", dur] => Ok(IpcRequest::StartTimer {
            secs: parse_duration_secs(dur)?,
            label: "Timer".into(),
        }),
        ["timer", dur, rest @ ..] if !rest.is_empty() => Ok(IpcRequest::StartTimer {
            secs: parse_duration_secs(dur)?,
            label: rest.join(" "),
        }),
        ["sudo", title, program, rest @ ..] => Ok(IpcRequest::SudoExec {
            title: (*title).into(),
            program: (*program).into(),
            args: rest.iter().map(|s| (*s).into()).collect(),
        }),
        ["activity", rest @ ..] => parse_activity_args(rest),
        _ => Err(
            "usage: rivetctl <ping|status|close-all|reload|lock|activity <start|update|end> ...|timer <dur> [label]|timer cancel|wallpaper set <path>|toggle <region>|open <region>|close <region>|notify <summary> [body]|island <charge <pct>|workspace <id> [name]|media <title> <artist>|clear>>"
                .into(),
        ),
    }
}

fn spawn_shell_detached() -> std::io::Result<()> {
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("rivet-shell")));
    let bin = match sibling {
        Some(path) if path.exists() => path,
        _ => std::path::PathBuf::from("rivet-shell"),
    };
    Command::new(bin)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

async fn send_with_autostart(path: &Path, req: &IpcRequest) -> Result<IpcResponse, String> {
    if let Ok(resp) = send_request(path, req).await {
        return Ok(resp);
    }

    if matches!(
        req,
        IpcRequest::ToggleRegion(_)
            | IpcRequest::OpenRegion(_)
            | IpcRequest::SetWallpaper { .. }
            | IpcRequest::Notify { .. }
            | IpcRequest::IslandWorkspace { .. }
            | IpcRequest::IslandCharge { .. }
            | IpcRequest::IslandMedia { .. }
            | IpcRequest::StartTimer { .. }
            | IpcRequest::SudoExec { .. }
            | IpcRequest::ActivityStart { .. }
            | IpcRequest::ActivityAsk { .. }
    ) {
        spawn_shell_detached().map_err(|err| format!("failed to launch rivet-shell: {err}"))?;
        for _ in 0..16 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if let Ok(IpcResponse::Pong) = send_request(path, &IpcRequest::Ping).await {
                return send_request(path, req)
                    .await
                    .map_err(|err| format!("IPC request failed after autostart: {err}"));
            }
        }
    }

    Err(format!(
        "rivet-shell is not responding at {}",
        path.display()
    ))
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let refs: Vec<&str> = raw.iter().map(String::as_str).collect();
    let req = match parse_cli_args(&refs) {
        Ok(req) => req,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::from(2);
        }
    };

    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("rivetctl: runtime error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let sock = default_socket_path();
    match rt.block_on(send_with_autostart(&sock, &req)) {
        Ok(IpcResponse::Pong) => {
            println!("pong");
            ExitCode::SUCCESS
        }
        Ok(IpcResponse::Ok) => ExitCode::SUCCESS,
        Ok(IpcResponse::Status { visible_regions }) => {
            println!("{visible_regions:?}");
            ExitCode::SUCCESS
        }
        Ok(IpcResponse::ActivityAction { action }) => {
            println!("{action}");
            ExitCode::SUCCESS
        }
        Ok(IpcResponse::Error { message }) => {
            eprintln!("rivetctl: {message}");
            ExitCode::FAILURE
        }
        Err(msg) => {
            eprintln!("rivetctl: {msg}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_island_and_notify_subcommands() {
        assert_eq!(
            parse_cli_args(&["notify", "Build", "Passed"]).unwrap(),
            IpcRequest::Notify {
                app_name: "Rivet".into(),
                summary: "Build".into(),
                body: "Passed".into(),
            }
        );
        assert_eq!(
            parse_cli_args(&["island", "charge", "72"]).unwrap(),
            IpcRequest::IslandCharge {
                percent: 72,
                plugged: true,
            }
        );
        assert_eq!(
            parse_cli_args(&["island", "workspace", "3"]).unwrap(),
            IpcRequest::IslandWorkspace {
                id: 3,
                name: "3".into(),
            }
        );
        assert_eq!(
            parse_cli_args(&["island", "media", "Softly", "Karan Aujla"]).unwrap(),
            IpcRequest::IslandMedia {
                title: "Softly".into(),
                artist: "Karan Aujla".into(),
            }
        );
        assert_eq!(
            parse_cli_args(&["island", "clear"]).unwrap(),
            IpcRequest::IslandClear
        );
        assert_eq!(
            parse_cli_args(&["window", "toggle-tile"]).unwrap(),
            IpcRequest::WindowToggleTile
        );
        assert_eq!(
            parse_cli_args(&["workspace", "toggle-tile"]).unwrap(),
            IpcRequest::WorkspaceToggleTile
        );
    }

    #[test]
    fn parses_rivetctl_subcommands() {
        assert_eq!(
            parse_cli_args(&["toggle", "app-finder"]).unwrap(),
            IpcRequest::ToggleRegion(RegionId::AppFinder)
        );
        assert_eq!(parse_cli_args(&["ping"]).unwrap(), IpcRequest::Ping);
        assert_eq!(
            parse_cli_args(&["close-all"]).unwrap(),
            IpcRequest::CloseAll
        );
        assert_eq!(
            parse_cli_args(&["reload"]).unwrap(),
            IpcRequest::ReloadConfig
        );
        assert!(parse_cli_args(&["toggle", "unknown"]).is_err());
    }

    #[test]
    fn parses_activity_start_update_and_end() {
        assert_eq!(
            parse_cli_args(&[
                "activity",
                "start",
                "Building",
                "--id",
                "build",
                "--progress",
                "0"
            ])
            .unwrap(),
            IpcRequest::ActivityStart {
                id: Some("build".into()),
                title: "Building".into(),
                detail: None,
                progress: Some(0),
                ttl_secs: None,
            }
        );
        assert_eq!(
            parse_cli_args(&[
                "activity",
                "update",
                "build",
                "--progress",
                "40",
                "--detail",
                "Compiling",
            ])
            .unwrap(),
            IpcRequest::ActivityUpdate {
                id: "build".into(),
                title: None,
                detail: Some("Compiling".into()),
                progress: Some(40),
                ttl_secs: None,
            }
        );
        assert_eq!(
            parse_cli_args(&["activity", "end", "build", "--status", "failure"]).unwrap(),
            IpcRequest::ActivityEnd {
                id: "build".into(),
                status: ActivityStatus::Failure,
                detail: None,
            }
        );
        assert!(parse_cli_args(&["activity", "start", "X", "--progress", "105"]).is_err());
        assert!(parse_cli_args(&["activity", "end", "build", "--status", "maybe"]).is_err());
        assert_eq!(
            parse_cli_args(&[
                "activity",
                "ask",
                "build",
                "Allow this command?",
                "--action",
                "allow",
                "--action",
                "deny",
                "--timeout",
                "30s",
            ])
            .unwrap(),
            IpcRequest::ActivityAsk {
                id: "build".into(),
                question: "Allow this command?".into(),
                actions: vec!["allow".into(), "deny".into()],
                timeout_secs: Some(30),
            }
        );
        assert!(parse_cli_args(&["activity", "ask", "build", "No actions?"]).is_err());
    }
}
