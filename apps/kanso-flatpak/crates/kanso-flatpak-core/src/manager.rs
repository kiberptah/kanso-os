//! Flatpak CLI queries, scope detection, PTY-backed transaction runner with live progress & cancel,
//! detached app launch, and headless system health checks.

use crate::format::normalize_repo_url;
use crate::paths::{
    KansoFlatpakPaths, DESKTOP_HANDLER_PATH, FLATPAK_POLKIT_RULES_PATH, SYSTEM_FLATHUB_REPO_SEED,
    SYSTEM_MIMEAPPS_PATH, THUMBNAILER_PATH,
};
use crate::permissions::{analyze_permissions_ini, SandboxSummary};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallScope {
    System,
    User,
}

impl InstallScope {
    pub fn cli_flag(self) -> &'static str {
        match self {
            Self::System => "--system",
            Self::User => "--user",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User => "user",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::System => "System-wide",
            Self::User => "Current user",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledApp {
    pub app_id: String,
    pub name: String,
    pub version: Option<String>,
    pub branch: String,
    pub origin: String,
    pub scope: InstallScope,
    pub installed_size: Option<String>,
    pub comment: Option<String>,
    pub runtime: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfiguredRemote {
    pub name: String,
    pub title: String,
    pub url: String,
    pub scope: InstallScope,
    pub disabled: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RemoteAppInfo {
    pub app_id: String,
    pub ref_string: Option<String>,
    pub branch: Option<String>,
    pub arch: Option<String>,
    pub version: Option<String>,
    pub download_size: Option<String>,
    pub installed_size: Option<String>,
    pub runtime: Option<String>,
    pub subject: Option<String>,
    pub date: Option<String>,
    pub metadata_ini: Option<String>,
    pub sandbox: SandboxSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressUpdate {
    pub fraction: Option<f64>,
    pub status: String,
    pub log_line: Option<String>,
}

/// Thread-safe handle allowing the UI to cleanly abort a running `flatpak` transaction.
#[derive(Debug, Default)]
pub struct CancelHandle {
    cancelled: AtomicBool,
    child_pid: AtomicI32,
}

impl CancelHandle {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let pid = self.child_pid.load(Ordering::SeqCst);
        if pid > 0 {
            unsafe {
                // Signal the entire PTY session process group so flatpak cleans up cleanly.
                libc::kill(-pid, libc::SIGTERM);
            }
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn set_pid(&self, pid: i32) {
        self.child_pid.store(pid, Ordering::SeqCst);
    }

    fn clear_pid(&self) {
        self.child_pid.store(0, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthCheckReport {
    pub ok: bool,
    pub flatpak_available: bool,
    pub flatpak_version: Option<String>,
    pub curl_available: bool,
    pub flathub_seed_available: bool,
    pub flathub_remote_configured: bool,
    pub default_scope: InstallScope,
    pub desktop_handler_installed: bool,
    pub desktop_handler_path: String,
    pub thumbnailer_installed: bool,
    pub thumbnailer_path: String,
    pub system_mimeapps_installed: bool,
    pub system_mimeapps_path: String,
    pub mimeapps_wired: bool,
    pub theme_mode: String,
    pub active_tokens_css: PathBuf,
    pub remotes_count: usize,
    pub installed_apps_count: usize,
}

/// Checks if a command binary is available on `PATH`.
pub fn binary_in_path(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join(name);
        candidate.is_file()
    })
}

/// Determines the preferred default install scope:
/// System-wide if the current user is in `wheel` (and Flatpak's polkit rule allows passwordless
/// system installs) or is root; otherwise per-user.
pub fn default_install_scope() -> InstallScope {
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return InstallScope::System;
    }
    if Path::new(FLATPAK_POLKIT_RULES_PATH).is_file() && current_user_in_wheel() {
        return InstallScope::System;
    }
    InstallScope::User
}

fn current_user_in_wheel() -> bool {
    if let Ok(out) = Command::new("id").arg("-Gn").output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            return text.split_whitespace().any(|g| g == "wheel");
        }
    }
    false
}

/// Queries installed Flatpak applications across system and/or user installations.
pub fn list_installed_apps(scope_filter: Option<InstallScope>) -> Vec<InstalledApp> {
    let mut cmd = Command::new("flatpak");
    cmd.arg("list").arg("--app");
    if let Some(scope) = scope_filter {
        cmd.arg(scope.cli_flag());
    }
    cmd.arg("--columns=application,name,version,branch,origin,installation,size");
    cmd.env("LC_ALL", "C.UTF-8");

    let Ok(output) = cmd.output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_flatpak_list_tsv(&stdout, scope_filter)
}

pub fn parse_flatpak_list_tsv(raw: &str, forced_scope: Option<InstallScope>) -> Vec<InstalledApp> {
    let mut apps = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 {
            continue;
        }
        let app_id = cols[0].trim();
        if app_id.is_empty() || app_id == "Application ID" {
            continue;
        }
        let name = cols.get(1).map(|s| s.trim()).unwrap_or(app_id);
        let version = cols
            .get(2)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let branch = cols
            .get(3)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("stable")
            .to_string();
        let origin = cols.get(4).map(|s| s.trim()).unwrap_or("").to_string();
        let scope = forced_scope.unwrap_or_else(|| {
            match cols.get(5).map(|s| s.trim()).unwrap_or("system") {
                "user" => InstallScope::User,
                _ => InstallScope::System,
            }
        });
        let installed_size = cols
            .get(6)
            .map(|s| s.trim().replace('\u{a0}', " "))
            .filter(|s| !s.is_empty());

        apps.push(InstalledApp {
            app_id: app_id.to_string(),
            name: if name.is_empty() {
                app_id.to_string()
            } else {
                name.to_string()
            },
            version,
            branch,
            origin,
            scope,
            installed_size,
            comment: None,
            runtime: None,
        });
    }
    apps
}

/// Finds an installed Flatpak matching `app_id` (case-insensitive fallback) across both scopes.
pub fn find_installed_app(
    app_id: &str,
    scope_filter: Option<InstallScope>,
) -> Option<InstalledApp> {
    let apps = list_installed_apps(scope_filter);
    let mut found = apps
        .iter()
        .find(|a| a.app_id == app_id)
        .or_else(|| apps.iter().find(|a| a.app_id.eq_ignore_ascii_case(app_id)))
        .cloned()?;

    // Enrich comment/runtime from `flatpak info`
    if let Ok(out) = Command::new("flatpak")
        .args(["info", found.scope.cli_flag(), &found.app_id])
        .env("LC_ALL", "C.UTF-8")
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                let t = line.trim();
                if found.comment.is_none() && t.contains(" - ") && !t.contains(": ") {
                    if let Some((_, desc)) = t.split_once(" - ") {
                        let d = desc.trim();
                        if !d.is_empty() {
                            found.comment = Some(d.to_string());
                        }
                    }
                } else if let Some((k, v)) = t.split_once(':') {
                    let key = k.trim();
                    let val = v.trim().replace('\u{a0}', " ");
                    if key == "Runtime" && !val.is_empty() {
                        found.runtime = Some(val);
                    } else if key == "Installed Size"
                        && found.installed_size.is_none()
                        && !val.is_empty()
                    {
                        found.installed_size = Some(val);
                    } else if key == "Version" && found.version.is_none() && !val.is_empty() {
                        found.version = Some(val);
                    }
                }
            }
        }
    }

