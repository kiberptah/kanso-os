use kanso_launcher_core::model::{LaunchAction, LauncherItem};
use kanso_launcher_core::power::resolve_power_command;
use kanso_launcher_core::restart::{
    build_restart_match_spec, collect_target_pids, view_matches_spec, ProcSnapshot,
    RestartMatchSpec,
};
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const GRACEFUL_EXIT_TIMEOUT: Duration = Duration::from_millis(1500);
const FORCE_KILL_TIMEOUT: Duration = Duration::from_millis(500);
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(50);
const WAYFIRE_IPC_TIMEOUT: Duration = Duration::from_millis(500);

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

/// Closes all windows and terminates all running processes belonging to `item`
/// (gracefully via Wayfire IPC / `flatpak kill` / `SIGTERM`, escalating to `SIGKILL`
/// for stubborn stragglers), then opens `item` fresh on a background thread so the
/// launcher UI never blocks.
pub fn restart_item(item: LauncherItem) {
    let builder = thread::Builder::new().name("kanso-restart".to_string());
    if let Err(err) = builder.spawn(move || {
        restart_item_blocking(&item);
    }) {
        eprintln!("[kanso-launcher] failed to spawn restart thread: {err}");
    }
}

fn restart_item_blocking(item: &LauncherItem) {
    let spec = build_restart_match_spec(item);

    // 1. Terminate Flatpak sandbox cleanly when applicable.
    if let Some(ref flatpak_id) = spec.flatpak_id {
        let _ = Command::new("flatpak")
            .args(["kill", flatpak_id])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    // 2. Ask Wayfire to close matching windows and collect their owning PIDs.
    let wayfire_pids = close_matching_wayfire_views(&spec);

    // 3. Find all matching user processes (and their descendants), excluding protected/self/ancestors.
    let procs = scan_user_processes(spec.appimage_id.is_some());
    let mut target_pids = collect_target_pids(&procs, &spec, &wayfire_pids, std::process::id());

    // 4. Send SIGTERM and wait briefly for clean shutdown so single-instance locks release.
    if !target_pids.is_empty() {
        send_signal(&target_pids, libc::SIGTERM);
        wait_for_pids_exit(&mut target_pids, GRACEFUL_EXIT_TIMEOUT);

        // 5. Escalate to SIGKILL for any hung/stubborn processes.
        if !target_pids.is_empty() {
            send_signal(&target_pids, libc::SIGKILL);
            wait_for_pids_exit(&mut target_pids, FORCE_KILL_TIMEOUT);
        }
    }

    // 6. Launch a fresh instance.
    if let Err(err) = launch_item(item) {
        eprintln!(
            "[kanso-launcher] restart launch failed for '{}': {err}",
            item.id
        );
    }
}

fn send_signal(pids: &[u32], signal: libc::c_int) {
    for &pid in pids {
        if let Ok(raw_pid) = libc::pid_t::try_from(pid) {
            if raw_pid > 1 {
                // SAFETY: `kill` is called on validated user-owned PIDs > 1 with standard POSIX signals.
                unsafe {
                    libc::kill(raw_pid, signal);
                }
            }
        }
    }
}

fn wait_for_pids_exit(pids: &mut Vec<u32>, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        pids.retain(|&pid| is_pid_alive(pid));
        if pids.is_empty() || Instant::now() >= deadline {
            break;
        }
        thread::sleep(EXIT_POLL_INTERVAL);
    }
}

fn is_pid_alive(pid: u32) -> bool {
    let stat_path = format!("/proc/{pid}/stat");
    let Ok(stat) = fs::read_to_string(stat_path) else {
        return false;
    };
    // Treat zombies ('Z' / 'X') as already exited so they never stall restart.
    if let Some(rparen) = stat.rfind(')') {
        if let Some(state) = stat[rparen + 1..].split_whitespace().next() {
            if state == "Z" || state == "X" {
                return false;
            }
        }
    }
    true
}

