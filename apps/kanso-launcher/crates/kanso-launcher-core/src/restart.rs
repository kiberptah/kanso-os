use crate::model::{LaunchAction, LauncherItem};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Wrappers that execute another command passed in subsequent arguments.
const COMMAND_WRAPPERS: &[&str] = &[
    "env",
    "nohup",
    "nice",
    "ionice",
    "setsid",
    "dbus-launch",
    "gamemoderun",
    "prime-run",
    "mangohud",
];

/// Terminal emulators that may wrap a `Terminal=true` desktop entry via `-e` / `--`.
const TERMINAL_WRAPPERS: &[&str] = &[
    "foot",
    "footclient",
    "alacritty",
    "kitty",
    "wezterm",
    "xterm",
    "urxvt",
    "gnome-terminal",
    "konsole",
];

/// Generic runtimes/interpreters where killing by bare binary name would hit unrelated apps.
const GENERIC_INTERPRETERS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "fish",
    "ksh",
    "python",
    "python2",
    "python3",
    "perl",
    "ruby",
    "node",
    "nodejs",
    "java",
    "javaw",
    "electron",
    "wine",
    "wine64",
    "flatpak",
    "kanso-appimage",
    "xdg-open",
    "gio",
];

/// Critical desktop/session processes that must never be terminated by an app restart.
const PROTECTED_PROCESS_NAMES: &[&str] = &[
    "awww-daemon",
    "blueman-applet",
    "dbus-broker",
    "dbus-daemon",
    "flatpak-portal",
    "flatpak-session",
    "flatpak-session-helper",
    "greetd",
    "hyprlock",
    "kanshi",
    "kanso-audio-rou",
    "kanso-audio-router",
    "kanso-calendar",
    "kanso-calendar-",
    "kanso-calendar-daemon",
    "kanso-launcher",
    "kanso-launcher-",
    "kanso-launcher-daemon",
    "kanso-notificat",
    "kanso-notifications",
    "kanso-notifications-daemon",
    "kanso-prompter",
    "kanso-share-pic",
    "kanso-share-picker",
    "kanso-switcher",
    "kanso-switcher-",
    "kanso-switcher-daemon",
    "kanso-volume",
    "kanso-volume-",
    "kanso-volume-daemon",
    "kanso-window-me",
    "kanso-window-menu",
    "kanso-window-menu-daemon",
    "login",
    "nm-applet",
    "pipewire",
    "polkitd",
    "regreet",
    "sfwbar",
    "sshd",
    "swayidle",
    "swaync",
    "systemd",
    "wayfire",
    "wireplumber",
    "xdg-desktop-por",
    "xdg-desktop-portal",
    "xdg-desktop-portal-gtk",
    "xdg-desktop-portal-wlr",
    "xdg-document-po",
    "xdg-document-portal",
    "xdg-permission-",
    "xdg-permission-store",
    "xfce-polkit",
    "xwayland",
];

/// Linux `TASK_COMM_LEN - 1` maximum length of `/proc/<pid>/comm`.
const LINUX_COMM_MAX_LEN: usize = 15;

/// Headless description of how to identify running windows and processes belonging to an app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestartMatchSpec {
    pub flatpak_id: Option<String>,
    pub appimage_id: Option<String>,
    /// Lowercase candidate Wayland `app-id` values (for Wayfire IPC view matching).
    pub app_ids: Vec<String>,
    /// Exact executable paths (e.g. `/usr/lib/firefox/firefox`) when non-generic.
    pub exec_paths: Vec<String>,
    /// Lowercase executable basenames (e.g. `firefox`) when non-generic.
    pub exec_names: Vec<String>,
    pub interpreter: Option<String>,
    /// Specific script/app arguments matched in `/proc/<pid>/cmdline` when launched via a generic runtime.
    pub script_args: Vec<String>,
}

/// Snapshot of a single `/proc/<pid>` entry owned by the current user.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcSnapshot {
    pub pid: u32,
    pub ppid: u32,
    pub start_time: u64,
    pub cgroup: String,
    pub comm: String,
    pub exe: Option<String>,
    pub cmdline: Vec<String>,
    pub appimage_env: Option<String>,
}

