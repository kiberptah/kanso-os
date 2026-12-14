use super::{launch_item, notify_failure};
use gtk::glib::find_program_in_path;
use kanso_launcher_core::model::{LaunchAction, LauncherItem};
use kanso_launcher_core::restart::{
    build_restart_match_spec, collect_target_pids, flatpak_info_args, flatpak_instance,
    process_identity, unwrap_command_argv, verified_instances, view_matches_spec, ProcSnapshot,
    RestartMatchSpec,
};
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

const GRACEFUL_EXIT_TIMEOUT: Duration = Duration::from_millis(1500);
const FORCE_KILL_TIMEOUT: Duration = Duration::from_millis(500);
const WAYFIRE_IPC_TIMEOUT: Duration = Duration::from_millis(500);
const IDENTITY_ERROR: &str = "Restart canceled. Could not verify the running application.";
const WINDOW_ERROR: &str = "Restart canceled. Could not check the application's windows.";
const STILL_RUNNING: &str = "Restart canceled. Finish closing the application and try again.";
const PORTAL_ERROR: &str =
    "Restart canceled. Run kanso-doctor to check the Flatpak document portal.";
const MISSING_APP: &str = "Restart canceled. Check that the application is still installed.";
type Check<T> = Result<T, &'static str>;

pub fn restart_item(item: LauncherItem) {
    static RESTART: Mutex<()> = Mutex::new(());
    let title = item.title.clone();
    if let Err(err) = thread::Builder::new()
        .name("kanso-restart".into())
        .spawn(move || {
            let Ok(_guard) = RESTART.try_lock() else {
                notify_failure(&item.title, "Another application restart is in progress.");
                return;
            };
            if let Err(reason) = stop_for_restart(&item) {
                notify_failure(&item.title, reason);
            } else {
                // Launch failures have their own journal entry and notification.
                let _ = launch_item(&item);
            }
        })
    {
        eprintln!("[kanso-launcher] restart worker: {err}");
        notify_failure(&title, "Could not start the restart operation.");
    }
}

