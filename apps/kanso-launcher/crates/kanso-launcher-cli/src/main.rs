use clap::{Parser, Subcommand};
use kanso_launcher_core::category::CategoryId;
use kanso_launcher_core::config::load_launcher_config;
use kanso_launcher_core::display::{xwayland_available, DisplayMode};
use kanso_launcher_core::engine::{SearchConfig, SearchEngine};
use kanso_launcher_core::ipc::{send_connected, send_request, IpcRequest, LAUNCH_UNHANDLED};
use kanso_launcher_core::paths::KansoLauncherPaths;
use kanso_launcher_core::pinned::{
    resolve_installed_pins, seed_default_pins_if_needed, PinnedBoardMetrics,
};
use kanso_launcher_core::provider::LauncherIndex;
use kanso_launcher_core::sources::{LocalSources, Usage};
use kanso_launcher_core::taskbar::{load_taskbar_hints, resolve_anchor_geometry};
use std::env;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const DAEMON_BIN_NAME: &str = "kanso-launcher-daemon";
const DAEMON_FALLBACK_PATH: &str = "/usr/lib/kanso-launcher/kanso-launcher-daemon";

#[derive(Parser, Debug)]
#[command(
    name = "kanso-launcher",
    version,
    about = "Kanso OS Taskbar-Attached Windows-Style Launcher (fast zero-GTK CLI client)"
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
        /// Immediately show the launcher once initialized
        #[arg(long)]
        show_on_start: bool,
    },

    /// Toggle launcher visibility (auto-starts the daemon if not already running)
    Toggle {
        /// Optional Wayland output name to target
        #[arg(long)]
        output: Option<String>,

        /// Optional category key to select on open (default: "all")
        #[arg(long)]
        category: Option<String>,

        /// Reserved for future launcher modes (e.g. "clipboard", "power")
        #[arg(long)]
        mode: Option<String>,
    },

    /// Show the launcher (auto-starts the daemon if not already running)
    Show {
        #[arg(long)]
        output: Option<String>,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        mode: Option<String>,
    },

    /// Hide the launcher if currently visible
    Hide,

    /// Add a local executable, desktop entry or AppImage without running it.
    #[command(long_flag = "add-executable")]
    AddExecutable { path: PathBuf },

    /// Review a file handler and print the saved desktop ID (empty on cancel).
    RegisterHandler { mime: String, path: PathBuf },

    /// Ask the resident launcher to start an indexed desktop entry or one of its actions
    Launch {
        desktop_id: String,
        files: Vec<String>,
        #[arg(long)]
        action: Option<String>,
    },

    /// Run a standalone X11-capable app under XWayland, without changing launcher preferences
    #[command(name = "xwayland")]
    Xwayland {
        #[arg(last = true, required = true, num_args = 1..)]
        command: Vec<std::ffi::OsString>,
    },

    /// Reload config, Kanso Acrylic CSS tokens, taskbar anchor, and .desktop index
    Reload,

    /// Query daemon status
    Status {
        #[arg(long)]
        json: bool,
    },

    /// Stop the running daemon cleanly
    Quit,

    /// Headless verification of config, taskbar anchor geometry, and desktop indexing
    Check {
        #[arg(long)]
        json: bool,
    },

    /// Inspect search results without activation, network access or Wayfire IPC
    Search {
        #[arg(allow_hyphen_values = true)]
        query: String,
        #[arg(long)]
        json: bool,
    },

    /// Headless dump of discovered categories and applications (optionally filtered by search query)
    List {
        /// Filter to a specific category key (default: "all")
        #[arg(long, default_value = "all")]
        category: String,

        /// Optional search query to rank matching applications across all apps
        #[arg(long)]
        query: Option<String>,

        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = KansoLauncherPaths::new(cli.home.clone());

    if cli.dry_run {
        return run_check(&paths, false);
    }

    match cli.command {
        None => run_ipc_with_autostart(
            &paths,
            cli.home.as_ref(),
            IpcRequest::Toggle {
                output: None,
                category: None,
                mode: None,
            },
        ),
        Some(Commands::Daemon { show_on_start }) => exec_daemon(cli.home.as_ref(), show_on_start),
        Some(Commands::Toggle {
            output,
            category,
            mode,
        }) => run_ipc_with_autostart(
            &paths,
            cli.home.as_ref(),
            IpcRequest::Toggle {
                output,
                category,
                mode,
            },
        ),
        Some(Commands::Show {
            output,
            category,
            mode,
        }) => run_ipc_with_autostart(
            &paths,
            cli.home.as_ref(),
            IpcRequest::Show {
                output,
                category,
                mode,
            },
        ),
        Some(Commands::AddExecutable { path }) => {
            if let Err(err) = kanso_launcher_core::desktop::import::classify(&path) {
                eprintln!("[kanso-launcher] {err}");
                return ExitCode::FAILURE;
            }
            run_ipc_with_autostart(
                &paths,
                cli.home.as_ref(),
                IpcRequest::AddExecutable { path },
            )
        }
        Some(Commands::RegisterHandler { path, mime }) => run_ipc_with_autostart(
            &paths,
            cli.home.as_ref(),
            IpcRequest::RegisterHandler { path, mime },
        ),
        Some(Commands::Launch {
            desktop_id,
            action,
            files,
        }) => {
            if !files.is_empty() {
                if action.is_some()
                    || !desktop_id.starts_with("executable:")
                    || files.iter().any(|f| !Path::new(f).is_absolute())
                {
                    eprintln!("File arguments require a shortcut and absolute local paths.");
                    return ExitCode::FAILURE;
                }
                return run_ipc_with_autostart(
                    &paths,
                    cli.home.as_ref(),
                    IpcRequest::OpenFiles { desktop_id, files },
                );
            }
            run_launch(&paths.socket_path(), desktop_id, action)
        }
        Some(Commands::Xwayland { command }) => {
            if !xwayland_available() {
                eprintln!("[kanso-launcher] XWayland needs a session with DISPLAY set.");
                return ExitCode::FAILURE;
            }
            let mut child = Command::new(&command[0]);
            child.args(&command[1..]);
            DisplayMode::Xwayland.apply(&mut child);
            let err = child.exec();
            eprintln!("[kanso-launcher] Could not start the application under XWayland: {err}");
            ExitCode::FAILURE
        }
        Some(Commands::Hide) => match send_request(&paths.socket_path(), &IpcRequest::Hide) {
            Ok(_) => ExitCode::SUCCESS,
            Err(_) => ExitCode::SUCCESS, // Already not running -> hidden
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
            Err(_) => ExitCode::SUCCESS, // No running daemon to reload; next open loads fresh
        },
        Some(Commands::Status { json }) => run_status(&paths, json),
        Some(Commands::Quit) => match send_request(&paths.socket_path(), &IpcRequest::Quit) {
            Ok(_) => ExitCode::SUCCESS,
            Err(_) => ExitCode::SUCCESS,
        },
        Some(Commands::Search { query, json }) => run_search(&paths, &query, json),
        Some(Commands::Check { json }) => run_check(&paths, json),
        Some(Commands::List {
            category,
            query,
            json,
        }) => run_list(&paths, &category, query.as_deref(), json),
    }
}

