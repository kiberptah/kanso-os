mod activation;
mod dbus;
mod extrude;
mod layer_shell;
mod style;
mod wayfire;
mod window;

use clap::Parser;
use kanso_notifications_core::paths::KansoNotificationPaths;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "kanso-notifications-daemon",
    version,
    about = "Kanso OS Native Acrylic Notification Daemon & Center"
)]
struct Args {
    /// Immediately show the Notification Center on startup
    #[arg(long)]
    show_on_start: bool,

    /// Override HOME directory
    #[arg(long)]
    home: Option<PathBuf>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let paths = KansoNotificationPaths::new(args.home);
    match window::run_daemon(paths, args.show_on_start) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
