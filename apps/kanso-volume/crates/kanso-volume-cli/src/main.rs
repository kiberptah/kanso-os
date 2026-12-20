use clap::{Parser, Subcommand, ValueEnum};
use kanso_volume_core::ipc::{send_request, IpcRequest, MicMuteAction};
use kanso_volume_core::model::{
    format_kanso_channels_badge, max_volume_for, DefaultMicState, OutputDevice,
};
use kanso_volume_core::paths::{
    read_hide_split_parent_nodes, read_over_amplification, read_theme_mode, KansoVolumePaths,
};
use kanso_volume_core::taskbar::{load_taskbar_hints, resolve_anchor_geometry};
use std::env;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const DAEMON_BIN_NAME: &str = "kanso-volume-daemon";
const DAEMON_FALLBACK_PATH: &str = "/usr/lib/kanso-volume/kanso-volume-daemon";

#[derive(Parser, Debug)]
#[command(
    name = "kanso-volume",
    version,
    about = "Kanso OS Taskbar-Attached Acrylic Volume Controller (fast zero-GTK CLI client)"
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
enum MicMuteArg {
    On,
    Off,
    Toggle,
}

impl From<MicMuteArg> for MicMuteAction {
    fn from(value: MicMuteArg) -> Self {
        match value {
            MicMuteArg::On => MicMuteAction::On,
            MicMuteArg::Off => MicMuteAction::Off,
            MicMuteArg::Toggle => MicMuteAction::Toggle,
        }
    }
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run the hidden resident GTK3/layer-shell daemon listening on the IPC socket
    Daemon {
        /// Immediately show the volume popup once initialized
        #[arg(long)]
        show_on_start: bool,
    },

    /// Toggle volume popup visibility (auto-starts the daemon if not already running)
    Toggle {
        /// Optional Wayland output name to target
        #[arg(long)]
        output: Option<String>,
    },

    /// Show the volume popup (auto-starts the daemon if not already running)
    Show {
        /// Optional Wayland output name to target
        #[arg(long)]
        output: Option<String>,
        /// Prefer the matching application's slider when unambiguous
        #[arg(long)]
        player: Option<String>,
        /// Media title to distinguish multiple streams of one application
        #[arg(long)]
        track: Option<String>,
    },

    /// Hide the volume popup if currently visible
    Hide,

    /// Reload Kanso Acrylic CSS tokens, typography, preferences, and taskbar anchor geometry
    Reload,

    /// Switch the default playback output sink by name, index, or friendly description
    SetOutput {
        /// Target sink name, numeric PulseAudio index, or description
        target: String,
    },

    /// Mute, unmute, or toggle the default input microphone
    MicMute {
        /// Action to perform (defaults to toggle)
        #[arg(value_enum, default_value_t = MicMuteArg::Toggle)]
        mode: MicMuteArg,
    },

    /// Query daemon status
    Status {
        #[arg(long)]
        json: bool,
    },

    /// Dump live audio snapshot (from running daemon) or headless status
    List {
        #[arg(long)]
        json: bool,
    },

    /// Stop the running daemon cleanly
    Quit,

