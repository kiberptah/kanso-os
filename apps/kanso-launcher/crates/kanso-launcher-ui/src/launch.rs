use kanso_launcher_core::model::{LaunchAction, LauncherItem};
use kanso_launcher_core::power::resolve_power_command;
use std::env;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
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

    let freetype_props = read_freetype_properties_from_env_d();

    // Prefer a detached transient systemd user scope so launched apps get their
    // own cgroup/session scope independent of kanso-launcher.
    // Explicitly inject the latest FREETYPE_PROPERTIES from ~/.config/environment.d/60-kanso-fonts.conf
    // because `--scope` inherits the caller's environment rather than the systemd user manager's.
    let mut sd = Command::new("systemd-run");
    sd.args(["--user", "--scope", "--quiet", "--"]);
    sd.args(argv);
    apply_workdir(&mut sd, working_dir);
    apply_freetype_env(&mut sd, freetype_props.as_deref());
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
    apply_freetype_env(&mut direct, freetype_props.as_deref());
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

fn apply_freetype_env(cmd: &mut Command, props: Option<&str>) {
    if let Some(val) = props {
        cmd.env("FREETYPE_PROPERTIES", val);
    }
}

fn freetype_env_conf_path() -> Option<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("environment.d/60-kanso-fonts.conf"));
    }
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".config/environment.d/60-kanso-fonts.conf"))
}

fn read_freetype_properties_from_env_d() -> Option<String> {
    let path = freetype_env_conf_path()?;
    let text = fs::read_to_string(path).ok()?;
    parse_env_var(&text, "FREETYPE_PROPERTIES")
}

fn parse_env_var(content: &str, key: &str) -> Option<String> {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k.trim() != key {
            continue;
        }
        let mut val = v.trim();
        if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            val = &val[1..val.len() - 1];
        }
        if !val.is_empty() {
            return Some(val.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quoted_freetype_properties_from_environment_d() {
        let sample = "\
# Kanso OS — FreeType rendering properties
FREETYPE_PROPERTIES=\"truetype:interpreter-version=40 autofitter:no-stem-darkening=0\"
";
        assert_eq!(
            parse_env_var(sample, "FREETYPE_PROPERTIES").as_deref(),
            Some("truetype:interpreter-version=40 autofitter:no-stem-darkening=0")
        );
        assert_eq!(parse_env_var(sample, "OTHER_KEY"), None);
    }
}