    Some(found)
}

/// Queries configured Flatpak remotes across both `--system` and `--user`.
pub fn list_remotes() -> Vec<ConfiguredRemote> {
    let mut out = Vec::new();
    for scope in [InstallScope::System, InstallScope::User] {
        let Ok(output) = Command::new("flatpak")
            .args([
                "remotes",
                scope.cli_flag(),
                "--show-disabled",
                "--columns=name,title,url,options",
            ])
            .env("LC_ALL", "C.UTF-8")
            .output()
        else {
            continue;
        };
        if !output.status.success() {
            continue;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        out.extend(parse_remotes_tsv(&text, scope));
    }
    out
}

pub fn parse_remotes_tsv(raw: &str, scope: InstallScope) -> Vec<ConfiguredRemote> {
    let mut remotes = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 3 {
            continue;
        }
        let name = cols[0].trim();
        if name.is_empty() || name == "Name" {
            continue;
        }
        let title = cols.get(1).map(|s| s.trim()).unwrap_or(name);
        let url = cols.get(2).map(|s| s.trim()).unwrap_or("");
        let opts = cols.get(3).map(|s| s.trim()).unwrap_or("");
        let disabled = opts.split(',').any(|o| o.trim() == "disabled");

        remotes.push(ConfiguredRemote {
            name: name.to_string(),
            title: if title.is_empty() {
                name.to_string()
            } else {
                title.to_string()
            },
            url: url.to_string(),
            scope,
            disabled,
        });
    }
    remotes
}

