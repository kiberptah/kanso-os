mod dialog;
mod style;
mod thumbnail;

use clap::{Parser, Subcommand};
use dialog::{
    show_error_dialog, show_open_dialog, show_uninstall_dialog, OpenDialogChoice, OpenDialogInput,
};
use kanso_appimage_core::format::format_bytes;
use kanso_appimage_core::inspect::{inspect_appimage, shared_lib_installed, AppImageKind};
use kanso_appimage_core::manager::{
    find_existing_for_metadata, find_integrated_by_binary_path, find_integrated_by_query,
    install_appimage, install_inspected_appimage, list_integrated, prune_orphans, run_health_check,
    spawn_appimage_detached, spawn_appimage_once_detached, uninstall_appimage, uninstall_record,
    InstallOptions, IntegratedAppSummary,
};
use kanso_appimage_core::paths::KansoAppImagePaths;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "kanso-appimage",
    version,
    about = "Kanso OS Native AppImage MIME Handler, Integrator & Thumbnailer"
)]
struct Cli {
    /// Headless summary of resolved paths, runtime checks, and integrated AppImages without opening a window
    #[arg(long)]
    dry_run: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Default MIME handler: launches already-integrated AppImages directly or prompts Run Once / Integrate
    Open {
        /// Path to the .AppImage file
        file: PathBuf,
        /// Always display the prompt dialog even if the file is already integrated
        #[arg(long)]
        prompt: bool,
        /// Optional arguments forwarded to the AppImage when launched
        #[arg(trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Safely inspect an AppImage's metadata and embedded icon without executing it
    Inspect {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Review and add a new AppImage without launching it or replacing an installation
    AddToLauncher { file: PathBuf },
    /// Integrate (or update) an AppImage headlessly via CLI
    Install {
        file: PathBuf,
        /// Copy into ~/Applications instead of moving the original file
        #[arg(long)]
        copy: bool,
        /// Do not launch the AppImage after integrating
        #[arg(long)]
        no_launch: bool,
        #[arg(long)]
        json: bool,
    },
    /// Ensure executable bit and run an AppImage detached without integrating
    Run {
        file: PathBuf,
        #[arg(trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Move a managed AppImage to Trash and remove its launcher entry and icon
    Uninstall {
        target: String,
        /// Show an Acrylic GTK3 confirmation dialog before uninstalling
        #[arg(long)]
        gui: bool,
        #[arg(long)]
        json: bool,
    },
    /// List all Kanso-integrated AppImages
    List {
        #[arg(long)]
        json: bool,
    },
    /// Remove orphaned desktop entries and icons for AppImages deleted from ~/Applications
    Prune {
        #[arg(long)]
        quiet: bool,
        #[arg(long)]
        json: bool,
    },
    /// Headless tumbler thumbnailer entry point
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
        #[arg(long, default_value = "open")]
        mode: String,
    },
}

#[derive(Serialize)]
struct InspectJson<'a> {
    source_path: &'a PathBuf,
    file_name: &'a str,
    file_size_bytes: u64,
    kind: AppImageKind,
    payload_offset: u64,
    app_key: &'a str,
    app_id: &'a str,
    display_name: &'a str,
    version: Option<&'a str>,
    comment: Option<&'a str>,
    desktop_member: Option<&'a str>,
    has_icon: bool,
    icon_source_member: Option<&'a str>,
    icon_format: Option<&'static str>,
    existing_integration_id: Option<String>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = KansoAppImagePaths::from_env();

    if cli.dry_run {
        return cmd_dry_run(&paths);
    }

    let Some(cmd) = cli.command else {
        return cmd_check(&paths, false);
    };

    match cmd {
        Command::Open { file, prompt, args } => cmd_open(&paths, &file, prompt, &args),
        Command::Inspect { file, json } => cmd_inspect(&paths, &file, json),
        Command::AddToLauncher { file } => {
            kanso_ui::file_picker::enable_portal();
            match review_launcher_add(&paths, &file) {
                Ok(true) => ExitCode::SUCCESS,
                Ok(false) => ExitCode::from(3),
                Err(error) => {
                    eprintln!("kanso-appimage: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Install {
            file,
            copy,
            no_launch,
            json,
        } => cmd_install(&paths, &file, !copy, no_launch, json),
        Command::Run { file, args } => cmd_run(&file, &args),
        Command::Uninstall { target, gui, json } => cmd_uninstall(&paths, &target, gui, json),
        Command::List { json } => cmd_list(&paths, json),
        Command::Prune { quiet, json } => cmd_prune(&paths, quiet, json),
        Command::Thumbnail {
            input,
            output,
            size,
        } => cmd_thumbnail(&input, &output, size),
        Command::Check { json } => cmd_check(&paths, json),
        Command::Demo { mode } => cmd_demo(&paths, &mode),
    }
}

fn cmd_dry_run(paths: &KansoAppImagePaths) -> ExitCode {
    let report = run_health_check(paths);
    println!("kanso-appimage dry-run:");
    println!(
        "  applications_dir    : {}",
        report.applications_dir.display()
    );
    println!(
        "  desktop_entries_dir : {}",
        report.desktop_entries_dir.display()
    );
    println!(
        "  managed_icons_dir   : {}",
        report.managed_icons_dir.display()
    );
    println!("  theme_mode          : {}", report.theme_mode);
    println!(
        "  active_tokens_css   : {}",
        report.active_tokens_css.display()
    );
    println!("  fuse2_available     : {}", report.fuse2_available);
    println!("  fuse3_available     : {}", report.fuse3_available);
    println!("  unsquashfs          : {}", report.unsquashfs_available);
    println!("  integrated_count    : {}", report.integrated_count);
    println!("  orphaned_count      : {}", report.orphaned_count);
    ExitCode::SUCCESS
}

fn cmd_check(paths: &KansoAppImagePaths, json: bool) -> ExitCode {
    let report = run_health_check(paths);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())
        );
    } else {
        println!(
            "kanso-appimage check: {}",
            if report.ok { "OK" } else { "FAILED" }
        );
        println!("  fuse2 (libfuse.so.2) : {}", report.fuse2_available);
        println!("  fuse3 (libfuse3.so)  : {}", report.fuse3_available);
        println!("  unsquashfs           : {}", report.unsquashfs_available);
        println!("  bsdtar               : {}", report.bsdtar_available);
        println!(
            "  desktop handler      : {} ({})",
            report.desktop_handler_installed, report.desktop_handler_path
        );
        println!(
            "  thumbnailer          : {} ({})",
            report.thumbnailer_installed, report.thumbnailer_path
        );
        println!(
            "  system mimeapps      : {} ({})",
            report.system_mimeapps_installed, report.system_mimeapps_path
        );
        println!(
            "  auto-prune units     : {} ({})",
            report.prune_units_installed, report.prune_path_unit
        );
        println!("  theme mode           : {}", report.theme_mode);
        println!(
            "  integrated apps      : {} ({} orphaned)",
            report.integrated_count, report.orphaned_count
        );
    }

    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn review_launcher_add(paths: &KansoAppImagePaths, file: &Path) -> Result<bool, String> {
    use kanso_appimage_core::manager::LauncherReview;
    let review = dialog::with_activity(paths, "Inspecting AppImage…", None, || {
        LauncherReview::inspect(file)
    })?;
    if find_existing_for_metadata(paths, &review.meta).is_some() {
        return Err("Already registered. Open the AppImage to review an update.".into());
    }
    let Some((name, icon)) = dialog::show_launcher_review(paths, &review.meta)? else {
        return Ok(false);
    };
    dialog::with_activity(paths, "Adding to Launcher…", None, || {
        review.add(paths, &name, icon)
    })?;
    Ok(true)
}

fn cmd_open(
    paths: &KansoAppImagePaths,
    file: &Path,
    force_prompt: bool,
    args: &[String],
) -> ExitCode {
    // If the user opened an already-integrated AppImage in ~/Applications/, launch directly.
    if !force_prompt && find_integrated_by_binary_path(paths, file).is_some() {
        return match spawn_appimage_detached(file, args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("kanso-appimage: {err}");
                show_error_dialog(paths, "Failed to launch AppImage", &err);
                ExitCode::FAILURE
            }
        };
    }

    let meta = match dialog::with_activity(paths, "Inspecting AppImage…", None, || {
        inspect_appimage(file)
    }) {
        Ok(m) => m,
        Err(err) => {
            eprintln!("kanso-appimage: {err}");
            show_error_dialog(paths, "Cannot open AppImage", &err);
            return ExitCode::FAILURE;
        }
    };

    let existing = find_existing_for_metadata(paths, &meta);
    let canon_apps = fs::canonicalize(paths.applications_storage_dir())
        .unwrap_or_else(|_| paths.applications_storage_dir());
    let canon_src = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let already_in_apps = canon_src.starts_with(&canon_apps);
    let fuse2_ok = shared_lib_installed(&["libfuse.so.2"]);

    let input = OpenDialogInput::from_metadata(&meta, already_in_apps, existing.as_ref(), fuse2_ok);

    let choice = match show_open_dialog(paths, &input) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("kanso-appimage: {err}");
            return ExitCode::FAILURE;
        }
    };

    match choice {
        OpenDialogChoice::Cancel => ExitCode::SUCCESS,
        OpenDialogChoice::RunOnce => match spawn_appimage_once_detached(file, args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("kanso-appimage: {err}");
                show_error_dialog(paths, "Failed to launch AppImage", &err);
                ExitCode::FAILURE
            }
        },
        OpenDialogChoice::IntegrateAndRun { move_source } => {
            match dialog::with_activity(
                paths,
                "Integrating AppImage…",
                Some("AppImage integrated"),
                || install_inspected_appimage(paths, &meta, InstallOptions { move_source }),
            ) {
                Ok(report) => {
                    if !report.cleanup_warnings.is_empty() {
                        show_error_dialog(
                            paths,
                            "Integrated with files left in place",
                            &report.cleanup_warnings.join("\n"),
                        );
                    }
                    match spawn_appimage_detached(&report.appimage_path, args) {
                        Ok(()) => ExitCode::SUCCESS,
                        Err(err) => {
                            eprintln!("kanso-appimage: {err}");
                            show_error_dialog(paths, "Integrated, but launch failed", &err);
                            ExitCode::FAILURE
                        }
                    }
                }
                Err(err) => {
                    eprintln!("kanso-appimage: {err}");
                    show_error_dialog(paths, "Failed to integrate AppImage", &err);
                    ExitCode::FAILURE
                }
            }
        }
    }
}

