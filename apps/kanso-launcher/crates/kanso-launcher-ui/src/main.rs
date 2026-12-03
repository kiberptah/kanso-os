mod launch;
mod layer_shell;
mod style;
mod window;

use clap::{Parser, Subcommand};
use kanso_launcher_core::category::CategoryId;
use kanso_launcher_core::config::load_launcher_config;
use kanso_launcher_core::ipc::{send_request, IpcRequest};
use kanso_launcher_core::paths::KansoLauncherPaths;
use kanso_launcher_core::provider::LauncherIndex;
use kanso_launcher_core::taskbar::{load_taskbar_hints, resolve_anchor_geometry};
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Parser, Debug)]
#[command(
    name = "kanso-launcher",
    version,
    about = "Kanso OS Taskbar-Attached Windows-Style Launcher (GTK3 / gtk-layer-shell / Rust)"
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

        /// Reserved for future launcher modes (e.g. "clipboard")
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
        Some(Commands::Daemon { show_on_start }) => {
            match window::run_daemon(paths, show_on_start) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("[FAIL] {err}");
                    ExitCode::FAILURE
                }
            }
        }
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
        Some(Commands::Check { json }) => run_check(&paths, json),
        Some(Commands::List {
            category,
            query,
            json,
        }) => run_list(&paths, &category, query.as_deref(), json),
    }
}

fn run_ipc_with_autostart(
    paths: &KansoLauncherPaths,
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

    // Daemon is not running yet -> spawn it detached and open directly (or wait & send).
    let exe = match env::current_exe() {
        Ok(p) => p,
        Err(err) => {
            eprintln!("[FAIL] cannot resolve kanso-launcher executable: {err}");
            return ExitCode::FAILURE;
        }
    };

    let mut argv = vec![exe.to_string_lossy().into_owned()];
    if let Some(home) = home_override {
        argv.push("--home".to_string());
        argv.push(home.to_string_lossy().into_owned());
    }
    argv.push("daemon".to_string());

    if let Err(err) = launch::spawn_detached(&argv, None) {
        eprintln!("[FAIL] failed to autostart kanso-launcher daemon: {err}");
        return ExitCode::FAILURE;
    }

    let deadline = Instant::now() + Duration::from_millis(2000);
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(25));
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
        "[FAIL] timed out waiting for kanso-launcher daemon at {}",
        sock.display()
    );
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

fn run_check(paths: &KansoLauncherPaths, json: bool) -> ExitCode {
    let cfg = load_launcher_config(paths);
    let hints = load_taskbar_hints(paths);
    let anchor = resolve_anchor_geometry(&cfg, &hints);
    let app_dirs = paths.application_dirs();
    let index = LauncherIndex::build(&app_dirs, &cfg);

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
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
    } else {
        println!(
            "[PASS] kanso-launcher check: apps={}, categories={}, edge={}, size={}x{}, layout={:?}, default_category={}",
            index.items.len(),
            index.categories.len(),
            anchor.edge.as_str(),
            cfg.width_px,
            cfg.height_px,
            cfg.layout_mode,
            cfg.default_category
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