fn run_launch(socket: &Path, desktop_id: String, action: Option<String>) -> ExitCode {
    // A write followed by a missing reply is ambiguous. Retrying can start a second copy.
    let stream = match UnixStream::connect(socket) {
        Ok(stream) => stream,
        Err(err) => {
            eprintln!("[kanso-launcher] daemon unavailable: {err}");
            return ExitCode::from(3);
        }
    };
    match send_connected(stream, &IpcRequest::Launch { desktop_id, action }) {
        Ok(reply) if reply.ok => ExitCode::SUCCESS,
        Ok(reply) if reply.message.as_deref() == Some(LAUNCH_UNHANDLED) => ExitCode::from(3),
        Ok(_) => {
            eprintln!("[kanso-launcher] launch failed");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("[kanso-launcher] launch could not be confirmed: {err}");
            // Distinct from exit 1 (daemon already notified) so callers can notify without retrying.
            ExitCode::from(4)
        }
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
    paths: &KansoLauncherPaths,
    home_override: Option<&PathBuf>,
    req: IpcRequest,
) -> ExitCode {
    let sock = paths.socket_path();
    if let Ok(stream) = UnixStream::connect(&sock) {
        return send_once(stream, &req);
    }

    // Daemon is not running yet -> spawn it detached, then forward the IPC command.
    let daemon_bin = resolve_daemon_binary();
    let args = daemon_args(home_override, false);
    if let Err(err) = spawn_daemon_detached(&daemon_bin, &args) {
        eprintln!("[FAIL] failed to autostart kanso-launcher daemon: {err}");
        return ExitCode::FAILURE;
    }

    let deadline = Instant::now() + Duration::from_millis(2000);
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
        if let Ok(stream) = UnixStream::connect(&sock) {
            return send_once(stream, &req);
        }
    }

    eprintln!(
        "[FAIL] timed out waiting for kanso-launcher daemon at {}",
        sock.display()
    );
    ExitCode::FAILURE
}