impl ProcSnapshot {
    pub fn protected(&self) -> bool {
        let exe = self.exe.as_deref();
        let argv0 = self.cmdline.first().map(String::as_str);
        if is_protected_process(&self.comm, exe) || is_protected_process("", argv0) {
            return true;
        }
        let settings = [Some(self.comm.as_str()), exe, argv0]
            .into_iter()
            .flatten()
            .any(|name| path_basename(name).eq_ignore_ascii_case("kanso-settings"));
        let has = |arg: &str| self.cmdline.iter().skip(1).any(|s| s == arg);
        settings && (has("watch-opacity") || has("bluetooth") && has("--applet"))
    }

    fn in_target_sandbox(&self, spec: &RestartMatchSpec) -> bool {
        match spec.flatpak_id.as_deref() {
            Some(id) => flatpak_instance(&self.cgroup, id).is_some(),
            None => !self.cgroup.contains("/app-flatpak-"),
        }
    }
}

/// Return the exact instance from a unified cgroup path. Never match an ID prefix.
pub fn flatpak_instance<'a>(cgroup: &'a str, id: &str) -> Option<&'a str> {
    let (_, unit) = cgroup.rsplit_once("/app.slice/app-flatpak-")?;
    let (app, instance) = unit.strip_suffix(".scope")?.rsplit_once('-')?;
    if instance.is_empty() || !instance.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    (app.replace("\\x2d", "-") == id).then_some(instance)
}

/// Extract PPID and process start time. A process name can itself contain a ')'.
pub fn process_identity(stat: &str) -> Option<(u32, u64)> {
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    if matches!(fields.next()?, "Z" | "X") {
        return None;
    }
    Some((fields.next()?.parse().ok()?, fields.nth(17)?.parse().ok()?))
}

/// Builds a `RestartMatchSpec` from a `LauncherItem` without performing any OS side effects.
pub fn build_restart_match_spec(item: &LauncherItem) -> RestartMatchSpec {
    let mut spec = RestartMatchSpec {
        flatpak_id: item.flatpak_id.clone().filter(|s| !s.trim().is_empty()),
        appimage_id: item.appimage_id.clone().filter(|s| !s.trim().is_empty()),
        ..Default::default()
    };

    let desktop_stem = strip_desktop_suffix(&item.id);
    push_unique_lower(&mut spec.app_ids, desktop_stem);
    if let Some(ref fp) = spec.flatpak_id {
        push_unique_lower(&mut spec.app_ids, fp);
    }

    if let LaunchAction::ExecCommand { argv, .. } = &item.action {
        let effective = unwrap_command_argv(argv);
        if let Some(cmd) = effective.first() {
            let cmd_base = path_basename(cmd).to_ascii_lowercase();

            if cmd_base == "flatpak" {
                if spec.flatpak_id.is_none() {
                    if let Some(fp_id) = extract_flatpak_run_app_id(effective) {
                        push_unique_lower(&mut spec.app_ids, &fp_id);
                        spec.flatpak_id = Some(fp_id);
                    }
                }
            } else if cmd_base == "kanso-appimage" {
                if let Some(ai_id) = extract_kanso_appimage_id(effective) {
                    if spec.appimage_id.is_none() {
                        spec.appimage_id = Some(ai_id.clone());
                    }
                    push_unique_string(&mut spec.script_args, &ai_id);
                }
            } else if is_generic_interpreter(&cmd_base) {
                if let Some(script) = extract_interpreter_target_arg(&effective[1..]) {
                    // A relative filename, module name or subcommand can refer to
                    // unrelated projects. Only use the window identity in that case.
                    if Path::new(script).is_absolute() {
                        spec.interpreter = Some(cmd_base);
                        push_unique_string(&mut spec.script_args, script);
                    }
                }
            } else {
                if cmd.contains('/') {
                    push_unique_string(&mut spec.exec_paths, cmd);
                }
                if !cmd_base.is_empty() {
                    push_unique_lower(&mut spec.exec_names, &cmd_base);
                    push_unique_lower(&mut spec.app_ids, &cmd_base);
                }
            }
        }
    }

    spec
}

