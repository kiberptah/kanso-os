use clap::{Parser, Subcommand};
use kanso_switcher_core::config::{
    load_switcher_config, save_layout_mode, SwitcherLayoutMode, WorkspaceFilter,
};
use kanso_switcher_core::icon::DesktopIconIndex;
use kanso_switcher_core::ipc::{send_request, IpcRequest};
use kanso_switcher_core::layout::compute_strip_layout;
use kanso_switcher_core::paths::KansoSwitcherPaths;
use kanso_switcher_core::vertical_layout::compute_vertical_layout;
use kanso_switcher_core::wayfire::WayfireIpc;
use std::env;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const DAEMON_BIN_NAME: &str = "kanso-switcher-daemon";
const DAEMON_FALLBACK_PATH: &str = "/usr/lib/kanso-switcher/kanso-switcher-daemon";

#[derive(Parser, Debug)]
#[command(
    name = "kanso-switcher",
    version,
    about = "Kanso OS Live-Preview Window Switcher (fast zero-GTK CLI client)"
)]
struct Cli {
    /// Override home directory (useful for isolated headless testing)
    #[arg(long, global = true)]
    home: Option<PathBuf>,

    /// Headless dry-run summary without opening a window or touching IPC
    #[arg(long, global = true)]
    dry_run: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run the hidden resident GTK3/layer-shell daemon listening on the IPC socket
    Daemon {
        /// Immediately show the switcher interactively once initialized
        #[arg(long)]
        show_on_start: bool,
    },

    /// Open switcher in hold-Alt mode selecting next window, or advance if already open
    Next {
        /// Include windows from all workspaces instead of active workspace only
        #[arg(long)]
        all_workspaces: bool,
    },

    /// Open switcher in hold-Alt mode selecting previous window, or step backward if open
    Prev {
        /// Include windows from all workspaces instead of active workspace only
        #[arg(long)]
        all_workspaces: bool,
    },

    /// Show switcher in interactive mode (stays open until Enter, click, or Escape)
    Show {
        /// Include windows from all workspaces instead of active workspace only
        #[arg(long)]
        all_workspaces: bool,
    },

    /// Cancel and hide the switcher if currently visible
    Hide,

    /// Reload config, Kanso Acrylic CSS tokens, icon theme, and .desktop index
    Reload,

    /// Show or switch layout mode (`vertical`, `horizontal`, or `toggle`) and live-reload daemon
    Layout {
        /// Target layout (`vertical`, `horizontal`, or `toggle`). Omit to print current layout.
        mode: Option<String>,
    },

    /// Query resident daemon status
    Status {
        #[arg(long)]
        json: bool,
    },

    /// Stop the running daemon cleanly
    Quit,

    /// Headless verification of config, paths, icon index, and layout geometry
    Check {
        #[arg(long)]
        json: bool,
    },

    /// Headless dump of currently switchable windows in MRU order (if Wayfire IPC is reachable)
    List {
        #[arg(long)]
        all_workspaces: bool,

        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = KansoSwitcherPaths::new(cli.home.clone());

    if cli.dry_run {
        return run_check(&paths, false);
    }

    match cli.command {
        None => run_ipc_with_autostart(
            &paths,
            cli.home.as_ref(),
            IpcRequest::Next {
                all_workspaces: None,
            },
        ),
        Some(Commands::Daemon { show_on_start }) => exec_daemon(cli.home.as_ref(), show_on_start),
        Some(Commands::Next { all_workspaces }) => run_ipc_with_autostart(
            &paths,
            cli.home.as_ref(),
            IpcRequest::Next {
                all_workspaces: if all_workspaces { Some(true) } else { None },
            },
        ),
        Some(Commands::Prev { all_workspaces }) => run_ipc_with_autostart(
            &paths,
            cli.home.as_ref(),
            IpcRequest::Prev {
                all_workspaces: if all_workspaces { Some(true) } else { None },
            },
        ),
        Some(Commands::Show { all_workspaces }) => run_ipc_with_autostart(
            &paths,
            cli.home.as_ref(),
            IpcRequest::Show {
                all_workspaces: if all_workspaces { Some(true) } else { None },
            },
        ),
        Some(Commands::Hide) => match send_request(&paths.socket_path(), &IpcRequest::Hide) {
            Ok(_) | Err(_) => ExitCode::SUCCESS,
        },
        Some(Commands::Reload) => match send_request(&paths.socket_path(), &IpcRequest::Reload) {
            Ok(resp) if resp.ok => ExitCode::SUCCESS,
            Ok(resp) => {
                eprintln!(
                    "[FAIL] reload rejected: {}",
                    resp.message.unwrap_or_default()
                );
                ExitCode::FAILURE
            }
            Err(_) => ExitCode::SUCCESS,
        },
        Some(Commands::Layout { mode }) => run_layout(&paths, mode.as_deref()),
        Some(Commands::Status { json }) => run_status(&paths, json),
        Some(Commands::Quit) => match send_request(&paths.socket_path(), &IpcRequest::Quit) {
            Ok(_) | Err(_) => ExitCode::SUCCESS,
        },
        Some(Commands::Check { json }) => run_check(&paths, json),
        Some(Commands::List {
            all_workspaces,
            json,
        }) => run_list(&paths, all_workspaces, json),
    }
}

fn resolve_daemon_binary() -> PathBuf {
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(DAEMON_BIN_NAME);
            if sibling.is_file() {
                return sibling;
            }
        }
    }

    let fallback = Path::new(DAEMON_FALLBACK_PATH);
    if fallback.is_file() {
        return fallback.to_path_buf();
    }

    PathBuf::from(DAEMON_BIN_NAME)
}

