use clap::{Parser, Subcommand};
use kanso_window_menu_core::ipc::{send_daemon_request, DaemonRequest};
use kanso_window_menu_core::model::{
    build_menu_items, compute_comfort_geometry, compute_menu_placement, HeaderSpan, Rect,
    WindowMenuTarget, TILED_EDGES_ALL,
};
use kanso_window_menu_core::paths::{read_theme_mode, KansoWindowMenuPaths};
use std::env;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

const DAEMON_BIN_NAME: &str = "kanso-window-menu-daemon";

#[derive(Parser, Debug)]
#[command(
    name = "kanso-window-menu",
    version,
    about = "Kanso OS Acrylic Window Header Context Menu (fast zero-GTK CLI client)"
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
    /// Run the hidden resident GTK3/layer-shell daemon listening to Wayfire IPC
    Daemon,

    /// Dismiss the menu if currently visible
    Hide,

    /// Reload Kanso Acrylic CSS tokens and typography in the running daemon
    Reload,

    /// Query daemon status
    Status {
        #[arg(long)]
        json: bool,
    },

    /// Stop the running daemon cleanly
    Quit,

    /// Headless verification of paths, theme mode, menu model, and placement geometry
    Check {
        #[arg(long)]
        json: bool,
    },

    /// Manually open the menu at (x, y) for a view ID (diagnostic helper)
    Show {
        #[arg(long)]
        view_id: u64,
        #[arg(long, default_value_t = 320)]
        x: i32,
        #[arg(long, default_value_t = 40)]
        y: i32,
        #[arg(long)]
        maximized: bool,
        /// Optional Kanso header bottom edge (extrudes downward from this Y coordinate)
        #[arg(long)]
        header_bottom: Option<i32>,
        #[arg(long)]
        output: Option<String>,
    },
}

fn resolve_paths(home_override: Option<PathBuf>) -> KansoWindowMenuPaths {
    let mut paths = KansoWindowMenuPaths::resolve();
    if let Some(home) = home_override {
        paths.home = home;
    }
    paths
}

fn locate_daemon_bin() -> PathBuf {
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(DAEMON_BIN_NAME);
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    PathBuf::from(DAEMON_BIN_NAME)
}