fn cmd_inspect(paths: &KansoAppImagePaths, file: &Path, json: bool) -> ExitCode {
    let meta = match inspect_appimage(file) {
        Ok(m) => m,
        Err(err) => {
            eprintln!("kanso-appimage: {err}");
            return ExitCode::FAILURE;
        }
    };
    let existing = find_existing_for_metadata(paths, &meta);

    if json {
        let payload = InspectJson {
            source_path: &meta.source_path,
            file_name: &meta.file_name,
            file_size_bytes: meta.file_size_bytes,
            kind: meta.kind,
            payload_offset: meta.payload_offset,
            app_key: &meta.app_key,
            app_id: &meta.app_id,
            display_name: &meta.display_name,
            version: meta.version.as_deref(),
            comment: meta.comment.as_deref(),
            desktop_member: meta.desktop_member.as_deref(),
            has_icon: meta.icon.is_some(),
            icon_source_member: meta.icon.as_ref().map(|i| i.source_member.as_str()),
            icon_format: meta.icon.as_ref().map(|i| i.format.extension()),
            existing_integration_id: existing.map(|e| e.id),
        };
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
        );
    } else {
        println!("Name        : {}", meta.display_name);
        if let Some(ref ver) = meta.version {
            println!("Version     : {ver}");
        }
        if let Some(ref c) = meta.comment {
            println!("Comment     : {c}");
        }
        println!("App ID      : {}", meta.app_id);
        println!(
            "Type        : {} (offset {})",
            meta.kind.label(),
            meta.payload_offset
        );
        println!("Size        : {}", format_bytes(meta.file_size_bytes));
        println!(
            "Desktop     : {}",
            meta.desktop_member.as_deref().unwrap_or("<none>")
        );
        println!(
            "Icon        : {}",
            meta.icon
                .as_ref()
                .map(|i| format!(
                    "{} ({}, {} bytes)",
                    i.source_member,
                    i.format.extension(),
                    i.bytes.len()
                ))
                .unwrap_or_else(|| "<none>".to_string())
        );
        if let Some(ex) = existing {
            println!("Existing    : {} ({})", ex.id, ex.appimage_path.display());
        }
    }

    ExitCode::SUCCESS
}