fn daemon_args(home_override: Option<&PathBuf>, show_on_start: bool) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(home) = home_override {
        args.push("--home".to_string());
        args.push(home.to_string_lossy().into_owned());
    }
    if show_on_start {
        args.push("--show-on-start".to_string());
    }
    args
}

fn exec_daemon(home_override: Option<&PathBuf>, show_on_start: bool) -> ExitCode {
    let daemon_bin = resolve_daemon_binary();
    let args = daemon_args(home_override, show_on_start);
    let err = Command::new(&daemon_bin).args(&args).exec();
    eprintln!(
        "[FAIL] failed to exec daemon '{}': {err}",
        daemon_bin.display()
    );
    ExitCode::FAILURE
}

fn spawn_daemon_detached(daemon_bin: &Path, args: &[String]) -> Result<(), String> {
    let mut argv = Vec::with_capacity(args.len() + 1);
    argv.push(daemon_bin.to_string_lossy().into_owned());
    argv.extend(args.iter().cloned());

    // Prefer a detached transient systemd user scope so the daemon is independent
    // of the short-lived CLI caller.
    let mut sd = Command::new("systemd-run");
    sd.args(["--user", "--scope", "--quiet", "--"]);
    sd.args(&argv);
    sd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid() is async-signal-safe and called in the child before exec.
    unsafe {
        sd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    if sd.spawn().is_ok() {
        return Ok(());
    }

    let mut direct = Command::new(daemon_bin);
    direct.args(args);
    direct
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid() is async-signal-safe and called in the child before exec.
    unsafe {
        direct.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    direct
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("failed to spawn '{}': {err}", daemon_bin.display()))
}

fn run_ipc_with_autostart(
    paths: &KansoSwitcherPaths,
    home_override: Option<&PathBuf>,
    req: IpcRequest,
) -> ExitCode {
    let sock = paths.socket_path();
    if let Ok(resp) = send_request(&sock, &req) {
        if resp.ok {
            return ExitCode::SUCCESS;
        }
        eprintln!(
            "[FAIL] daemon error: {}",
            resp.message.unwrap_or_else(|| "unknown error".to_string())
        );
        return ExitCode::FAILURE;
    }

    let daemon_bin = resolve_daemon_binary();
    let args = daemon_args(home_override, false);
    if let Err(err) = spawn_daemon_detached(&daemon_bin, &args) {
        eprintln!("[FAIL] failed to autostart kanso-switcher daemon: {err}");
        return ExitCode::FAILURE;
    }

    let deadline = Instant::now() + Duration::from_millis(2000);
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
        if let Ok(resp) = send_request(&sock, &req) {
            if resp.ok {
                return ExitCode::SUCCESS;
            }
            eprintln!(
                "[FAIL] daemon error: {}",
                resp.message.unwrap_or_else(|| "unknown error".to_string())
            );
            return ExitCode::FAILURE;
        }
    }

    eprintln!(
        "[FAIL] timed out waiting for kanso-switcher daemon at {}",
        sock.display()
    );
    ExitCode::FAILURE
}

fn run_layout(paths: &KansoSwitcherPaths, mode_arg: Option<&str>) -> ExitCode {
    let cfg = load_switcher_config(paths);
    let Some(raw_mode) = mode_arg else {
        println!("{}", cfg.layout_mode.as_str());
        return ExitCode::SUCCESS;
    };

    let target = if raw_mode.trim().eq_ignore_ascii_case("toggle") {
        cfg.layout_mode.toggled()
    } else {
        match raw_mode.parse::<SwitcherLayoutMode>() {
            Ok(m) => m,
            Err(err) => {
                eprintln!("[FAIL] {err}");
                return ExitCode::FAILURE;
            }
        }
    };

    if let Err(err) = save_layout_mode(paths, target) {
        eprintln!("[FAIL] {err}");
        return ExitCode::FAILURE;
    }

    let _ = send_request(&paths.socket_path(), &IpcRequest::Reload);
    println!("{}", target.as_str());
    ExitCode::SUCCESS
}

