use rivet_core::ipc::{IpcRequest, IpcResponse, RegionId};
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
        _ => Err(
            "usage: rivetctl <ping|status|close-all|reload|lock|timer <dur> [label]|timer cancel|wallpaper set <path>|toggle <region>|open <region>|close <region>|notify <summary> [body]|island <charge <pct>|workspace <id> [name]|media <title> <artist>|clear>>"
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
}