fn run_check(paths: &KansoWindowMenuPaths, as_json: bool) -> ExitCode {
    let theme = read_theme_mode(paths);
    let wf_sock = paths.discover_wayfire_socket();
    let sample_workarea = Rect::new(0, 0, 1920, 1027);
    let comfort = compute_comfort_geometry(sample_workarea);
    let sample_target = WindowMenuTarget {
        view_id: 1,
        title: "Sample Window".into(),
        app_id: "sample".into(),
        tiled_edges: 0,
        fullscreen: false,
        minimized: false,
        can_resize: true,
        output_name: None,
        output_geometry: Rect::new(0, 0, 1920, 1080),
        workarea: sample_workarea,
        anchor_x: 320,
        anchor_y: 20,
        kanso_header: Some(HeaderSpan {
            left: 0,
            right: 1920,
            bottom: 38,
        }),
    };
    let items = build_menu_items(&sample_target);
    let placement = compute_menu_placement(1910, 16, 190, 160, 1920, 1080);

    if as_json {
        let out = serde_json::json!({
            "ok": true,
            "theme_mode": theme.as_str(),
            "tokens_css": paths.tokens_css(),
            "typography_css": paths.typography_css(),
            "daemon_socket": paths.socket_path(),
            "wayfire_socket": wf_sock,
            "sample_comfort_geometry": comfort,
            "sample_edge_placement": placement,
            "items": items,
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
    } else {
        println!("kanso-window-menu check: OK");
        println!("  theme_mode:     {}", theme.as_str());
        println!("  tokens_css:     {}", paths.tokens_css().display());
        println!("  typography_css: {}", paths.typography_css().display());
        println!("  daemon_socket:  {}", paths.socket_path().display());
        println!(
            "  wayfire_socket: {}",
            wf_sock
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "(not found)".into())
        );
        println!(
            "  comfort_size:   {}x{} at ({}, {}) on 1920x1027 workarea",
            comfort.width, comfort.height, comfort.x, comfort.y
        );
        println!("  menu_items:     {}", items.len());
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = resolve_paths(cli.home.clone());

    if cli.dry_run {
        return run_check(&paths, false);
    }

    match cli.command {
        None | Some(Commands::Check { json: false }) => run_check(&paths, false),
        Some(Commands::Check { json: true }) => run_check(&paths, true),
        Some(Commands::Daemon) => {
            let daemon_bin = locate_daemon_bin();
            let mut cmd = Command::new(&daemon_bin);
            if let Some(home) = cli.home {
                cmd.arg("--home").arg(home);
            }
            let err = cmd.exec();
            eprintln!(
                "kanso-window-menu: failed to exec {}: {err}",
                daemon_bin.display()
            );
            ExitCode::from(1)
        }
        Some(Commands::Hide) => {
            match send_daemon_request(&paths.socket_path(), &DaemonRequest::Hide) {
                Ok(resp) if resp.ok => ExitCode::SUCCESS,
                Ok(resp) => {
                    eprintln!(
                        "kanso-window-menu: hide failed: {}",
                        resp.message.unwrap_or_default()
                    );
                    ExitCode::from(1)
                }
                Err(_) => ExitCode::SUCCESS,
            }
        }
        Some(Commands::Reload) => {
            match send_daemon_request(&paths.socket_path(), &DaemonRequest::Reload) {
                Ok(resp) if resp.ok => ExitCode::SUCCESS,
                Ok(resp) => {
                    eprintln!(
                        "kanso-window-menu: reload failed: {}",
                        resp.message.unwrap_or_default()
                    );
                    ExitCode::from(1)
                }
                Err(_) => ExitCode::SUCCESS,
            }
        }
        Some(Commands::Quit) => {
            match send_daemon_request(&paths.socket_path(), &DaemonRequest::Quit) {
                Ok(resp) if resp.ok => ExitCode::SUCCESS,
                Ok(resp) => {
                    eprintln!(
                        "kanso-window-menu: quit failed: {}",
                        resp.message.unwrap_or_default()
                    );
                    ExitCode::from(1)
                }
                Err(_) => ExitCode::SUCCESS,
            }
        }
        Some(Commands::Status { json }) => {
            match send_daemon_request(&paths.socket_path(), &DaemonRequest::Status) {
                Ok(resp) if resp.ok => {
                    if let Some(status) = resp.status {
                        if json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&status).unwrap_or_default()
                            );
                        } else {
                            println!("running: true");
                            println!("visible: {}", status.visible);
                            println!("wayfire_state: {}", status.wayfire_state);
                            println!("wayfire_connected: {}", status.wayfire_connected);
                            println!(
                                "wayfire_event_supported: {}",
                                status.wayfire_event_supported
                            );
                            println!("target_view_id: {:?}", status.target_view_id);
                        }
                    }
                    ExitCode::SUCCESS
                }
                Ok(resp) => {
                    eprintln!(
                        "kanso-window-menu: status error: {}",
                        resp.message.unwrap_or_default()
                    );
                    ExitCode::from(1)
                }
                Err(e) => {
                    if json {
                        println!("{}", serde_json::json!({ "running": false, "error": e }));
                    } else {
                        println!("running: false ({e})");
                    }
                    ExitCode::from(1)
                }
            }
        }
        Some(Commands::Show {
            view_id,
            x,
            y,
            maximized,
            header_bottom,
            output,
        }) => {
            let kanso_header = header_bottom.map(|bottom| HeaderSpan {
                left: 0,
                right: 1920,
                bottom,
            });
            let target = WindowMenuTarget {
                view_id,
                title: String::new(),
                app_id: String::new(),
                tiled_edges: if maximized { TILED_EDGES_ALL } else { 0 },
                fullscreen: false,
                minimized: false,
                can_resize: true,
                output_name: output,
                output_geometry: Rect::new(0, 0, 1920, 1080),
                workarea: Rect::new(0, 0, 1920, 1027),
                anchor_x: x,
                anchor_y: y,
                kanso_header,
            };
            match send_daemon_request(&paths.socket_path(), &DaemonRequest::Show { target }) {
                Ok(resp) if resp.ok => ExitCode::SUCCESS,
                Ok(resp) => {
                    eprintln!(
                        "kanso-window-menu: show failed: {}",
                        resp.message.unwrap_or_default()
                    );
                    ExitCode::from(1)
                }
                Err(e) => {
                    eprintln!("kanso-window-menu: {e}");
                    ExitCode::from(1)
                }
            }
        }
    }
}
