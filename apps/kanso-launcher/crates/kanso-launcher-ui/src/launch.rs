use kanso_launcher_core::model::{LaunchAction, LauncherItem};
use kanso_launcher_core::power::resolve_power_command;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// Launches a `LauncherItem` completely detached from the launcher daemon so
/// restarting or stopping `kanso-launcher` never terminates user applications.
pub fn launch_item(item: &LauncherItem) -> Result<(), String> {
    match &item.action {
        LaunchAction::ExecCommand { argv, working_dir } => {
            if argv.is_empty() {
                return Err(format!("item '{}' has empty command", item.id));
            }
            spawn_detached(argv, working_dir.as_deref())
        }
        LaunchAction::CopyText { .. } => {
            Err("clipboard/copy actions are planned for a future milestone".to_string())
        }
        LaunchAction::SessionPower { verb } => {
            let argv = resolve_power_command(verb)
                .ok_or_else(|| format!("unknown session power action '{verb}'"))?;
            spawn_detached(&argv, None)
        }
    }
}

pub fn spawn_detached(argv: &[String], working_dir: Option<&str>) -> Result<(), String> {
    if argv.is_empty() {
        return Err("cannot spawn empty command".to_string());
    }

    // Prefer a detached transient systemd user scope so launched apps get their
    // own cgroup/session scope independent of kanso-launcher.
    let mut sd = Command::new("systemd-run");
    sd.args(["--user", "--scope", "--quiet", "--"]);
    sd.args(argv);
    apply_workdir(&mut sd, working_dir);
    sd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid() is async-signal-safe and called in the child before exec.
    unsafe {
        sd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    if sd.spawn().is_ok() {
        return Ok(());
    }

    // Fallback: spawn directly in a new session via setsid().
    let mut direct = Command::new(&argv[0]);
    direct.args(&argv[1..]);
    apply_workdir(&mut direct, working_dir);
    direct
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid() is async-signal-safe and called in the child before exec.
    unsafe {
        direct.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    direct
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("failed to launch '{}': {err}", argv[0]))
}

fn apply_workdir(cmd: &mut Command, working_dir: Option<&str>) {
    if let Some(dir) = working_dir.filter(|s| !s.trim().is_empty()) {
        let p = Path::new(dir);
        if p.is_dir() {
            cmd.current_dir(p);
        }
    }
}