/// Finds a configured enabled remote matching the given URL, or (only when `repo_url` is `None`)
/// matching the suggested remote name.
pub fn find_matching_remote(
    remotes: &[ConfiguredRemote],
    repo_url: Option<&str>,
    suggested_name: Option<&str>,
) -> Option<ConfiguredRemote> {
    if let Some(url) = repo_url {
        let norm = normalize_repo_url(url);
        return remotes
            .iter()
            .find(|r| !r.disabled && normalize_repo_url(&r.url) == norm)
            .cloned();
    }
    if let Some(name) = suggested_name {
        if let Some(found) = remotes
            .iter()
            .find(|r| !r.disabled && r.name.eq_ignore_ascii_case(name))
        {
            return Some(found.clone());
        }
    }
    None
}

/// Default extra Flatpak runtime language codes ensured alongside built-in `en`
/// so all 4 Kanso OS Regional Format presets (`en_US`, `en_GB`, `en_SE`, `de_DE`) work out of the box.
pub const PRESET_FLATPAK_EXTRA_LANGUAGES: &[&str] = &["de"];

/// Merges required extra language codes into a raw `flatpak config --get extra-languages` value.
/// Returns `Some(merged)` only when one or more required codes are missing.
pub fn merge_flatpak_extra_languages(current: &str, required: &[&str]) -> Option<String> {
    let raw = current.trim();
    let mut existing: Vec<String> = Vec::new();
    if !raw.is_empty() && raw != "*unset*" {
        for tok in raw.split(';') {
            let t = tok.trim();
            if !t.is_empty() && !existing.iter().any(|e| e == t) {
                existing.push(t.to_string());
            }
        }
    }
    let mut updated = existing.clone();
    for req in required {
        let r = req.trim();
        if !r.is_empty() && !updated.iter().any(|e| e == r) {
            updated.push(r.to_string());
        }
    }
    if updated == existing {
        None
    } else {
        Some(updated.join(";"))
    }
}

/// Ensures `extra-languages` in the given Flatpak scope includes `PRESET_FLATPAK_EXTRA_LANGUAGES`
/// without overwriting any additional languages the user may have configured.
pub fn ensure_flatpak_preset_languages_for_scope(scope: InstallScope) -> Result<(), String> {
    let get_out = Command::new("flatpak")
        .args(["config", scope.cli_flag(), "--get", "extra-languages"])
        .env("LC_ALL", "C.UTF-8")
        .output()
        .map_err(|e| format!("Failed to query flatpak extra-languages: {e}"))?;
    if !get_out.status.success() {
        let stderr = String::from_utf8_lossy(&get_out.stderr).trim().to_string();
        return Err(stderr);
    }
    let current = String::from_utf8_lossy(&get_out.stdout);
    let Some(merged) = merge_flatpak_extra_languages(&current, PRESET_FLATPAK_EXTRA_LANGUAGES)
    else {
        return Ok(());
    };
    let set_out = Command::new("flatpak")
        .args([
            "config",
            scope.cli_flag(),
            "--set",
            "extra-languages",
            &merged,
        ])
        .env("LC_ALL", "C.UTF-8")
        .output()
        .map_err(|e| format!("Failed to configure flatpak extra-languages: {e}"))?;
    if set_out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&set_out.stderr).trim().to_string())
    }
}