fn run_status(paths: &KansoSwitcherPaths, json: bool) -> ExitCode {
    let sock = paths.socket_path();
    match send_request(&sock, &IpcRequest::Status) {
        Ok(resp) => {
            let layout_mode = resp.layout_mode.as_deref().unwrap_or("unknown");
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "running": true,
                        "visible": resp.visible,
                        "layout_mode": layout_mode,
                        "window_count": resp.window_count,
                        "selected_index": resp.selected_index,
                        "wayfire_state": resp.wayfire_state,
                        "socket": sock,
                    }))
                    .unwrap_or_default()
                );
            } else {
                println!(
                    "running=true visible={} layout={} windows={} selected={} socket={}",
                    resp.visible,
                    layout_mode,
                    resp.window_count.unwrap_or(0),
                    resp.selected_index
                        .map(|i| i.to_string())
                        .unwrap_or_else(|| "-".to_string()),
                    sock.display()
                );
            }
            ExitCode::SUCCESS
        }
        Err(_) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "running": false,
                        "visible": false,
                        "socket": sock,
                    }))
                    .unwrap_or_default()
                );
            } else {
                println!("running=false visible=false socket={}", sock.display());
            }
            ExitCode::SUCCESS
        }
    }
}

fn run_check(paths: &KansoSwitcherPaths, json: bool) -> ExitCode {
    let cfg = load_switcher_config(paths);
    let icon_index = DesktopIconIndex::build(&paths.application_dirs());
    let sample_layout = compute_strip_layout(&[], 1920, &cfg);
    let sample_vertical = compute_vertical_layout(&[], 1920, 1080, &cfg);
    let wf_socket = paths.wayfire_socket();

    if json {
        let payload = serde_json::json!({
            "ok": true,
            "layout_mode": cfg.layout_mode.as_str(),
            "config_path": paths.switcher_config(),
            "socket_path": paths.socket_path(),
            "wayfire_socket": wf_socket,
            "config": cfg,
            "desktop_icon_entries": icon_index.desktop_count(),
            "max_strip_width_1080p": sample_layout.max_strip_width,
            "vertical_panel_width_1080p": sample_vertical.panel_width,
            "vertical_max_panel_height_1080p": sample_vertical.max_panel_height,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
    } else {
        println!(
            "[PASS] kanso-switcher check: layout={}, vertical={}px (max_h={}px@1080p, icon/preview={}px), horizontal_preview={}x{} (radius={}px, icon={}px), filter={}, minimized={}, desktop_icons={}, wayfire_ipc={}",
            cfg.layout_mode.as_str(),
            sample_vertical.panel_width,
            sample_vertical.max_panel_height,
            cfg.vertical_icon_size_px,
            cfg.preview_width_px,
            cfg.preview_height_px,
            cfg.preview_corner_radius_px,
            cfg.icon_size_px,
            cfg.workspace_filter.as_str(),
            cfg.include_minimized,
            icon_index.desktop_count(),
            wf_socket
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "offline".to_string()),
        );
    }

    ExitCode::SUCCESS
}

fn run_list(paths: &KansoSwitcherPaths, all_workspaces: bool, json: bool) -> ExitCode {
    let cfg = load_switcher_config(paths);
    let filter = if all_workspaces {
        WorkspaceFilter::All
    } else {
        cfg.workspace_filter
    };
    let icon_index = DesktopIconIndex::build(&paths.application_dirs());

    let Some(sock) = paths.wayfire_socket() else {
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "online": false,
                    "count": 0,
                    "windows": [],
                }))
                .unwrap_or_default()
            );
        } else {
            println!("Wayfire IPC offline (0 windows)");
        }
        return ExitCode::SUCCESS;
    };

    let Ok(mut ipc) = WayfireIpc::connect(&sock) else {
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "online": false,
                    "count": 0,
                    "windows": [],
                }))
                .unwrap_or_default()
            );
        } else {
            println!("Wayfire IPC unreachable at {}", sock.display());
        }
        return ExitCode::SUCCESS;
    };

    let (_, mut windows) = match ipc.query_windows(filter, cfg.include_minimized) {
        Ok(res) => res,
        Err(err) => {
            eprintln!("[FAIL] {err}");
            return ExitCode::FAILURE;
        }
    };

    for w in &mut windows {
        w.icon_name = icon_index.resolve_icon(&w.app_id);
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "online": true,
                "filter": filter.as_str(),
                "count": windows.len(),
                "windows": windows,
            }))
            .unwrap_or_default()
        );
    } else {
        println!(
            "Switchable windows ({}, filter={}):",
            windows.len(),
            filter.as_str()
        );
        for (idx, w) in windows.iter().enumerate() {
            let state = if w.activated {
                "active"
            } else if w.minimized {
                "minimized"
            } else {
                "normal"
            };
            println!(
                "  [{idx}] id={} app={} icon={} state={} — {}",
                w.id,
                w.app_id,
                w.icon_name.as_deref().unwrap_or("-"),
                state,
                w.display_title()
            );
        }
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_daemon_args_cleanly() {
        assert!(daemon_args(None, false).is_empty());
        assert_eq!(daemon_args(None, true), vec!["--show-on-start"]);
        let home = PathBuf::from("/tmp/kanso-test-home");
        assert_eq!(
            daemon_args(Some(&home), true),
            vec!["--home", "/tmp/kanso-test-home", "--show-on-start"]
        );
    }
}
