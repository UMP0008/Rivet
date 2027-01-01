mod anime_space;
mod desktop_menu;
mod welcome;

use gtk::Application;
use gtk::glib;
use gtk::prelude::*;
use rivet_app_finder::AppFinderSurface;
use rivet_core::config::RivetConfig;
use rivet_core::fluid::AnchorOrigin;
use rivet_core::ipc::{ActivityStatus, IpcRequest, IpcResponse, RegionId};
use rivet_core::state::ThemeState;
use rivet_desktop_widgets::DesktopWidgetsSurface;
use rivet_dock::{DockAction, DockSurface};
use rivet_dynamic_island::DynamicIslandSurface;
use rivet_lock_screen::LockScreenSurface;
use rivet_overview::{OverviewAction, OverviewSurface, capture_workspace_thumbnails};
use rivet_pet::PetOverlay;
use rivet_services::audio_viz::spawn_audio_visualizer;
use rivet_services::compositor::{CompositorEvent, HyprlandBackend};
use rivet_services::connectivity::{ConnectivityEvent, spawn_connectivity_watcher};
use rivet_services::ipc_bus::{BindOutcome, IpcServer, default_socket_path};
use rivet_services::lyrics::fetch_synced_lyrics;
use rivet_services::media::{MediaCommand, MediaPlaybackStatus, spawn_mpris_watcher};
use rivet_services::notifications::{
    NotificationEvent, NotificationReply, NotificationServerStatus, spawn_notification_server,
};
use rivet_services::osd::{OsdEvent, OsdKind, spawn_osd_watchers};
use rivet_services::power::{PowerEvent, read_sysfs_battery, spawn_upower_watcher};
use rivet_services::recorder::{
    RecordingCommand, RecordingEvent, RecordingKind, format_duration, spawn_recorder_worker,
};
use rivet_services::system_controls::{
    PowerAction, SystemControlCommand, spawn_system_controls_worker,
};
use rivet_services::touch::{TouchGesture, TouchPhase, TouchSignal, spawn_touch_monitor};
use rivet_services::weather::spawn_weather_monitor;
use rivet_system_controls::SystemControlsSurface;
use rivet_ui::edge_trigger::spawn_edge_triggers_all_monitors;
use rivet_ui::fluid_surface::{BackdropCatcher, OpenTriggerSource};
use rivet_ui::osk::OnScreenKeyboard;
use rivet_ui::tokens::{install_accent_css, install_base_css};
use rivet_ui::touch_ripple::TouchRippleOverlay;
use rivet_wallpaper_switcher::WallpaperSwitcherSurface;
use std::cell::RefCell;
use std::rc::Rc;

const APP_ID: &str = "dev.rivet.Shell";

struct ShellState {
    app: Application,
    config: Rc<RefCell<RivetConfig>>,
    app_finder: AppFinderSurface,
    dynamic_island: DynamicIslandSurface,
    dock: DockSurface,
    overview: OverviewSurface,
    system_controls: SystemControlsSurface,
    wallpaper_switcher: WallpaperSwitcherSurface,
    lock_screen: LockScreenSurface,
    desktop_widgets: DesktopWidgetsSurface,
    desktop_menu: desktop_menu::DesktopMenuSurface,
    welcome: welcome::WelcomeSurface,
    pet: PetOverlay,
    anime_space: anime_space::AnimeSpaceSurface,
    touch_ripple: TouchRippleOverlay,
    osk: OnScreenKeyboard,
    overview_cmd_tx: tokio::sync::mpsc::Sender<OverviewAction>,
    recorder_cmd_tx: tokio::sync::mpsc::Sender<RecordingCommand>,
}

thread_local! {
    static SHELL: RefCell<Option<ShellState>> = const { RefCell::new(None) };
}

fn with_island(f: impl FnOnce(&DynamicIslandSurface)) {
    SHELL.with(|cell| {
        if let Some(shell) = cell.borrow().as_ref() {
            f(&shell.dynamic_island);
        }
    });
}

fn with_dock(f: impl FnOnce(&DockSurface)) {
    SHELL.with(|cell| {
        if let Some(shell) = cell.borrow().as_ref() {
            f(&shell.dock);
        }
    });
}

fn with_lock(f: impl FnOnce(&LockScreenSurface)) {
    SHELL.with(|cell| {
        if let Some(shell) = cell.borrow().as_ref() {
            f(&shell.lock_screen);
        }
    });
}

fn with_widgets(f: impl FnOnce(&DesktopWidgetsSurface)) {
    SHELL.with(|cell| {
        if let Some(shell) = cell.borrow().as_ref() {
            f(&shell.desktop_widgets);
        }
    });
}

fn with_controls(f: impl FnOnce(&SystemControlsSurface)) {
    SHELL.with(|cell| {
        if let Some(shell) = cell.borrow().as_ref() {
            f(&shell.system_controls);
        }
    });
}

fn with_overview(f: impl FnOnce(&OverviewSurface)) {
    SHELL.with(|cell| {
        if let Some(shell) = cell.borrow().as_ref() {
            f(&shell.overview);
        }
    });
}

fn with_pet(f: impl FnOnce(&PetOverlay)) {
    SHELL.with(|cell| {
        if let Some(shell) = cell.borrow().as_ref() {
            f(&shell.pet);
        }
    });
}

