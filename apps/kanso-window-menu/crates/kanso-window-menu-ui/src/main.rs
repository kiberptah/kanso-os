mod layer_shell;
mod style;
mod window;

use clap::Parser;
use kanso_window_menu_core::paths::KansoWindowMenuPaths;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(
    name = "kanso-window-menu-daemon",
    version,
    about = "Kanso OS Resident Acrylic Window Header Context Menu Daemon"
)]
struct Args {
    /// Override home directory (useful for isolated testing)
    #[arg(long)]
    home: Option<PathBuf>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let mut paths = KansoWindowMenuPaths::resolve();
    if let Some(home) = args.home {
        paths.home = home;
    }

    match window::run_daemon(paths) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("kanso-window-menu-daemon: {err}");
            ExitCode::from(1)
        }
    }
}