// Once connected the daemon may already have acted, even if its reply is lost.
// Replaying a toggle would immediately close the newly opened launcher.
fn send_once(stream: UnixStream, req: &IpcRequest) -> ExitCode {
    match send_connected(stream, req) {
        Ok(resp) if resp.ok => {
            if matches!(req, IpcRequest::RegisterHandler { .. }) {
                if let Some(id) = resp.message {
                    println!("{id}");
                }
            }
            return ExitCode::SUCCESS;
        }
        Ok(resp) => eprintln!(
            "[FAIL] daemon error: {}",
            resp.message.as_deref().unwrap_or("unknown error")
        ),
        Err(err) => eprintln!("[FAIL] launcher reply failed: {err}"),
    }
    ExitCode::FAILURE
}

fn run_status(paths: &KansoLauncherPaths, json: bool) -> ExitCode {
    let sock = paths.socket_path();
    match send_request(&sock, &IpcRequest::Status) {
        Ok(resp) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "running": true,
                        "visible": resp.visible,
                        "app_count": resp.app_count,
                        "category_count": resp.category_count,
                        "socket": sock,
                    }))
                    .unwrap_or_default()
                );
            } else {
                println!(
                    "running=true visible={} apps={} categories={} socket={}",
                    resp.visible,
                    resp.app_count.unwrap_or(0),
                    resp.category_count.unwrap_or(0),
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

fn run_search(paths: &KansoLauncherPaths, query: &str, json: bool) -> ExitCode {
    let config = match SearchConfig::load(&paths.kanso_config_dir()) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    let index = LauncherIndex::build(&paths.application_dirs(), &load_launcher_config(paths));
    let engine = SearchEngine {
        sources: LocalSources::load(paths, &config),
        usage: if config.history {
            Usage::load(paths)
        } else {
            Usage::default()
        },
        config,
        windows: vec![],
    };
    let mut results = engine.search(&index.items, paths.home_dir(), query);
    if let Some(job) = results.pending.take() {
        if let Some(browser) = results.browser {
            results
                .sections
                .push(kanso_launcher_core::model::LauncherSection {
                    title: "Translation".into(),
                    icon_name: None,
                    items: vec![browser],
                });
        } else {
            results = job.complete(paths.home_dir(), || false, false);
        }
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&results.sections).unwrap()
        );
    } else if results.sections.is_empty() {
        println!("{}", results.hint.as_deref().unwrap_or("No matches."));
    } else {
        for section in results.sections {
            println!("{}", section.title);
            for item in section.items {
                println!("  {}  {}", item.title, item.subtitle.unwrap_or_default());
            }
        }
    }
    ExitCode::SUCCESS
}