    /// Headless verification of paths, theme mode, preferences, and taskbar anchor geometry
    Check {
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = KansoVolumePaths::new(cli.home.clone());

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
        Some(Commands::Show {
            output,
            player,
            track,
        }) => run_ipc_with_autostart(
            &paths,
            cli.home.as_ref(),
            IpcRequest::Show {
                output,
                player,
                track,
            },
        ),
        Some(Commands::Hide) => match send_request(&paths.socket_path(), &IpcRequest::Hide) {
            Ok(_) => ExitCode::SUCCESS,
            Err(_) => ExitCode::SUCCESS,
        },
        Some(Commands::Reload) => match send_request(&paths.socket_path(), &IpcRequest::Reload) {
            Ok(resp) if resp.ok => ExitCode::SUCCESS,
            Ok(resp) => {
                if let Some(msg) = resp.message {
                    eprintln!("[WARN] kanso-volume reload: {msg}");
                }
                ExitCode::FAILURE
            }
            Err(_) => ExitCode::SUCCESS,
        },
        Some(Commands::SetOutput { target }) => {
            run_ipc_with_autostart(&paths, cli.home.as_ref(), IpcRequest::SetOutput { target })
        }
        Some(Commands::MicMute { mode }) => run_ipc_with_autostart(
            &paths,
            cli.home.as_ref(),
            IpcRequest::MicMute {
                action: mode.into(),
            },
        ),
        Some(Commands::Status { json }) => run_status(&paths, json),
        Some(Commands::List { json }) => run_list(&paths, json),
        Some(Commands::Quit) => match send_request(&paths.socket_path(), &IpcRequest::Quit) {
            Ok(_) => ExitCode::SUCCESS,
            Err(_) => ExitCode::SUCCESS,
        },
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
    eprintln!("[FAIL] unable to exec '{}': {err}", bin.display());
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
    cmd.spawn()?;
    Ok(())
}

fn run_ipc_with_autostart(
    paths: &KansoVolumePaths,
    home: Option<&PathBuf>,
    request: IpcRequest,
) -> ExitCode {
    let socket = paths.socket_path();
    if let Ok(resp) = send_request(&socket, &request) {
        return if resp.ok {
            ExitCode::SUCCESS
        } else {
            if let Some(msg) = resp.message {
                eprintln!("[FAIL] kanso-volume: {msg}");
            }
            ExitCode::FAILURE
        };
    }

    if let Err(err) = spawn_daemon_detached(home) {
        eprintln!("[FAIL] failed to auto-start kanso-volume-daemon: {err}");
        return ExitCode::FAILURE;
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut last_err: Option<String> = None;
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(25));
        if let Ok(resp) = send_request(&socket, &request) {
            if resp.ok {
                return ExitCode::SUCCESS;
            }
            if resp.message.as_deref() == Some("audio server not ready") {
                last_err = resp.message;
                continue;
            }
            if let Some(msg) = resp.message {
                eprintln!("[FAIL] kanso-volume: {msg}");
            }
            return ExitCode::FAILURE;
        }
    }

    if let Some(msg) = last_err {
        eprintln!("[FAIL] kanso-volume: {msg}");
    } else {
        eprintln!(
            "[FAIL] timed out waiting for kanso-volume-daemon on {}",
            socket.display()
        );
    }
    ExitCode::FAILURE
}

fn run_status(paths: &KansoVolumePaths, json: bool) -> ExitCode {
    let socket = paths.socket_path();
    match send_request(&socket, &IpcRequest::Status) {
        Ok(resp) => {
            let outputs: Vec<OutputDevice> = resp.outputs.unwrap_or_default();
            let default_mic = resp.default_mic.unwrap_or_default();
            if json {
                let payload = serde_json::json!({
                    "running": true,
                    "visible": resp.visible,
                    "master_volume": resp.master_volume,
                    "master_muted": resp.master_muted,
                    "app_count": resp.app_count,
                    "outputs": outputs,
                    "default_mic": default_mic,
                    "socket": socket.display().to_string(),
                });
                println!("{payload}");
            } else {
                println!(
                    "running=true visible={} master_volume={}% muted={} mic_muted={} outputs={} apps={}",
                    resp.visible,
                    resp.master_volume.unwrap_or(0),
                    resp.master_muted.unwrap_or(false),
                    default_mic.muted,
                    outputs.len(),
                    resp.app_count.unwrap_or(0)
                );
            }
            ExitCode::SUCCESS
        }
        Err(_) => {
            if json {
                let payload = serde_json::json!({
                    "running": false,
                    "visible": false,
                    "outputs": [],
                    "default_mic": DefaultMicState::default(),
                    "socket": socket.display().to_string(),
                });
                println!("{payload}");
            } else {
                println!("running=false visible=false");
            }
            ExitCode::SUCCESS
        }
    }
}