fn probe(program: &str, args: &[String]) -> Option<String> {
    let output = Command::new("timeout")
        .args(["--kill-after=1s", "5s", program])
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn preflight(
    item: &LauncherItem,
    probe: impl Fn(&str, &[String]) -> Option<String>,
) -> Check<(RestartMatchSpec, Option<String>)> {
    let mut spec = build_restart_match_spec(item);
    let LaunchAction::ExecCommand { argv, .. } = &item.action else {
        return Err(MISSING_APP);
    };
    let effective = unwrap_command_argv(argv);
    argv.first()
        .and_then(find_program_in_path)
        .ok_or(MISSING_APP)?;
    let path = effective
        .first()
        .and_then(find_program_in_path)
        .ok_or(MISSING_APP)?;
    if !spec.exec_names.is_empty() {
        let canonical = path.canonicalize().map_err(|_| MISSING_APP)?;
        spec.exec_paths
            .push(canonical.to_string_lossy().into_owned());
    }
    if spec.interpreter.is_some() && spec.script_args.iter().any(|arg| !Path::new(arg).is_file()) {
        return Err(MISSING_APP);
    }
    if let Some(app) = &spec.flatpak_id {
        let args = flatpak_info_args(effective, app).ok_or(MISSING_APP)?;
        let deployment = probe("flatpak", &args).ok_or(MISSING_APP)?;
        if !deployment.starts_with(&format!("app/{app}/")) {
            return Err(MISSING_APP);
        }
        // Activate an idle portal and verify both its reply and its actual mount.
        // Never restart a shared service behind the backs of existing sandboxes.
        probe("kanso-doctor", &["--check-portal".into()]).ok_or(PORTAL_ERROR)?;
        return Ok((spec, Some(deployment.trim().to_owned())));
    }
    Ok((spec, None))
}

fn flatpak_ps() -> Check<String> {
    probe(
        "flatpak",
        &[
            "ps".into(),
            "--columns=application,instance,pid,arch,branch".into(),
        ],
    )
    .ok_or(IDENTITY_ERROR)
}

fn stop_for_restart(item: &LauncherItem) -> Check<()> {
    let (spec, deployment) = preflight(item, probe)?;
    let procs = scan_user_processes(spec.appimage_id.is_some())?;
    if let Some(deployment) = &deployment {
        if !verified_instances(&flatpak_ps()?, deployment, &procs) {
            return Err(IDENTITY_ERROR);
        }
    }

    let sock = discover_wayfire_socket().ok_or(WINDOW_ERROR)?;
    let mut stream = UnixStream::connect(sock).map_err(|_| WINDOW_ERROR)?;
    stream
        .set_read_timeout(Some(WAYFIRE_IPC_TIMEOUT))
        .map_err(|_| WINDOW_ERROR)?;
    stream
        .set_write_timeout(Some(WAYFIRE_IPC_TIMEOUT))
        .map_err(|_| WINDOW_ERROR)?;
    let views = list_windows(&mut stream)?;
    let owners: Vec<u32> = views
        .iter()
        .filter(|view| view_matches_spec(&view.app_id, &spec))
        .map(|view| view.pid)
        .collect();
    let pids = collect_target_pids(&procs, &spec, &owners, std::process::id());
    close_targets(&mut stream, &views, &pids, &procs, &spec)?;
    // Never target a newly arrived instance. Refuse to race its profile locks.
    if let (Some(app), Some(deployment)) = (&spec.flatpak_id, &deployment) {
        let latest = scan_user_processes(false)?;
        if latest
            .iter()
            .any(|p| flatpak_instance(&p.cgroup, app).is_some())
            || !verified_instances(&flatpak_ps()?, deployment, &latest)
        {
            return Err(STILL_RUNNING);
        }
    }
    Ok(())
}

fn target_windows(views: &[Window], pids: &[u32], spec: &RestartMatchSpec) -> Check<Vec<i64>> {
    let mut ids = Vec::new();
    for view in views {
        if pids.binary_search(&view.pid).is_ok() {
            ids.push(view.id);
        } else if view_matches_spec(&view.app_id, spec) {
            // Wayfire may report no PID for Xwayland views. A fresh same-app
            // window may also be a save prompt owned by a different process.
            return Err(IDENTITY_ERROR);
        }
    }
    Ok(ids)
}

fn close_targets(
    stream: &mut UnixStream,
    views: &[Window],
    pids: &[u32],
    procs: &[ProcSnapshot],
    spec: &RestartMatchSpec,
) -> Check<()> {
    let mut targets = procs
        .iter()
        .filter(|p| pids.binary_search(&p.pid).is_ok())
        .map(Target::pin)
        .collect::<Check<Vec<_>>>()?;

    // Ask the application first. Do not kill a window that refused to close or
    // replaced itself with a save prompt. Windowless and tray apps still get TERM.
    let open = target_windows(views, pids, spec)?;
    if !open.is_empty() {
        for id in open {
            wayfire_ipc_call(stream, "window-rules/close-view", json!({ "id": id }))
                .ok_or(WINDOW_ERROR)?;
        }
        wait_for_exit(&mut targets, GRACEFUL_EXIT_TIMEOUT);
    }
    for (signal, timeout) in [
        (libc::SIGTERM, GRACEFUL_EXIT_TIMEOUT),
        (libc::SIGKILL, FORCE_KILL_TIMEOUT),
    ] {
        if targets.is_empty() {
            break;
        }
        if !target_windows(&list_windows(stream)?, pids, spec)?.is_empty() {
            return Err(STILL_RUNNING);
        }
        for target in &targets {
            // Give the sandboxed app an opportunity to quit before its supervisor.
            if signal == libc::SIGTERM
                && spec.flatpak_id.is_some()
                && matches!(target.original.comm.as_str(), "bwrap" | "xdg-dbus-proxy")
            {
                continue;
            }
            target.signal(signal)?;
        }
        wait_for_exit(&mut targets, timeout);
    }
    if !targets.is_empty() {
        return Err(STILL_RUNNING);
    }
    Ok(())
}

struct Target<'a> {
    original: &'a ProcSnapshot,
    pidfd: OwnedFd,
}