/// Returns `true` when a Wayfire view `app-id` corresponds to `spec`.
pub fn view_matches_spec(app_id: &str, spec: &RestartMatchSpec) -> bool {
    let trimmed = app_id.trim();
    if trimmed.is_empty() {
        return false;
    }
    let normalized = strip_desktop_suffix(trimmed).to_ascii_lowercase();
    let lower = trimmed.to_ascii_lowercase();
    spec.app_ids
        .iter()
        .any(|candidate| *candidate == lower || *candidate == normalized)
}

/// Returns `true` when a process belongs to critical desktop/session infrastructure
/// and must never be killed by an application restart.
pub fn is_protected_process(comm: &str, exe: Option<&str>) -> bool {
    let comm_lower = comm.trim().to_ascii_lowercase();
    if PROTECTED_PROCESS_NAMES
        .iter()
        .any(|p| comm_matches_name(&comm_lower, p))
    {
        return true;
    }
    if let Some(exe_path) = exe {
        let base = path_basename(exe_path).to_ascii_lowercase();
        if PROTECTED_PROCESS_NAMES.iter().any(|p| *p == base) {
            return true;
        }
    }
    false
}

/// Returns `true` when a single `/proc/<pid>` snapshot directly matches `spec`.
pub fn process_matches_spec(proc: &ProcSnapshot, spec: &RestartMatchSpec) -> bool {
    if proc.pid <= 1 || proc.protected() || !proc.in_target_sandbox(spec) {
        return false;
    }
    if spec.flatpak_id.is_some() {
        return true;
    }

    // Kanso AppImage ID match via APPIMAGE environment variable or cmdline.
    if let Some(ref ai_id) = spec.appimage_id {
        if proc.appimage_env.as_deref().is_some_and(|path| {
            spec.exec_paths.iter().any(|p| p == path)
                || Path::new(path)
                    .file_stem()
                    .is_some_and(|stem| stem.eq_ignore_ascii_case(std::ffi::OsStr::new(ai_id)))
        }) {
            return true;
        }
        return proc
            .cmdline
            .first()
            .is_some_and(|cmd| path_basename(cmd) == "kanso-appimage")
            && extract_kanso_appimage_id(&proc.cmdline).as_ref() == Some(ai_id);
    }

    // A known absolute executable path overrides basename and truncated comm matches.
    if let Some(path) = &proc.exe {
        if !spec.exec_paths.is_empty() {
            return spec.exec_paths.contains(path);
        }
    }

    // Non-generic executable basename / comm / argv[0] match.
    if !spec.exec_names.is_empty() {
        let exe_base = proc
            .exe
            .as_deref()
            .map(|p| path_basename(p).to_ascii_lowercase());
        let argv0_base = proc
            .cmdline
            .first()
            .map(|a| path_basename(a).to_ascii_lowercase());
        let comm_lower = proc.comm.trim().to_ascii_lowercase();

        for target in &spec.exec_names {
            if exe_base.as_deref() == Some(target.as_str())
                || argv0_base.as_deref() == Some(target.as_str())
                || comm_matches_name(&comm_lower, target)
            {
                return true;
            }
        }
    }

    // A filename anywhere in another process's argv (e.g. an editor) is not ownership.
    proc.cmdline.split_first().is_some_and(|(program, args)| {
        spec.interpreter
            .as_ref()
            .is_some_and(|name| path_basename(program).eq_ignore_ascii_case(name))
            && extract_interpreter_target_arg(args)
                .is_some_and(|arg| spec.script_args.iter().any(|target| target == arg))
    })
}