fn handle_request_on_gtk_thread(req: IpcRequest) -> IpcResponse {
    SHELL.with(|cell| {
        let borrow = cell.borrow();
        let Some(shell) = borrow.as_ref() else {
            return IpcResponse::Error {
                message: "shell not initialized".into(),
            };
        };

        // While the session lock screen is active, reject all interactive/privileged IPC
        // requests so no surface or sudo prompt can open over or bypass the lock screen.
        if shell.lock_screen.is_locked() {
            let allowed_while_locked = matches!(
                req,
                IpcRequest::Ping
                    | IpcRequest::Status
                    | IpcRequest::LockScreen
                    | IpcRequest::CloseAll
                    | IpcRequest::ReloadConfig
                    | IpcRequest::IslandCharge { .. }
                    | IpcRequest::IslandMedia { .. }
                    | IpcRequest::IslandClear
            );
            if !allowed_while_locked {
                return IpcResponse::Error {
                    message: "shell is locked".into(),
                };
            }
        }

        match req {
            IpcRequest::Ping => IpcResponse::Pong,
            IpcRequest::Status => {
                let mut visible_regions = Vec::new();
                if shell.app_finder.is_open() {
                    visible_regions.push(RegionId::AppFinder);
                }
                if shell.dynamic_island.is_active() {
                    visible_regions.push(RegionId::DynamicIsland);
                }
                if shell.dock.is_open() {
                    visible_regions.push(RegionId::Dock);
                }
                if shell.overview.is_open() {
                    visible_regions.push(RegionId::Overview);
                }
                if shell.system_controls.is_open() {
                    visible_regions.push(RegionId::SystemControls);
                }
                if shell.wallpaper_switcher.is_open() {
                    visible_regions.push(RegionId::WallpaperSwitcher);
                }
                if shell.welcome.is_open() {
                    visible_regions.push(RegionId::Welcome);
                }
                if shell.pet.is_open() {
                    visible_regions.push(RegionId::Pet);
                }
                if shell.anime_space.is_open() {
                    visible_regions.push(RegionId::AnimeSpace);
                }
                IpcResponse::Status { visible_regions }
            }
            IpcRequest::ToggleRegion(RegionId::AppFinder) => {
                shell.app_finder.toggle(None);
                IpcResponse::Ok
            }
            IpcRequest::OpenRegion(RegionId::AppFinder) => {
                shell.app_finder.open(OpenTriggerSource::Shortcut, None);
                IpcResponse::Ok
            }
            IpcRequest::CloseRegion(RegionId::AppFinder) => {
                shell.app_finder.close();
                IpcResponse::Ok
            }
            IpcRequest::ToggleRegion(RegionId::Dock) => {
                shell.dock.toggle();
                IpcResponse::Ok
            }
            IpcRequest::OpenRegion(RegionId::Dock) => {
                shell.dock.open();
                IpcResponse::Ok
            }
            IpcRequest::CloseRegion(RegionId::Dock) => {
                shell.dock.close();
                IpcResponse::Ok
            }
            IpcRequest::ToggleRegion(RegionId::SystemControls) => {
                shell.system_controls.toggle(None);
                IpcResponse::Ok
            }
            IpcRequest::OpenRegion(RegionId::SystemControls) => {
                shell
                    .system_controls
                    .open(OpenTriggerSource::Shortcut, None);
                IpcResponse::Ok
            }
            IpcRequest::CloseRegion(RegionId::SystemControls) => {
                shell.system_controls.close();
                IpcResponse::Ok
            }
            IpcRequest::ToggleRegion(RegionId::Overview) => {
                if shell.overview.is_open() {
                    shell.overview.close();
                } else {
                    shell.dock.close();
                    shell.system_controls.close();
                    shell.wallpaper_switcher.close();
                    shell.overview.open();
                }
                IpcResponse::Ok
            }
            IpcRequest::OpenRegion(RegionId::Overview) => {
                shell.dock.close();
                shell.system_controls.close();
                shell.wallpaper_switcher.close();
                shell.overview.open();
                IpcResponse::Ok
            }
            IpcRequest::CloseRegion(RegionId::Overview) => {
                shell.overview.close();
                IpcResponse::Ok
            }
            IpcRequest::WindowToggleTile => {
                let _ = shell
                    .overview_cmd_tx
                    .try_send(OverviewAction::ToggleWindowFloating(String::new()));
                IpcResponse::Ok
            }
            IpcRequest::WorkspaceToggleTile => {
                let _ = shell
                    .overview_cmd_tx
                    .try_send(OverviewAction::ToggleWorkspaceTiling);
                IpcResponse::Ok
            }
            IpcRequest::ToggleRegion(RegionId::WallpaperSwitcher) => {
                shell.wallpaper_switcher.toggle(None);
                IpcResponse::Ok
            }
            IpcRequest::OpenRegion(RegionId::WallpaperSwitcher) => {
                shell.wallpaper_switcher.open(None);
                IpcResponse::Ok
            }
            IpcRequest::CloseRegion(RegionId::WallpaperSwitcher) => {
                shell.wallpaper_switcher.close();
                IpcResponse::Ok
            }
            IpcRequest::CloseRegion(RegionId::DynamicIsland) => {
                shell.dynamic_island.clear();
                IpcResponse::Ok
            }
            IpcRequest::ToggleRegion(RegionId::DesktopWidgets) => {
                shell.desktop_widgets.toggle_enabled();
                IpcResponse::Ok
            }
            IpcRequest::OpenRegion(RegionId::DesktopWidgets) => {
                shell.desktop_widgets.toggle_edit_mode();
                IpcResponse::Ok
            }
            IpcRequest::CloseRegion(RegionId::DesktopWidgets) => {
                shell.desktop_widgets.toggle_enabled();
                IpcResponse::Ok
            }
            IpcRequest::ToggleRegion(RegionId::Welcome) => {
                shell.welcome.toggle();
                IpcResponse::Ok
            }
            IpcRequest::OpenRegion(RegionId::Welcome) => {
                shell.welcome.open();
                IpcResponse::Ok
            }
            IpcRequest::CloseRegion(RegionId::Welcome) => {
                shell.welcome.close();
                IpcResponse::Ok
            }
            IpcRequest::ToggleRegion(RegionId::Pet) => {
                shell.pet.toggle();
                IpcResponse::Ok
            }
            IpcRequest::OpenRegion(RegionId::Pet) => {
                shell.pet.show();
                IpcResponse::Ok
            }
            IpcRequest::CloseRegion(RegionId::Pet) => {
                shell.pet.hide();
                IpcResponse::Ok
            }
            IpcRequest::ToggleRegion(RegionId::AnimeSpace) => {
                shell.anime_space.toggle();
                IpcResponse::Ok
            }
            IpcRequest::OpenRegion(RegionId::AnimeSpace) => {
                shell.anime_space.open();
                IpcResponse::Ok
            }
            IpcRequest::CloseRegion(RegionId::AnimeSpace) => {
                shell.anime_space.close();
                IpcResponse::Ok
            }
            IpcRequest::CloseAll => {
                shell.app_finder.close();
                shell.dock.close();
                shell.overview.close();
                shell.system_controls.close();
                shell.wallpaper_switcher.close();
                shell.welcome.close();
                shell.anime_space.close();
                shell.desktop_menu.close();
                shell.dynamic_island.clear();
                IpcResponse::Ok
            }
            IpcRequest::ReloadConfig => {
                let fresh = RivetConfig::load();
                install_base_css(fresh.high_contrast);
                shell.app_finder.reload_config(&fresh);
                shell.dynamic_island.reload_config(&fresh);
                shell.dock.reload_config(&fresh);
                shell.overview.reload_config(&fresh);
                shell.system_controls.reload_config(&fresh);
                shell.wallpaper_switcher.reload_config(&fresh);
                shell.lock_screen.reload_config(&fresh);
                shell.desktop_widgets.reload_layout();
                shell.desktop_menu.reload_config(&fresh);
                let top_res = if fresh.notch.auto_hide { 0 } else { 48 };
                let bot_res = if fresh.dock.auto_hide { 0 } else { 74 };
                if top_res > 0 || bot_res > 0 {
                    clamp_floating_windows_to_workarea(top_res, bot_res);
                }
                rivet_services::theme_sync::sync_system_themes_with_motion_async(
                    fresh.theme.clone(),
                    ThemeState::load().accent_rgb,
                    fresh.animation_mode,
                );
                *shell.config.borrow_mut() = fresh;
                IpcResponse::Ok
            }
            IpcRequest::Notify {
                app_name,
                summary,
                body,
            } => {
                shell
                    .dynamic_island
                    .on_notification(app_name.clone(), app_name, summary, body);
                IpcResponse::Ok
            }
            IpcRequest::IslandWorkspace { id, name } => {
                shell.dynamic_island.on_workspace_switch(id, name);
                IpcResponse::Ok
            }
            IpcRequest::IslandCharge { percent, plugged } => {
                shell.dynamic_island.preview_charging(percent, plugged);
                IpcResponse::Ok
            }
            IpcRequest::IslandMedia { title, artist } => {
                shell.dynamic_island.on_media(title, artist);
                IpcResponse::Ok
            }
            IpcRequest::IslandClear => {
                shell.dynamic_island.clear();
                IpcResponse::Ok
            }
            IpcRequest::StartTimer { secs, label } => {
                shell.dynamic_island.on_start_timer(secs, label);
                IpcResponse::Ok
            }
            IpcRequest::CancelTimer => {
                shell.dynamic_island.on_cancel_timer();
                IpcResponse::Ok
            }
            IpcRequest::ActivityStart {
                id,
                title,
                detail,
                progress,
                ttl_secs,
            } => match shell
                .dynamic_island
                .on_activity_start(id, title, detail, progress, ttl_secs)
            {
                Ok(_) => IpcResponse::Ok,
                Err(message) => IpcResponse::Error { message },
            },
            IpcRequest::ActivityUpdate {
                id,
                title,
                detail,
                progress,
                ttl_secs,
            } => match shell
                .dynamic_island
                .on_activity_update(&id, title, detail, progress, ttl_secs)
            {
                Ok(()) => IpcResponse::Ok,
                Err(message) => IpcResponse::Error { message },
            },
            IpcRequest::ActivityEnd { id, status, detail } => {
                let model_status = match status {
                    ActivityStatus::Success => {
                        rivet_dynamic_island::model::LiveActivityStatus::Success
                    }
                    ActivityStatus::Failure => {
                        rivet_dynamic_island::model::LiveActivityStatus::Failure
                    }
                };
                match shell
                    .dynamic_island
                    .on_activity_end(&id, model_status, detail)
                {
                    Ok(()) => IpcResponse::Ok,
                    Err(message) => IpcResponse::Error { message },
                }
            }
            IpcRequest::ActivityAsk { .. } => IpcResponse::Error {
                message: "activity ask must be handled asynchronously".into(),
            },
            IpcRequest::SudoExec {
                title,
                program,
                args,
            } => {
                if program.trim().is_empty()
                    || program.chars().any(|c| c.is_control())
                    || args.iter().any(|a| a.chars().any(|c| c.is_control()))
                {
                    return IpcResponse::Error {
                        message: "invalid sudo program or arguments".into(),
                    };
                }
                let sanitize =
                    |s: &str| -> String { s.chars().filter(|c| !c.is_control()).collect() };
                let safe_title = sanitize(&title);
                let cmd_preview = if args.is_empty() {
                    format!("sudo {program}")
                } else {
                    format!("sudo {program} {}", args.join(" "))
                };
                let title_done = safe_title.clone();
                let prog_exec = program.clone();
                let args_exec = args.clone();
                shell.dynamic_island.open_sudo_prompt(
                    safe_title,
                    cmd_preview,
                    move |mut password| {
                        let title_c = title_done.clone();
                        let prog_c = prog_exec.clone();
                        let args_c = args_exec.clone();
                        std::thread::spawn(move || {
                            use std::io::Write;
                            use std::process::{Command, Stdio};

                            // `-k` invalidates any cached sudo timestamp so every elevated
                            // action requires fresh password authentication.
                            let spawn_res = Command::new("sudo")
                                .arg("-k")
                                .arg("-S")
                                .arg("-p")
                                .arg("")
                                .arg("--")
                                .arg(&prog_c)
                                .args(&args_c)
                                .stdin(Stdio::piped())
                                .stdout(Stdio::piped())
                                .stderr(Stdio::piped())
                                .spawn();
                            let Ok(mut child) = spawn_res else {
                                rivet_services::auth::zeroize_string(&mut password);
                                glib::MainContext::default().invoke(move || {
                                    with_island(|island| {
                                        island.set_sudo_error("Failed to launch sudo".into());
                                    });
                                });
                                return;
                            };
                            if let Some(mut stdin) = child.stdin.take() {
                                let _ = stdin.write_all(password.as_bytes());
                                let _ = stdin.write_all(b"\n");
                                let _ = stdin.flush();
                            }
                            rivet_services::auth::zeroize_string(&mut password);
                            drop(password);

                            let out = child.wait_with_output();
                            match out {
                                Ok(o) if o.status.success() => {
                                    glib::MainContext::default().invoke(move || {
                                        with_island(|island| {
                                            island.close_sudo_prompt();
                                            island.on_notification(
                                                "Rivet".into(),
                                                "system-software-install".into(),
                                                title_c,
                                                "Completed successfully".into(),
                                            );
                                        });
                                    });
                                }
                                Ok(o) => {
                                    let stderr =
                                        String::from_utf8_lossy(&o.stderr).trim().to_string();
                                    let low = stderr.to_ascii_lowercase();
                                    let wrong_pw = low.contains("incorrect password")
                                        || low.contains("sorry, try again")
                                        || low.contains("authentication failure")
                                        || low.contains("no password was provided");
                                    if wrong_pw {
                                        glib::MainContext::default().invoke(move || {
                                            with_island(|island| {
                                                island.set_sudo_error(
                                                    "Incorrect password · try again".into(),
                                                );
                                            });
                                        });
                                    } else {
                                        let short = stderr
                                            .lines()
                                            .last()
                                            .unwrap_or("Command failed")
                                            .to_string();
                                        glib::MainContext::default().invoke(move || {
                                            with_island(|island| {
                                                island.close_sudo_prompt();
                                                island.on_notification(
                                                    "Rivet".into(),
                                                    "dialog-error".into(),
                                                    format!("{title_c} failed"),
                                                    short,
                                                );
                                            });
                                        });
                                    }
                                }
                                Err(e) => {
                                    let msg = format!("sudo error: {e}");
                                    glib::MainContext::default().invoke(move || {
                                        with_island(|island| {
                                            island.set_sudo_error(msg);
                                        });
                                    });
                                }
                            }
                        });
                    },
                );
                IpcResponse::Ok
            }
            IpcRequest::LockScreen => {
                shell.app_finder.close();
                shell.dock.close();
                shell.overview.close();
                shell.system_controls.close();
                shell.wallpaper_switcher.close();
                shell.dynamic_island.clear();
                shell.lock_screen.lock();
                IpcResponse::Ok
            }
            IpcRequest::ToggleScreenRecord { region, with_audio } => {
                let _ = shell
                    .recorder_cmd_tx
                    .try_send(RecordingCommand::ToggleScreen { region, with_audio });
                IpcResponse::Ok
            }
            IpcRequest::ToggleVoiceRecord => {
                let _ = shell
                    .recorder_cmd_tx
                    .try_send(RecordingCommand::ToggleVoice);
                IpcResponse::Ok
            }
            IpcRequest::StopRecording => {
                let _ = shell.recorder_cmd_tx.try_send(RecordingCommand::Stop);
                IpcResponse::Ok
            }
            IpcRequest::SetWallpaper { path } => {
                let p = std::path::Path::new(&path);
                if !p.is_file() {
                    return IpcResponse::Error {
                        message: format!("wallpaper file not found: {path}"),
                    };
                }
                rivet_services::wallpaper::apply_wallpaper(p);

                let accent_rgb = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(p, 96, 96, true)
                    .ok()
                    .and_then(|pb| {
                        let ch = pb.n_channels() as usize;
                        let pixels = unsafe { pb.pixels() };
                        rivet_services::wallpaper::extract_palette_from_rgb(pixels, ch, 1)
                            .into_iter()
                            .next()
                    });

                if let Some(rgb) = accent_rgb {
                    install_accent_css(Some(rgb));
                    shell.dynamic_island.set_accent_rgb(rgb);
                    shell.overview.set_accent_rgb(rgb);
                    shell.system_controls.set_accent_rgb(rgb);
                    shell.lock_screen.set_accent_rgb(rgb);
                    shell.desktop_widgets.set_accent_rgb(rgb);
                    shell.desktop_menu.set_accent_rgb(rgb);
                    shell.pet.set_accent(rgb);
                    shell.touch_ripple.set_accent_rgb(rgb);
                    let shell_cfg = shell.config.borrow();
                    rivet_services::theme_sync::sync_system_themes_with_motion_async(
                        shell_cfg.theme.clone(),
                        Some(rgb),
                        shell_cfg.animation_mode,
                    );
                }
                shell
                    .lock_screen
                    .set_wallpaper(Some(std::path::PathBuf::from(&path)));
                shell
                    .desktop_menu
                    .set_wallpaper(Some(std::path::PathBuf::from(&path)));
                shell
                    .dock
                    .set_wallpaper(Some(std::path::PathBuf::from(&path)));
                shell
                    .overview
                    .set_wallpaper(Some(std::path::PathBuf::from(&path)));

                let mut saved = ThemeState::load();
                saved.active_wallpaper = Some(path.clone());
                if let Some(rgb) = accent_rgb {
                    saved.accent_rgb = Some(rgb);
                }
                let _ = saved.save();

                let label = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Custom Wallpaper")
                    .to_string();
                shell.dynamic_island.on_notification(
                    "Rivet".into(),
                    "rivet".into(),
                    "Wallpaper Updated".into(),
                    label,
                );
                IpcResponse::Ok
            }
            IpcRequest::ToggleRegion(other) | IpcRequest::OpenRegion(other) => IpcResponse::Error {
                message: format!("region {other:?} is not toggleable via IPC"),
            },
        }
    })
}

