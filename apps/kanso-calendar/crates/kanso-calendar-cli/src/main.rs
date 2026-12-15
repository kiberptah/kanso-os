use clap::{Parser, Subcommand, ValueEnum};
use kanso_calendar_core::calendar::{build_month_grid, LocalDateTime};
use kanso_calendar_core::ipc::{send_request, IpcRequest};
use kanso_calendar_core::model::{CalendarConfig, PlansStore, RailPanel};
use kanso_calendar_core::paths::{read_theme_mode, KansoCalendarPaths};
use kanso_calendar_core::smart_time::find_time_in_text;
use kanso_calendar_core::taskbar::{load_taskbar_hints, resolve_anchor_geometry};
use kanso_calendar_core::tz::{load_zone_catalog, resolve_zone_now};
use std::env;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const DAEMON_BIN_NAME: &str = "kanso-calendar-daemon";
const DAEMON_FALLBACK_PATH: &str = "/usr/lib/kanso-calendar/kanso-calendar-daemon";

#[derive(Parser, Debug)]
#[command(
    name = "kanso-calendar",
    version,
    about = "Kanso OS Taskbar-Attached Acrylic Calendar, Plans, Timer & Zones (fast zero-GTK CLI client)"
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

#[derive(ValueEnum, Clone, Copy, Debug)]
enum PanelArg {
    Plans,
    Timer,
    Zones,
}

impl From<PanelArg> for RailPanel {
    fn from(value: PanelArg) -> Self {
        match value {
            PanelArg::Plans => RailPanel::Plans,
            PanelArg::Timer => RailPanel::Timer,
            PanelArg::Zones => RailPanel::Zones,
        }
    }
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run the hidden resident GTK3/layer-shell daemon listening on the IPC socket
    Daemon {
        /// Immediately show the calendar flyout once initialized
        #[arg(long)]
        show_on_start: bool,
    },

    /// Toggle calendar flyout visibility (auto-starts the daemon if not already running)
    Toggle {
        /// Optional Wayland output name to target
        #[arg(long)]
        output: Option<String>,
    },

    /// Show the calendar flyout (auto-starts the daemon if not already running)
    Show {
        /// Optional Wayland output name to target
        #[arg(long)]
        output: Option<String>,
        /// Optional rail panel to open immediately (plans, timer, zones)
        #[arg(long, value_enum)]
        panel: Option<PanelArg>,
    },

    /// Hide the calendar flyout if currently visible
    Hide,

    /// Reload Kanso Acrylic CSS tokens, typography, calendar.ini, plans, and taskbar anchor geometry
    Reload,

    /// Query daemon status
    Status {
        #[arg(long)]
        json: bool,
    },

    /// Stop the running daemon cleanly
    Quit,

    /// Headless verification of paths, theme mode, config, plans, tzdata, and taskbar anchor geometry
    Check {
        #[arg(long)]
        json: bool,
    },
}

fn paths_for_home(home: Option<&PathBuf>) -> KansoCalendarPaths {
    match home {
        Some(h) => {
            let runtime = env::var_os("XDG_RUNTIME_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| h.join(".runtime"));
            KansoCalendarPaths::from_roots(
                h.join(".config"),
                h.join(".local").join("state"),
                runtime,
            )
        }
        None => KansoCalendarPaths::detect(),
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = paths_for_home(cli.home.as_ref());

    if cli.dry_run {
        return run_check(&paths, false);
    }

    match cli.command {
        None => run_ipc_with_autostart(
            &paths,
            cli.home.as_ref(),
            IpcRequest::Toggle { output: None },
        ),
        Some(Commands::Daemon { show_on_start }) => exec_daemon(cli.home.as_ref(), show_on_start),
        Some(Commands::Toggle { output }) => {
            run_ipc_with_autostart(&paths, cli.home.as_ref(), IpcRequest::Toggle { output })
        }
        Some(Commands::Show { output, panel }) => run_ipc_with_autostart(
            &paths,
            cli.home.as_ref(),
            IpcRequest::Show {
                output,
                panel: panel.map(Into::into),
            },
        ),
        Some(Commands::Hide) => {
            let _ = send_request(&paths.socket_path(), &IpcRequest::Hide);
            ExitCode::SUCCESS
        }
        Some(Commands::Reload) => match send_request(&paths.socket_path(), &IpcRequest::Reload) {
            Ok(resp) if resp.ok => ExitCode::SUCCESS,
            Ok(resp) => {
                if let Some(msg) = resp.message {
                    eprintln!("[WARN] kanso-calendar reload: {msg}");
                }
                ExitCode::FAILURE
            }
            Err(_) => ExitCode::SUCCESS,
        },
        Some(Commands::Status { json }) => run_status(&paths, json),
        Some(Commands::Quit) => {
            let _ = send_request(&paths.socket_path(), &IpcRequest::Quit);
            ExitCode::SUCCESS
        }
        Some(Commands::Check { json }) => run_check(&paths, json),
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
    let usr_bin = Path::new("/usr/bin").join(DAEMON_BIN_NAME);
    if usr_bin.is_file() {
        return usr_bin;
    }
    let fallback = Path::new(DAEMON_FALLBACK_PATH);
    if fallback.is_file() {
        return fallback.to_path_buf();
    }
    PathBuf::from(DAEMON_BIN_NAME)
}

fn exec_daemon(home: Option<&PathBuf>, show_on_start: bool) -> ExitCode {
    let bin = resolve_daemon_binary();
    let mut cmd = Command::new(&bin);
    if let Some(h) = home {
        cmd.arg("--home").arg(h);
    }
    if show_on_start {
        cmd.arg("--show-on-start");
    }
    let err = cmd.exec();
    eprintln!(
        "[FAIL] kanso-calendar: failed to exec {}: {err}",
        bin.display()
    );
    ExitCode::FAILURE
}

fn spawn_daemon_detached(home: Option<&PathBuf>) -> std::io::Result<()> {
    let bin = resolve_daemon_binary();
    let mut cmd = Command::new(&bin);
    if let Some(h) = home {
        cmd.arg("--home").arg(h);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _child = cmd.spawn()?;
    Ok(())
}

fn run_ipc_with_autostart(
    paths: &KansoCalendarPaths,
    home: Option<&PathBuf>,
    request: IpcRequest,
) -> ExitCode {
    let sock = paths.socket_path();
    if let Ok(resp) = send_request(&sock, &request) {
        return if resp.ok {
            ExitCode::SUCCESS
        } else {
            if let Some(msg) = resp.message {
                eprintln!("[WARN] kanso-calendar: {msg}");
            }
            ExitCode::FAILURE
        };
    }

    if let Err(err) = spawn_daemon_detached(home) {
        eprintln!("[FAIL] kanso-calendar: failed to start daemon: {err}");
        return ExitCode::FAILURE;
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(40));
        if let Ok(resp) = send_request(&sock, &request) {
            return if resp.ok {
                ExitCode::SUCCESS
            } else {
                if let Some(msg) = resp.message {
                    eprintln!("[WARN] kanso-calendar: {msg}");
                }
                ExitCode::FAILURE
            };
        }
    }

    eprintln!(
        "[FAIL] kanso-calendar: daemon did not become ready on {} within 3s",
        sock.display()
    );
    ExitCode::FAILURE
}

fn run_status(paths: &KansoCalendarPaths, json: bool) -> ExitCode {
    match send_request(&paths.socket_path(), &IpcRequest::Status) {
        Ok(resp) => {
            if json {
                if let Ok(out) = serde_json::to_string_pretty(&resp) {
                    println!("{out}");
                }
            } else {
                println!(
                    "running=true visible={} panel={} timer_running={} timer_remaining={}s active_plans={} zones={}",
                    resp.visible,
                    resp.active_panel.map_or("none", RailPanel::as_str),
                    resp.timer_running,
                    resp.timer_remaining_secs,
                    resp.active_plans,
                    resp.zone_count
                );
            }
            ExitCode::SUCCESS
        }
        Err(_) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "ok": false,
                        "running": false,
                        "visible": false
                    })
                );
            } else {
                println!("running=false visible=false");
            }
            ExitCode::FAILURE
        }
    }
}