fn scan_user_processes(read_appimage_env: bool) -> Vec<ProcSnapshot> {
    // SAFETY: `geteuid` has no preconditions and always succeeds.
    let my_uid = unsafe { libc::geteuid() };
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        if pid <= 1 {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.uid() != my_uid {
            continue;
        }

        let ppid = read_proc_ppid(&path).unwrap_or(0);
        let comm = fs::read_to_string(path.join("comm"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let exe = fs::read_link(path.join("exe")).ok().map(|p| {
            let s = p.to_string_lossy().into_owned();
            s.strip_suffix(" (deleted)").unwrap_or(&s).to_string()
        });
        let cmdline = fs::read(path.join("cmdline"))
            .map(|bytes| {
                bytes
                    .split(|&b| b == 0)
                    .filter(|seg| !seg.is_empty())
                    .map(|seg| String::from_utf8_lossy(seg).into_owned())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let appimage_env = if read_appimage_env {
            read_proc_env_var(&path, "APPIMAGE")
        } else {
            None
        };

        out.push(ProcSnapshot {
            pid,
            ppid,
            comm,
            exe,
            cmdline,
            appimage_env,
        });
    }
    out
}

fn read_proc_ppid(proc_dir: &Path) -> Option<u32> {
    let stat = fs::read_to_string(proc_dir.join("stat")).ok()?;
    let rparen = stat.rfind(')')?;
    stat[rparen + 1..]
        .split_whitespace()
        .nth(1)?
        .parse::<u32>()
        .ok()
}

fn read_proc_env_var(proc_dir: &Path, key: &str) -> Option<String> {
    let bytes = fs::read(proc_dir.join("environ")).ok()?;
    let prefix = format!("{key}=");
    for seg in bytes.split(|&b| b == 0) {
        if let Ok(text) = std::str::from_utf8(seg) {
            if let Some(val) = text.strip_prefix(&prefix) {
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn discover_wayfire_socket() -> Option<PathBuf> {
    if let Some(sock) = env::var_os("WAYFIRE_SOCKET").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(sock);
        if path.exists() {
            return Some(path);
        }
    }
    let runtime_dir = env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            // SAFETY: `geteuid` always succeeds.
            let uid = unsafe { libc::geteuid() };
            PathBuf::from(format!("/run/user/{uid}"))
        });
    let entries = fs::read_dir(runtime_dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let s = name.to_string_lossy();
        if s.starts_with("wayfire-") && s.ends_with(".socket") {
            return Some(entry.path());
        }
    }
    None
}

fn wayfire_ipc_call(stream: &mut UnixStream, method: &str, data: Value) -> Option<Value> {
    let payload = json!({ "method": method, "data": data }).to_string();
    let len = u32::try_from(payload.len()).ok()?;
    stream.write_all(&len.to_le_bytes()).ok()?;
    stream.write_all(payload.as_bytes()).ok()?;
    stream.flush().ok()?;

    let mut hdr = [0u8; 4];
    stream.read_exact(&mut hdr).ok()?;
    let resp_len = u32::from_le_bytes(hdr) as usize;
    if resp_len == 0 || resp_len > 8 * 1024 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; resp_len];
    stream.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

fn close_matching_wayfire_views(spec: &RestartMatchSpec) -> Vec<u32> {
    let Some(sock_path) = discover_wayfire_socket() else {
        return Vec::new();
    };
    let Ok(mut stream) = UnixStream::connect(&sock_path) else {
        return Vec::new();
    };
    let _ = stream.set_read_timeout(Some(WAYFIRE_IPC_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WAYFIRE_IPC_TIMEOUT));

    let Some(resp) = wayfire_ipc_call(&mut stream, "window-rules/list-views", json!({})) else {
        return Vec::new();
    };
    let Some(views) = resp.as_array() else {
        return Vec::new();
    };

    let mut matched_view_ids = Vec::new();
    let mut matched_pids = Vec::new();
    for view in views {
        let Some(app_id) = view.get("app-id").and_then(Value::as_str) else {
            continue;
        };
        if !view_matches_spec(app_id, spec) {
            continue;
        }
        if let Some(id) = view.get("id").and_then(Value::as_i64) {
            matched_view_ids.push(id);
        }
        if let Some(pid) = view
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok())
        {
            if pid > 1 {
                matched_pids.push(pid);
            }
        }
    }

    for view_id in matched_view_ids {
        let _ = wayfire_ipc_call(
            &mut stream,
            "window-rules/close-view",
            json!({ "id": view_id }),
        );
    }

    matched_pids
}

pub fn spawn_detached(argv: &[String], working_dir: Option<&str>) -> Result<(), String> {
    if argv.is_empty() {
        return Err("cannot spawn empty command".to_string());
    }

    let freetype_props = read_freetype_properties_from_env_d();
    let locale_env = read_locale_env_from_env_d();

    // Prefer a detached transient systemd user scope so launched apps get their
    // own cgroup/session scope independent of kanso-launcher.
    // Explicitly inject the latest FREETYPE_PROPERTIES and locale variables from
    // ~/.config/environment.d/{60-kanso-fonts,65-kanso-locale}.conf because
    // `--scope` inherits the caller's environment rather than the systemd user manager's.
    let mut sd = Command::new("systemd-run");
    sd.args(["--user", "--scope", "--quiet", "--"]);
    sd.args(argv);
    apply_workdir(&mut sd, working_dir);
    apply_freetype_env(&mut sd, freetype_props.as_deref());
    apply_locale_env(&mut sd, locale_env.as_deref());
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
    apply_locale_env(&mut direct, locale_env.as_deref());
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

fn apply_locale_env(cmd: &mut Command, vars: Option<&[(String, String)]>) {
    let Some(pairs) = vars else {
        return;
    };
    let mut has_language = false;
    for (k, v) in pairs {
        if k == "LANGUAGE" {
            has_language = true;
        }
        cmd.env(k, v);
    }
    if !has_language {
        cmd.env_remove("LANGUAGE");
    }
}

fn environment_d_conf_path(filename: &str) -> Option<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("environment.d").join(filename));
    }
    env::var_os("HOME").filter(|v| !v.is_empty()).map(|home| {
        PathBuf::from(home)
            .join(".config/environment.d")
            .join(filename)
    })
}

fn read_freetype_properties_from_env_d() -> Option<String> {
    let path = environment_d_conf_path("60-kanso-fonts.conf")?;
    let text = fs::read_to_string(path).ok()?;
    parse_env_var(&text, "FREETYPE_PROPERTIES")
}

fn read_locale_env_from_env_d() -> Option<Vec<(String, String)>> {
    let path = environment_d_conf_path("65-kanso-locale.conf")?;
    let text = fs::read_to_string(path).ok()?;
    let pairs = parse_locale_env_vars(&text);
    (!pairs.is_empty()).then_some(pairs)
}

fn is_allowed_locale_env_key(key: &str) -> bool {
    matches!(
        key,
        "LANG"
            | "LANGUAGE"
            | "LC_ADDRESS"
            | "LC_IDENTIFICATION"
            | "LC_MEASUREMENT"
            | "LC_MONETARY"
            | "LC_NAME"
            | "LC_NUMERIC"
            | "LC_PAPER"
            | "LC_TELEPHONE"
            | "LC_TIME"
    )
}

fn parse_locale_env_vars(content: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if !is_allowed_locale_env_key(key) {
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
            out.push((key.to_string(), val.to_string()));
        }
    }
    out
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

    #[test]
    fn parses_locale_env_vars_from_environment_d() {
        let sample = "\
# Kanso OS — User locale environment
LANG=en_US.UTF-8
LC_TIME=de_DE.UTF-8
LC_NUMERIC=\"en_SE.UTF-8\"
IGNORED_VAR=foo
";
        assert_eq!(
            parse_locale_env_vars(sample),
            vec![
                ("LANG".to_string(), "en_US.UTF-8".to_string()),
                ("LC_TIME".to_string(), "de_DE.UTF-8".to_string()),
                ("LC_NUMERIC".to_string(), "en_SE.UTF-8".to_string()),
            ]
        );
    }
}
