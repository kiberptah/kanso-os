mod dialog;
mod style;
mod thumbnail;

use clap::{Parser, Subcommand};
use dialog::{show_demo_dialog, show_open_flow, show_uninstall_flow};
use kanso_flatpak_core::manager::{
    default_install_scope, find_installed_app, launch_flatpak_app_detached, list_installed_apps,
    list_remotes, run_health_check, CancelHandle, InstallScope,
};
use kanso_flatpak_core::paths::KansoFlatpakPaths;
use kanso_flatpak_core::target::{
    execute_install, execute_uninstall, inspect_target, InspectOptions, InspectedTarget,
};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "kanso-flatpak",
    version,
    about = "Kanso OS Native Flatpak & Flathub MIME/URI Handler, Installer & Thumbnailer"
)]
struct Cli {
    /// Headless summary of resolved paths, runtime checks, remotes, and installed Flatpaks
    #[arg(long)]
    dry_run: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Default MIME & URI handler for .flatpakref, .flatpak, .flatpakrepo, flatpak+https://, and appstream://
    Open {
        /// File path or URI to open
        target: String,
    },
    /// Safely inspect a Flatpak file, URI, or app ID without installing or executing anything
    Inspect {
        target: String,
        /// Do not perform network requests (Flathub API / flatpak remote-info)
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        json: bool,
    },
    /// Install a Flatpak app or add a repository headlessly via CLI
    Install {
        target: String,
        /// Install for current user only (~/.local/share/flatpak)
        #[arg(long, conflicts_with = "system")]
        user: bool,
        /// Install system-wide (/var/lib/flatpak)
        #[arg(long, conflicts_with = "user")]
        system: bool,
        /// Force reinstall if already installed
        #[arg(long)]
        reinstall: bool,
        /// Do not launch the app after installing
        #[arg(long)]
        no_launch: bool,
        #[arg(long)]
        json: bool,
    },
    /// Uninstall an installed Flatpak application
    Uninstall {
        app_id: String,
        #[arg(long, conflicts_with = "system")]
        user: bool,
        #[arg(long, conflicts_with = "user")]
        system: bool,
        /// Also delete user application data under ~/.var/app/<app_id>
        #[arg(long)]
        delete_data: bool,
        /// Show an Acrylic GTK3 confirmation and progress dialog
        #[arg(long)]
        gui: bool,
        #[arg(long)]
        json: bool,
    },
    /// List installed Flatpak applications
    List {
        #[arg(long, conflicts_with = "system")]
        user: bool,
        #[arg(long, conflicts_with = "user")]
        system: bool,
        #[arg(long)]
        json: bool,
    },
    /// List configured Flatpak remotes across system and user installations
    Remotes {
        #[arg(long)]
        json: bool,
    },
    /// Headless tumbler thumbnailer entry point for .flatpak single-file bundles
    Thumbnail {
        #[arg(short, long)]
        input: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
        #[arg(short, long, default_value_t = 128)]
        size: i32,
    },
    /// Headless runtime & asset verification (requires no display server)
    Check {
        #[arg(long)]
        json: bool,
    },
    /// Open an interactive Acrylic dialog preview locally
    Demo {
        /// Preview mode: inspecting | install | installed | update | repo | uninstall | error
        #[arg(long, default_value = "install")]
        mode: String,
    },
}

#[derive(Serialize)]
struct CliActionResult {
    ok: bool,
    action: &'static str,
    target: String,
    scope: InstallScope,
}