fn start_background_services(
    replace_notifications: bool,
    media_cmd_rx: tokio::sync::mpsc::Receiver<MediaCommand>,
    mut dock_action_rx: tokio::sync::mpsc::Receiver<DockAction>,
    ctrl_cmd_rx: tokio::sync::mpsc::Receiver<SystemControlCommand>,
    mut overview_cmd_rx: tokio::sync::mpsc::Receiver<OverviewAction>,
    recorder_cmd_rx: tokio::sync::mpsc::Receiver<RecordingCommand>,
) {
    let socket_path = default_socket_path();
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(err) => {
                eprintln!("Rivet: failed to start background runtime: {err}");
                return;
            }
        };

        rt.block_on(async move {
            let server = match IpcServer::bind_or_detect_running(&socket_path).await {
                Ok(BindOutcome::AlreadyRunning) => {
                    glib::MainContext::default().invoke(|| {
                        SHELL.with(|cell| {
                            if let Some(shell) = cell.borrow().as_ref() {
                                shell.app.quit();
                            }
                        });
                    });
                    return;
                }
                Ok(BindOutcome::Bound(server)) => server,
                Err(err) => {
                    eprintln!("Rivet: could not bind {}: {err}", socket_path.display());
                    return;
                }
            };

            // 1. Hyprland compositor event stream (.socket2.sock) -> Workspace switching, Dock & Overview.
            let hypr_backend = HyprlandBackend::from_env();

            // Screen & Voice Recorder worker -> Dynamic Island live timer/waveform + System Controls state.
            let (rec_ev_tx, mut rec_ev_rx) = tokio::sync::mpsc::channel(32);
            spawn_recorder_worker(recorder_cmd_rx, rec_ev_tx);
            tokio::spawn(async move {
                while let Some(ev) = rec_ev_rx.recv().await {
                    glib::MainContext::default().invoke(move || match ev {
                        RecordingEvent::Started {
                            kind,
                            audio_enabled,
                            ..
                        } => {
                            let is_screen =
                                matches!(kind, RecordingKind::Screen | RecordingKind::ScreenRegion);
                            let is_voice = kind == RecordingKind::Voice;
                            with_island(|island| island.on_recording_started(kind, audio_enabled));
                            with_controls(|c| c.set_recording_state(is_screen, is_voice));
                        }
                        RecordingEvent::Tick {
                            kind,
                            elapsed_secs,
                            level,
                        } => {
                            with_island(|island| {
                                island.on_recording_tick(kind, elapsed_secs, level);
                            });
                        }
                        RecordingEvent::Stopped {
                            kind,
                            path,
                            duration_secs,
                        } => {
                            let name = path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("recording");
                            let dur = format_duration(duration_secs);
                            let title = match kind {
                                RecordingKind::Voice => "Voice Memo Saved",
                                _ => "Screen Recording Saved",
                            };
                            let path_str = path.to_string_lossy().into_owned();
                            with_island(|island| {
                                island.on_recording_stopped();
                                island.on_notification_with_path(
                                    "Rivet Recorder".into(),
                                    "Rivet Recorder".into(),
                                    title.into(),
                                    format!("{name} ({dur}) · Click to open"),
                                    Some(path_str),
                                );
                            });
                            with_controls(|c| c.set_recording_state(false, false));
                        }
                        RecordingEvent::Error(msg) => {
                            with_island(|island| {
                                island.on_recording_stopped();
                                island.on_notification(
                                    "Rivet Recorder".into(),
                                    "Rivet Recorder".into(),
                                    "Recording Error".into(),
                                    msg,
                                );
                            });
                            with_controls(|c| c.set_recording_state(false, false));
                        }
                    });
                }
            });

            // Touchscreen evdev monitor -> live touch-point ripple overlay + multi-finger/edge gestures.
            let mut touch_rx = spawn_touch_monitor();
            let hypr_touch = hypr_backend.clone();
            tokio::spawn(async move {
                while let Some(signal) = touch_rx.recv().await {
                    match signal {
                        TouchSignal::Point(pt) => {
                            glib::MainContext::default().invoke(move || {
                                SHELL.with(|cell| {
                                    if let Some(shell) = cell.borrow().as_ref() {
                                        match pt.phase {
                                            TouchPhase::Down => {
                                                shell
                                                    .touch_ripple
                                                    .on_touch_down(pt.slot, pt.x_norm, pt.y_norm);
                                                if pt.y_norm < 0.72 {
                                                    shell.osk.show_if_tablet_mode();
                                                }
                                            }
                                            TouchPhase::Move => shell
                                                .touch_ripple
                                                .on_touch_move(pt.slot, pt.x_norm, pt.y_norm),
                                            TouchPhase::Up => shell
                                                .touch_ripple
                                                .on_touch_up(pt.slot, pt.x_norm, pt.y_norm),
                                        }
                                    }
                                });
                            });
                        }
                        TouchSignal::Gesture(gesture) => match gesture {
                            TouchGesture::TwoFingerRight => {
                                if let Some(ref h) = hypr_touch {
                                    h.send_back_shortcut().await;
                                }
                            }
                            TouchGesture::ThreeFingerLeft => {
                                if let Some(ref h) = hypr_touch {
                                    h.switch_workspace_relative(1).await;
                                }
                            }
                            TouchGesture::ThreeFingerRight => {
                                if let Some(ref h) = hypr_touch {
                                    h.switch_workspace_relative(-1).await;
                                }
                            }
                            TouchGesture::ThreeFingerDown => {
                                glib::MainContext::default().invoke(move || {
                                    SHELL.with(|cell| {
                                        if let Some(shell) = cell.borrow().as_ref()
                                            && shell.overview.is_open()
                                        {
                                            shell.overview.close();
                                        }
                                    });
                                });
                            }
                            other => {
                                glib::MainContext::default().invoke(move || {
                                    SHELL.with(|cell| {
                                        if let Some(shell) = cell.borrow().as_ref() {
                                            match other {
                                                TouchGesture::ThreeFingerUp
                                                    if !shell.overview.is_open() =>
                                                {
                                                    shell.overview.open();
                                                }
                                                TouchGesture::FourFingerUp => {
                                                    shell.app_finder.toggle(None);
                                                }
                                                TouchGesture::FourFingerDown => {
                                                    shell.system_controls.toggle(None);
                                                }
                                                TouchGesture::TopEdgeDown => {
                                                    shell.dynamic_island.on_peek_open();
                                                }
                                                TouchGesture::BottomEdgeUp
                                                    if !shell.dock.is_open() =>
                                                {
                                                    shell.dock.open();
                                                }
                                                _ => {}
                                            }
                                        }
                                    });
                                });
                            }
                        },
                    }
                }
            });

            let (viz_active_tx, viz_active_rx) = tokio::sync::watch::channel(false);
            let viz_playing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let viz_fullscreen = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let sync_viz_active = std::sync::Arc::new({
                let tx = viz_active_tx.clone();
                let playing = viz_playing.clone();
                let fs = viz_fullscreen.clone();
                move || {
                    let should_run = playing.load(std::sync::atomic::Ordering::Relaxed)
                        && !fs.load(std::sync::atomic::Ordering::Relaxed);
                    let _ = tx.send_if_modified(|v| {
                        if *v != should_run {
                            *v = should_run;
                            true
                        } else {
                            false
                        }
                    });
                }
            });

            if let Some(hypr) = hypr_backend.clone() {
                let thumb_gen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
                let schedule_thumb_capture = {
                    let thumb_gen = thumb_gen.clone();
                    let hypr_cap = hypr.clone();
                    move |delay_ms: u64| {
                        let token = thumb_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                        let gen_ref = thumb_gen.clone();
                        let h = hypr_cap.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                            if gen_ref.load(std::sync::atomic::Ordering::SeqCst) != token {
                                return;
                            }
                            let (ov_open_tx, ov_open_rx) = tokio::sync::oneshot::channel::<bool>();
                            glib::MainContext::default().invoke(move || {
                                let mut open = false;
                                with_overview(|ov| open = ov.is_open());
                                let _ = ov_open_tx.send(open);
                            });
                            if ov_open_rx.await.unwrap_or(true) {
                                return;
                            }
                            let (clients, active_ws) =
                                tokio::join!(h.query_clients(), h.try_query_active_workspace_id(),);
                            let Some(ws_id) = active_ws else {
                                return;
                            };
                            let ws_wins: Vec<_> = clients
                                .into_iter()
                                .filter(|w| !w.is_minimized() && w.workspace_id == ws_id)
                                .collect();
                            if ws_wins.is_empty() {
                                return;
                            }
                            let thumbs = tokio::task::spawn_blocking(move || {
                                capture_workspace_thumbnails(&ws_wins)
                            })
                            .await
                            .unwrap_or_default();
                            if !thumbs.is_empty() {
                                let dock_thumbs: Vec<_> = thumbs
                                    .iter()
                                    .map(|(a, t)| {
                                        (a.clone(), t.width, t.height, t.stride, t.bgra.clone())
                                    })
                                    .collect();
                                glib::MainContext::default().invoke(move || {
                                    with_overview(|ov| ov.update_thumbnails(thumbs));
                                    with_dock(|dock| dock.update_thumbnails(dock_thumbs));
                                });
                            }
                        });
                    }
                };

                let (initial_clients, initial_ws, initial_active_ws) = tokio::join!(
                    hypr.query_clients(),
                    hypr.query_workspaces(),
                    hypr.query_active_workspace_id(),
                );
                let initial_fs = initial_clients
                    .iter()
                    .any(|w| w.workspace_id == initial_active_ws && w.fullscreen >= 2);
                viz_fullscreen.store(initial_fs, std::sync::atomic::Ordering::Relaxed);
                sync_viz_active();
                let clients_for_overview = initial_clients.clone();
                glib::MainContext::default().invoke(move || {
                    with_island(|island| island.set_fullscreen_active(initial_fs));
                    with_dock(|dock| {
                        dock.set_fullscreen_active(initial_fs);
                        dock.update_windows(initial_clients, Some(initial_active_ws));
                    });
                    with_overview(|ov| {
                        ov.update_state(initial_active_ws, initial_ws, clients_for_overview);
                    });
                });
                schedule_thumb_capture(550);

                let hypr_dock = hypr.clone();
                tokio::spawn(async move {
                    while let Some(action) = dock_action_rx.recv().await {
                        match action {
                            DockAction::FocusOrRestore(addr) => {
                                hypr_dock.restore_or_focus_window(&addr).await;
                            }
                            DockAction::Minimize(addr) => {
                                hypr_dock.minimize_window(&addr).await;
                            }
                        }
                        let (clients, ws_list, active_ws) = tokio::join!(
                            hypr_dock.query_clients(),
                            hypr_dock.query_workspaces(),
                            hypr_dock.query_active_workspace_id(),
                        );
                        let clients_ov = clients.clone();
                        glib::MainContext::default().invoke(move || {
                            with_dock(|dock| dock.update_windows(clients, Some(active_ws)));
                            with_overview(|ov| ov.update_state(active_ws, ws_list, clients_ov));
                        });
                    }
                });

                let hypr_ov = hypr.clone();
                tokio::spawn(async move {
                    while let Some(action) = overview_cmd_rx.recv().await {
                        let switched_ws_id = match action {
                            OverviewAction::Refresh => None,
                            OverviewAction::FocusWindow(addr) => {
                                hypr_ov.restore_or_focus_window(&addr).await;
                                None
                            }
                            OverviewAction::MinimizeWindow(addr) => {
                                hypr_ov.minimize_window(&addr).await;
                                None
                            }
                            OverviewAction::CloseWindow(addr) => {
                                hypr_ov.close_window(&addr).await;
                                None
                            }
                            OverviewAction::ToggleWindowFloating(addr) => {
                                if addr.is_empty() {
                                    hypr_ov.toggle_active_floating().await;
                                    let is_float = hypr_ov.query_active_window_floating().await;
                                    glib::MainContext::default().invoke(move || {
                                        with_island(|island| {
                                            island.on_osd(OsdEvent {
                                                kind: OsdKind::WindowMode,
                                                percent: if is_float { 100 } else { 0 },
                                                muted: !is_float,
                                                label: if is_float {
                                                    "Window · Floating".into()
                                                } else {
                                                    "Window · Tiled".into()
                                                },
                                            });
                                        });
                                    });
                                } else {
                                    hypr_ov.toggle_window_floating(&addr).await;
                                }
                                None
                            }
                            OverviewAction::SwitchWorkspace(id) => {
                                hypr_ov.switch_workspace(id).await;
                                Some(id)
                            }
                            OverviewAction::MoveWindowToWorkspace {
                                address,
                                workspace_id,
                            } => {
                                hypr_ov
                                    .move_window_to_workspace(&address, workspace_id)
                                    .await;
                                None
                            }
                            OverviewAction::ToggleWorkspaceTiling => {
                                let now_floating = hypr_ov.toggle_workspace_tiling().await;
                                glib::MainContext::default().invoke(move || {
                                    with_island(|island| {
                                        island.on_osd(OsdEvent {
                                            kind: OsdKind::WindowMode,
                                            percent: if now_floating { 100 } else { 0 },
                                            muted: !now_floating,
                                            label: if now_floating {
                                                "Workspace · Floating".into()
                                            } else {
                                                "Workspace · Tiled".into()
                                            },
                                        });
                                    });
                                });
                                None
                            }
                            OverviewAction::Closed => None,
                        };
                        let (clients, ws_list, queried_ws) = tokio::join!(
                            hypr_ov.query_clients(),
                            hypr_ov.query_workspaces(),
                            hypr_ov.try_query_active_workspace_id(),
                        );
                        let active_ws = switched_ws_id.or(queried_ws).unwrap_or(1);
                        let clients_ov = clients.clone();
                        glib::MainContext::default().invoke(move || {
                            with_dock(|dock| dock.update_windows(clients, Some(active_ws)));
                            with_overview(|ov| ov.update_state(active_ws, ws_list, clients_ov));
                        });
                    }
                });

                let (ws_tx, mut ws_rx) = tokio::sync::mpsc::channel(32);
                hypr.spawn_event_stream(ws_tx);
                let hypr_query = hypr.clone();
                let cap_on_event = schedule_thumb_capture.clone();
                let sync_viz_hypr = sync_viz_active.clone();
                tokio::spawn(async move {
                    let mut seen_window_addrs: std::collections::HashSet<String> =
                        std::collections::HashSet::new();
                    while let Some(ev) = ws_rx.recv().await {
                        match ev {
                            CompositorEvent::WorkspaceChanged { id, name } => {
                                glib::MainContext::default().invoke(move || {
                                    with_island(|island| island.on_workspace_switch(id, name));
                                });
                                let (clients, ws_list, queried_ws) = tokio::join!(
                                    hypr_query.query_clients(),
                                    hypr_query.query_workspaces(),
                                    hypr_query.try_query_active_workspace_id(),
                                );
                                let active_ws = if id > 0 { id } else { queried_ws.unwrap_or(1) };
                                let has_fs = clients
                                    .iter()
                                    .any(|w| w.workspace_id == active_ws && w.fullscreen >= 2);
                                viz_fullscreen.store(has_fs, std::sync::atomic::Ordering::Relaxed);
                                sync_viz_hypr();
                                let clients_ov = clients.clone();
                                glib::MainContext::default().invoke(move || {
                                    with_island(|island| island.set_fullscreen_active(has_fs));
                                    with_dock(|dock| {
                                        dock.set_fullscreen_active(has_fs);
                                        dock.update_windows(clients, Some(active_ws));
                                    });
                                    with_overview(|ov| {
                                        ov.update_state(active_ws, ws_list, clients_ov);
                                    });
                                });
                                cap_on_event(340);
                            }
                            CompositorEvent::WindowsChanged
                            | CompositorEvent::FocusedMonitorChanged { .. } => {
                                let (clients, ws_list, queried_ws) = tokio::join!(
                                    hypr_query.query_clients(),
                                    hypr_query.query_workspaces(),
                                    hypr_query.try_query_active_workspace_id(),
                                );
                                let has_fs = queried_ws.is_some_and(|ws_id| {
                                    clients
                                        .iter()
                                        .any(|w| w.workspace_id == ws_id && w.fullscreen >= 2)
                                });
                                viz_fullscreen.store(has_fs, std::sync::atomic::Ordering::Relaxed);
                                sync_viz_hypr();
                                let has_new_window = clients
                                    .iter()
                                    .any(|w| !seen_window_addrs.contains(&w.address));
                                seen_window_addrs.clear();
                                for w in &clients {
                                    seen_window_addrs.insert(w.address.clone());
                                }
                                let clients_ov = clients.clone();
                                glib::MainContext::default().invoke(move || {
                                    with_island(|island| island.set_fullscreen_active(has_fs));
                                    with_dock(|dock| {
                                        dock.set_fullscreen_active(has_fs);
                                        dock.update_windows(clients, queried_ws);
                                    });
                                    if let Some(active_ws) = queried_ws {
                                        with_overview(|ov| {
                                            ov.update_state(active_ws, ws_list, clients_ov);
                                        });
                                    }
                                    if has_new_window {
                                        SHELL.with(|cell| {
                                            if let Some(ref shell) = *cell.borrow() {
                                                let cfg = shell.config.borrow();
                                                let top_res =
                                                    if cfg.notch.auto_hide { 0 } else { 48 };
                                                let bot_res =
                                                    if cfg.dock.auto_hide { 0 } else { 74 };
                                                if top_res > 0 || bot_res > 0 {
                                                    clamp_floating_windows_to_workarea(
                                                        top_res, bot_res,
                                                    );
                                                }
                                            }
                                        });
                                    }
                                });
                            }
                        }
                    }
                });
            }

            // 1b. System Controls on-demand hardware worker (zero idle polling).
            {
                let (snap_tx, mut snap_rx) = tokio::sync::mpsc::channel(8);
                spawn_system_controls_worker(ctrl_cmd_rx, snap_tx, hypr_backend.clone());
                tokio::spawn(async move {
                    while let Some(snap) = snap_rx.recv().await {
                        glib::MainContext::default().invoke(move || {
                            with_controls(|ctrl| ctrl.apply_snapshot(snap));
                        });
                    }
                });
            }

            // 2. UPower D-Bus DisplayDevice watcher -> Charging wave + shake animation.
            {
                let (pwr_tx, mut pwr_rx) = tokio::sync::mpsc::channel(16);
                spawn_upower_watcher(pwr_tx);
                tokio::spawn(async move {
                    while let Some(ev) = pwr_rx.recv().await {
                        match ev {
                            PowerEvent::ChargerConnected { percent } => {
                                glib::MainContext::default().invoke(move || {
                                    with_island(|island| island.on_charging(percent, true));
                                    with_controls(|ctrl| ctrl.set_battery(percent, true));
                                    with_lock(|lock| lock.set_battery(percent, true));
                                    with_widgets(|dw| dw.set_battery(percent, true));
                                });
                            }
                            PowerEvent::ChargerDisconnected { percent } => {
                                glib::MainContext::default().invoke(move || {
                                    with_island(|island| island.on_charging(percent, false));
                                    with_controls(|ctrl| ctrl.set_battery(percent, false));
                                    with_lock(|lock| lock.set_battery(percent, false));
                                    with_widgets(|dw| dw.set_battery(percent, false));
                                });
                            }
                            PowerEvent::BatteryUpdated { percent, charging } => {
                                glib::MainContext::default().invoke(move || {
                                    with_island(|island| {
                                        island.set_ambient_battery(percent, charging);
                                    });
                                    with_controls(|ctrl| ctrl.set_battery(percent, charging));
                                    with_lock(|lock| lock.set_battery(percent, charging));
                                    with_widgets(|dw| dw.set_battery(percent, charging));
                                });
                            }
                        }
                    }
                });
            }

            // 3. Coexistence-safe org.freedesktop.Notifications D-Bus server + interactive actions.
            {
                let (notif_tx, mut notif_rx) = tokio::sync::mpsc::channel(32);
                let (notif_reply_tx, notif_reply_rx) =
                    tokio::sync::mpsc::channel::<NotificationReply>(32);
                let reply_tx_ui = notif_reply_tx.clone();
                glib::MainContext::default().invoke(move || {
                    with_island(|island| {
                        let tx = reply_tx_ui.clone();
                        island.set_notification_action_handler(move |id, action_key| {
                            let _ =
                                tx.try_send(NotificationReply::ActionInvoked { id, action_key });
                        });
                    });
                });
                match spawn_notification_server(replace_notifications, notif_tx, notif_reply_rx)
                    .await
                {
                    NotificationServerStatus::PrimaryOwned => {}
                    NotificationServerStatus::CoexistenceFallback(reason) => {
                        eprintln!("Rivet: notification coexistence mode: {reason}");
                    }
                }
                tokio::spawn(async move {
                    while let Some(ev) = notif_rx.recv().await {
                        glib::MainContext::default().invoke(move || match ev {
                            NotificationEvent::Notify(n) => {
                                let mut is_locked = false;
                                with_lock(|lock| is_locked = lock.is_locked());
                                if is_locked {
                                    // Never pop Dynamic Island overlay cards over the lockscreen clock;
                                    // only display a privacy-safe accent dot on the lock screen.
                                    with_lock(|lock| lock.on_notification_dot((0.40, 0.72, 1.0)));
                                } else {
                                    let mut dot_accent = (0.40, 0.72, 1.0);
                                    with_island(|island| {
                                        dot_accent = island.on_incoming_notification(n);
                                    });
                                    with_lock(|lock| lock.on_notification_dot(dot_accent));
                                }
                            }
                            NotificationEvent::Close(id) => {
                                with_island(|island| island.on_close_notification(id));
                            }
                        });
                    }
                });
            }

            // 3b. Event-driven Wayland clipboard history watcher (`wl-paste --watch`).
            rivet_services::clipboard::spawn_clipboard_watcher();

            // 3c. Event-driven browser & app download progress watcher (Unity LauncherEntry D-Bus).
            {
                let (dl_tx, mut dl_rx) = tokio::sync::mpsc::channel(32);
                rivet_services::downloads::spawn_download_watcher(dl_tx);
                tokio::spawn(async move {
                    while let Some(ev) = dl_rx.recv().await {
                        match ev {
                            rivet_services::downloads::DownloadProgressEvent::Updated {
                                id,
                                title,
                                detail,
                                progress,
                            } => {
                                glib::MainContext::default().invoke(move || {
                                    with_island(|island| {
                                        let _ = island.on_activity_start(
                                            Some(id),
                                            title,
                                            Some(detail),
                                            Some(progress),
                                            Some(45),
                                        );
                                    });
                                });
                            }
                            rivet_services::downloads::DownloadProgressEvent::Finished {
                                id,
                                detail,
                            } => {
                                glib::MainContext::default().invoke(move || {
                                    with_island(|island| {
                                        let _ = island.on_activity_end(
                                            &id,
                                            rivet_dynamic_island::model::LiveActivityStatus::Success,
                                            detail,
                                        );
                                    });
                                });
                            }
                        }
                    }
                });
            }

            // 4. Live MPRIS2 media watcher + on-demand PipeWire audio visualizer + synced lyrics.
            {
                let (media_tx, mut media_rx) = tokio::sync::mpsc::channel(16);
                let (viz_levels_tx, mut viz_levels_rx) = tokio::sync::mpsc::channel(4);

                spawn_mpris_watcher(media_tx, media_cmd_rx);
                spawn_audio_visualizer(viz_active_rx, viz_levels_tx);

                tokio::spawn(async move {
                    while let Some(bars) = viz_levels_rx.recv().await {
                        glib::MainContext::default().invoke(move || {
                            with_island(|island| island.on_viz_bars(bars));
                            with_pet(|pet| pet.on_audio_bars(&bars));
                        });
                    }
                });

                tokio::spawn(async move {
                    let mut last_track_key: Option<(String, String)> = None;
                    let mut last_status: Option<MediaPlaybackStatus> = None;
                    let mut last_pos_ms: Option<(u64, std::time::Instant)> = None;
                    while let Some(maybe_snap) = media_rx.recv().await {
                        match maybe_snap {
                            Some(snap) => {
                                let playing = snap.status == MediaPlaybackStatus::Playing;
                                viz_playing.store(playing, std::sync::atomic::Ordering::Relaxed);
                                sync_viz_active();
                                glib::MainContext::default().invoke(move || {
                                    with_pet(|pet| pet.set_music_playing(playing));
                                });

                                // Detect Play / Pause / Next / Fast-Forward / Rewind Fn-key actions
                                // and flash a crisp transient OSD in the notch.
                                let track_key = (snap.title.clone(), snap.artist.clone());
                                let now_inst = std::time::Instant::now();
                                let mut media_osd: Option<OsdEvent> = None;
                                if let Some(ref prev_key) = last_track_key {
                                    if *prev_key != track_key {
                                        media_osd = Some(OsdEvent {
                                            kind: OsdKind::MediaNext,
                                            percent: 100,
                                            muted: false,
                                            label: snap.title.clone(),
                                        });
                                    } else if let Some(prev_st) = last_status
                                        && prev_st != snap.status
                                    {
                                        media_osd = Some(OsdEvent {
                                            kind: if playing {
                                                OsdKind::MediaPlay
                                            } else {
                                                OsdKind::MediaPause
                                            },
                                            percent: if playing { 100 } else { 0 },
                                            muted: !playing,
                                            label: if playing {
                                                "Playing".into()
                                            } else {
                                                "Paused".into()
                                            },
                                        });
                                    } else if let Some((prev_p, prev_t)) = last_pos_ms {
                                        let expected = if playing {
                                            prev_p
                                                .saturating_add(prev_t.elapsed().as_millis() as u64)
                                        } else {
                                            prev_p
                                        };
                                        let diff = snap.position_ms as i64 - expected as i64;
                                        if diff.abs() > 3_200 {
                                            let secs = snap.position_ms / 1_000;
                                            let ts = format!("{}:{:02}", secs / 60, secs % 60);
                                            media_osd = Some(OsdEvent {
                                                kind: if diff > 0 {
                                                    OsdKind::MediaForward
                                                } else {
                                                    OsdKind::MediaRewind
                                                },
                                                percent: 100,
                                                muted: false,
                                                label: if diff > 0 {
                                                    format!("Forward · {ts}")
                                                } else {
                                                    format!("Rewind · {ts}")
                                                },
                                            });
                                        }
                                    }
                                }
                                last_status = Some(snap.status);
                                last_pos_ms = Some((snap.position_ms, now_inst));

                                if last_track_key.as_ref() != Some(&track_key) {
                                    last_track_key = Some(track_key);
                                    let l_title = snap.title.clone();
                                    let l_artist = snap.artist.clone();
                                    let l_dur = snap.duration_ms;
                                    tokio::spawn(async move {
                                        let lyrics =
                                            fetch_synced_lyrics(&l_title, &l_artist, l_dur).await;
                                        let lock_lines = lyrics
                                            .as_ref()
                                            .map(|l| l.lines.clone())
                                            .unwrap_or_default();
                                        glib::MainContext::default().invoke(move || {
                                            with_island(|island| {
                                                island.on_media_lyrics(&l_title, &l_artist, lyrics);
                                            });
                                            with_lock(|lock| lock.set_lyrics(lock_lines));
                                        });
                                    });
                                }

                                let snap_for_lock = snap.clone();
                                let snap_for_dw = snap.clone();
                                glib::MainContext::default().invoke(move || {
                                    with_island(|island| {
                                        island.on_media_snapshot(
                                            snap.title,
                                            snap.artist,
                                            snap.art_path,
                                            snap.duration_ms,
                                            snap.position_ms,
                                            playing,
                                        );
                                        if let Some(osd) = media_osd {
                                            island.on_osd(osd);
                                        }
                                    });
                                    with_lock(|lock| lock.on_media_update(Some(snap_for_lock)));
                                    with_widgets(|dw| dw.set_media(Some(snap_for_dw)));
                                });
                            }
                            None => {
                                last_track_key = None;
                                last_status = None;
                                last_pos_ms = None;
                                viz_playing.store(false, std::sync::atomic::Ordering::Relaxed);
                                sync_viz_active();
                                glib::MainContext::default().invoke(|| {
                                    with_pet(|pet| pet.set_music_playing(false));
                                    with_island(|island| island.on_media_cleared());
                                    with_widgets(|dw| dw.set_media(None));
                                    with_lock(|lock| lock.on_media_update(None));
                                });
                            }
                        }
                    }
                });
            }

            // 5. Hardware / Fn-key OSD watchers + zero-subprocess BlueZ & NetworkManager connectivity.
            {
                let (osd_tx, mut osd_rx) = tokio::sync::mpsc::channel(16);
                spawn_osd_watchers(osd_tx);
                tokio::spawn(async move {
                    while let Some(ev) = osd_rx.recv().await {
                        glib::MainContext::default().invoke(move || {
                            match ev.kind {
                                OsdKind::Volume => {
                                    let pct = ev.percent;
                                    let muted = ev.muted;
                                    with_controls(|ctrl| ctrl.set_volume(pct, muted));
                                }
                                OsdKind::Brightness => {
                                    let pct = ev.percent;
                                    with_controls(|ctrl| ctrl.set_brightness(pct));
                                }
                                _ => {}
                            }
                            with_island(|island| island.on_osd(ev));
                        });
                    }
                });

                let (conn_tx, mut conn_rx) = tokio::sync::mpsc::channel(16);
                spawn_connectivity_watcher(conn_tx);

                let (wx_tx, mut wx_rx) = tokio::sync::mpsc::unbounded_channel();
                spawn_weather_monitor(wx_tx);
                tokio::spawn(async move {
                    while let Some(snap) = wx_rx.recv().await {
                        let snap_dw = snap.clone();
                        glib::idle_add_once(move || {
                            with_island(|island| island.set_weather(snap));
                            with_widgets(|dw| dw.set_weather(snap_dw));
                        });
                    }
                });
                tokio::spawn(async move {
                    while let Some(ev) = conn_rx.recv().await {
                        let ev_lock = ev.clone();
                        let osd = match ev {
                            ConnectivityEvent::WifiConnected { ssid } => OsdEvent {
                                kind: OsdKind::Wifi,
                                percent: 100,
                                muted: false,
                                label: ssid,
                            },
                            ConnectivityEvent::WifiDisconnected => OsdEvent {
                                kind: OsdKind::Wifi,
                                percent: 0,
                                muted: true,
                                label: "Wi-Fi Off".into(),
                            },
                            ConnectivityEvent::BluetoothConnected { name } => OsdEvent {
                                kind: OsdKind::Bluetooth,
                                percent: 100,
                                muted: false,
                                label: name,
                            },
                            ConnectivityEvent::BluetoothDisconnected { name } => OsdEvent {
                                kind: OsdKind::Bluetooth,
                                percent: 0,
                                muted: true,
                                label: format!("{name} Off"),
                            },
                        };
                        glib::MainContext::default().invoke(move || {
                            with_island(|island| island.on_osd(osd));
                            with_lock(|lock| lock.on_connectivity(&ev_lock));
                        });
                    }
                });
            }

            // 6. Unix control socket server for rivetctl.
            let serve_res = server
                .serve(|req| async move {
                    if let IpcRequest::ActivityAsk {
                        id,
                        question,
                        actions,
                        timeout_secs,
                    } = req
                    {
                        let (setup_tx, setup_rx) =
                            tokio::sync::oneshot::channel::<Result<(String, u64, u64), String>>();
                        let (ans_tx, ans_rx) = tokio::sync::oneshot::channel::<String>();

                        glib::MainContext::default().invoke(move || {
                            let res = SHELL.with(|cell| {
                                let borrow = cell.borrow();
                                let Some(shell) = borrow.as_ref() else {
                                    return Err("shell not initialized".into());
                                };
                                if shell.lock_screen.is_locked() {
                                    return Err("shell is locked".into());
                                }
                                shell.dynamic_island.on_activity_ask(
                                    &id,
                                    question,
                                    actions,
                                    timeout_secs,
                                    move |chosen| {
                                        let _ = ans_tx.send(chosen);
                                    },
                                )
                            });
                            let _ = setup_tx.send(res);
                        });

                        let (clean_id, q_seq, clamped_secs) = match setup_rx.await {
                            Ok(Ok(info)) => info,
                            Ok(Err(message)) => return IpcResponse::Error { message },
                            Err(_) => {
                                return IpcResponse::Error {
                                    message: "shell UI thread dropped activity ask".into(),
                                };
                            }
                        };

                        return match tokio::time::timeout(
                            std::time::Duration::from_secs(clamped_secs),
                            ans_rx,
                        )
                        .await
                        {
                            Ok(Ok(action)) => IpcResponse::ActivityAction { action },
                            Ok(Err(_)) => IpcResponse::Error {
                                message: "activity question cancelled".into(),
                            },
                            Err(_) => {
                                glib::MainContext::default().invoke(move || {
                                    with_island(|island| {
                                        island.cancel_activity_question(&clean_id, q_seq);
                                    });
                                });
                                IpcResponse::Error {
                                    message: "activity question timed out".into(),
                                }
                            }
                        };
                    }

                    let (tx, rx) = tokio::sync::oneshot::channel();
                    glib::MainContext::default().invoke(move || {
                        let resp = handle_request_on_gtk_thread(req);
                        let _ = tx.send(resp);
                    });
                    rx.await.unwrap_or_else(|_| IpcResponse::Error {
                        message: "shell UI thread dropped IPC request".into(),
                    })
                })
                .await;
            if let Err(err) = serve_res {
                eprintln!("Rivet: IPC server stopped: {err}");
            }
        });
    });
}