/// Resolves all user PIDs to terminate for a restart:
/// - directly matched processes from `/proc` + PIDs reported by matching Wayfire views
/// - plus all descendant processes of those matched PIDs
/// - strictly excluding PID <= 1, `self_pid`, any ancestor of `self_pid`, and protected processes.
pub fn collect_target_pids(
    procs: &[ProcSnapshot],
    spec: &RestartMatchSpec,
    wayfire_view_pids: &[u32],
    self_pid: u32,
) -> Vec<u32> {
    let by_pid: HashMap<u32, &ProcSnapshot> = procs.iter().map(|p| (p.pid, p)).collect();

    // Compute protected ancestor chain of self_pid so we never kill ourselves or our session tree.
    let mut excluded: HashSet<u32> = HashSet::new();
    excluded.insert(0);
    excluded.insert(1);
    excluded.insert(self_pid);
    let mut cur = self_pid;
    for _ in 0..64 {
        let Some(p) = by_pid.get(&cur) else {
            break;
        };
        if p.ppid <= 1 || !excluded.insert(p.ppid) {
            break;
        }
        cur = p.ppid;
    }

    let is_killable = |pid: u32| -> bool {
        if excluded.contains(&pid) {
            return false;
        }
        by_pid
            .get(&pid)
            .is_some_and(|p| !p.protected() && p.in_target_sandbox(spec))
    };

    let mut matched: HashSet<u32> = HashSet::new();
    for &pid in wayfire_view_pids {
        if is_killable(pid)
            && (spec.exec_paths.is_empty() || process_matches_spec(by_pid[&pid], spec))
        {
            matched.insert(pid);
        }
    }
    for proc in procs {
        if is_killable(proc.pid) && process_matches_spec(proc, spec) {
            matched.insert(proc.pid);
        }
    }

    // Expand to include descendant processes (e.g. browser content/GPU workers, helper children).
    let mut children_by_ppid: HashMap<u32, Vec<u32>> = HashMap::new();
    for proc in procs {
        children_by_ppid
            .entry(proc.ppid)
            .or_default()
            .push(proc.pid);
    }

    let mut stack: Vec<u32> = matched.iter().copied().collect();
    while let Some(pid) = stack.pop() {
        if let Some(children) = children_by_ppid.get(&pid) {
            for &child in children {
                if by_pid[&pid].cgroup == by_pid[&child].cgroup
                    && is_killable(child)
                    && matched.insert(child)
                {
                    stack.push(child);
                }
            }
        }
    }

    let mut out: Vec<u32> = matched.into_iter().collect();
    out.sort_unstable();
    out
}

pub fn unwrap_command_argv(argv: &[String]) -> &[String] {
    let mut slice = argv;
    for _ in 0..8 {
        let Some(first) = slice.first() else {
            break;
        };
        let base = path_basename(first).to_ascii_lowercase();

        if base == "env" {
            let mut idx = 1;
            while idx < slice.len() {
                let tok = &slice[idx];
                if tok == "--" {
                    idx += 1;
                    break;
                }
                if tok == "-u" || tok == "--unset" {
                    idx += 2;
                    continue;
                }
                if tok.starts_with('-') || tok.contains('=') {
                    idx += 1;
                    continue;
                }
                break;
            }
            slice = &slice[idx.min(slice.len())..];
            continue;
        }

        if base == "systemd-run" {
            let mut idx = 1;
            while idx < slice.len() {
                let tok = &slice[idx];
                if tok == "--" {
                    idx += 1;
                    break;
                }
                if tok.starts_with('-') {
                    idx += 1;
                    continue;
                }
                break;
            }
            slice = &slice[idx.min(slice.len())..];
            continue;
        }

        if COMMAND_WRAPPERS.iter().any(|w| *w == base) {
            let mut idx = 1;
            while idx < slice.len() && slice[idx].starts_with('-') {
                idx += 1;
            }
            slice = &slice[idx.min(slice.len())..];
            continue;
        }

        if TERMINAL_WRAPPERS.iter().any(|t| *t == base) {
            if let Some(pos) = slice
                .iter()
                .position(|tok| tok == "-e" || tok == "--execute" || tok == "--")
            {
                if pos + 1 < slice.len() {
                    slice = &slice[pos + 1..];
                    continue;
                }
            }
        }

        break;
    }
    slice
}

fn flatpak_ref(argv: &[String]) -> Option<usize> {
    let run = argv.iter().position(|tok| tok == "run")?;
    (run + 1..argv.len()).find(|&i| !argv[i].starts_with('-'))
}

