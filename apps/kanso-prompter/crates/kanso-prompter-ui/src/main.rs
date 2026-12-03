mod dbus_service;
mod dialog;
mod style;

use clap::{Parser, Subcommand};
use kanso_prompter_core::blank_password::has_blank_password;
use kanso_prompter_core::paths::{KansoPrompterPaths, DBUS_SERVICE_PATH};
use kanso_prompter_core::secret_exchange::run_self_test;
use serde::Serialize;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc;

#[derive(Parser, Debug)]
#[command(
    name = "kanso-prompter",
    version,
    about = "Kanso OS Standalone D-Bus-Activated Secret Service Prompter (GTK3 / Rust)"
)]
struct Cli {
    /// Seconds of inactivity before the D-Bus service exits automatically (0 disables auto-exit)
    #[arg(long, default_value_t = 30)]
    idle_timeout: u64,

    /// Replace an existing owner of org.gnome.keyring.SystemPrompter
    #[arg(short, long)]
    replace: bool,

    /// Headless summary of resolved service configuration without owning D-Bus or opening a window
    #[arg(long)]
    dry_run: bool,

    /// Override home directory (useful for isolated testing)
    #[arg(long)]
    home: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run headless self-checks (sx-aes-1 crypto, theme paths, D-Bus activation unit)
    Check {
        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// One-shot startup helper that silently unlocks an unencrypted/new Login keyring on blank-password accounts
    UnlockBlank {
        /// Report what would happen without calling D-Bus
        #[arg(long)]
        dry_run: bool,

        /// Maximum milliseconds to wait for org.freedesktop.secrets on session startup
        #[arg(long, default_value_t = 4000)]
        timeout_ms: u64,
    },

    /// Open an interactive Acrylic preview dialog locally without D-Bus
    Demo {
        /// Prompt style to preview: unlock, create, or confirm
        #[arg(long, default_value = "unlock")]
        mode: String,
    },
}

#[derive(Serialize)]
struct CheckReport {
    ok: bool,
    bus_name: &'static str,
    object_path: &'static str,
    sx_aes_1_self_test: bool,
    theme_mode: &'static str,
    tokens_css: String,
    tokens_css_exists: bool,
    dbus_service_path: &'static str,
    dbus_service_installed: bool,
    blank_password_account: bool,
}

fn run_check(paths: &KansoPrompterPaths, json: bool) -> ExitCode {
    let crypto_ok = run_self_test().is_ok();
    let active_tokens = paths.active_tokens_css();
    let report = CheckReport {
        ok: crypto_ok,
        bus_name: dbus_service::PROMPTER_BUS_NAME,
        object_path: dbus_service::PROMPTER_OBJECT_PATH,
        sx_aes_1_self_test: crypto_ok,
        theme_mode: paths.read_theme_mode().as_str(),
        tokens_css: active_tokens.display().to_string(),
        tokens_css_exists: active_tokens.is_file(),
        dbus_service_path: DBUS_SERVICE_PATH,
        dbus_service_installed: KansoPrompterPaths::dbus_service_installed(),
        blank_password_account: has_blank_password(),
    };

    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(err) => {
                eprintln!("kanso-prompter: failed to serialize JSON report: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        println!(
            "[{}] sx-aes-1 crypto round-trip self-test",
            if report.sx_aes_1_self_test {
                "PASS"
            } else {
                "FAIL"
            }
        );
        println!(
            "[INFO] D-Bus service: {} at {}",
            report.bus_name, report.object_path
        );
        println!(
            "[INFO] Activation file: {} (installed={})",
            report.dbus_service_path, report.dbus_service_installed
        );
        println!(
            "[INFO] Theme: {} ({}, exists={})",
            report.theme_mode, report.tokens_css, report.tokens_css_exists
        );
        println!(
            "[INFO] Blank-password account: {}",
            report.blank_password_account
        );
    }

    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = match cli.home {
        Some(home) => KansoPrompterPaths::from_home(home),
        None => KansoPrompterPaths::from_env(),
    };

    match cli.command {
        Some(Commands::Check { json }) => return run_check(&paths, json),
        Some(Commands::UnlockBlank {
            dry_run,
            timeout_ms,
        }) => {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    eprintln!("kanso-prompter: failed to build Tokio runtime: {err}");
                    return ExitCode::FAILURE;
                }
            };
            return match rt.block_on(dbus_service::run_unlock_blank(dry_run, timeout_ms)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("kanso-prompter unlock-blank: {err}");
                    ExitCode::FAILURE
                }
            };
        }
        Some(Commands::Demo { mode }) => {
            return match dialog::run_demo(&mode, paths) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("kanso-prompter demo: {err}");
                    ExitCode::FAILURE
                }
            };
        }
        None => {}
    }

    if cli.dry_run {
        println!(
            "[DRY-RUN] would serve {} at {} (idle_timeout={}s, replace={}, theme={})",
            dbus_service::PROMPTER_BUS_NAME,
            dbus_service::PROMPTER_OBJECT_PATH,
            cli.idle_timeout,
            cli.replace,
            paths.read_theme_mode().as_str(),
        );
        return ExitCode::SUCCESS;
    }

    let (ui_tx, ui_rx) = mpsc::channel();
    let idle_timeout = cli.idle_timeout;
    let replace = cli.replace;

    let dbus_thread = std::thread::Builder::new()
        .name("kanso-prompter-dbus".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|e| format!("failed to build Tokio runtime: {e}"))?;
            let res = rt.block_on(dbus_service::run_dbus_service(
                ui_tx.clone(),
                idle_timeout,
                replace,
            ));
            let _ = ui_tx.send(dialog::UiCommand::Shutdown);
            res
        });

    let dbus_handle = match dbus_thread {
        Ok(h) => h,
        Err(err) => {
            eprintln!("kanso-prompter: failed to spawn D-Bus thread: {err}");
            return ExitCode::FAILURE;
        }
    };

    dialog::run_ui_loop(ui_rx, paths);

    match dbus_handle.join() {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(err)) => {
            eprintln!("kanso-prompter: {err}");
            ExitCode::FAILURE
        }
        Err(_) => {
            eprintln!("kanso-prompter: D-Bus worker thread panicked");
            ExitCode::FAILURE
        }
    }
}