fn scope_from_flags(user: bool, system: bool) -> Option<InstallScope> {
    if user {
        Some(InstallScope::User)
    } else if system {
        Some(InstallScope::System)
    } else {
        None
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = KansoFlatpakPaths::from_env();

    if cli.dry_run {
        return cmd_dry_run(&paths);
    }

    let Some(cmd) = cli.command else {
        return cmd_check(&paths, false);
    };

    match cmd {
        Command::Open { target } => cmd_open(&paths, &target),
        Command::Inspect {
            target,
            offline,
            json,
        } => cmd_inspect(&paths, &target, offline, json),
        Command::Install {
            target,
            user,
            system,
            reinstall,
            no_launch,
            json,
        } => cmd_install(
            &paths,
            &target,
            scope_from_flags(user, system),
            reinstall,
            no_launch,
            json,
        ),
        Command::Uninstall {
            app_id,
            user,
            system,
            delete_data,
            gui,
            json,
        } => cmd_uninstall(
            &paths,
            &app_id,
            scope_from_flags(user, system),
            delete_data,
            gui,
            json,
        ),
        Command::List { user, system, json } => cmd_list(scope_from_flags(user, system), json),
        Command::Remotes { json } => cmd_remotes(json),
        Command::Thumbnail {
            input,
            output,
            size,
        } => cmd_thumbnail(&input, &output, size),
        Command::Check { json } => cmd_check(&paths, json),
        Command::Demo { mode } => cmd_demo(&paths, &mode),
    }
}

fn cmd_dry_run(paths: &KansoFlatpakPaths) -> ExitCode {
    let report = run_health_check(paths);
    println!("kanso-flatpak dry-run:");
    println!("  flatpak_available   : {}", report.flatpak_available);
    println!(
        "  flatpak_version     : {}",
        report.flatpak_version.as_deref().unwrap_or("<missing>")
    );
    println!("  curl_available      : {}", report.curl_available);
    println!(
        "  flathub_configured  : {}",
        report.flathub_remote_configured
    );
    println!("  default_scope       : {}", report.default_scope.label());
    println!("  theme_mode          : {}", report.theme_mode);
    println!(
        "  active_tokens_css   : {}",
        report.active_tokens_css.display()
    );
    println!("  remotes_count       : {}", report.remotes_count);
    println!("  installed_apps      : {}", report.installed_apps_count);
    ExitCode::SUCCESS
}

fn cmd_check(paths: &KansoFlatpakPaths, json: bool) -> ExitCode {
    let report = run_health_check(paths);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())
        );
    } else {
        println!(
            "kanso-flatpak check: {}",
            if report.ok { "OK" } else { "FAILED" }
        );
        println!(
            "  flatpak              : {} ({})",
            report.flatpak_available,
            report.flatpak_version.as_deref().unwrap_or("not installed")
        );
        println!("  curl (HTTPS)         : {}", report.curl_available);
        println!(
            "  flathub remote       : {}",
            report.flathub_remote_configured
        );
        println!("  flathub system seed  : {}", report.flathub_seed_available);
        println!("  default scope        : {}", report.default_scope.label());
        println!(
            "  desktop handler      : {} ({})",
            report.desktop_handler_installed, report.desktop_handler_path
        );
        println!(
            "  thumbnailer          : {} ({})",
            report.thumbnailer_installed, report.thumbnailer_path
        );
        println!(
            "  system mimeapps      : {} (wired={}, {})",
            report.system_mimeapps_installed, report.mimeapps_wired, report.system_mimeapps_path
        );
        println!("  theme mode           : {}", report.theme_mode);
        println!(
            "  remotes / apps       : {} remote(s), {} installed app(s)",
            report.remotes_count, report.installed_apps_count
        );
    }
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn cmd_open(paths: &KansoFlatpakPaths, target: &str) -> ExitCode {
    match show_open_flow(paths, target) {
        Ok(_) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("kanso-flatpak: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_inspect(paths: &KansoFlatpakPaths, target: &str, offline: bool, json: bool) -> ExitCode {
    let inspected = match inspect_target(paths, target, InspectOptions { offline }) {
        Ok(i) => i,
        Err(err) => {
            eprintln!("kanso-flatpak: {err}");
            return ExitCode::FAILURE;
        }
    };

    if json {
        let view = inspected.to_json_view();
        println!(
            "{}",
            serde_json::to_string_pretty(&view).unwrap_or_else(|_| "{}".to_string())
        );
        return ExitCode::SUCCESS;
    }

    match inspected {
        InspectedTarget::App(app) => {
            println!("Type         : {}", app.kind.label());
            println!("Name         : {}", app.display_name);
            println!("App ID       : {}", app.app_id);
            if let Some(ref v) = app.version {
                println!("Version      : {v}");
            }
            println!("Branch       : {}", app.branch);
            if let Some(ref s) = app.summary {
                println!("Summary      : {s}");
            }
            if let Some(ref d) = app.developer_name {
                println!("Developer    : {d}");
            }
            if let Some(ref ver) = app.verification {
                println!("Verification : {}", ver.label);
            }
            println!(
                "Remote       : {} ({})",
                app.remote_name,
                if app.remote_configured {
                    "configured"
                } else {
                    "new"
                }
            );
            if let Some(ref dl) = app.download_size {
                println!("Download     : {dl}");
            }
            if let Some(ref inst) = app.installed_size {
                println!("Installed    : {inst}");
            }
            if let Some(ref rt) = app.runtime {
                println!("Runtime      : {rt}");
            }
            if !app.sandbox.is_empty() {
                println!("Sandbox      : {}", app.sandbox.headline);
            }
            if let Some(ref ex) = app.existing_install {
                println!(
                    "Existing     : {} ({}, {})",
                    ex.name,
                    ex.scope.label(),
                    ex.version.as_deref().unwrap_or("installed")
                );
            }
            println!(
                "Icon         : {}",
                app.icon
                    .as_ref()
                    .map(|i| format!("{} ({} bytes)", i.source, i.bytes.len()))
                    .unwrap_or_else(|| "<none>".to_string())
            );
        }
        InspectedTarget::Repo(repo) => {
            println!("Type         : {}", repo.kind.label());
            println!("Title        : {}", repo.title);
            println!("Remote Name  : {}", repo.remote_name);
            println!("URL          : {}", repo.url);
            if let Some(ref c) = repo.comment {
                println!("Comment      : {c}");
            }
            println!(
                "GPG Key      : {}",
                if repo.has_gpg_key { "yes" } else { "no" }
            );
            if !repo.configured_scopes.is_empty() {
                let s: Vec<&str> = repo.configured_scopes.iter().map(|sc| sc.label()).collect();
                println!("Configured   : {}", s.join(", "));
            }
        }
    }

    ExitCode::SUCCESS
}

fn cmd_install(
    paths: &KansoFlatpakPaths,
    raw_target: &str,
    scope_override: Option<InstallScope>,
    reinstall: bool,
    no_launch: bool,
    json: bool,
) -> ExitCode {
    let inspected = match inspect_target(paths, raw_target, InspectOptions { offline: false }) {
        Ok(t) => t,
        Err(err) => {
            eprintln!("kanso-flatpak: {err}");
            return ExitCode::FAILURE;
        }
    };

    let scope = scope_override.unwrap_or(match &inspected {
        InspectedTarget::App(a) => a.preferred_scope,
        InspectedTarget::Repo(r) => r.preferred_scope,
    });

    let cancel = CancelHandle::new();
    let res = execute_install(&inspected, scope, reinstall, &cancel, |upd| {
        if !json {
            eprintln!("  {}", upd.status);
        }
    });

    if let Err(err) = res {
        eprintln!("kanso-flatpak: {err}");
        return ExitCode::FAILURE;
    }

    match &inspected {
        InspectedTarget::App(app) => {
            if !no_launch && !app.is_runtime {
                let _ = launch_flatpak_app_detached(&app.app_id, Some(&app.branch), Some(scope));
            }
            if json {
                let payload = CliActionResult {
                    ok: true,
                    action: "install",
                    target: app.app_id.clone(),
                    scope,
                };
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
                );
            } else {
                println!(
                    "Installed '{}' ({}) [{}]",
                    app.display_name,
                    app.app_id,
                    scope.label()
                );
            }
        }
        InspectedTarget::Repo(repo) => {
            if json {
                let payload = CliActionResult {
                    ok: true,
                    action: "remote-add",
                    target: repo.remote_name.clone(),
                    scope,
                };
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
                );
            } else {
                println!(
                    "Added repository '{}' ({}) [{}]",
                    repo.title,
                    repo.remote_name,
                    scope.label()
                );
            }
        }
    }

    ExitCode::SUCCESS
}

