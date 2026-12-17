use clap::{Parser, Subcommand, ValueEnum};
use kanso_notifications_core::config::NotificationsConfig;
use kanso_notifications_core::desktop::DesktopAppIndex;
use kanso_notifications_core::ipc::{send_request, watch_events, DndCommand, IpcRequest};
use kanso_notifications_core::markup::sanitize_notification_body;
use kanso_notifications_core::paths::{read_theme_mode, KansoNotificationPaths};
use kanso_notifications_core::taskbar::{
    load_taskbar_hints, resolve_anchor_geometry, resolve_toast_anchor_geometry,
};
use serde_json::json;
use std::env;
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Parser)]
#[command(
    name = "kanso-notifications",
    version,
    about = "Kanso OS Native Acrylic Notification Daemon & Center CLI"
)]
struct Cli {
    /// Print headless configuration and anchor geometry without opening a window
    #[arg(long)]
    dry_run: bool,

    /// Override HOME directory (useful for headless testing)
    #[arg(long, global = true)]
    home: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum DndArg {
    On,
    Off,
    Toggle,
    Status,
}

impl From<DndArg> for DndCommand {
    fn from(value: DndArg) -> Self {
        match value {
            DndArg::On => DndCommand::On,
            DndArg::Off => DndCommand::Off,
            DndArg::Toggle => DndCommand::Toggle,
            DndArg::Status => DndCommand::Status,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum TestNotifyKind {
    All,
    Basic,
    Actions,
    Reply,
    Progress,
    Critical,
    Group,
    Transient,
}

#[derive(Debug, Subcommand)]
enum ArchiveCommands {
    /// List notifications currently in the in-memory Session Archive
    List {
        #[arg(long)]
        json: bool,
    },
    /// Restore a notification from the Session Archive back to the Active Center
    Restore { id: u32 },
    /// Permanently delete all notifications in the Session Archive
    Clear,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Run the resident D-Bus + layer-shell notification daemon
    Daemon {
        /// Immediately show the Notification Center on startup
        #[arg(long)]
        show_on_start: bool,
    },
    /// Toggle Notification Center visibility (auto-starts daemon if needed)
    Toggle {
        #[arg(long)]
        output: Option<String>,
    },
    /// Show the Notification Center
    Show {
        #[arg(long)]
        output: Option<String>,
    },
    /// Hide the Notification Center
    Hide,
    /// Control or query Do Not Disturb mode
    Dnd {
        #[arg(value_enum, default_value_t = DndArg::Status)]
        mode: DndArg,
    },
    /// Clear active notifications (moves to Session Archive unless --permanent is set)
    Clear {
        #[arg(long)]
        app: Option<String>,
        /// Permanently delete instead of moving to the Session Archive
        #[arg(long)]
        permanent: bool,
    },
    /// Dismiss visible floating toast banner(s) to Active Center without removing from history
    DismissToasts {
        #[arg(long)]
        app: Option<String>,
        /// Target a specific notification ID instead of all matching toasts
        #[arg(long)]
        id: Option<u32>,
        /// Honor the `dismiss_screenshot_toast_on_paste` setting before dismissing
        #[arg(long)]
        on_paste: bool,
        #[arg(long)]
        json: bool,
    },
    /// Inspect, restore, or permanently empty the in-memory Session Archive
    Archive {
        #[command(subcommand)]
        action: ArchiveCommands,
    },
    /// Undo the most recent dismissal or Clear All batch from the Session Archive
    Undo,
    /// Acquire a reference-counted popup inhibitor (e.g. screen-share)
    Inhibit {
        #[arg(long)]
        id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Release a popup inhibitor
    Uninhibit {
        #[arg(long)]
        id: String,
        #[arg(long)]
        all: bool,
    },
    /// Clear all active external popup inhibitors
    ClearInhibitors,
    /// Live-reload config, Acrylic tokens, typography, and anchor geometry
    Reload,
    /// Report daemon status, unread count, archive count, DND, and inhibitor state
    Status {
        #[arg(long)]
        json: bool,
    },
    /// List active notifications held by the daemon
    List {
        #[arg(long)]
        json: bool,
    },
    /// Stream event-driven NDJSON state snapshots until disconnected
    Watch {
        #[arg(long)]
        json: bool,
    },
    /// Headless self-check (no WAYLAND_DISPLAY / DISPLAY required)
    Check {
        #[arg(long)]
        json: bool,
    },
    /// Send sample freedesktop notifications for live QA
    TestNotify {
        #[arg(long, value_enum, default_value_t = TestNotifyKind::Basic)]
        kind: TestNotifyKind,
    },
    /// Gracefully stop the running daemon
    Quit,
}

fn find_daemon_binary() -> PathBuf {
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("kanso-notifications-daemon");
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    PathBuf::from("kanso-notifications-daemon")
}

fn spawn_daemon_detached(paths: &KansoNotificationPaths) -> io::Result<()> {
    let bin = find_daemon_binary();
    let mut cmd = Command::new(bin);
    if paths.home != env::var_os("HOME").map(PathBuf::from).unwrap_or_default() {
        cmd.arg("--home").arg(&paths.home);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

fn send_with_autostart(
    paths: &KansoNotificationPaths,
    req: IpcRequest,
    autostart: bool,
) -> Result<kanso_notifications_core::ipc::IpcResponse, String> {
    let sock = paths.socket_path();
    match send_request(&sock, &req) {
        Ok(resp) => return Ok(resp),
        Err(err) if !autostart => {
            return Err(format!(
                "kanso-notifications daemon not reachable at {}: {err}",
                sock.display()
            ));
        }
        Err(_) => {}
    }

    spawn_daemon_detached(paths)
        .map_err(|err| format!("failed to auto-start kanso-notifications-daemon: {err}"))?;

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(40));
        if let Ok(resp) = send_request(&sock, &req) {
            return Ok(resp);
        }
    }

    Err(format!(
        "timed out waiting for kanso-notifications-daemon on {}",
        sock.display()
    ))
}

fn run_headless_check(paths: &KansoNotificationPaths, as_json: bool) -> ExitCode {
    let theme = read_theme_mode(paths);
    let config = NotificationsConfig::load(paths);
    let hints = load_taskbar_hints(paths);
    let center_anchor = resolve_anchor_geometry(&hints);
    let toast_anchor =
        resolve_toast_anchor_geometry(&hints, config.toast_corner, config.toast_margin_px);
    let desktop_index = DesktopAppIndex::load_default(&paths.home);

    let (sanitized_markup, sanitized_plain) =
        sanitize_notification_body("<b>Kanso</b> &amp; <a href=\"https://kanso.os\">Check</a> < 3");
    let markup_ok =
        sanitized_markup.contains("<b>Kanso</b>") && sanitized_plain == "Kanso & Check < 3";

    if as_json {
        let payload = json!({
            "ok": markup_ok,
            "theme_mode": theme.as_str(),
            "socket_path": paths.socket_path(),
            "state_file_path": paths.state_file_path(),
            "history_file_path": paths.history_file_path(),
            "thumbs_dir": paths.thumbs_dir(),
            "config_path": paths.notifications_config(),
            "config": config,
            "taskbar_hints": hints,
            "center_anchor": center_anchor,
            "toast_anchor": toast_anchor,
            "indexed_desktop_entries": desktop_index.len(),
            "markup_sanitizer_ok": markup_ok,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
    } else {
        println!("kanso-notifications headless check: OK");
        println!("  theme_mode: {}", theme.as_str());
        println!("  socket: {}", paths.socket_path().display());
        println!("  state_file: {}", paths.state_file_path().display());
        println!("  history_file: {}", paths.history_file_path().display());
        println!(
            "  limits: per_app={} total={} ttl={}h persist={} archive={} (cap={})",
            config.max_per_app_history,
            config.max_total_history,
            config.retention_hours,
            config.persist_history,
            config.archive_enabled,
            config.max_archive
        );
        println!(
            "  taskbar: edge={} margin={}px thickness={}px",
            hints.edge.as_str(),
            hints.margin_px,
            hints.thickness_px
        );
        println!(
            "  center_anchor: edge={} bevel={} radii={:?}",
            center_anchor.edge.as_str(),
            center_anchor.bevel_side.as_str(),
            center_anchor.corner_radii
        );
        println!(
            "  toast_anchor: corner={} newest_at_bottom={} margins=(t={},r={},b={},l={})",
            toast_anchor.corner.as_str(),
            toast_anchor.newest_at_bottom,
            toast_anchor.margin_top,
            toast_anchor.margin_right,
            toast_anchor.margin_bottom,
            toast_anchor.margin_left
        );
        println!("  desktop_entries_indexed: {}", desktop_index.len());
    }

    if markup_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn send_gdbus_notify(
    app: &str,
    icon: &str,
    summary: &str,
    body: &str,
    actions: &[(&str, &str)],
    hints_gvariant: &str,
    timeout_ms: i32,
) -> Result<(), String> {
    let mut actions_parts = Vec::with_capacity(actions.len() * 2);
    for (k, v) in actions {
        actions_parts.push(format!("'{}'", k.replace('\'', "\\'")));
        actions_parts.push(format!("'{}'", v.replace('\'', "\\'")));
    }
    let actions_str = format!("[{}]", actions_parts.join(", "));
    let status = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.Notifications",
            "--object-path",
            "/org/freedesktop/Notifications",
            "--method",
            "org.freedesktop.Notifications.Notify",
            app,
            "0",
            icon,
            summary,
            body,
            &actions_str,
            hints_gvariant,
            &timeout_ms.to_string(),
        ])
        .stdout(Stdio::null())
        .status()
        .map_err(|e| format!("failed to run gdbus: {e}"))?;
    if !status.success() {
        return Err(format!("gdbus Notify failed with status {status}"));
    }
    Ok(())
}

fn run_test_notify(kind: TestNotifyKind) -> ExitCode {
    fn send_one(k: TestNotifyKind) -> Result<(), String> {
        match k {
            TestNotifyKind::Basic => send_gdbus_notify(
                "Kanso OS",
                "preferences-system-notifications-symbolic",
                "Welcome to Kanso Notifications",
                "Native <b>Acrylic</b> notifications with zero <i>libadwaita</i> overhead.",
                &[("default", "Open")],
                "{'urgency': <byte 1>}",
                6000,
            ),
            TestNotifyKind::Actions => send_gdbus_notify(
                "Kanso Screenshot",
                "accessories-screenshot",
                "Screenshot saved",
                "Saved to ~/Pictures/Screenshots/kanso-capture.png",
                &[
                    ("default", "Open"),
                    ("open_folder", "Show in Folder"),
                    ("copy", "Copy Path"),
                ],
                "{'urgency': <byte 1>}",
                8000,
            ),
            TestNotifyKind::Reply => send_gdbus_notify(
                "Telegram",
                "telegram",
                "Alex Rivera",
                "Are we still on for the Kanso build test at 3pm?",
                &[
                    ("default", "Open Chat"),
                    ("inline-reply", "Reply to Alex..."),
                    ("mark_read", "Mark as Read"),
                ],
                "{'urgency': <byte 1>, 'x-kde-reply-placeholder-text': <'Write a reply...'>}",
                10000,
            ),
            TestNotifyKind::Progress => send_gdbus_notify(
                "File Transfer",
                "folder-download",
                "Downloading kanso-os-2026.iso",
                "64% complete — 42 MB/s",
                &[],
                "{'urgency': <byte 1>, 'value': <int32 64>, 'x-canonical-private-synchronous': <'kanso-demo-progress'>}",
                6000,
            ),
            TestNotifyKind::Critical => send_gdbus_notify(
                "Power Manager",
                "battery-caution-symbolic",
                "Battery critically low (5%)",
                "Connect power adapter soon to avoid automatic suspend.",
                &[("power_settings", "Power Settings")],
                "{'urgency': <byte 2>}",
                0,
            ),
            TestNotifyKind::Group => {
                for i in 1..=3 {
                    send_gdbus_notify(
                        "Telegram",
                        "telegram",
                        &format!("Team Channel (#{i})"),
                        &format!("Build pipeline check {i} passed cleanly."),
                        &[("default", "Open")],
                        "{'urgency': <byte 1>, 'desktop-entry': <'org.telegram.desktop'>}",
                        6000,
                    )?;
                }
                Ok(())
            }
            TestNotifyKind::Transient => send_gdbus_notify(
                "Kanso OSD",
                "display-brightness-symbolic",
                "Display Brightness",
                "Brightness set to 75%",
                &[],
                "{'urgency': <byte 0>, 'transient': <true>, 'value': <int32 75>}",
                3000,
            ),
            TestNotifyKind::All => {
                for item in [
                    TestNotifyKind::Basic,
                    TestNotifyKind::Actions,
                    TestNotifyKind::Reply,
                    TestNotifyKind::Progress,
                    TestNotifyKind::Group,
                    TestNotifyKind::Transient,
                    TestNotifyKind::Critical,
                ] {
                    send_one(item)?;
                }
                Ok(())
            }
        }
    }

    match send_one(kind) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = KansoNotificationPaths::new(cli.home);

    if cli.dry_run {
        return run_headless_check(&paths, false);
    }

    match cli.command.unwrap_or(Commands::Toggle { output: None }) {
        Commands::Daemon { show_on_start } => {
            let bin = find_daemon_binary();
            let mut cmd = Command::new(&bin);
            if show_on_start {
                cmd.arg("--show-on-start");
            }
            if paths.home != env::var_os("HOME").map(PathBuf::from).unwrap_or_default() {
                cmd.arg("--home").arg(&paths.home);
            }
            let err = cmd.exec();
            eprintln!("error: failed to exec {}: {err}", bin.display());
            ExitCode::FAILURE
        }
        Commands::Toggle { output } => {
            match send_with_autostart(&paths, IpcRequest::Toggle { output }, true) {
                Ok(_) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Commands::Show { output } => {
            match send_with_autostart(&paths, IpcRequest::Show { output }, true) {
                Ok(_) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Commands::Hide => match send_with_autostart(&paths, IpcRequest::Hide, false) {
            Ok(_) => ExitCode::SUCCESS,
            Err(_) => ExitCode::SUCCESS,
        },
        Commands::Dnd { mode } => {
            let dnd_cmd: DndCommand = mode.into();
            let autostart = !matches!(dnd_cmd, DndCommand::Status);
            match send_with_autostart(&paths, IpcRequest::Dnd { mode: dnd_cmd }, autostart) {
                Ok(resp) => {
                    if matches!(dnd_cmd, DndCommand::Status) {
                        println!("{}", if resp.state.dnd { "on" } else { "off" });
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Commands::Clear { app, permanent } => {
            match send_with_autostart(&paths, IpcRequest::Clear { app, permanent }, false) {
                Ok(_) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Commands::DismissToasts {
            app,
            id,
            on_paste,
            json: as_json,
        } => {
            match send_with_autostart(
                &paths,
                IpcRequest::DismissToasts { app, id, on_paste },
                false,
            ) {
                Ok(resp) => {
                    let dismissed = resp
                        .message
                        .as_deref()
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    if as_json {
                        println!(
                            "{}",
                            json!({
                                "ok": resp.ok,
                                "dismissed": dismissed,
                                "visible_toast_count": resp.state.visible_toast_count,
                            })
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(_) => {
                    if as_json {
                        println!(
                            "{}",
                            json!({
                                "ok": false,
                                "dismissed": 0,
                                "visible_toast_count": 0,
                            })
                        );
                    }
                    ExitCode::SUCCESS
                }
            }
        }
        Commands::Archive { action } => match action {
            ArchiveCommands::List { json: as_json } => {
                match send_with_autostart(&paths, IpcRequest::ArchiveList, false) {
                    Ok(resp) => {
                        let list = resp.notifications.unwrap_or_default();
                        if as_json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&list).unwrap_or_default()
                            );
                        } else if list.is_empty() {
                            println!("Session archive is empty.");
                        } else {
                            for n in &list {
                                println!("[{}] {} — {}", n.id, n.app_name, n.summary);
                            }
                        }
                        ExitCode::SUCCESS
                    }
                    Err(err) => {
                        eprintln!("error: {err}");
                        ExitCode::FAILURE
                    }
                }
            }
            ArchiveCommands::Restore { id } => {
                match send_with_autostart(&paths, IpcRequest::ArchiveRestore { id }, false) {
                    Ok(resp) if resp.ok => ExitCode::SUCCESS,
                    Ok(resp) => {
                        eprintln!(
                            "error: {}",
                            resp.message
                                .unwrap_or_else(|| format!("archived notification {id} not found"))
                        );
                        ExitCode::FAILURE
                    }
                    Err(err) => {
                        eprintln!("error: {err}");
                        ExitCode::FAILURE
                    }
                }
            }
            ArchiveCommands::Clear => {
                match send_with_autostart(&paths, IpcRequest::ArchiveClear, false) {
                    Ok(_) => ExitCode::SUCCESS,
                    Err(err) => {
                        eprintln!("error: {err}");
                        ExitCode::FAILURE
                    }
                }
            }
        },
        Commands::Undo => match send_with_autostart(&paths, IpcRequest::Undo, false) {
            Ok(_) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        Commands::Inhibit { id, reason } => {
            match send_with_autostart(&paths, IpcRequest::Inhibit { id, reason }, false) {
                Ok(_) => ExitCode::SUCCESS,
                Err(_) => ExitCode::SUCCESS,
            }
        }
        Commands::Uninhibit { id, all } => {
            match send_with_autostart(&paths, IpcRequest::Uninhibit { id, all }, false) {
                Ok(_) => ExitCode::SUCCESS,
                Err(_) => ExitCode::SUCCESS,
            }
        }
        Commands::ClearInhibitors => {
            match send_with_autostart(&paths, IpcRequest::ClearInhibitors, false) {
                Ok(_) => ExitCode::SUCCESS,
                Err(_) => ExitCode::SUCCESS,
            }
        }
        Commands::Reload => match send_with_autostart(&paths, IpcRequest::Reload, false) {
            Ok(_) => ExitCode::SUCCESS,
            Err(_) => ExitCode::SUCCESS,
        },
        Commands::Status { json: as_json } => {
            match send_with_autostart(&paths, IpcRequest::Status, false) {
                Ok(resp) => {
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&resp.state).unwrap_or_default()
                        );
                    } else {
                        println!(
                            "running=true visible={} unread={} total={} archive={} dnd={} inhibited={} toasts={} wayfire_state={}",
                            resp.state.visible,
                            resp.state.unread_count,
                            resp.state.total_count,
                            resp.state.archive_count,
                            resp.state.dnd,
                            resp.state.inhibited,
                            resp.state.visible_toast_count,
                            resp.state.wayfire_state
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(_) => {
                    if as_json {
                        println!(
                            "{}",
                            json!({"running": false, "visible": false, "unread_count": 0, "total_count": 0, "archive_count": 0, "dnd": false, "inhibited": false})
                        );
                    } else {
                        println!("running=false");
                    }
                    ExitCode::FAILURE
                }
            }
        }
        Commands::List { json: as_json } => {
            match send_with_autostart(&paths, IpcRequest::List, false) {
                Ok(resp) => {
                    let list = resp.notifications.unwrap_or_default();
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&list).unwrap_or_default()
                        );
                    } else if list.is_empty() {
                        println!("No notifications.");
                    } else {
                        for n in &list {
                            println!("[{}] {} — {}", n.id, n.app_name, n.summary);
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Commands::Watch { json: _ } => {
            let sock = paths.socket_path();
            let mut stdout = io::stdout();
            match watch_events(&sock, |state| {
                if let Ok(line) = serde_json::to_string(&state) {
                    if writeln!(stdout, "{line}").is_err() || stdout.flush().is_err() {
                        return false;
                    }
                }
                true
            }) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Commands::Check { json: as_json } => run_headless_check(&paths, as_json),
        Commands::TestNotify { kind } => run_test_notify(kind),
        Commands::Quit => match send_with_autostart(&paths, IpcRequest::Quit, false) {
            Ok(_) => ExitCode::SUCCESS,
            Err(_) => ExitCode::SUCCESS,
        },
    }
}
