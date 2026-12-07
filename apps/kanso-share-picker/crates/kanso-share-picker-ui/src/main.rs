mod capture;
mod picker;
mod style;

use clap::Parser;
use kanso_share_picker_core::icon::DesktopAppIndex;
use kanso_share_picker_core::layout::{compute_arrangement_rects, compute_grid_layout};
use kanso_share_picker_core::paths::KansoSharePickerPaths;
use kanso_share_picker_core::protocol::{ParsedSources, PickerState};
use std::io::{self, Read};
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "kanso-share-picker",
    version,
    about = "Kanso OS Native Acrylic Screen & Window Share Picker for xdg-desktop-portal-wlr"
)]
struct Cli {
    /// Headless self-check (no Wayland/X11 display required)
    #[arg(long)]
    check: bool,

    /// Parse candidate sources and compute layout without launching GTK
    #[arg(long)]
    dry_run: bool,

    /// Use built-in multi-monitor + multi-window sample input (with --dry-run)
    #[arg(long)]
    sample: bool,

    /// Headlessly echo the Nth parsed source verbatim to stdout (with --dry-run)
    #[arg(long)]
    select_index: Option<usize>,

    /// Launch live interactive picker directly from current Wayfire monitors and windows
    #[arg(long)]
    demo: bool,

    /// Optional prompt text (accepted for dmenu compatibility)
    #[arg(short = 'p', long = "prompt")]
    prompt: Option<String>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = KansoSharePickerPaths::discover();

    if cli.check {
        return run_check(&paths);
    }

    if cli.dry_run {
        return run_dry_run(&paths, cli.sample, cli.select_index);
    }

    if cli.demo {
        return match picker::run_picker(&paths, None, true) {
            Ok(Some(line)) => {
                println!("{line}");
                ExitCode::SUCCESS
            }
            Ok(None) => ExitCode::from(1),
            Err(err) => {
                eprintln!("kanso-share-picker: {err}");
                ExitCode::from(2)
            }
        };
    }

    // Standard xdg-desktop-portal-wlr (chooser_type=dmenu) mode: read candidates from stdin.
    let mut raw_stdin = String::new();
    if let Err(err) = io::stdin().read_to_string(&mut raw_stdin) {
        eprintln!("kanso-share-picker: failed to read stdin: {err}");
        return ExitCode::from(2);
    }

    let sources = ParsedSources::parse_xdpw_stdin(&raw_stdin);
    if sources.is_empty() {
        return ExitCode::from(1);
    }

    match picker::run_picker(&paths, Some(sources), false) {
        Ok(Some(line)) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Ok(None) => ExitCode::from(1),
        Err(err) => {
            eprintln!("kanso-share-picker: {err}");
            ExitCode::from(2)
        }
    }
}

fn run_check(paths: &KansoSharePickerPaths) -> ExitCode {
    let index = DesktopAppIndex::build(&paths.application_dirs());
    let sample = ParsedSources::sample();
    let state = PickerState::new(sample.clone());
    let layout = compute_grid_layout(
        state.active_tab,
        state.visible_ids_for_active_tab().len(),
        sample.windows.len(),
        sample.monitors.len(),
        1920,
        1080,
    );
    let rects = compute_arrangement_rects(&sample.monitors, 520.0, 88.0, 6.0);

    let report = serde_json::json!({
        "status": "ok",
        "theme_mode": format!("{:?}", paths.read_theme_mode()),
        "tokens_css_exists": paths.active_tokens_css().is_file() || paths.tokens_css().is_file(),
        "typography_css_exists": paths.typography_css().is_file(),
        "desktop_entries_indexed": index.desktop_count(),
        "sample_monitors": sample.monitors.len(),
        "sample_windows": sample.windows.len(),
        "sample_dialog_width": layout.dialog_width,
        "sample_arrangement_rects": rects.len(),
        "default_selection": state.confirm_raw_line(),
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())
    );
    ExitCode::SUCCESS
}

fn run_dry_run(
    paths: &KansoSharePickerPaths,
    use_sample: bool,
    select_index: Option<usize>,
) -> ExitCode {
    let mut sources = if use_sample {
        ParsedSources::sample()
    } else {
        let mut raw = String::new();
        if let Err(err) = io::stdin().read_to_string(&mut raw) {
            eprintln!("kanso-share-picker: failed to read stdin: {err}");
            return ExitCode::from(2);
        }
        ParsedSources::parse_xdpw_stdin(&raw)
    };

    let index = DesktopAppIndex::build(&paths.application_dirs());
    for win in &mut sources.windows {
        if win.app_name.is_empty() && !win.app_id.is_empty() {
            if let Some(name) = index.resolve_display_name(&win.app_id) {
                win.app_name = name;
            }
        }
    }

    if let Some(idx) = select_index {
        let mut all_raw: Vec<&str> = sources
            .monitors
            .iter()
            .map(|m| m.raw_line.as_str())
            .collect();
        all_raw.extend(sources.windows.iter().map(|w| w.raw_line.as_str()));
        if let Some(line) = all_raw.get(idx) {
            println!("{line}");
            return ExitCode::SUCCESS;
        }
        eprintln!(
            "kanso-share-picker: --select-index {idx} out of range (total {})",
            all_raw.len()
        );
        return ExitCode::from(1);
    }

    let state = PickerState::new(sources.clone());
    let layout = compute_grid_layout(
        state.active_tab,
        state.visible_ids_for_active_tab().len(),
        sources.windows.len(),
        sources.monitors.len(),
        1920,
        1080,
    );
    let summary = serde_json::json!({
        "dialog_title": sources.dialog_title(),
        "default_tab": state.active_tab,
        "has_both_tabs": sources.has_both_tabs(),
        "monitors": sources.monitors,
        "windows": sources.windows,
        "layout": layout,
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&summary).unwrap_or_else(|_| "{}".to_string())
    );
    ExitCode::SUCCESS
}