fn cmd_uninstall(
    paths: &KansoFlatpakPaths,
    app_id: &str,
    scope_override: Option<InstallScope>,
    delete_data: bool,
    gui: bool,
    json: bool,
) -> ExitCode {
    if gui {
        return match show_uninstall_flow(paths, app_id, scope_override) {
            Ok(_) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("kanso-flatpak: {err}");
                ExitCode::FAILURE
            }
        };
    }

    let Some(app) = find_installed_app(app_id, scope_override) else {
        eprintln!("kanso-flatpak: No installed Flatpak app matching '{app_id}' was found.");
        return ExitCode::FAILURE;
    };
    let scope = scope_override.unwrap_or(app.scope);
    let cancel = CancelHandle::new();

    match execute_uninstall(&app.app_id, scope, delete_data, &cancel, |upd| {
        if !json {
            eprintln!("  {}", upd.status);
        }
    }) {
        Ok(_) => {
            if json {
                let payload = CliActionResult {
                    ok: true,
                    action: "uninstall",
                    target: app.app_id,
                    scope,
                };
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
                );
            } else {
                println!(
                    "Uninstalled '{}' ({}) [{}]",
                    app.name,
                    app.app_id,
                    scope.label()
                );
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("kanso-flatpak: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_list(scope_filter: Option<InstallScope>, json: bool) -> ExitCode {
    let apps = list_installed_apps(scope_filter);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&apps).unwrap_or_else(|_| "[]".to_string())
        );
    } else if apps.is_empty() {
        println!("No Flatpak applications installed.");
    } else {
        for app in &apps {
            let ver = app
                .version
                .as_deref()
                .map(|v| format!(" v{}", v.trim_start_matches('v')))
                .unwrap_or_default();
            let sz = app
                .installed_size
                .as_deref()
                .map(|s| format!("  ({s})"))
                .unwrap_or_default();
            println!(
                "{}{ver}  [{}]  {} · {}{sz}",
                app.name,
                app.app_id,
                app.scope.label(),
                app.origin
            );
        }
    }
    ExitCode::SUCCESS
}

fn cmd_remotes(json: bool) -> ExitCode {
    let remotes = list_remotes();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&remotes).unwrap_or_else(|_| "[]".to_string())
        );
    } else if remotes.is_empty() {
        println!(
            "No Flatpak remotes configured (default scope: {}).",
            default_install_scope().label()
        );
    } else {
        for r in &remotes {
            let state = if r.disabled { "disabled" } else { "enabled" };
            println!(
                "{}  ({})  [{} · {}]  {}",
                r.name,
                r.title,
                r.scope.label(),
                state,
                r.url
            );
        }
    }
    ExitCode::SUCCESS
}

fn cmd_thumbnail(input: &Path, output: &Path, size: i32) -> ExitCode {
    match thumbnail::render_flatpak_thumbnail(input, output, size) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("kanso-flatpak thumbnail: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_demo(paths: &KansoFlatpakPaths, mode: &str) -> ExitCode {
    match show_demo_dialog(paths, mode) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("kanso-flatpak demo: {err}");
            ExitCode::FAILURE
        }
    }
}