/// Ensures the `flathub` remote exists in `--user` scope by importing Arch's local seed file if present.
pub fn ensure_flathub_remote_for_scope(scope: InstallScope) -> Result<(), String> {
    let remotes = list_remotes();
    if remotes
        .iter()
        .any(|r| r.scope == scope && !r.disabled && r.name == "flathub")
    {
        return Ok(());
    }
    let source = if Path::new(SYSTEM_FLATHUB_REPO_SEED).is_file() {
        SYSTEM_FLATHUB_REPO_SEED
    } else {
        "https://dl.flathub.org/repo/flathub.flatpakrepo"
    };
    let output = Command::new("flatpak")
        .args([
            "remote-add",
            scope.cli_flag(),
            "--if-not-exists",
            "flathub",
            source,
        ])
        .env("LC_ALL", "C.UTF-8")
        .output()
        .map_err(|e| format!("Failed to run flatpak remote-add: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!(
                "Failed to configure Flathub remote for {} scope.",
                scope.label()
            )
        } else {
            stderr
        })
    }
}

/// Queries `flatpak remote-info` and `--show-metadata` for exact sizes, runtime, and sandbox permissions.
pub fn query_remote_info(
    remote: &str,
    app_id: &str,
    branch: Option<&str>,
    scope: InstallScope,
) -> Option<RemoteAppInfo> {
    let ref_arg = match branch.filter(|b| !b.is_empty()) {
        Some(b) => format!("{app_id}//{b}"),
        None => app_id.to_string(),
    };

    let info_out = Command::new("flatpak")
        .args(["remote-info", scope.cli_flag(), remote, &ref_arg])
        .env("LC_ALL", "C.UTF-8")
        .output()
        .ok()?;
    if !info_out.status.success() {
        return None;
    }

    let mut parsed = parse_remote_info_text(app_id, &String::from_utf8_lossy(&info_out.stdout));

    if let Ok(meta_out) = Command::new("flatpak")
        .args([
            "remote-info",
            scope.cli_flag(),
            "--show-metadata",
            remote,
            &ref_arg,
        ])
        .env("LC_ALL", "C.UTF-8")
        .output()
    {
        if meta_out.status.success() {
            let meta_ini = String::from_utf8_lossy(&meta_out.stdout).into_owned();
            parsed.sandbox = analyze_permissions_ini(&meta_ini);
            parsed.metadata_ini = Some(meta_ini);
        }
    }

    Some(parsed)
}

pub fn parse_remote_info_text(app_id: &str, text: &str) -> RemoteAppInfo {
    let mut info = RemoteAppInfo {
        app_id: app_id.to_string(),
        ..Default::default()
    };
    for line in text.lines() {
        let trimmed = line.trim();
        let Some((k, v)) = trimmed.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim().replace('\u{a0}', " ");
        if val.is_empty() {
            continue;
        }
        match key {
            "ID" => info.app_id = val,
            "Ref" => info.ref_string = Some(val),
            "Arch" => info.arch = Some(val),
            "Branch" => info.branch = Some(val),
            "Version" => info.version = Some(val),
            "Download Size" | "Download" => info.download_size = Some(val),
            "Installed Size" | "Installed" => info.installed_size = Some(val),
            "Runtime" => info.runtime = Some(val),
            "Subject" => info.subject = Some(val),
            "Date" => info.date = Some(val),
            _ => {}
        }
    }
    info
}

/// Runs a `flatpak` command inside a Linux PTY so live percentage progress streams smoothly,
/// honoring cancellation cleanly via process-group `SIGTERM`.
pub fn run_flatpak_with_pty<F>(
    args: &[String],
    cancel: &CancelHandle,
    mut on_progress: F,
) -> Result<String, String>
where
    F: FnMut(ProgressUpdate),
{
    run_command_with_pty("flatpak", args, cancel, &mut on_progress)
}