fn cmd_install(
    paths: &KansoAppImagePaths,
    file: &Path,
    move_source: bool,
    no_launch: bool,
    json: bool,
) -> ExitCode {
    let report = match install_appimage(paths, file, InstallOptions { move_source }) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("kanso-appimage: {err}");
            return ExitCode::FAILURE;
        }
    };

    for warning in &report.cleanup_warnings {
        eprintln!("kanso-appimage: {warning}");
    }
    if !no_launch {
        if let Err(err) = spawn_appimage_detached(&report.appimage_path, &[]) {
            eprintln!("kanso-appimage: integrated but failed to launch: {err}");
            return ExitCode::FAILURE;
        }
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())
        );
    } else {
        println!(
            "{} '{}' ({})",
            if report.updated_existing {
                "Updated"
            } else {
                "Integrated"
            },
            report.name,
            report.id
        );
        println!("  AppImage : {}", report.appimage_path.display());
        println!("  Desktop  : {}", report.desktop_path.display());
        if let Some(ref icon) = report.icon_path {
            println!("  Icon     : {}", icon.display());
        }
        if let Some(path) = &report.removed_previous_binary {
            println!("  Moved to Trash: {}", path.display());
        }
    }

    ExitCode::SUCCESS
}

fn cmd_run(file: &Path, args: &[String]) -> ExitCode {
    match spawn_appimage_once_detached(file, args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("kanso-appimage: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_uninstall(paths: &KansoAppImagePaths, target: &str, gui: bool, json: bool) -> ExitCode {
    if gui {
        let Some(record) = find_integrated_by_query(paths, target) else {
            let msg = format!("No Kanso-integrated AppImage matching '{target}' was found.");
            eprintln!("kanso-appimage: {msg}");
            show_error_dialog(paths, "AppImage not found", &msg);
            return ExitCode::FAILURE;
        };
        match show_uninstall_dialog(paths, &record) {
            Ok(true) => match dialog::with_activity(
                paths,
                "Removing AppImage…",
                Some("AppImage removed"),
                || uninstall_record(paths, &record),
            ) {
                Ok(rep) => {
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&rep).unwrap_or_else(|_| "{}".to_string())
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("kanso-appimage: {err}");
                    show_error_dialog(paths, "Uninstall failed", &err);
                    ExitCode::FAILURE
                }
            },
            Ok(false) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("kanso-appimage: {err}");
                ExitCode::FAILURE
            }
        }
    } else {
        match uninstall_appimage(paths, target) {
            Ok(rep) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&rep).unwrap_or_else(|_| "{}".to_string())
                    );
                } else {
                    println!("Uninstalled '{}' ({})", rep.name, rep.id);
                    if let Some(path) = &rep.removed_appimage {
                        println!("Moved to Trash: {}", path.display());
                    }
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("kanso-appimage: {err}");
                ExitCode::FAILURE
            }
        }
    }
}