impl<'a> Target<'a> {
    fn pin(original: &'a ProcSnapshot) -> Check<Self> {
        // SAFETY: Linux pidfd_open takes a PID and zero flags, and returns a fresh fd.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, original.pid, 0) };
        if fd < 0 {
            return Err(IDENTITY_ERROR);
        }
        // SAFETY: a successful pidfd_open transfers sole ownership of the fd.
        let pidfd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        let target = Self { original, pidfd };
        target.revalidate()?;
        Ok(target)
    }

    fn revalidate(&self) -> Check<()> {
        let current = read_process(self.original.pid, false).ok_or(IDENTITY_ERROR)?;
        if self.original.start_time != current.start_time
            || self.original.cgroup != current.cgroup
            || self.original.exe != current.exe
            || current.protected()
        {
            return Err(IDENTITY_ERROR);
        }
        Ok(())
    }

    fn exited(&self) -> bool {
        let mut poll = libc::pollfd {
            fd: self.pidfd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll is a single writable pollfd. A pidfd becomes readable on exit.
        unsafe {
            libc::poll(&mut poll, 1, 0) > 0 && poll.revents & (libc::POLLIN | libc::POLLHUP) != 0
        }
    }

    fn signal(&self, signal: libc::c_int) -> Check<()> {
        if self.exited() {
            return Ok(());
        }
        if let Err(error) = self.revalidate() {
            return if self.exited() { Ok(()) } else { Err(error) };
        }
        // SAFETY: this fd is pinned to the original process, even if its numeric PID
        // is reassigned after the final identity check. No siginfo or flags are needed.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.pidfd.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if rc < 0 && io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
            return Err(IDENTITY_ERROR);
        }
        Ok(())
    }
}