fn run_list(paths: &KansoVolumePaths, json: bool) -> ExitCode {
    let socket = paths.socket_path();
    match send_request(&socket, &IpcRequest::List) {
        Ok(resp) if resp.ok => {
            if let Some(snap) = resp.snapshot {
                if json {
                    match serde_json::to_string_pretty(&snap) {
                        Ok(out) => println!("{out}"),
                        Err(err) => {
                            eprintln!("[FAIL] serialize snapshot: {err}");
                            return ExitCode::FAILURE;
                        }
                    }
                } else {
                    println!(
                        "Master: {} — {}%{}",
                        snap.master.description,
                        snap.master.volume_percent,
                        if snap.master.muted { " (muted)" } else { "" }
                    );
                    if snap.outputs.is_empty() {
                        println!("Outputs: (none)");
                    } else {
                        println!("Outputs:");
                        for out in &snap.outputs {
                            let marker = if out.is_default { "*" } else { " " };
                            let badge = if out.kanso_managed {
                                format_kanso_channels_badge(&out.kanso_parent_channels)
                                    .map(|b| format!(" [{b}]"))
                                    .unwrap_or_default()
                            } else {
                                String::new()
                            };
                            println!(
                                "  {marker} [{}] {} ({}){badge}",
                                out.index, out.description, out.name
                            );
                        }
                    }
                    if snap.default_mic.available {
                        println!(
                            "Mic: {} — {}",
                            snap.default_mic.description,
                            if snap.default_mic.muted {
                                "muted"
                            } else {
                                "active"
                            }
                        );
                    } else {
                        println!("Mic: (unavailable)");
                    }
                    if snap.apps.is_empty() {
                        println!("Apps: (none)");
                    } else {
                        println!("Apps:");
                        for app in &snap.apps {
                            println!(
                                "  [{}] {} — {}%{}",
                                app.index,
                                app.name,
                                app.volume_percent,
                                if app.muted { " (muted)" } else { "" }
                            );
                        }
                    }
                }
                return ExitCode::SUCCESS;
            }
        }
        _ => {}
    }

    // Headless fallback when no daemon is running
    if json {
        let payload = serde_json::json!({
            "running": false,
            "connected": false,
            "outputs": [],
            "default_mic": DefaultMicState::default(),
            "apps": [],
        });
        println!("{payload}");
    } else {
        println!("kanso-volume daemon is not running (headless mode)");
    }
    ExitCode::SUCCESS
}

fn run_check(paths: &KansoVolumePaths, json: bool) -> ExitCode {
    let theme = read_theme_mode(paths);
    let hints = load_taskbar_hints(paths);
    let anchor = resolve_anchor_geometry(&hints);
    let over_amplification = read_over_amplification(paths);
    let max_volume_percent = max_volume_for(over_amplification);
    let hide_split_parent_nodes = read_hide_split_parent_nodes(paths);

    if json {
        let payload = serde_json::json!({
            "ok": true,
            "home": paths.home.display().to_string(),
            "socket": paths.socket_path().display().to_string(),
            "tokens_css": paths.tokens_css().display().to_string(),
            "tokens_exists": paths.tokens_css().is_file(),
            "typography_css": paths.typography_css().display().to_string(),
            "typography_exists": paths.typography_css().is_file(),
            "sound_ini": paths.sound_ini().display().to_string(),
            "audio_routing_json": paths.audio_routing_json().display().to_string(),
            "over_amplification": over_amplification,
            "max_volume_percent": max_volume_percent,
            "hide_split_parent_nodes": hide_split_parent_nodes,
            "sfwbar_config": paths.sfwbar_config().display().to_string(),
            "sfwbar_exists": paths.sfwbar_config().is_file(),
            "theme_mode": theme.as_str(),
            "taskbar": hints,
            "anchor": anchor,
        });
        match serde_json::to_string_pretty(&payload) {
            Ok(out) => println!("{out}"),
            Err(err) => {
                eprintln!("[FAIL] serialize check output: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        println!("kanso-volume check: OK");
        println!("  home:         {}", paths.home.display());
        println!("  socket:       {}", paths.socket_path().display());
        println!("  theme_mode:   {}", theme.as_str());
        println!(
            "  audio_prefs:  over_amplification={} max_volume={}% hide_split_parent_nodes={}",
            over_amplification, max_volume_percent, hide_split_parent_nodes
        );
        println!(
            "  taskbar:      edge={} margin={}px thickness={}px",
            hints.edge.as_str(),
            hints.margin_px,
            hints.thickness_px
        );
        println!(
            "  anchor:       bevel={} radii={:?} borders={:?}",
            anchor.bevel_side.as_str(),
            anchor.corner_radii,
            anchor.border_widths
        );
    }
    ExitCode::SUCCESS
}