fn run_check(paths: &KansoCalendarPaths, json: bool) -> ExitCode {
    let theme = read_theme_mode(paths);
    let hints = load_taskbar_hints(paths);
    let anchor = resolve_anchor_geometry(&hints);
    let cfg = CalendarConfig::load(paths);
    let store = PlansStore::load(paths);
    let now = LocalDateTime::now();
    let grid = build_month_grid(now.date.year, now.date.month, hints.week_starts_on_sunday);
    let catalog = load_zone_catalog();
    let resolved_zones: Vec<String> = cfg
        .zones
        .iter()
        .filter_map(|z| {
            resolve_zone_now(z).map(|zc| format!("{} ({}) {}", zc.city, zc.abbrev, zc.format_hm()))
        })
        .collect();
    let smart_catch_ok = find_time_in_text("Team sync at 17:30 today")
        .is_some_and(|hit| hit.hour == 17 && hit.minute == 30);

    let report = serde_json::json!({
        "ok": smart_catch_ok && grid.len() == 42,
        "theme": theme.as_str(),
        "today": now.date.key(),
        "iso_week": now.date.iso_week(),
        "local_time": now.format_hm(),
        "taskbar_edge": hints.edge.as_str(),
        "extruded": anchor.is_extruded(),
        "rail_placement": anchor.rail_placement().as_str(),
        "rail_on_left": anchor.rail_on_left(),
        "week_starts_on_sunday": hints.week_starts_on_sunday,
        "clock_24h": hints.clock_24h,
        "show_seconds": cfg.effective_show_seconds(hints.clock_show_seconds),
        "timer_presets": cfg.timer_presets.iter().map(|p| p.format_chip()).collect::<Vec<_>>(),
        "zones_configured": cfg.zones,
        "zones_resolved": resolved_zones,
        "tzdata_catalog_count": catalog.len(),
        "active_plans": store.total_active_count(),
        "smart_time_catch_ok": smart_catch_ok,
        "socket_path": paths.socket_path(),
        "config_path": paths.calendar_ini_path(),
        "plans_path": paths.plans_store_path(),
    });

    if json {
        if let Ok(pretty) = serde_json::to_string_pretty(&report) {
            println!("{pretty}");
        }
    } else {
        println!("[OK] kanso-calendar headless check");
        println!("  theme        : {}", theme.as_str());
        println!(
            "  today        : {} (ISO W{}, {})",
            now.date.key(),
            now.date.iso_week(),
            now.format_hm()
        );
        println!(
            "  taskbar      : edge={} extruded={} rail={} week_starts_sunday={}",
            hints.edge.as_str(),
            anchor.is_extruded(),
            anchor.rail_placement().as_str(),
            hints.week_starts_on_sunday
        );
        println!(
            "  presets      : {}",
            cfg.timer_presets
                .iter()
                .map(|p| p.format_chip())
                .collect::<Vec<_>>()
                .join(", ")
        );
        println!(
            "  zones        : {} configured ({} in tzdata catalog)",
            cfg.zones.len(),
            catalog.len()
        );
        println!("  active plans : {}", store.total_active_count());
        println!(
            "  smart time   : {}",
            if smart_catch_ok { "ok" } else { "FAIL" }
        );
    }

    if smart_catch_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
