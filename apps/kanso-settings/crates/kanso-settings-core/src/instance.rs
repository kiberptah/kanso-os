use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const DEFAULT_ACTIVATE_TIMEOUT: Duration = Duration::from_millis(2500);
const MAX_IPC_LINE_BYTES: u64 = 32 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstanceAction {
    #[default]
    Show,
    Hide,
    Reload,
    Status,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivateRequest {
    #[serde(default)]
    pub action: InstanceAction,
    /// Optional category page requested via `--page <id>`.
    /// `None` preserves whichever page is currently open in an already-visible window,
    /// or defaults to `"appearance"` when reopening from hidden daemon state.
    #[serde(default)]
    pub page: Option<String>,
    /// Kept separate from the case-insensitive page and anchor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallpaper: Option<PathBuf>,
}

impl ActivateRequest {
    pub fn show(page: Option<String>) -> Self {
        Self {
            action: InstanceAction::Show,
            page: normalize_page_arg(page),
            wallpaper: None,
        }
    }

    pub fn set_wallpaper(path: PathBuf) -> Self {
        Self {
            wallpaper: Some(path),
            ..Self::show(Some("wallpaper".into()))
        }
    }

    pub fn hide() -> Self {
        Self {
            action: InstanceAction::Hide,
            page: None,
            wallpaper: None,
        }
    }

    pub fn reload() -> Self {
        Self {
            action: InstanceAction::Reload,
            page: None,
            wallpaper: None,
        }
    }

    pub fn status() -> Self {
        Self {
            action: InstanceAction::Status,
            page: None,
            wallpaper: None,
        }
    }

    pub fn quit() -> Self {
        Self {
            action: InstanceAction::Quit,
            page: None,
            wallpaper: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivateResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_page: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl ActivateResponse {
    pub fn ok() -> Self {
        Self {
            ok: true,
            visible: None,
            active_page: None,
            message: None,
        }
    }

    pub fn ok_status(visible: bool, active_page: Option<String>) -> Self {
        Self {
            ok: true,
            visible: Some(visible),
            active_page,
            message: None,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            visible: None,
            active_page: None,
            message: Some(message.into()),
        }
    }
}

/// Holds the exclusive kernel `flock` and Unix IPC listener for the single active
/// `kanso-settings` GUI instance.
///
/// The lock file descriptor is opened with `O_CLOEXEC` so child processes spawned by
/// Settings (e.g. `pavucontrol`, `sfwbar`, `watch-opacity`) never inherit the lock.
pub struct SingleInstanceGuard {
    _lock_file: File,
    socket_path: PathBuf,
    listener: Option<UnixListener>,
}

impl SingleInstanceGuard {
    /// Transfers ownership of the bound IPC `UnixListener` to the UI accept thread while
    /// keeping the exclusive lock and socket cleanup owned by this guard.
    pub fn take_listener(&mut self) -> Option<UnixListener> {
        self.listener.take()
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        // Drop the listener and unlink the socket BEFORE `_lock_file` is dropped so we
        // still hold the exclusive `flock` and can never unlink a newer instance's socket.
        self.listener.take();
        let _ = fs::remove_file(&self.socket_path);
        // `self.lock_file` is dropped automatically right after this method returns,
        // releasing the kernel `flock`.
    }
}

pub enum InstanceAcquisition {
    /// This process is the sole primary GUI instance and owns the lock + IPC socket.
    Primary(SingleInstanceGuard),
    /// An existing GUI instance is already running and confirmed activation/focus.
    ActivatedExisting,
    /// An existing GUI instance holds the lock, but its IPC socket did not respond in time.
    /// Callers MUST NOT open a second window.
    AlreadyRunningUnresponsive { existing_pid: Option<u32> },
}

/// Normalizes an optional `--page` argument (trim + lowercase, mapping blank strings to `None`).
pub fn normalize_page_arg(page: Option<String>) -> Option<String> {
    page.map(|p| p.trim().to_ascii_lowercase())
        .filter(|p| !p.is_empty())
}

/// Splits a `--page` target into `(canonical_page_id, optional_anchor_id)`.
///
/// Supports explicit fragment syntax (`"time#clock"`, `"taskbar#modules"`) as well as
/// legacy/friendly aliases (`"taskbar-clock"` -> `("time", None)`,
/// `"timezone"` -> `("time", Some("system"))`, `"clock"` -> `("time", Some("clock"))`).
pub fn parse_page_target(raw: &str) -> (String, Option<String>) {
    let trimmed = raw.trim().to_ascii_lowercase();
    if let Some((page_part, anchor_part)) = trimmed.split_once('#') {
        let raw_page = page_part.trim();
        let raw_anchor = anchor_part.trim();
        let page =
            match raw_page {
                "wallpaper" | "wallpapers" => "appearance".to_string(),
                "taskbar-clock" | "clock" | "time" | "date-time" | "time-date" | "timezone"
                | "ntp" => "time".to_string(),
                "languages" | "locale" | "region" | "language-region" => "language".to_string(),
                "workspace" | "workspaces" | "virtual-desktops" | "desktops" | "expo"
                | "vswitch" | "vswipe" => "workspaces".to_string(),
                "sound" | "audio" | "volume" | "mixer" | "pavucontrol" | "speakers"
                | "microphone" => "sound".to_string(),
                "storage" | "drives" | "disks" | "external-drives" | "automount" => {
                    "storage".to_string()
                }
                "notification" | "notifications" | "toasts" | "dnd" | "screenshot"
                | "screenshots" => "notifications".to_string(),
                other => other.to_string(),
            };
        let anchor_opt = if matches!(raw_page, "wallpaper" | "wallpapers") {
            let mapped = match raw_anchor {
                "" | "current" | "wallpaper" => "wallpaper",
                "presets" | "builtin" => "wallpaper-presets",
                "custom" => "wallpaper-custom",
                other => other,
            };
            Some(mapped.to_string())
        } else if raw_anchor.is_empty() {
            None
        } else {
            Some(raw_anchor.to_string())
        };
        return (page, anchor_opt);
    }

    match trimmed.as_str() {
        "wallpaper" | "wallpapers" => ("appearance".to_string(), Some("wallpaper".to_string())),
        "time" | "date-time" | "time-date" | "taskbar-clock" => ("time".to_string(), None),
        "timezone" | "ntp" => ("time".to_string(), Some("system".to_string())),
        "clock" => ("time".to_string(), Some("clock".to_string())),
        "languages" | "locale" | "region" | "language-region" => ("language".to_string(), None),
        "keyboard-layouts" | "input-sources" | "layout-shortcut" => {
            ("language".to_string(), Some("keyboard".to_string()))
        }
        "workspace" | "workspaces" | "virtual-desktops" | "desktops" | "vswitch" => {
            ("workspaces".to_string(), None)
        }
        "expo" => ("workspaces".to_string(), Some("overview".to_string())),
        "vswipe" => ("workspaces".to_string(), Some("gestures".to_string())),
        "sound" | "audio" | "volume" | "pavucontrol" => ("sound".to_string(), None),
        "output" | "speakers" => ("sound".to_string(), Some("output".to_string())),
        "microphone" | "mic" => ("sound".to_string(), Some("input".to_string())),
        "mixer" | "volume-mixer" | "app-volume" => ("sound".to_string(), Some("apps".to_string())),
        "storage" | "drives" | "disks" | "external-drives" | "automount" => {
            ("storage".to_string(), None)
        }
        "notification" | "notifications" | "toasts" => ("notifications".to_string(), None),
        "dnd" | "do-not-disturb" => ("notifications".to_string(), Some("dnd".to_string())),
        "screenshot" | "screenshots" => {
            ("notifications".to_string(), Some("screenshots".to_string()))
        }
        _ => (trimmed, None),
    }
}

/// Acquires the single-instance lock for `paths`, or signals the already-running
/// `kanso-settings` window to present itself (and optionally switch to `page`).
pub fn acquire_or_activate(
    paths: &KansoPaths,
    page: Option<String>,
) -> io::Result<InstanceAcquisition> {
    acquire_or_notify(paths, ActivateRequest::show(page))
}

/// Acquires the single-instance lock for `paths`, or sends `request` (e.g. `Show` or `Status`)
/// to the already-running primary instance.
pub fn acquire_or_notify(
    paths: &KansoPaths,
    request: ActivateRequest,
) -> io::Result<InstanceAcquisition> {
    acquire_or_notify_at(
        &paths.instance_lock(),
        &paths.instance_socket(),
        request,
        DEFAULT_ACTIVATE_TIMEOUT,
    )
}

/// Sends a single IPC request (`Show`, `Hide`, `Reload`, `Status`, `Quit`) to an existing
/// `kanso-settings` instance without attempting to acquire the primary lock.
pub fn send_instance_command(
    paths: &KansoPaths,
    request: &ActivateRequest,
    timeout: Duration,
) -> io::Result<ActivateResponse> {
    send_instance_command_at(&paths.instance_socket(), request, timeout)
}

/// Lower-level testable variant of [`send_instance_command`] with an explicit socket path.
pub fn send_instance_command_at(
    socket_path: &Path,
    request: &ActivateRequest,
    timeout: Duration,
) -> io::Result<ActivateResponse> {
    send_activate_request(socket_path, request, timeout)
}

/// Spawns `program` detached in its own session (`setsid()`) with null stdio so an
/// auto-started `kanso-settings daemon` outlives the launching shell or menu.
pub fn spawn_detached_daemon(program: &Path, args: &[String]) -> io::Result<()> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: `setsid()` is async-signal-safe and executed in the child process before `exec`.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map(|_| ())
}

/// Lower-level testable variant of [`acquire_or_activate`] with injectable lock/socket paths
/// and wait timeout.
pub fn acquire_or_activate_at(
    lock_path: &Path,
    socket_path: &Path,
    page: Option<String>,
    wait_timeout: Duration,
) -> io::Result<InstanceAcquisition> {
    acquire_or_notify_at(
        lock_path,
        socket_path,
        ActivateRequest::show(page),
        wait_timeout,
    )
}

/// Lower-level testable variant of [`acquire_or_notify`] with injectable lock/socket paths
/// and wait timeout.
pub fn acquire_or_notify_at(
    lock_path: &Path,
    socket_path: &Path,
    mut request: ActivateRequest,
    wait_timeout: Duration,
) -> io::Result<InstanceAcquisition> {
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent)?;
    }
    if let Some(parent) = socket_path.parent() {
        fs::create_dir_all(parent)?;
    }

    // Never truncate on open — a secondary process must not wipe the primary's PID before locking.
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC)
        .open(lock_path)?;

    if try_flock_exclusive(&lock_file)? {
        return Ok(InstanceAcquisition::Primary(become_primary(
            lock_file,
            socket_path,
        )?));
    }

    // Another live process holds the exclusive lock. Contact it over the Unix IPC socket,
    // retrying briefly to bridge the sub-millisecond window while a concurrent primary finishes
    // binding its socket or an exiting primary finishes shutting down.
    request.page = normalize_page_arg(request.page);
    let deadline = Instant::now() + wait_timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let io_timeout = remaining
            .min(Duration::from_millis(1500))
            .max(Duration::from_millis(100));
        match send_activate_request(socket_path, &request, io_timeout) {
            Ok(resp) if resp.ok => return Ok(InstanceAcquisition::ActivatedExisting),
            Ok(_) | Err(_) => {
                // Re-check the lock in case the previous primary exited while we tried to connect.
                if try_flock_exclusive(&lock_file)? {
                    return Ok(InstanceAcquisition::Primary(become_primary(
                        lock_file,
                        socket_path,
                    )?));
                }
                if Instant::now() >= deadline {
                    return Ok(InstanceAcquisition::AlreadyRunningUnresponsive {
                        existing_pid: read_lock_pid(lock_path),
                    });
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

/// Handles a single incoming IPC client connection on the primary's `UnixListener`.
pub fn serve_single_connection<F>(mut stream: UnixStream, handler: F) -> io::Result<()>
where
    F: FnOnce(ActivateRequest) -> ActivateResponse,
{
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut line = String::new();
    {
        let clone = stream.try_clone()?;
        let mut reader = BufReader::new(clone.take(MAX_IPC_LINE_BYTES));
        let n = reader.read_line(&mut line)?;
        if n == 0 || line.trim().is_empty() {
            return Ok(());
        }
    }

    let resp = match serde_json::from_str::<ActivateRequest>(line.trim()) {
        Ok(req) => handler(req),
        Err(err) => ActivateResponse::err(format!("invalid activate request: {err}")),
    };

    let payload = serde_json::to_string(&resp)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    writeln!(stream, "{payload}")?;
    stream.flush()?;
    Ok(())
}

fn try_flock_exclusive(file: &File) -> io::Result<bool> {
    // SAFETY: `file.as_raw_fd()` is a valid open file descriptor owned by `file`.
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        Ok(true)
    } else {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::WouldBlock
            || err.raw_os_error() == Some(libc::EWOULDBLOCK)
            || err.raw_os_error() == Some(libc::EAGAIN)
        {
            Ok(false)
        } else {
            Err(err)
        }
    }
}

fn become_primary(mut lock_file: File, socket_path: &Path) -> io::Result<SingleInstanceGuard> {
    let _ = lock_file.set_len(0);
    let _ = lock_file.seek(SeekFrom::Start(0));
    let _ = writeln!(lock_file, "{}", std::process::id());
    let _ = lock_file.flush();

    // Safe to remove any stale socket file because we hold the exclusive `flock`.
    if socket_path.exists() {
        let _ = fs::remove_file(socket_path);
    }

    let listener = UnixListener::bind(socket_path)?;
    let _ = fs::set_permissions(socket_path, fs::Permissions::from_mode(0o600));

    Ok(SingleInstanceGuard {
        _lock_file: lock_file,
        socket_path: socket_path.to_path_buf(),
        listener: Some(listener),
    })
}

fn send_activate_request(
    socket_path: &Path,
    request: &ActivateRequest,
    timeout: Duration,
) -> io::Result<ActivateResponse> {
    let mut stream = UnixStream::connect(socket_path)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;

    let payload = serde_json::to_string(request)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
    writeln!(stream, "{payload}")?;
    stream.flush()?;

    let mut reader = BufReader::new(stream.take(MAX_IPC_LINE_BYTES));
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "empty response from kanso-settings instance",
        ));
    }

    serde_json::from_str(line.trim()).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

fn read_lock_pid(lock_path: &Path) -> Option<u32> {
    fs::read_to_string(lock_path)
        .ok()
        .and_then(|raw| raw.trim().parse::<u32>().ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::mpsc;
    use tempfile::TempDir;

    #[test]
    fn normalizes_page_arguments() {
        assert_eq!(normalize_page_arg(None), None);
        assert_eq!(normalize_page_arg(Some("".to_string())), None);
        assert_eq!(normalize_page_arg(Some("   ".to_string())), None);
        assert_eq!(
            normalize_page_arg(Some("  TaskBar ".to_string())),
            Some("taskbar".to_string())
        );
    }

    #[test]
    fn primary_acquires_lock_and_secondary_activates_existing_instance() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());

        let acq = acquire_or_activate(&paths, Some("appearance".to_string())).unwrap();
        let mut guard = match acq {
            InstanceAcquisition::Primary(g) => g,
            _ => panic!("expected primary acquisition"),
        };
        assert!(guard.socket_path().exists());

        let listener = guard.take_listener().expect("listener must be available");
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let stream = stream.unwrap();
                let tx = tx.clone();
                serve_single_connection(stream, move |req| {
                    tx.send(req).unwrap();
                    ActivateResponse::ok()
                })
                .unwrap();
            }
        });

        // Second launch with explicit --page switches the existing window's page
        let second = acquire_or_activate(&paths, Some("  Taskbar ".to_string())).unwrap();
        assert!(matches!(second, InstanceAcquisition::ActivatedExisting));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            ActivateRequest::show(Some("taskbar".to_string()))
        );

        // Third launch without --page preserves the existing window's active page (`None`)
        let third = acquire_or_activate(&paths, None).unwrap();
        assert!(matches!(third, InstanceAcquisition::ActivatedExisting));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            ActivateRequest::show(None)
        );

        server.join().unwrap();

        // Dropping the primary guard cleans up the socket and releases the lock
        let sock_path = guard.socket_path().to_path_buf();
        drop(guard);
        assert!(!sock_path.exists());

        let next = acquire_or_activate(&paths, None).unwrap();
        assert!(matches!(next, InstanceAcquisition::Primary(_)));
    }

    #[test]
    fn lock_fd_has_cloexec_and_child_process_does_not_inherit_lock() {
        let tmp = TempDir::new().unwrap();
        let lock = tmp.path().join("settings.lock");
        let sock = tmp.path().join("settings.sock");

        let guard =
            match acquire_or_activate_at(&lock, &sock, None, Duration::from_millis(300)).unwrap() {
                InstanceAcquisition::Primary(g) => g,
                _ => panic!("expected primary acquisition"),
            };

        // Verify FD_CLOEXEC is set on the lock file descriptor
        // SAFETY: `guard._lock_file` is an open file descriptor owned by `guard`.
        let flags = unsafe { libc::fcntl(guard._lock_file.as_raw_fd(), libc::F_GETFD) };
        assert!(flags >= 0);
        assert_ne!(flags & libc::FD_CLOEXEC, 0);

        // Spawn a background child process while holding the guard, then drop the guard
        // while the child is still running — a new primary must immediately succeed.
        let mut child = Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .expect("spawn sleep child");

        drop(guard);

        let reacquired =
            acquire_or_activate_at(&lock, &sock, None, Duration::from_millis(300)).unwrap();
        let _ = child.kill();
        let _ = child.wait();
        assert!(matches!(reacquired, InstanceAcquisition::Primary(_)));
    }

    #[test]
    fn recovers_from_stale_socket_when_no_process_holds_lock() {
        let tmp = TempDir::new().unwrap();
        let lock = tmp.path().join("settings.lock");
        let sock = tmp.path().join("settings.sock");

        // Create and drop a listener so a stale socket file remains on disk with no lock holder
        let stale = UnixListener::bind(&sock).unwrap();
        drop(stale);
        assert!(sock.exists());

        let acq = acquire_or_activate_at(&lock, &sock, None, Duration::from_millis(300)).unwrap();
        assert!(matches!(acq, InstanceAcquisition::Primary(_)));
    }

    #[test]
    fn secondary_takes_over_when_primary_exits_during_wait() {
        let tmp = TempDir::new().unwrap();
        let lock = tmp.path().join("settings.lock");
        let sock = tmp.path().join("settings.sock");

        let guard =
            match acquire_or_activate_at(&lock, &sock, None, Duration::from_millis(500)).unwrap() {
                InstanceAcquisition::Primary(g) => g,
                _ => panic!("expected primary"),
            };

        // Drop primary after 120ms without serving IPC (simulates closing just as 2nd starts)
        let closer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(120));
            drop(guard);
        });

        let acq = acquire_or_activate_at(&lock, &sock, None, Duration::from_secs(2)).unwrap();
        closer.join().unwrap();
        assert!(matches!(acq, InstanceAcquisition::Primary(_)));
    }

    #[test]
    fn unresponsive_primary_blocks_second_window_and_reports_existing_pid() {
        let tmp = TempDir::new().unwrap();
        let lock = tmp.path().join("settings.lock");
        let sock = tmp.path().join("settings.sock");

        // Hold lock and drop listener so socket refuses connections while lock stays held
        let mut guard =
            match acquire_or_activate_at(&lock, &sock, None, Duration::from_millis(300)).unwrap() {
                InstanceAcquisition::Primary(g) => g,
                _ => panic!("expected primary"),
            };
        drop(guard.take_listener());

        let acq = acquire_or_activate_at(&lock, &sock, None, Duration::from_millis(150)).unwrap();
        match acq {
            InstanceAcquisition::AlreadyRunningUnresponsive { existing_pid } => {
                assert_eq!(existing_pid, Some(std::process::id()));
            }
            _ => panic!("expected AlreadyRunningUnresponsive while primary lock is held"),
        }
        drop(guard);
    }

    #[test]
    fn daemon_ipc_actions_and_legacy_payload_roundtrip() {
        // Legacy clients omitting `action` default to `Show`.
        let legacy: ActivateRequest = serde_json::from_str(r#"{"page":"fonts"}"#).unwrap();
        assert_eq!(legacy, ActivateRequest::show(Some("fonts".to_string())));

        let image = PathBuf::from("/Pictures/L'été #1 (日).PNG");
        let request = ActivateRequest::set_wallpaper(image.clone());
        let decoded: ActivateRequest =
            serde_json::from_slice(&serde_json::to_vec(&request).unwrap()).unwrap();
        assert_eq!(decoded.page.as_deref(), Some("wallpaper"));
        assert_eq!(decoded.wallpaper, Some(image));

        let tmp = TempDir::new().unwrap();
        let lock = tmp.path().join("settings.lock");
        let sock = tmp.path().join("settings.sock");
        let mut guard = match acquire_or_notify_at(
            &lock,
            &sock,
            ActivateRequest::status(),
            Duration::from_millis(300),
        )
        .unwrap()
        {
            InstanceAcquisition::Primary(g) => g,
            _ => panic!("expected primary"),
        };

        let listener = guard.take_listener().unwrap();
        let server = thread::spawn(move || {
            for stream in listener.incoming().take(4) {
                let stream = stream.unwrap();
                serve_single_connection(stream, |req| match req.action {
                    InstanceAction::Status => {
                        ActivateResponse::ok_status(true, Some("appearance".to_string()))
                    }
                    InstanceAction::Reload | InstanceAction::Hide | InstanceAction::Quit => {
                        ActivateResponse::ok()
                    }
                    InstanceAction::Show => {
                        ActivateResponse::ok_status(true, req.page.or(Some("appearance".into())))
                    }
                })
                .unwrap();
            }
        });

        let timeout = Duration::from_secs(2);
        let status = send_instance_command_at(&sock, &ActivateRequest::status(), timeout).unwrap();
        assert!(status.ok);
        assert_eq!(status.visible, Some(true));
        assert_eq!(status.active_page.as_deref(), Some("appearance"));

        assert!(
            send_instance_command_at(&sock, &ActivateRequest::reload(), timeout)
                .unwrap()
                .ok
        );
        assert!(
            send_instance_command_at(&sock, &ActivateRequest::hide(), timeout)
                .unwrap()
                .ok
        );
        assert!(
            send_instance_command_at(&sock, &ActivateRequest::quit(), timeout)
                .unwrap()
                .ok
        );
        server.join().unwrap();
        drop(guard);
    }

    #[test]
    fn parse_page_target_splits_fragments_and_resolves_aliases() {
        assert_eq!(
            parse_page_target("taskbar#clock"),
            ("taskbar".to_string(), Some("clock".to_string()))
        );
        assert_eq!(
            parse_page_target("  TASKBAR # Clock  "),
            ("taskbar".to_string(), Some("clock".to_string()))
        );
        assert_eq!(parse_page_target("taskbar#"), ("taskbar".to_string(), None));
        assert_eq!(parse_page_target("time"), ("time".to_string(), None));
        assert_eq!(parse_page_target("date-time"), ("time".to_string(), None));
        assert_eq!(parse_page_target("time-date"), ("time".to_string(), None));
        assert_eq!(
            parse_page_target("taskbar-clock"),
            ("time".to_string(), None)
        );
        assert_eq!(
            parse_page_target("timezone"),
            ("time".to_string(), Some("system".to_string()))
        );
        assert_eq!(
            parse_page_target("ntp"),
            ("time".to_string(), Some("system".to_string()))
        );
        assert_eq!(
            parse_page_target("clock"),
            ("time".to_string(), Some("clock".to_string()))
        );
        assert_eq!(
            parse_page_target("time#system"),
            ("time".to_string(), Some("system".to_string()))
        );
        assert_eq!(
            parse_page_target("time#clock"),
            ("time".to_string(), Some("clock".to_string()))
        );
        assert_eq!(
            parse_page_target("taskbar-clock#clock"),
            ("time".to_string(), Some("clock".to_string()))
        );
        assert_eq!(
            parse_page_target("#clock"),
            (String::new(), Some("clock".to_string()))
        );
        assert_eq!(
            parse_page_target("appearance"),
            ("appearance".to_string(), None)
        );
        assert_eq!(
            parse_page_target("appearance#wallpaper"),
            ("appearance".to_string(), Some("wallpaper".to_string()))
        );
        assert_eq!(
            parse_page_target("wallpaper"),
            ("appearance".to_string(), Some("wallpaper".to_string()))
        );
        assert_eq!(
            parse_page_target("wallpapers"),
            ("appearance".to_string(), Some("wallpaper".to_string()))
        );
        assert_eq!(
            parse_page_target("wallpaper#current"),
            ("appearance".to_string(), Some("wallpaper".to_string()))
        );
        assert_eq!(
            parse_page_target("wallpaper#presets"),
            (
                "appearance".to_string(),
                Some("wallpaper-presets".to_string())
            )
        );
        assert_eq!(
            parse_page_target("wallpaper#custom"),
            (
                "appearance".to_string(),
                Some("wallpaper-custom".to_string())
            )
        );
        assert_eq!(
            parse_page_target("wallpaper#"),
            ("appearance".to_string(), Some("wallpaper".to_string()))
        );
        assert_eq!(
            parse_page_target("workspaces"),
            ("workspaces".to_string(), None)
        );
        assert_eq!(
            parse_page_target("virtual-desktops"),
            ("workspaces".to_string(), None)
        );
        assert_eq!(
            parse_page_target("expo"),
            ("workspaces".to_string(), Some("overview".to_string()))
        );
        assert_eq!(
            parse_page_target("vswipe"),
            ("workspaces".to_string(), Some("gestures".to_string()))
        );
        assert_eq!(
            parse_page_target("workspace#navigation"),
            ("workspaces".to_string(), Some("navigation".to_string()))
        );
        assert_eq!(parse_page_target("sound"), ("sound".to_string(), None));
        assert_eq!(parse_page_target("audio"), ("sound".to_string(), None));
        assert_eq!(
            parse_page_target("microphone"),
            ("sound".to_string(), Some("input".to_string()))
        );
        assert_eq!(
            parse_page_target("mixer"),
            ("sound".to_string(), Some("apps".to_string()))
        );
        assert_eq!(
            parse_page_target("notifications"),
            ("notifications".to_string(), None)
        );
        assert_eq!(
            parse_page_target("screenshots"),
            ("notifications".to_string(), Some("screenshots".to_string()))
        );
        assert_eq!(
            parse_page_target("dnd"),
            ("notifications".to_string(), Some("dnd".to_string()))
        );
        assert_eq!(
            parse_page_target("audio#hardware"),
            ("sound".to_string(), Some("hardware".to_string()))
        );
    }
}