pub fn run_command_with_pty<F>(
    program: &str,
    args: &[String],
    cancel: &CancelHandle,
    mut on_progress: F,
) -> Result<String, String>
where
    F: FnMut(ProgressUpdate),
{
    if cancel.is_cancelled() {
        return Err("Operation cancelled.".to_string());
    }

    let (master_fd, slave_fd) = open_pty(120, 40)?;
    let slave_raw = slave_fd.as_raw_fd();

    let mut cmd = Command::new(program);
    cmd.args(args)
        .env("LC_ALL", "C.UTF-8")
        .env("TERM", "xterm-256color")
        .env("COLUMNS", "120");

    // Duplicate slave PTY to stdin/stdout/stderr of child
    let stdin_fd = dup_owned(slave_raw)?;
    let stdout_fd = dup_owned(slave_raw)?;
    let stderr_fd = dup_owned(slave_raw)?;
    cmd.stdin(Stdio::from(stdin_fd))
        .stdout(Stdio::from(stdout_fd))
        .stderr(Stdio::from(stderr_fd));

    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            let _ = libc::ioctl(0, libc::TIOCSCTTY as libc::c_ulong, 0);
            Ok(())
        });
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start {program}: {e}"))?;
    drop(slave_fd);

    let child_pid = child.id() as i32;
    cancel.set_pid(child_pid);

    // Set master fd non-blocking so poll loop remains responsive to cancellation
    unsafe {
        let flags = libc::fcntl(master_fd.as_raw_fd(), libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(
                master_fd.as_raw_fd(),
                libc::F_SETFL,
                flags | libc::O_NONBLOCK,
            );
        }
    }

    let mut master_file = std::fs::File::from(master_fd);
    let mut raw_buf = [0u8; 4096];
    let mut pending = String::new();
    let mut full_log = Vec::<String>::new();
    let mut cancel_sent_at: Option<Instant> = None;

    loop {
        if cancel.is_cancelled() {
            match cancel_sent_at {
                None => {
                    unsafe {
                        libc::kill(-child_pid, libc::SIGTERM);
                    }
                    cancel_sent_at = Some(Instant::now());
                }
                Some(t) if t.elapsed() > Duration::from_secs(2) => unsafe {
                    libc::kill(-child_pid, libc::SIGKILL);
                },
                _ => {}
            }
        }

        let mut pfd = libc::pollfd {
            fd: master_file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let poll_rc = unsafe { libc::poll(&mut pfd, 1, 75) };
        if poll_rc > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP)) != 0 {
            match master_file.read(&mut raw_buf) {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = String::from_utf8_lossy(&raw_buf[..n]);
                    pending.push_str(&chunk);
                    drain_pty_lines(&mut pending, &mut full_log, &mut on_progress);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => break,
            }
        }

        if let Ok(Some(_)) = child.try_wait() {
            // Drain any remaining bytes buffered in PTY
            while let Ok(n) = master_file.read(&mut raw_buf) {
                if n == 0 {
                    break;
                }
                pending.push_str(&String::from_utf8_lossy(&raw_buf[..n]));
                drain_pty_lines(&mut pending, &mut full_log, &mut on_progress);
            }
            break;
        }
    }

    if !pending.trim().is_empty() {
        let mut tail = std::mem::take(&mut pending);
        tail.push('\n');
        drain_pty_lines(&mut tail, &mut full_log, &mut on_progress);
    }

    let status = child
        .wait()
        .map_err(|e| format!("Failed waiting for {program}: {e}"))?;
    cancel.clear_pid();

    let combined_log = full_log.join("\n");
    if cancel.is_cancelled() {
        return Err("Operation cancelled.".to_string());
    }

    if status.success() {
        Ok(combined_log)
    } else {
        let last_err = full_log
            .iter()
            .rev()
            .find(|l| {
                let lower = l.to_ascii_lowercase();
                lower.contains("error:") || lower.contains("failed") || lower.contains("not found")
            })
            .or_else(|| full_log.last())
            .cloned()
            .unwrap_or_else(|| format!("{program} exited with status {status}"));
        Err(last_err)
    }
}

fn open_pty(cols: u16, rows: u16) -> Result<(OwnedFd, OwnedFd), String> {
    let mut master: libc::c_int = -1;
    let mut slave: libc::c_int = -1;
    let ws = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &ws,
        )
    };
    if rc != 0 || master < 0 || slave < 0 {
        return Err(format!(
            "Failed to allocate PTY for flatpak progress: {}",
            std::io::Error::last_os_error()
        ));
    }
    unsafe { Ok((OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave))) }
}