fn run_check(paths: &KansoLauncherPaths, json: bool) -> ExitCode {
    if let Err(err) = SearchConfig::load(&paths.kanso_config_dir()) {
        eprintln!("[FAIL] {err}");
        return ExitCode::FAILURE;
    }
    let mut cfg = load_launcher_config(paths);
    let hints = load_taskbar_hints(paths);
    let anchor = resolve_anchor_geometry(&cfg, &hints);
    let app_dirs = paths.application_dirs();
    let index = LauncherIndex::build(&app_dirs, &cfg);
    let pinned_metrics = PinnedBoardMetrics::for_launcher(&cfg);
    seed_default_pins_if_needed(&mut cfg, &index, pinned_metrics);
    let installed_pins = resolve_installed_pins(&cfg.pinned_items, &index);

    if json {
        let payload = serde_json::json!({
            "ok": true,
            "config_path": paths.launcher_config(),
            "sfwbar_config": paths.sfwbar_config(),
            "socket_path": paths.socket_path(),
            "config": cfg,
            "taskbar_hints": hints,
            "anchor_geometry": anchor,
            "app_count": index.items.len(),
            "category_count": index.categories.len(),
            "categories": index.categories,
            "default_grouping": cfg.default_grouping,
            "pinned_grid_enabled": cfg.pinned_grid_enabled,
            "pinned_count": installed_pins.len(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
    } else {
        println!(
            "[PASS] kanso-launcher check: apps={}, categories={}, pinned={}, grid={}, grouping={}, edge={}, bevel={}, size={}x{}",
            index.items.len(),
            index.categories.len(),
            installed_pins.len(),
            cfg.pinned_grid_enabled,
            cfg.default_grouping.as_str(),
            anchor.edge.as_str(),
            anchor.bevel_side.as_str(),
            cfg.width_px,
            cfg.height_px,
        );
        for cat in &index.categories {
            println!("  - {} ({}): {}", cat.label, cat.id.key(), cat.count);
        }
    }

    ExitCode::SUCCESS
}

fn run_list(
    paths: &KansoLauncherPaths,
    category_key: &str,
    query: Option<&str>,
    json: bool,
) -> ExitCode {
    let cfg = load_launcher_config(paths);
    let index = LauncherIndex::build(&paths.application_dirs(), &cfg);

    if let Some(q) = query.filter(|s| !s.trim().is_empty()) {
        let items = index.search(q);
        if json {
            let payload = serde_json::json!({
                "query": q,
                "count": items.len(),
                "items": items,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).unwrap_or_default()
            );
        } else {
            println!("Search: {:?} ({} apps)", q, items.len());
            for item in items {
                if let Some(sub) = item.subtitle.as_deref() {
                    println!("  {} [{}] — {}", item.title, item.id, sub);
                } else {
                    println!("  {} [{}]", item.title, item.id);
                }
            }
        }
        return ExitCode::SUCCESS;
    }

    let cat_id = CategoryId::from_key(category_key);
    let items = index.items_for_category(&cat_id);

    if json {
        let payload = serde_json::json!({
            "category": cat_id.key(),
            "count": items.len(),
            "categories": index.categories,
            "items": items,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
    } else {
        println!("Category: {} ({} apps)", cat_id.key(), items.len());
        for item in items {
            if let Some(sub) = item.subtitle.as_deref() {
                println!("  {} [{}] — {}", item.title, item.id, sub);
            } else {
                println!("  {} [{}]", item.title, item.id);
            }
        }
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_toggle_reply_is_not_replayed() {
        use std::io::{BufRead, BufReader};
        let home = tempfile::tempdir().unwrap();
        let paths = KansoLauncherPaths::new(Some(home.path().to_owned()));
        let socket = paths.socket_path();
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        let accept = listener.try_clone().unwrap();
        let worker = thread::spawn(move || {
            let mut reader = BufReader::new(accept.accept().unwrap().0);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(matches!(
                serde_json::from_str(&line).unwrap(),
                IpcRequest::Toggle { .. }
            ));
        });
        assert_eq!(
            run_ipc_with_autostart(
                &paths,
                None,
                IpcRequest::Toggle {
                    output: None,
                    category: None,
                    mode: None
                }
            ),
            ExitCode::FAILURE
        );
        worker.join().unwrap();
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn launch_fallback_requires_definite_non_delivery() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("launcher.sock");
        let send = || run_launch(&socket, "editor.desktop".into(), Some("new-window".into()));
        assert_eq!(send(), ExitCode::from(3));
        let listener = UnixListener::bind(&socket).unwrap();
        let worker = thread::spawn(move || {
            for reply in [
                Some(serde_json::json!({"ok":false, "visible":false, "message":LAUNCH_UNHANDLED})),
                None,
                Some(serde_json::json!({"ok":false, "visible":false, "message":"spawn error"})),
                Some(serde_json::json!({"ok":true, "visible":false})),
            ] {
                let (mut client, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&client).read_line(&mut line).unwrap();
                assert_eq!(
                    serde_json::from_str::<IpcRequest>(&line).unwrap(),
                    IpcRequest::Launch {
                        desktop_id: "editor.desktop".into(),
                        action: Some("new-window".into())
                    }
                );
                if let Some(reply) = reply {
                    writeln!(client, "{reply}").unwrap();
                }
            }
        });
        assert_eq!(send(), ExitCode::from(3));
        assert_eq!(send(), ExitCode::from(4));
        assert_eq!(send(), ExitCode::FAILURE);
        assert_eq!(send(), ExitCode::SUCCESS);
        worker.join().unwrap();
    }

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
