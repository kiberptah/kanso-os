mod extrude;
mod layer_shell;
mod pulse;
mod style;
mod window;

use clap::Parser;
use kanso_volume_core::paths::KansoVolumePaths;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(
    name = "kanso-volume-daemon",
    version,
    about = "Kanso OS Volume Controller resident GTK3 / gtk-layer-shell / libpulse daemon"
)]
struct DaemonCli {
    /// Override home directory (useful for isolated testing)
    #[arg(long)]
    home: Option<PathBuf>,

    /// Immediately show the volume popup once initialized
    #[arg(long)]
    show_on_start: bool,
}

fn main() -> ExitCode {
    let cli = DaemonCli::parse();
    let paths = KansoVolumePaths::new(cli.home);

    match window::run_daemon(paths, cli.show_on_start) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("[FAIL] {err}");
            ExitCode::FAILURE
        }
    }
}