fn main() -> glib::ExitCode {
    let replace_notifications = std::env::args().any(|a| a == "--replace-notifications");
    let application = Application::builder().application_id(APP_ID).build();

    application.connect_activate(move |app| {
        let already_mounted = SHELL.with(|cell| cell.borrow().is_some());
        if already_mounted {
            return;
        }

        // Keep resident daemon alive even when all surfaces are unmapped/hidden.
        let _hold = Box::leak(Box::new(app.hold()));

        let config = Rc::new(RefCell::new(RivetConfig::load()));
        let theme_state = ThemeState::load();
        install_base_css(config.borrow().high_contrast);
        install_accent_css(theme_state.accent_rgb);

        let backdrop = BackdropCatcher::new(app);
        let app_finder = AppFinderSurface::mount(app, config.clone(), backdrop.clone());
        let dynamic_island = DynamicIslandSurface::mount(app, config.clone());
        let dock = DockSurface::mount(app, config.clone());
        let overview = OverviewSurface::mount(app, config.clone());
        let system_controls = SystemControlsSurface::mount(app, config.clone(), backdrop.clone());
        let lock_screen = LockScreenSurface::new(app);
        let desktop_widgets = DesktopWidgetsSurface::mount(app);
        let finder_for_dm = app_finder.clone();
        let widgets_for_dm = desktop_widgets.clone();
        let lock_for_dm = lock_screen.clone();
        let desktop_menu = desktop_menu::DesktopMenuSurface::mount(
            app,
            config.clone(),
            move |action| match action {
                desktop_menu::DesktopMenuAction::OpenTerminal => {
                    let term = desktop_menu::load_hypr_program("terminal", "kitty");
                    let _ = std::process::Command::new(term).spawn();
                }
                desktop_menu::DesktopMenuAction::OpenFiles => {
                    let fm = desktop_menu::load_hypr_program("fileManager", "nautilus");
                    let _ = std::process::Command::new(fm).spawn();
                }
                desktop_menu::DesktopMenuAction::OpenAppFinder => {
                    finder_for_dm.toggle(None);
                }
                desktop_menu::DesktopMenuAction::OpenWallpapers => {
                    SHELL.with(|cell| {
                        if let Some(shell) = cell.borrow().as_ref() {
                            shell.wallpaper_switcher.toggle(None);
                        }
                    });
                }
                desktop_menu::DesktopMenuAction::EditWidgets => {
                    widgets_for_dm.toggle_edit_mode();
                }
                desktop_menu::DesktopMenuAction::ToggleWorkspaceMode => {
                    let _ = std::process::Command::new("/usr/bin/hyprctl")
                        .args(["eval", "_G.rivetToggleWorkspaceMode(true)"])
                        .spawn();
                }
                desktop_menu::DesktopMenuAction::OpenSettings => {
                    let settings_bin = std::env::current_exe()
                        .ok()
                        .and_then(|p| p.parent().map(|d| d.join("rivet-settings")))
                        .filter(|p| p.is_file())
                        .unwrap_or_else(|| std::path::PathBuf::from("rivet-settings"));
                    let _ = std::process::Command::new(settings_bin).spawn();
                }
                desktop_menu::DesktopMenuAction::LockScreen => {
                    lock_for_dm.lock();
                }
            },
        );
        let desktop_menu_for_dw = desktop_menu.clone();
        desktop_widgets.set_secondary_click_handler(move |x, y| {
            desktop_menu_for_dw.open_at(x, y);
        });
        if let Some(bat) = read_sysfs_battery() {
            dynamic_island.set_ambient_battery(bat.percent, bat.charging);
            system_controls.set_battery(bat.percent, bat.charging);
            lock_screen.set_battery(bat.percent, bat.charging);
            desktop_widgets.set_battery(bat.percent, bat.charging);
        }
        let touch_ripple = TouchRippleOverlay::mount(app);
        let osk = OnScreenKeyboard::mount(app);
        dynamic_island.set_clock_style(theme_state.clock_style);
        if let Some(ref saved_wall) = theme_state.active_wallpaper {
            lock_screen.set_wallpaper(Some(std::path::PathBuf::from(saved_wall)));
            desktop_menu.set_wallpaper(Some(std::path::PathBuf::from(saved_wall)));
            dock.set_wallpaper(Some(std::path::PathBuf::from(saved_wall)));
            overview.set_wallpaper(Some(std::path::PathBuf::from(saved_wall)));
            rivet_services::wallpaper::restore_wallpaper_on_startup(std::path::Path::new(
                saved_wall,
            ));
        }
        if let Some(rgb) = theme_state.accent_rgb {
            dynamic_island.set_accent_rgb(rgb);
            overview.set_accent_rgb(rgb);
            system_controls.set_accent_rgb(rgb);
            lock_screen.set_accent_rgb(rgb);
            desktop_widgets.set_accent_rgb(rgb);
            desktop_menu.set_accent_rgb(rgb);
            touch_ripple.set_accent_rgb(rgb);
        }
        let init_cfg = config.borrow();
        let init_top_res = if init_cfg.notch.auto_hide { 0 } else { 48 };
        let init_bot_res = if init_cfg.dock.auto_hide { 0 } else { 74 };
        rivet_services::theme_sync::sync_system_themes_with_motion_async(
            init_cfg.theme.clone(),
            theme_state.accent_rgb,
            init_cfg.animation_mode,
        );
        drop(init_cfg);
        if init_top_res > 0 || init_bot_res > 0 {
            clamp_floating_windows_to_workarea(init_top_res, init_bot_res);
        }

        dynamic_island.set_clock_style_handler(|style| {
            let mut saved = ThemeState::load();
            saved.clock_style = style;
            let _ = saved.save();
        });

        let island_for_accent = dynamic_island.clone();
        let overview_for_accent = overview.clone();
        let controls_for_accent = system_controls.clone();
        let lock_for_accent = lock_screen.clone();
        let dw_for_accent = desktop_widgets.clone();
        let dm_for_accent = desktop_menu.clone();
        let dock_for_accent = dock.clone();
        let touch_for_accent = touch_ripple.clone();
        let wallpaper_switcher = WallpaperSwitcherSurface::mount(
            app,
            config.clone(),
            backdrop,
            theme_state,
            move |wall_path, accent_rgb| {
                install_accent_css(Some(accent_rgb));
                island_for_accent.set_accent_rgb(accent_rgb);
                overview_for_accent.set_accent_rgb(accent_rgb);
                controls_for_accent.set_accent_rgb(accent_rgb);
                lock_for_accent.set_accent_rgb(accent_rgb);
                dw_for_accent.set_accent_rgb(accent_rgb);
                dm_for_accent.set_accent_rgb(accent_rgb);
                let wall_pb = wall_path.as_ref().map(std::path::PathBuf::from);
                lock_for_accent.set_wallpaper(wall_pb.clone());
                dm_for_accent.set_wallpaper(wall_pb.clone());
                dock_for_accent.set_wallpaper(wall_pb.clone());
                overview_for_accent.set_wallpaper(wall_pb);
                touch_for_accent.set_accent_rgb(accent_rgb);
                let mut saved = ThemeState::load();
                saved.active_wallpaper = wall_path;
                saved.accent_rgb = Some(accent_rgb);
                let _ = saved.save();
                let fresh_cfg = RivetConfig::load();
                rivet_services::theme_sync::sync_system_themes_with_motion_async(
                    fresh_cfg.theme,
                    Some(accent_rgb),
                    fresh_cfg.animation_mode,
                );
            },
        );

        let (overview_cmd_tx, overview_cmd_rx) = tokio::sync::mpsc::channel(16);
        let (recorder_cmd_tx, recorder_cmd_rx) = tokio::sync::mpsc::channel(16);
        let rec_tx_for_island = recorder_cmd_tx.clone();
        dynamic_island.set_stop_recording_handler(move || {
            let _ = rec_tx_for_island.try_send(RecordingCommand::Stop);
        });
        let finder_for_ov = app_finder.clone();
        let ov_tx_cb = overview_cmd_tx.clone();
        overview.set_action_handler(move |action| {
            if matches!(action, OverviewAction::Closed) {
                finder_for_ov.close();
                return;
            }
            let _ = ov_tx_cb.try_send(action);
        });
        let ov_for_finder = overview.clone();
        app_finder.set_on_close_handler(move || {
            if ov_for_finder.is_open() {
                ov_for_finder.close();
            }
        });

        let (media_cmd_tx, media_cmd_rx) = tokio::sync::mpsc::channel(16);
        let media_tx_island = media_cmd_tx.clone();
        dynamic_island.set_media_command_handler(move |cmd| {
            let _ = media_tx_island.try_send(cmd);
        });
        let media_tx_for_lock = media_cmd_tx.clone();
        lock_screen.set_media_handler(move |cmd| {
            let _ = media_tx_for_lock.try_send(cmd);
        });

        let (dock_action_tx, dock_action_rx) = tokio::sync::mpsc::channel(16);
        dock.set_action_handler(move |action| {
            let _ = dock_action_tx.try_send(action);
        });

        let (ctrl_cmd_tx, ctrl_cmd_rx) = tokio::sync::mpsc::channel(16);
        let wallpaper_for_ctrl = wallpaper_switcher.clone();
        let media_tx_for_dw = media_cmd_tx.clone();
        desktop_widgets.set_media_command_handler(move |cmd| {
            let _ = media_tx_for_dw.try_send(cmd);
        });

        let lock_for_ctrl = lock_screen.clone();
        let island_for_power = dynamic_island.clone();
        let osk_for_ctrl = osk.clone();
        let ctrl_tx_for_ctrl = ctrl_cmd_tx.clone();
        system_controls.set_command_handler(move |cmd| {
            if let SystemControlCommand::ToggleTabletMode(active) = cmd {
                osk_for_ctrl.set_tablet_mode(active);
                return;
            }
            if matches!(cmd, SystemControlCommand::OpenWallpapers) {
                wallpaper_for_ctrl.open(None);
                return;
            }
            if matches!(cmd, SystemControlCommand::OpenPowerMenu) {
                // `SystemControlsSurface` sets `should_close = true` and closes itself right
                // after dropping its `RefCell` borrow, so never call `close()` re-entrantly here.
                island_for_power.open_power_menu();
                return;
            }
            if matches!(cmd, SystemControlCommand::OpenSettings) {
                let settings_bin = std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|d| d.join("rivet-settings")))
                    .filter(|p| p.is_file())
                    .unwrap_or_else(|| std::path::PathBuf::from("rivet-settings"));
                let _ = std::process::Command::new(settings_bin).spawn();
                return;
            }
            if matches!(cmd, SystemControlCommand::Power(PowerAction::Lock)) {
                lock_for_ctrl.lock();
                return;
            }
            if matches!(cmd, SystemControlCommand::ToggleScreenRecord) {
                SHELL.with(|cell| {
                    if let Some(shell) = cell.borrow().as_ref() {
                        let _ = shell
                            .recorder_cmd_tx
                            .try_send(RecordingCommand::ToggleScreen {
                                region: false,
                                with_audio: true,
                            });
                    }
                });
                return;
            }
            if matches!(cmd, SystemControlCommand::ToggleVoiceRecord) {
                SHELL.with(|cell| {
                    if let Some(shell) = cell.borrow().as_ref() {
                        let _ = shell
                            .recorder_cmd_tx
                            .try_send(RecordingCommand::ToggleVoice);
                    }
                });
                return;
            }
            let _ = ctrl_tx_for_ctrl.try_send(cmd);
        });
        let lock_for_island = lock_screen.clone();
        let ctrl_tx_for_island = ctrl_cmd_tx.clone();
        dynamic_island.set_power_action_handler(move |action| {
            if matches!(action, PowerAction::Lock) {
                lock_for_island.lock();
            } else {
                let _ = ctrl_tx_for_island.try_send(SystemControlCommand::Power(action));
            }
        });
        let island_for_ctrl_osd = dynamic_island.clone();
        system_controls.set_osd_handler(move |ev| {
            island_for_ctrl_osd.on_osd(ev);
        });

        let finder_for_edge = app_finder.clone();
        let dwell_ms = config.borrow().edge_dwell_ms;
        spawn_edge_triggers_all_monitors(
            app,
            AnchorOrigin::BottomLeft,
            140,
            4,
            dwell_ms,
            Rc::new(move |monitor| {
                if !finder_for_edge.is_open() {
                    finder_for_edge.open(OpenTriggerSource::EdgeDwell, monitor.as_ref());
                }
            }),
        );

        // Top-middle edge trigger: hovering the top bezel while idle reveals the activities/notifications hub.
        let island_for_top_edge = dynamic_island.clone();
        spawn_edge_triggers_all_monitors(
            app,
            AnchorOrigin::TopCenter,
            220,
            4,
            80,
            Rc::new(move |_| {
                island_for_top_edge.on_peek_open();
            }),
        );

        // Bottom-center edge trigger: hovering the bottom bezel reveals the context-aware Dock
        // and immediately refreshes live window state.
        let dock_for_bottom_edge = dock.clone();
        let ov_tx_for_dock = overview_cmd_tx.clone();
        spawn_edge_triggers_all_monitors(
            app,
            AnchorOrigin::BottomCenter,
            260,
            4,
            80,
            Rc::new(move |_| {
                if !dock_for_bottom_edge.is_open() {
                    let _ = ov_tx_for_dock.try_send(OverviewAction::Refresh);
                    dock_for_bottom_edge.open();
                }
            }),
        );

        // Bottom-right edge trigger: hovering the bottom-right corner reveals System Controls.
        let controls_for_edge = system_controls.clone();
        spawn_edge_triggers_all_monitors(
            app,
            AnchorOrigin::BottomRight,
            140,
            4,
            dwell_ms,
            Rc::new(move |monitor| {
                if !controls_for_edge.is_open() {
                    controls_for_edge.open(OpenTriggerSource::EdgeDwell, monitor.as_ref());
                }
            }),
        );

        let welcome = welcome::WelcomeSurface::mount(app);
        if welcome::is_first_run() {
            let w_first = welcome.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(800), move || {
                w_first.open();
            });
        }

        let initial_pet_accent = ThemeState::load()
            .accent_rgb
            .map(|c| (c[0], c[1], c[2]))
            .unwrap_or((124, 156, 255));
        let pet = PetOverlay::mount(app, initial_pet_accent);
        let anime_space = anime_space::AnimeSpaceSurface::mount(app);

        SHELL.with(|cell| {
            *cell.borrow_mut() = Some(ShellState {
                app: app.clone(),
                config,
                app_finder,
                dynamic_island,
                dock,
                overview,
                system_controls,
                wallpaper_switcher,
                lock_screen,
                desktop_widgets,
                desktop_menu,
                welcome,
                pet,
                anime_space,
                touch_ripple,
                osk,
                overview_cmd_tx,
                recorder_cmd_tx,
            });
        });

        start_background_services(
            replace_notifications,
            media_cmd_rx,
            dock_action_rx,
            ctrl_cmd_rx,
            overview_cmd_rx,
            recorder_cmd_rx,
        );
    });

    // Pass empty args to GTK so custom flags like `--replace-notifications` aren't rejected.
    application.run_with_args(&[] as &[&str])
}