fn dup_owned(fd: libc::c_int) -> Result<OwnedFd, String> {
    let duped = unsafe { libc::dup(fd) };
    if duped < 0 {
        return Err(format!(
            "Failed to dup PTY descriptor: {}",
            std::io::Error::last_os_error()
        ));
    }
    unsafe { Ok(OwnedFd::from_raw_fd(duped)) }
}

fn drain_pty_lines<F>(pending: &mut String, full_log: &mut Vec<String>, on_progress: &mut F)
where
    F: FnMut(ProgressUpdate),
{
    while let Some(pos) = pending.find(['\r', '\n']) {
        let raw_line: String = pending.drain(..=pos).collect();
        let cleaned = strip_ansi_escapes(&raw_line).trim().to_string();
        if cleaned.is_empty() {
            continue;
        }
        let update = parse_progress_line(&cleaned);
        if full_log.last().map(String::as_str) != Some(cleaned.as_str()) {
            // Keep log bounded to last 200 distinct lines
            if full_log.len() >= 200 {
                full_log.remove(0);
            }
            full_log.push(cleaned.clone());
        }
        on_progress(update);
    }
}

/// Strips ANSI CSI/OSC escape sequences from terminal output.
pub fn strip_ansi_escapes(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1B {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'[' => {
                    // CSI sequence: ends at byte in 0x40..=0x7E
                    i += 1;
                    while i < bytes.len() && !(0x40..=0x7E).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                }
                b']' => {
                    // OSC sequence: ends at BEL (0x07) or ST (ESC \)
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1B && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                _ => {
                    if let Some(ch) = raw[i..].chars().next() {
                        i += ch.len_utf8();
                    } else {
                        i += 1;
                    }
                }
            }
        } else {
            let ch = raw[i..].chars().next().unwrap();
            if !ch.is_control() || ch == '\t' {
                out.push(ch);
            }
            i += ch.len_utf8();
        }
    }
    out
}

/// Parses a single ANSI-stripped Flatpak output line into a progress fraction and readable status.
pub fn parse_progress_line(line: &str) -> ProgressUpdate {
    let cleaned = line.replace('\u{a0}', " ");
    let cleaned = cleaned.trim();
    let fraction = extract_percentage(cleaned).map(|p| (p as f64 / 100.0).clamp(0.0, 1.0));

    // Strip both bracketed `[████    ]` and unbracketed Unicode block bars (`████▌`) to keep UI crisp
    let status = strip_ascii_bar(cleaned);
    ProgressUpdate {
        fraction,
        status: if status.is_empty() {
            cleaned.to_string()
        } else {
            status
        },
        log_line: Some(cleaned.to_string()),
    }
}

fn extract_percentage(s: &str) -> Option<u32> {
    let bytes = s.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'%' && idx > 0 {
            let mut start = idx;
            while start > 0 && bytes[start - 1].is_ascii_digit() {
                start -= 1;
            }
            if start < idx {
                if let Ok(val) = s[start..idx].parse::<u32>() {
                    if val <= 100 {
                        return Some(val);
                    }
                }
            }
        }
    }
    None
}

fn strip_ascii_bar(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_bar = false;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '[' && !in_bar {
            // Check if this bracket contains progress bar characters (blocks, '=', '#', '-', spaces)
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == ']') {
                let inside = &chars[i + 1..i + 1 + rel_end];
                let looks_like_bar = !inside.is_empty()
                    && inside.iter().all(|&c| {
                        c == ' '
                            || c == '='
                            || c == '#'
                            || c == '-'
                            || c == '█'
                            || c == '▓'
                            || c == '▒'
                            || c == '░'
                            || c == '━'
                            || c == '─'
                            || c == '–'
                            || c == '▏'
                            || c == '▎'
                            || c == '▍'
                            || c == '▌'
                            || c == '▋'
                            || c == '▊'
                            || c == '▉'
                    });
                if looks_like_bar {
                    i += rel_end + 2;
                    in_bar = false;
                    continue;
                }
            }
        }
        // Strip standalone Unicode Block Elements (`U+2580..=U+259F`, e.g. Flatpak's unbracketed `████▌`)
        if ('\u{2580}'..='\u{259F}').contains(&ch) {
            i += 1;
            continue;
        }
        out.push(if ch == '\u{a0}' { ' ' } else { ch });
        i += 1;
    }
    // Collapse multiple spaces
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Launches an installed Flatpak app detached in its own session so closing the installer keeps it running.
pub fn launch_flatpak_app_detached(
    app_id: &str,
    branch: Option<&str>,
    scope: Option<InstallScope>,
) -> Result<(), String> {
    let mut cmd = Command::new("flatpak");
    cmd.arg("run");
    if let Some(sc) = scope {
        cmd.arg(sc.cli_flag());
    }
    if let Some(br) = branch.filter(|b| !b.is_empty()) {
        cmd.arg(format!("--branch={br}"));
    }
    cmd.arg(app_id)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }

    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to launch {app_id}: {e}"))
}