fn cmd_list(paths: &KansoAppImagePaths, json: bool) -> ExitCode {
    let items = list_integrated(paths);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".to_string())
        );
    } else if items.is_empty() {
        println!("No Kanso-integrated AppImages found.");
    } else {
        for item in &items {
            let status = if item.binary_exists { "ok" } else { "orphaned" };
            let ver = item
                .version
                .as_deref()
                .map(|v| format!(" v{}", v.trim_start_matches('v')))
                .unwrap_or_default();
            println!(
                "{}{ver}  [{}]  ({status})  {}",
                item.name,
                item.id,
                item.appimage_path.display()
            );
        }
    }
    ExitCode::SUCCESS
}

fn cmd_prune(paths: &KansoAppImagePaths, quiet: bool, json: bool) -> ExitCode {
    let report = prune_orphans(paths);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())
        );
    } else if !quiet {
        if report.pruned.is_empty() {
            println!("No orphaned AppImage entries found.");
        } else {
            for item in &report.pruned {
                println!("Pruned orphaned AppImage '{}' ({})", item.name, item.id);
            }
        }
    }
    ExitCode::SUCCESS
}

fn cmd_thumbnail(input: &Path, output: &Path, size: i32) -> ExitCode {
    match thumbnail::render_appimage_thumbnail(input, output, size) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("kanso-appimage thumbnail: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_demo(paths: &KansoAppImagePaths, mode: &str) -> ExitCode {
    match mode {
        "uninstall" => {
            let fake = IntegratedAppSummary {
                id: "obsidian-12345678".to_string(),
                app_key: "obsidian".to_string(),
                name: "Obsidian".to_string(),
                version: Some("1.8.0".to_string()),
                comment: Some("Knowledge base".to_string()),
                appimage_path: paths
                    .applications_storage_dir()
                    .join("Obsidian-1.8.0.AppImage"),
                desktop_path: paths.desktop_file_for_id("obsidian-12345678"),
                icon_path: None,
                binary_exists: true,
            };
            match show_uninstall_dialog(paths, &fake) {
                Ok(confirmed) => {
                    println!("demo uninstall: confirmed={confirmed}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("kanso-appimage demo: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        other => {
            let existing = (other == "update").then(|| IntegratedAppSummary {
                id: "obsidian-12345678".to_string(),
                app_key: "obsidian".to_string(),
                name: "Obsidian".to_string(),
                version: Some("1.7.4".to_string()),
                comment: None,
                appimage_path: paths
                    .applications_storage_dir()
                    .join("Obsidian-1.7.4.AppImage"),
                desktop_path: paths.desktop_file_for_id("obsidian-12345678"),
                icon_path: None,
                binary_exists: true,
            });
            let input = OpenDialogInput {
                display_name: "Obsidian",
                version: Some("1.8.0"),
                comment: Some("A powerful knowledge base on top of local Markdown files"),
                file_name: "Obsidian-1.8.0.AppImage",
                file_size_bytes: 124_151_398,
                kind: AppImageKind::Type2,
                icon: None,
                already_in_applications: false,
                existing_match: existing.as_ref(),
                fuse2_available: true,
            };
            match show_open_dialog(paths, &input) {
                Ok(choice) => {
                    println!("demo {other}: choice={choice:?}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("kanso-appimage demo: {err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}