fn extract_flatpak_run_app_id(argv: &[String]) -> Option<String> {
    let reference = &argv[flatpak_ref(argv)?];
    let id = reference
        .strip_prefix("app/")
        .unwrap_or(reference)
        .split('/')
        .next()?;
    (id.contains('.')
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)))
    .then(|| id.to_string())
}

/// Check the actual deployment selected by Exec, including its branch and architecture.
/// A stale or inconsistent X-Flatpak key is never sufficient authority to stop an app.
pub fn flatpak_info_args(argv: &[String], expected_id: &str) -> Option<Vec<String>> {
    if path_basename(argv.first()?) != "flatpak" || extract_flatpak_run_app_id(argv)? != expected_id
    {
        return None;
    }
    let pos = flatpak_ref(argv)?;
    let mut args = vec!["info".to_string(), "--show-ref".to_string()];
    let mut branch = None;
    for arg in &argv[1..pos] {
        if let Some(value) = arg.strip_prefix("--branch=") {
            branch = Some(value.to_string());
        } else if arg.starts_with("--arch=")
            || arg.starts_with("--installation=")
            || matches!(arg.as_str(), "--system" | "--user")
        {
            args.push(arg.clone());
        }
    }
    args.push("--".into());
    args.push(argv[pos].clone());
    args.extend(branch);
    Some(args)
}

/// Check both the registered Flatpak wrappers and all discovered scopes, including tray apps.
pub fn verified_instances(ps: &str, deployment: &str, procs: &[ProcSnapshot]) -> bool {
    let Some((app, arch_branch)) = deployment
        .strip_prefix("app/")
        .and_then(|s| s.split_once('/'))
    else {
        return false;
    };
    let Some((arch, branch)) = arch_branch.split_once('/') else {
        return false;
    };
    let mut known = HashSet::new();
    for line in ps.lines() {
        let mut fields = line.split('\t');
        if fields.next() != Some(app) {
            continue;
        }
        let (Some(instance), Some(pid)) = (
            fields.next(),
            fields.next().and_then(|s| s.parse::<u32>().ok()),
        ) else {
            return false;
        };
        if fields.next() != Some(arch)
            || fields.next() != Some(branch)
            || !procs
                .iter()
                .any(|p| p.pid == pid && flatpak_instance(&p.cgroup, app) == Some(instance))
        {
            return false;
        }
        known.insert(instance);
    }
    procs
        .iter()
        .filter_map(|p| flatpak_instance(&p.cgroup, app))
        .all(|instance| known.contains(instance))
}

fn extract_kanso_appimage_id(argv: &[String]) -> Option<String> {
    let run_pos = argv.iter().position(|tok| tok == "run")?;
    argv[run_pos + 1..]
        .iter()
        .find(|tok| !tok.starts_with('-') && !tok.trim().is_empty())
        .cloned()
}

fn extract_interpreter_target_arg(args: &[String]) -> Option<&str> {
    let mut skip_next = false;
    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if arg == "-c" || arg == "-e" {
            return None;
        }
        if arg == "-m" || arg == "-jar" || arg == "-cp" || arg == "-classpath" {
            if arg == "-cp" || arg == "-classpath" {
                skip_next = true;
            }
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        if !arg.trim().is_empty() {
            return Some(arg.as_str());
        }
    }
    None
}

