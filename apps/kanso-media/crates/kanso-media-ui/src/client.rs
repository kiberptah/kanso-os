//! A shortcut should only pay for a local socket write. Keep GTK and its
//! platform libraries out of this process, even on the first invocation.
use anyhow::{bail, ensure, Context, Result};
use kanso_media_core::{runtime, Options};
use std::{
    env,
    io::{Read, Write},
    os::unix::{net::UnixStream, process::CommandExt},
    process::Command,
    thread,
    time::Duration,
};

fn main() -> Result<()> {
    let action = std::env::args().nth(1).unwrap_or_else(|| "toggle".into());
    match action.as_str() {
        "--check" | "--dry-run" => {
            if action == "--check" {
                for program in [
                    "kanso-media-capture",
                    "parec",
                    "pactl",
                    "grim",
                    "slurp",
                    "satty",
                    "wl-copy",
                ] {
                    ensure!(
                        env::split_paths(&env::var_os("PATH").unwrap_or_default())
                            .any(|dir| dir.join(program).is_file()),
                        "Missing {program}"
                    );
                }
                let encoders = Command::new("ffmpeg")
                    .args(["-hide_banner", "-encoders"])
                    .output()?;
                let names = String::from_utf8_lossy(&encoders.stdout);
                for encoder in ["libx264", "libx264rgb", "aac", "png", "gif"] {
                    ensure!(
                        names
                            .lines()
                            .any(|line| line.split_whitespace().nth(1) == Some(encoder)),
                        "FFmpeg encoder unavailable: {encoder}"
                    );
                }
            }
            println!("{}", serde_json::to_string(&Options::read())?);
            return Ok(());
        }
        "--help" | "-h" => {
            println!("kanso-media [toggle|save|record|pause|mic-mute|status|lock|daemon|--check|--dry-run]");
            return Ok(());
        }
        "mic-mute" => {
            ensure!(
                Command::new("kanso-media-key")
                    .arg("mic-mute")
                    .status()?
                    .success(),
                "Could not mute microphone"
            );
            return Ok(());
        }
        "daemon" => {
            let executable = env::current_exe()?.with_file_name("kanso-media-daemon");
            return Err(Command::new(executable).exec().into());
        }
        "toggle" | "save" | "record" | "pause" | "status" | "lock" => {}
        _ => bail!("Unknown command. See kanso-media --help"),
    }
    let path = runtime()?.join("kanso-media.sock");
    let mut socket = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(_) if action == "lock" => return Ok(()),
        Err(_) if action == "status" => {
            println!("{{\"running\":false}}");
            return Ok(());
        }
        Err(_) => {
            ensure!(
                Command::new("systemctl")
                    .args(["--user", "start", "kanso-media.service"])
                    .status()?
                    .success(),
                "Cannot start Kanso Media"
            );
            let mut conn = None;
            for _ in 0..100 {
                if let Ok(s) = UnixStream::connect(&path) {
                    conn = Some(s);
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
            conn.context("Media service did not start")?
        }
    };
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.write_all(action.as_bytes())?;
    socket.shutdown(std::net::Shutdown::Write)?;
    let mut response = String::new();
    socket.read_to_string(&mut response)?;
    ensure!(!response.is_empty(), "No response from Media");
    if action == "status" {
        println!("{response}")
    }
    Ok(())
}