fn wait_for_exit(targets: &mut Vec<Target<'_>>, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        targets.retain(|t| !t.exited());
        if targets.is_empty() || Instant::now() >= deadline {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn scan_user_processes(read_appimage_env: bool) -> Check<Vec<ProcSnapshot>> {
    // Test sessions share the host UID and /proc. Never match applications outside them.
    let isolated = env::var("KANSO_ISOLATED_SESSION").ok();
    Ok(fs::read_dir("/proc")
        .map_err(|_| IDENTITY_ERROR)?
        .flatten()
        .filter(|entry| {
            isolated.as_ref().is_none_or(|runtime| {
                read_proc_env_var(&entry.path(), "KANSO_ISOLATED_SESSION").as_ref() == Some(runtime)
            })
        })
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter_map(|pid| read_process(pid, read_appimage_env))
        .collect())
}

fn read_process(pid: u32, read_appimage_env: bool) -> Option<ProcSnapshot> {
    let path = PathBuf::from(format!("/proc/{pid}"));
    // SAFETY: geteuid has no preconditions.
    if pid <= 1 || fs::metadata(&path).ok()?.uid() != unsafe { libc::geteuid() } {
        return None;
    }
    let stat = fs::read_to_string(path.join("stat")).ok()?;
    let (ppid, start_time) = process_identity(&stat)?;
    let cgroup = fs::read_to_string(path.join("cgroup"))
        .ok()?
        .lines()
        .find_map(|s| s.strip_prefix("0::"))?
        .to_string();
    let comm = fs::read_to_string(path.join("comm"))
        .ok()?
        .trim()
        .to_string();
    let exe = fs::read_link(path.join("exe")).ok().map(|p| {
        let s = p.to_string_lossy();
        s.strip_suffix(" (deleted)").unwrap_or(&s).to_string()
    });
    let cmdline = fs::read(path.join("cmdline"))
        .ok()?
        .split(|&b| b == 0)
        .filter(|seg| !seg.is_empty())
        .map(|seg| String::from_utf8_lossy(seg).into_owned())
        .collect();
    let appimage_env = read_appimage_env
        .then(|| read_proc_env_var(&path, "APPIMAGE"))
        .flatten();

    Some(ProcSnapshot {
        pid,
        ppid,
        start_time,
        cgroup,
        comm,
        exe,
        cmdline,
        appimage_env,
    })
}

struct Window {
    id: i64,
    pid: u32,
    app_id: String,
}

fn list_windows(stream: &mut UnixStream) -> Check<Vec<Window>> {
    let response =
        wayfire_ipc_call(stream, "window-rules/list-views", json!({})).ok_or(WINDOW_ERROR)?;
    let views = response.as_array().ok_or(WINDOW_ERROR)?;
    Ok(views
        .iter()
        .filter_map(|v| {
            if v["role"] == "desktop-environment" || v["mapped"] == false {
                return None;
            }
            Some(Window {
                id: v["id"].as_i64()?,
                pid: v["pid"]
                    .as_u64()
                    .and_then(|pid| pid.try_into().ok())
                    .unwrap_or_default(),
                app_id: v["app-id"].as_str().unwrap_or_default().into(),
            })
        })
        .collect())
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

#[cfg(test)]
mod tests {
    use super::*;
    use kanso_launcher_core::provider::LauncherIndex;
    use std::os::unix::fs::symlink;
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn refuses_unidentified_or_new_window_owners() {
        let spec = RestartMatchSpec {
            app_ids: vec!["editor".into()],
            ..Default::default()
        };
        for pid in [0, 301] {
            let views = [Window {
                id: 11,
                pid,
                app_id: "editor".into(),
            }];
            assert_eq!(target_windows(&views, &[300], &spec), Err(IDENTITY_ERROR));
        }
    }

    #[test]
    fn preflight_requires_exact_deployment_and_healthy_portal() {
        let tmp = tempfile::tempdir().unwrap();
        let executable = tmp.path().join("flatpak");
        symlink("/usr/bin/true", &executable).unwrap();
        fs::write(tmp.path().join("test.desktop"), format!(
            "[Desktop Entry]\nName=Test\nType=Application\nExec={} run org.test.App\nX-Flatpak=org.test.App\n",
            executable.display()
        )).unwrap();
        let index = LauncherIndex::build(&[tmp.path().into()], &Default::default());
        let item = &index.items[0];
        assert_eq!(
            preflight(item, |_, _| Some("app/other/x86_64/stable".into())),
            Err(MISSING_APP)
        );
        let check = |healthy: bool| {
            preflight(item, |command, args| match command {
                "flatpak" => Some("app/org.test.App/x86_64/stable".into()),
                "kanso-doctor" => {
                    assert_eq!(args, &["--check-portal"]);
                    healthy.then(String::new)
                }
                _ => panic!("unexpected command"),
            })
        };
        assert_eq!(check(false), Err(PORTAL_ERROR));
        assert!(check(true).is_ok());
        fs::remove_file(executable).unwrap();
        assert_eq!(check(true), Err(MISSING_APP));
    }

    #[test]
    fn respects_a_save_prompt_and_only_signals_the_pinned_test_child() {
        let mut child = Command::new("/usr/bin/sleep").arg("8").spawn().unwrap();
        let pid = child.id();
        let mut snapshot = read_process(pid, false).unwrap();
        snapshot.start_time += 1;
        assert!(Target::pin(&snapshot).is_err());
        snapshot.start_time -= 1;
        let (mut client, mut server) = UnixStream::pair().unwrap();
        let compositor = thread::spawn(move || {
            for (method, reply) in [
                ("window-rules/close-view", json!({"result":"ok"})),
                (
                    "window-rules/list-views",
                    json!([{"id": 402, "pid":pid, "app-id":"save-prompt"}]),
                ),
                ("window-rules/list-views", json!([])),
            ] {
                let mut header = [0; 4];
                server.read_exact(&mut header).unwrap();
                let mut buf = vec![0; u32::from_le_bytes(header) as usize];
                server.read_exact(&mut buf).unwrap();
                let request = serde_json::from_slice::<Value>(&buf).unwrap();
                assert_eq!(request["method"], method);
                let bytes = serde_json::to_vec(&reply).unwrap();
                server
                    .write_all(&(bytes.len() as u32).to_le_bytes())
                    .unwrap();
                server.write_all(&bytes).unwrap();
            }
        });
        let windows = [Window {
            id: 401,
            pid,
            app_id: "editor".into(),
        }];
        let procs = [snapshot];
        let spec = RestartMatchSpec::default();
        assert_eq!(
            close_targets(&mut client, &windows, &[pid], &procs, &spec),
            Err(STILL_RUNNING)
        );
        assert!(child.try_wait().unwrap().is_none());
        close_targets(&mut client, &[], &[pid], &procs, &spec).unwrap();
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGTERM));
        compositor.join().unwrap();
    }
}