/// Runs headless runtime, remote, desktop handler, thumbnailer, and MIME association checks.
pub fn run_health_check(paths: &KansoFlatpakPaths) -> HealthCheckReport {
    let flatpak_available = binary_in_path("flatpak");
    let flatpak_version = if flatpak_available {
        Command::new("flatpak")
            .arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        None
    };
    let curl_available = binary_in_path("curl");
    let remotes = if flatpak_available {
        list_remotes()
    } else {
        Vec::new()
    };
    let flathub_remote_configured = remotes
        .iter()
        .any(|r| !r.disabled && r.name.eq_ignore_ascii_case("flathub"));
    let installed_apps = if flatpak_available {
        list_installed_apps(None)
    } else {
        Vec::new()
    };

    let system_mimeapps_installed = KansoFlatpakPaths::system_mimeapps_installed();
    let mimeapps_wired = fs::read_to_string(SYSTEM_MIMEAPPS_PATH)
        .map(|raw| {
            raw.contains("application/vnd.flatpak.ref=kanso-flatpak.desktop")
                && raw.contains("x-scheme-handler/flatpak+https=kanso-flatpak.desktop")
        })
        .unwrap_or(false);

    let ok = flatpak_available && curl_available;

    HealthCheckReport {
        ok,
        flatpak_available,
        flatpak_version,
        curl_available,
        flathub_seed_available: KansoFlatpakPaths::flathub_seed_available(),
        flathub_remote_configured,
        default_scope: default_install_scope(),
        desktop_handler_installed: KansoFlatpakPaths::desktop_handler_installed(),
        desktop_handler_path: DESKTOP_HANDLER_PATH.to_string(),
        thumbnailer_installed: KansoFlatpakPaths::thumbnailer_installed(),
        thumbnailer_path: THUMBNAILER_PATH.to_string(),
        system_mimeapps_installed,
        system_mimeapps_path: SYSTEM_MIMEAPPS_PATH.to_string(),
        mimeapps_wired,
        theme_mode: paths.read_theme_mode().as_str().to_string(),
        active_tokens_css: paths.active_tokens_css(),
        remotes_count: remotes.len(),
        installed_apps_count: installed_apps.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flatpak_list_and_remotes_tsv() {
        let list_out =
            "com.discordapp.Discord\tDiscord\t1.0.172\tstable\tflathub\tsystem\t599.1\u{a0}MB\n\
                        org.telegram.desktop\tTelegram\t7.5\tstable\tflathub\tuser\t278.6 MB\n";
        let apps = parse_flatpak_list_tsv(list_out, None);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].app_id, "com.discordapp.Discord");
        assert_eq!(apps[0].scope, InstallScope::System);
        assert_eq!(apps[0].installed_size.as_deref(), Some("599.1 MB"));
        assert_eq!(apps[1].scope, InstallScope::User);

        let remotes_out = "flathub\tFlathub\thttps://dl.flathub.org/repo/\tsystem\n\
                           flathub-beta\tFlathub Beta\thttps://dl.flathub.org/beta-repo/\tsystem,disabled\n";
        let remotes = parse_remotes_tsv(remotes_out, InstallScope::System);
        assert_eq!(remotes.len(), 2);
        assert!(!remotes[0].disabled);
        assert!(remotes[1].disabled);
    }

    #[test]
    fn parses_remote_info_output() {
        let raw = r#"
            ID: com.discordapp.Discord
           Ref: app/com.discordapp.Discord/x86_64/stable
          Arch: x86_64
        Branch: stable
 Download Size: 253.4 MB
Installed Size: 599.1 MB
       Runtime: org.freedesktop.Platform/x86_64/26.08
"#;
        let info = parse_remote_info_text("com.discordapp.Discord", raw);
        assert_eq!(info.download_size.as_deref(), Some("253.4 MB"));
        assert_eq!(info.installed_size.as_deref(), Some("599.1 MB"));
        assert_eq!(
            info.runtime.as_deref(),
            Some("org.freedesktop.Platform/x86_64/26.08")
        );
    }

    #[test]
    fn strips_ansi_and_parses_pty_progress_lines() {
        let raw = "\x1b[1mInstalling 1/2…\x1b[0m [██████    ]  60%  14.2 MB/s";
        let clean = strip_ansi_escapes(raw);
        let upd = parse_progress_line(&clean);
        assert_eq!(upd.fraction, Some(0.60));
        assert_eq!(upd.status, "Installing 1/2… 60% 14.2 MB/s");

        // Flatpak 1.18+ unbracketed Unicode block bar + non-breaking space in transfer rate
        let unbracketed = "Installing 2/2… ████▌                21%  17.4\u{a0}MB/s";
        let upd2 = parse_progress_line(unbracketed);
        assert_eq!(upd2.fraction, Some(0.21));
        assert_eq!(upd2.status, "Installing 2/2… 21% 17.4 MB/s");
    }

    #[test]
    fn pty_runner_streams_progress_and_supports_cancellation() {
        let cancel = CancelHandle::new();
        let mut seen_fractions = Vec::new();
        let args = vec![
            "-c".to_string(),
            "printf 'Downloading… [██  ] 25%%\\r'; sleep 0.05; printf 'Installing… [████] 100%%\\n'".to_string(),
        ];
        let res = run_command_with_pty("sh", &args, &cancel, |upd| {
            if let Some(f) = upd.fraction {
                seen_fractions.push((f * 100.0).round() as u32);
            }
        });
        assert!(res.is_ok(), "pty command should succeed: {res:?}");
        assert!(seen_fractions.contains(&25));
        assert!(seen_fractions.contains(&100));
    }

    #[test]
    fn merges_flatpak_extra_languages_without_clobbering_existing() {
        assert_eq!(
            merge_flatpak_extra_languages("*unset*\n", &["de"]).as_deref(),
            Some("de")
        );
        assert_eq!(
            merge_flatpak_extra_languages("", &["de"]).as_deref(),
            Some("de")
        );
        assert_eq!(
            merge_flatpak_extra_languages("ru;ja", &["de"]).as_deref(),
            Some("ru;ja;de")
        );
        assert_eq!(merge_flatpak_extra_languages("de;ru", &["de"]), None);
        assert_eq!(merge_flatpak_extra_languages("de", &["de"]), None);
    }

    #[test]
    fn find_matching_remote_never_falls_back_to_suggested_name_when_url_is_given() {
        let remotes = vec![ConfiguredRemote {
            name: "flathub".to_string(),
            title: "Flathub".to_string(),
            url: "https://dl.flathub.org/repo/".to_string(),
            scope: InstallScope::System,
            disabled: false,
        }];

        // Spoofed Url= with SuggestRemoteName=flathub must NOT match the trusted flathub remote.
        assert!(find_matching_remote(
            &remotes,
            Some("https://evil.example.org/repo/"),
            Some("flathub"),
        )
        .is_none());

        // Matching normalized URL resolves even if SuggestRemoteName differs.
        let matched = find_matching_remote(
            &remotes,
            Some("https://dl.flathub.org/repo"),
            Some("other-name"),
        );
        assert_eq!(matched.as_ref().map(|r| r.name.as_str()), Some("flathub"));

        // Suggested name fallback only applies when repo_url is None.
        let by_name = find_matching_remote(&remotes, None, Some("flathub"));
        assert_eq!(by_name.as_ref().map(|r| r.name.as_str()), Some("flathub"));
    }

    #[test]
    fn strip_ansi_escapes_handles_multibyte_char_after_esc() {
        assert_eq!(strip_ansi_escapes("\x1b█progress"), "progress");
    }
}