fn clamp_floating_windows_to_workarea(top_reserved: i32, bottom_reserved: i32) {
    std::thread::spawn(move || {
        use std::process::Command;

        let Ok(mon_out) = Command::new("/usr/bin/hyprctl")
            .args(["monitors", "-j"])
            .output()
        else {
            return;
        };
        let Ok(mons) = serde_json::from_slice::<Vec<serde_json::Value>>(&mon_out.stdout) else {
            return;
        };
        let Some(mon) = mons.first() else {
            return;
        };
        let mon_h = mon["height"].as_i64().unwrap_or(1080) as i32;
        let max_bottom = (mon_h - bottom_reserved).max(top_reserved + 160);
        let avail_h = (max_bottom - top_reserved).max(160);

        let Ok(cli_out) = Command::new("/usr/bin/hyprctl")
            .args(["clients", "-j"])
            .output()
        else {
            return;
        };
        let Ok(clients) = serde_json::from_slice::<Vec<serde_json::Value>>(&cli_out.stdout) else {
            return;
        };

        for c in clients {
            let mapped = c["mapped"].as_bool().unwrap_or(false);
            let floating = c["floating"].as_bool().unwrap_or(false);
            let fs = c["fullscreen"].as_i64().unwrap_or(0);
            let ws_id = c["workspace"]["id"].as_i64().unwrap_or(0);
            if !mapped || !floating || fs != 0 || ws_id <= 0 {
                continue;
            }
            let Some(addr) = c["address"].as_str() else {
                continue;
            };
            if !addr.starts_with("0x") || !addr[2..].bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let x = c["at"][0].as_i64().unwrap_or(0) as i32;
            let y = c["at"][1].as_i64().unwrap_or(0) as i32;
            let w = c["size"][0].as_i64().unwrap_or(0) as i32;
            let h = c["size"][1].as_i64().unwrap_or(0) as i32;
            if w <= 0 || h <= 0 {
                continue;
            }

            let mut new_y = y;
            let mut new_h = h;
            if new_y < top_reserved {
                let shift = top_reserved - new_y;
                new_y = top_reserved;
                if new_y + new_h > max_bottom {
                    new_h = (new_h - shift).clamp(160, avail_h);
                }
            }
            if new_y + new_h > max_bottom {
                new_h = (max_bottom - new_y).clamp(160, avail_h);
            }
            if new_y == y && new_h == h {
                continue;
            }

            if new_h != h {
                let expr = format!(
                    "hl.dispatch(hl.dsp.window.resize({{ x = {w}, y = {new_h}, relative = false, window = \"address:{addr}\" }}))"
                );
                let _ = Command::new("/usr/bin/hyprctl")
                    .args(["eval", &expr])
                    .output();
            }
            if new_y != y {
                let expr = format!(
                    "hl.dispatch(hl.dsp.window.move({{ x = {x}, y = {new_y}, relative = false, window = \"address:{addr}\" }}))"
                );
                let _ = Command::new("/usr/bin/hyprctl")
                    .args(["eval", &expr])
                    .output();
            }
        }
    });
}
