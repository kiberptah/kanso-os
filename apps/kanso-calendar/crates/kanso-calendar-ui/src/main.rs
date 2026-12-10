mod calendar_canvas;
mod extrude;
mod glint;
mod layer_shell;
mod style;
mod window;

use clap::Parser;
use kanso_calendar_core::paths::KansoCalendarPaths;
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(
    name = "kanso-calendar-daemon",
    version,
    about = "Resident hidden GTK3/layer-shell daemon for Kanso OS Calendar"
)]
struct DaemonCli {
    /// Override home directory (useful for isolated testing)
    #[arg(long)]
    home: Option<PathBuf>,

    /// Immediately show the calendar flyout once initialized
    #[arg(long)]
    show_on_start: bool,
}

fn main() -> ExitCode {
    let cli = DaemonCli::parse();
    let paths = match cli.home {
        Some(h) => {
            let runtime = env::var_os("XDG_RUNTIME_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| h.join(".runtime"));
            KansoCalendarPaths::from_roots(
                h.join(".config"),
                h.join(".local").join("state"),
                runtime,
            )
        }
        None => KansoCalendarPaths::detect(),
    };
    window::run_daemon(paths, cli.show_on_start)
}
