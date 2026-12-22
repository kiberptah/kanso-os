mod extrude;
mod launch;
mod layer_shell;
mod pinned_ui;
mod style;
mod window;

use clap::Parser;
use kanso_launcher_core::paths::KansoLauncherPaths;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(
    name = "kanso-launcher-daemon",
    version,
    about = "Kanso OS Launcher resident GTK3 / gtk-layer-shell daemon"
)]
struct DaemonCli {
    /// Override home directory (useful for isolated testing)
    #[arg(long)]
    home: Option<PathBuf>,

    /// Immediately show the launcher once initialized
    #[arg(long)]
    show_on_start: bool,
}

fn main() -> ExitCode {
    let cli = DaemonCli::parse();
    // GTK3 reads this process setting when showing a native chooser.
    // Set it once before GTK or any worker threads start.
    launch::enable_file_portal();
    let paths = KansoLauncherPaths::new(cli.home);

    match window::run_daemon(paths, cli.show_on_start) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("[FAIL] {err}");
            ExitCode::FAILURE
        }
    }
}
