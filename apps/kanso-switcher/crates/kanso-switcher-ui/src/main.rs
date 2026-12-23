mod capture;
mod horizontal;
mod layer_shell;
mod native_panel;
mod style;
mod ui_common;
mod vertical;
mod window;

use clap::Parser;
use kanso_switcher_core::paths::KansoSwitcherPaths;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(
    name = "kanso-switcher-daemon",
    version,
    about = "Kanso OS Window Switcher resident GTK3 / gtk-layer-shell daemon"
)]
struct DaemonCli {
    /// Override home directory (useful for isolated testing)
    #[arg(long)]
    home: Option<PathBuf>,

    /// Immediately show the switcher interactively once initialized
    #[arg(long)]
    show_on_start: bool,
}

fn main() -> ExitCode {
    let cli = DaemonCli::parse();
    let paths = KansoSwitcherPaths::new(cli.home);

    match window::run_daemon(paths, cli.show_on_start) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("[FAIL] {err}");
            ExitCode::FAILURE
        }
    }
}