fn is_generic_interpreter(base_lower: &str) -> bool {
    if GENERIC_INTERPRETERS.contains(&base_lower) {
        return true;
    }
    // Match versioned interpreters like python3.12, electron32, node20
    (base_lower.starts_with("python")
        && base_lower[6..]
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.'))
        || (base_lower.starts_with("electron")
            && base_lower[8..].chars().all(|c| c.is_ascii_digit()))
}

fn comm_matches_name(comm_lower: &str, name_lower: &str) -> bool {
    if comm_lower.is_empty() || name_lower.is_empty() {
        return false;
    }
    if comm_lower == name_lower {
        return true;
    }
    if name_lower.len() > LINUX_COMM_MAX_LEN
        && comm_lower.len() == LINUX_COMM_MAX_LEN
        && name_lower.starts_with(comm_lower)
    {
        return true;
    }
    false
}

fn strip_desktop_suffix(id: &str) -> &str {
    id.strip_suffix(".desktop")
        .or_else(|| id.strip_suffix(".DESKTOP"))
        .unwrap_or(id)
}

fn path_basename(raw: &str) -> &str {
    Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(raw)
}

fn push_unique_lower(vec: &mut Vec<String>, val: &str) {
    let lower = val.trim().to_ascii_lowercase();
    if !lower.is_empty() && !vec.iter().any(|existing| existing == &lower) {
        vec.push(lower);
    }
}

fn push_unique_string(vec: &mut Vec<String>, val: &str) {
    let trimmed = val.trim();
    if !trimmed.is_empty() && !vec.iter().any(|existing| existing == trimmed) {
        vec.push(trimmed.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ItemKind;

    fn sample_item(id: &str, argv: &[&str]) -> LauncherItem {
        LauncherItem {
            id: id.to_string(),
            kind: ItemKind::Application,
            title: id.to_string(),
            subtitle: None,
            icon: None,
            categories: Vec::new(),
            keywords: Vec::new(),
            desktop_path: None,
            appimage_id: None,
            flatpak_id: None,
            added_epoch_secs: 0,
            modified_epoch_secs: 0,
            action: LaunchAction::ExecCommand {
                argv: argv.iter().map(|s| (*s).to_string()).collect(),
                working_dir: None,
                display: Default::default(),
            },
        }
    }

    #[test]
    fn flatpak_identity_checks_exact_escaped_scope_and_wrapper() {
        let id = "org.desktop_plus.desktop-plus";
        let sandbox = |pid, app: &str, instance| ProcSnapshot {
            pid,
            cgroup: format!("/app.slice/app-flatpak-{app}-{instance}.scope"),
            ..Default::default()
        };
        let app = r"org.desktop_plus.desktop\x2dplus";
        let procs = vec![
            sandbox(21, app, 192),
            sandbox(22, app, 192),
            sandbox(23, app, 193),
            sandbox(24, "org.desktop_plus.desktop-plus-beta", 194),
            ProcSnapshot {
                pid: 25,
                ..Default::default()
            },
        ];
        let spec = build_restart_match_spec(&sample_item("test.desktop", &["flatpak", "run", id]));
        assert_eq!(
            collect_target_pids(&procs, &spec, &[24, 25, 99], 2),
            [21, 22, 23]
        );
        let valid = format!("{id}\t192\t21\tx86_64\tstable\n{id}\t193\t23\tx86_64\tstable\n");
        let deployment = &format!("app/{id}/x86_64/stable");
        assert!(verified_instances(&valid, deployment, &procs));
        assert!(!verified_instances(&valid, deployment, &[]));
        assert!(!verified_instances(
            &valid.replacen("stable", "beta", 1),
            deployment,
            &procs
        ));
        assert!(!verified_instances(
            &valid.replace("193", "195"),
            deployment,
            &procs
        ));
        assert!(!verified_instances(
            &valid.replace("21", "25"),
            deployment,
            &procs
        ));
        assert!(!verified_instances("", deployment, &procs));
        assert!(verified_instances("", deployment, &[]));
        let native = build_restart_match_spec(&sample_item("native.desktop", &["native"]));
        assert_eq!(collect_target_pids(&procs, &native, &[21, 25, 99], 2), [25]);
    }

    #[test]
    fn refuses_conflicting_executable_despite_duplicate_name_and_window_id() {
        let spec = build_restart_match_spec(&sample_item("tool.desktop", &["/opt/foo/tool"]));
        let proc = ProcSnapshot {
            pid: 321,
            comm: "tool".into(),
            exe: Some("/opt/bar/tool".into()),
            ..Default::default()
        };
        assert!(collect_target_pids(&[proc], &spec, &[321], 2).is_empty());
    }

    #[test]
    fn flatpak_deployment_preflight_rejects_mismatched_metadata() {
        let argv = [
            "flatpak",
            "run",
            "--arch=x86_64",
            "--branch=stable",
            "--command=app",
            "org.example.App",
            "--branch=other",
        ]
        .map(String::from);
        assert_eq!(
            flatpak_info_args(&argv, "org.example.App").unwrap(),
            [
                "info",
                "--show-ref",
                "--arch=x86_64",
                "--",
                "org.example.App",
                "stable"
            ]
        );
        assert!(flatpak_info_args(&argv, "org.example.Other").is_none());
    }

    #[test]
    fn process_ownership_ignores_script_basenames_and_other_scopes() {
        let spec = build_restart_match_spec(&sample_item(
            "tool.desktop",
            &["python3", "/opt/app/main.py"],
        ));
        let process = |pid, cmd, arg, group: &str| ProcSnapshot {
            pid,
            ppid: 201,
            cmdline: vec![String::from(cmd), String::from(arg)],
            cgroup: group.to_string(),
            ..Default::default()
        };
        let procs = vec![
            ProcSnapshot {
                ppid: 1,
                ..process(201, "python3", "/opt/app/main.py", "tool")
            },
            process(202, "python3", "/other/main.py", "other"),
            process(203, "editor", "/opt/app/main.py", "other"),
            process(204, "helper", "", "tool"),
            process(205, "node", "/opt/app/main.py", "other"),
            process(206, "python3", "main.py", "other"),
        ];
        assert_eq!(collect_target_pids(&procs, &spec, &[], 2), [201, 204]);
        let relative =
            build_restart_match_spec(&sample_item("tool.desktop", &["python3", "main.py"]));
        assert!(collect_target_pids(&procs, &relative, &[], 2).is_empty());
        assert_eq!(collect_target_pids(&procs, &relative, &[206], 2), [206]);
    }

    #[test]
    fn protects_session_infrastructure_by_exe_comm_or_argv() {
        for name in [
            "Xwayland",
            "xdg-document-po",
            "xdg-desktop-portal-wlr",
            "flatpak-session-helper",
            "kanso-switcher",
            "kanso-audio-router",
            "kanso-calendar",
            "xfce-polkit",
        ] {
            assert!(is_protected_process(name, None));
            assert!(ProcSnapshot {
                cmdline: vec![format!("/usr/bin/{name}")],
                ..Default::default()
            }
            .protected());
        }
        let settings = |args: &[&str]| ProcSnapshot {
            comm: "kanso-settings".to_owned(),
            cmdline: std::iter::once("kanso-settings")
                .chain(args.iter().copied())
                .map(String::from)
                .collect(),
            ..Default::default()
        };
        assert!(settings(&["watch-opacity"]).protected());
        assert!(settings(&["bluetooth", "--applet"]).protected());
        assert!(!settings(&["--page", "bluetooth"]).protected());
    }

    #[test]
    fn parses_start_time_without_assuming_simple_process_names() {
        let stat = "42 (worker ) thread) S 31 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 777 19";
        assert_eq!(process_identity(stat), Some((31, 777)));
        assert_eq!(process_identity(&stat.replace(" S ", " Z ")), None);
        assert_eq!(process_identity("42 (truncated) S 31"), None);
    }

    #[test]
    fn unwraps_env_and_terminal_wrappers_without_targeting_terminal_emulator() {
        let term_app = sample_item("htop.desktop", &["foot", "-e", "htop"]);
        let spec = build_restart_match_spec(&term_app);
        assert_eq!(spec.exec_names, vec!["htop"]);
        assert!(!spec.exec_names.iter().any(|n| n == "foot"));

        let foot_app = sample_item("foot.desktop", &["env", "TERM=foot", "/usr/bin/foot"]);
        let foot_spec = build_restart_match_spec(&foot_app);
        assert_eq!(foot_spec.exec_names, vec!["foot"]);
        assert_eq!(foot_spec.exec_paths, vec!["/usr/bin/foot"]);
    }

    #[test]
    fn extracts_flatpak_and_interpreter_targets_safely() {
        let fp_item = sample_item(
            "org.gimp.GIMP.desktop",
            &[
                "/usr/bin/flatpak",
                "run",
                "--branch=stable",
                "--arch=x86_64",
                "org.gimp.GIMP",
            ],
        );
        let fp_spec = build_restart_match_spec(&fp_item);
        assert_eq!(fp_spec.flatpak_id.as_deref(), Some("org.gimp.GIMP"));
        assert!(fp_spec.exec_names.is_empty());
        assert!(view_matches_spec("org.gimp.GIMP", &fp_spec));

        let py_item = sample_item(
            "mytool.desktop",
            &["/usr/bin/python3", "/usr/share/mytool/main.py"],
        );
        let py_spec = build_restart_match_spec(&py_item);
        assert!(py_spec.exec_names.is_empty());
        assert_eq!(py_spec.script_args, vec!["/usr/share/mytool/main.py"]);
    }

    #[test]
    fn collects_matched_pids_and_descendants_while_protecting_self_ancestors_and_desktop() {
        let item = sample_item("firefox.desktop", &["/usr/lib/firefox/firefox"]);
        let spec = build_restart_match_spec(&item);

        let procs = vec![
            ProcSnapshot {
                pid: 100,
                ppid: 1,
                comm: "wayfire".into(),
                exe: Some("/usr/bin/wayfire".into()),
                cmdline: vec!["wayfire".into()],
                appimage_env: None,
                ..Default::default()
            },
            ProcSnapshot {
                pid: 200,
                ppid: 100,
                comm: "kanso-launcher-".into(),
                exe: Some("/usr/bin/kanso-launcher-daemon".into()),
                cmdline: vec!["kanso-launcher-daemon".into()],
                appimage_env: None,
                ..Default::default()
            },
            ProcSnapshot {
                pid: 300,
                ppid: 1,
                comm: "firefox".into(),
                exe: Some("/usr/lib/firefox/firefox".into()),
                cmdline: vec!["/usr/lib/firefox/firefox".into()],
                appimage_env: None,
                ..Default::default()
            },
            ProcSnapshot {
                pid: 301,
                ppid: 300,
                comm: "Isolated Web Co".into(),
                exe: Some("/usr/lib/firefox/firefox".into()),
                cmdline: vec!["/usr/lib/firefox/firefox".into(), "-contentproc".into()],
                appimage_env: None,
                ..Default::default()
            },
            ProcSnapshot {
                pid: 302,
                ppid: 301,
                comm: "helper-worker".into(),
                exe: Some("/usr/lib/firefox/glxtest".into()),
                cmdline: vec!["/usr/lib/firefox/glxtest".into()],
                appimage_env: None,
                ..Default::default()
            },
            ProcSnapshot {
                pid: 400,
                ppid: 1,
                comm: "thunar".into(),
                exe: Some("/usr/bin/thunar".into()),
                cmdline: vec!["thunar".into()],
                appimage_env: None,
                ..Default::default()
            },
        ];

        // Even if wayfire_view_pids somehow included self or wayfire, they must be excluded.
        let pids = collect_target_pids(&procs, &spec, &[100, 200, 300], 200);
        assert_eq!(pids, vec![300, 301, 302]);
    }

    #[test]
    fn matches_truncated_linux_comm_and_appimage_env() {
        let long_item = sample_item(
            "kanso-settings.desktop",
            &["/usr/bin/kanso-settings-daemon"],
        );
        let long_spec = build_restart_match_spec(&long_item);
        let proc_trunc = ProcSnapshot {
            pid: 500,
            ppid: 1,
            comm: "kanso-settings-".into(),
            exe: None,
            cmdline: Vec::new(),
            appimage_env: None,
            ..Default::default()
        };
        assert!(process_matches_spec(&proc_trunc, &long_spec));

        let mut ai_item = sample_item("obsidian.desktop", &["kanso-appimage", "run", "obsidian"]);
        ai_item.appimage_id = Some("obsidian".into());
        let ai_spec = build_restart_match_spec(&ai_item);
        let proc_ai = ProcSnapshot {
            pid: 600,
            ppid: 1,
            comm: "obsidian".into(),
            exe: Some("/tmp/.mount_Obsid/obsidian".into()),
            cmdline: vec!["/tmp/.mount_Obsid/obsidian".into()],
            appimage_env: Some("/home/test/.local/share/kanso-appimages/obsidian.AppImage".into()),
            ..Default::default()
        };
        assert!(process_matches_spec(&proc_ai, &ai_spec));
    }
}
