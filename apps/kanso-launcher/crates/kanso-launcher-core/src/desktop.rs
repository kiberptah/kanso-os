pub mod import;
use crate::category::{map_xdg_categories, StandardCategory};
use crate::display::DisplayMode;
use crate::model::{LaunchAction, LauncherItem};
use crate::restart::{build_restart_match_spec, RestartMatchSpec};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopApp {
    pub desktop_id: String,
    pub name: String,
    pub generic_name: Option<String>,
    pub comment: Option<String>,
    pub icon: Option<String>,
    pub exec: String,
    pub working_dir: Option<String>,
    pub terminal: bool,
    pub categories: Vec<StandardCategory>,
    pub raw_categories: Vec<String>,
    pub keywords: Vec<String>,
    pub desktop_path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appimage_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flatpak_id: Option<String>,
    #[serde(default)]
    pub added_epoch_secs: u64,
    #[serde(default)]
    pub modified_epoch_secs: u64,
}

impl DesktopApp {
    /// Builds an executable argv vector expanding freedesktop `Exec=` field codes
    /// and wrapping `Terminal=true` apps in `foot -e` (or `$TERMINAL -e`).
    pub fn resolve_launch_argv(&self) -> Option<Vec<String>> {
        parse_exec_command(
            &self.exec,
            &self.name,
            self.icon.as_deref(),
            &self.desktop_path,
            self.terminal,
        )
    }
}

#[derive(Debug)]
enum ParsedEntry {
    Hidden,
    Ignored,
    App(Box<DesktopApp>),
}

/// Discovers visible `.desktop` applications across `app_dirs` (ordered highest -> lowest priority).
/// Higher-priority entries override or hide lower-priority entries sharing the same desktop ID.
pub fn discover_desktop_apps(app_dirs: &[PathBuf]) -> Vec<DesktopApp> {
    let desktops = current_desktops();
    let mut by_id: HashMap<String, Option<DesktopApp>> = HashMap::new();

    for root in app_dirs {
        if !root.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        collect_desktop_files(root, root, &mut files);
        files.sort_by(|a, b| a.0.cmp(&b.0));

        for (desktop_id, path) in files {
            if by_id.contains_key(&desktop_id) {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            match parse_desktop_file(&desktop_id, &path, &raw, &desktops) {
                ParsedEntry::Hidden => {
                    by_id.insert(desktop_id, None);
                }
                ParsedEntry::Ignored => {}
                ParsedEntry::App(app) => {
                    by_id.insert(desktop_id, Some(*app));
                }
            }
        }
    }

    let mut apps: Vec<DesktopApp> = by_id.into_values().flatten().collect();
    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.desktop_id.cmp(&b.desktop_id))
    });
    apps
}

/// Computes a lightweight fingerprint of application directories so the daemon only
/// re-indexes `.desktop` files when packages/shortcuts actually changed on disk.
pub fn fingerprint_app_dirs(app_dirs: &[PathBuf]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for dir in app_dirs {
        dir.hash(&mut hasher);
        if let Ok(meta) = fs::metadata(dir) {
            if let Ok(modified) = meta.modified() {
                if let Ok(dur) = modified.duration_since(UNIX_EPOCH) {
                    dur.as_secs().hash(&mut hasher);
                    dur.subsec_nanos().hash(&mut hasher);
                }
            }
        }
        if let Ok(entries) = fs::read_dir(dir) {
            let mut count = 0usize;
            for entry in entries.flatten() {
                count += 1;
                if let Ok(ft) = entry.file_type() {
                    if ft.is_dir() {
                        if let Ok(sub_meta) = entry.metadata() {
                            if let Ok(m) = sub_meta.modified() {
                                if let Ok(dur) = m.duration_since(UNIX_EPOCH) {
                                    entry.file_name().hash(&mut hasher);
                                    dur.as_secs().hash(&mut hasher);
                                }
                            }
                        }
                    }
                }
            }
            count.hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn collect_desktop_files(root: &Path, current: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(current) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            collect_desktop_files(root, &path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("desktop"))
        {
            if let Ok(rel) = path.strip_prefix(root) {
                let id = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("-");
                out.push((id, path));
            }
        }
    }
}

fn current_desktops() -> Vec<String> {
    env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_else(|_| "wayfire".to_string())
        .split(':')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn section_values(content: &str, name: &str) -> Option<HashMap<String, String>> {
    let mut found = false;
    let mut values: HashMap<String, String> = HashMap::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = &line[1..line.len() - 1];
            if found {
                break;
            }
            found = section == name;
            continue;
        }
        if !found {
            continue;
        }
        if let Some((key, val)) = line.split_once('=') {
            let k = key.trim();
            // Keep unlocalized canonical keys (localized keys like Name[fr] contain '[')
            if !k.contains('[') {
                values
                    .entry(k.to_string())
                    .or_insert_with(|| val.trim().to_string());
            }
        }
    }

    found.then_some(values)
}

/// Preview only actions the desktop file advertises. Resolve the command
/// again on activation so a removed action cannot run from an old preview.
pub fn desktop_actions(item: &LauncherItem) -> Vec<(String, String)> {
    let Some(text) = item
        .desktop_path
        .as_ref()
        .and_then(|p| fs::read_to_string(p).ok())
    else {
        return vec![];
    };
    let Some(entry) = section_values(&text, "Desktop Entry") else {
        return vec![];
    };
    let Some(actions) = entry.get("Actions") else {
        return vec![];
    };
    let mut actions: Vec<_> = split_list(actions)
        .into_iter()
        .filter_map(|id| {
            let group = section_values(&text, &format!("Desktop Action {id}"))?;
            let name = unescape_desktop_string(group.get("Name")?);
            action_item(item, &text, &entry, &id)?;
            Some((id, name))
        })
        .collect();
    actions.sort_by_key(|(id, _)| !is_new_window(id));
    actions
}

pub fn is_new_window(id: &str) -> bool {
    id.eq_ignore_ascii_case("new-window") || id.eq_ignore_ascii_case("new-empty-window")
}

/// Only accept actions declared by an indexed desktop file. The taskbar never supplies argv.
pub fn resolve_desktop_action(item: &LauncherItem, action: &str) -> Option<LauncherItem> {
    let path = item.desktop_path.as_ref()?;
    let text = fs::read_to_string(path).ok()?;
    let entry = section_values(&text, "Desktop Entry")?;
    if !split_list(entry.get("Actions")?)
        .iter()
        .any(|id| id == action)
    {
        return None;
    }
    action_item(item, &text, &entry, action)
}

fn action_item(
    item: &LauncherItem,
    text: &str,
    entry: &HashMap<String, String>,
    action: &str,
) -> Option<LauncherItem> {
    let path = item.desktop_path.as_ref()?;
    let group = section_values(text, &format!("Desktop Action {action}"))?;
    let terminal = is_true(entry.get("Terminal"));
    let argv = parse_exec_command(
        &unescape_desktop_string(group.get("Exec")?),
        // A launcher display override must never change action arguments.
        &unescape_desktop_string(entry.get("Name")?),
        entry
            .get("Icon")
            .map(|s| unescape_desktop_string(s))
            .as_deref(),
        path,
        terminal,
    )?;
    let mut app = item.clone();
    let LaunchAction::ExecCommand {
        argv: args,
        display,
        ..
    } = &mut app.action
    else {
        return None;
    };
    // A desktop action can use a different executable, including a sandbox wrapper.
    if *display == DisplayMode::Xwayland {
        *display = DisplayMode::for_command(&argv, terminal, item.flatpak_id.is_some(), true);
    }
    *args = argv;
    Some(app)
}

/// Read hints and action arguments from the same desktop file on the launch worker.
pub struct WindowHints {
    pub identity: RestartMatchSpec,
    pub single: bool,
    pub new_window: Option<LauncherItem>,
}

pub fn window_hints(item: &LauncherItem) -> WindowHints {
    let text = item
        .desktop_path
        .as_ref()
        .and_then(|path| fs::read_to_string(path).ok())
        .unwrap_or_default();
    let entry = section_values(&text, "Desktop Entry").unwrap_or_default();
    let new_window = entry.get("Actions").and_then(|actions| {
        split_list(actions)
            .iter()
            .filter(|id| is_new_window(id))
            .find_map(|id| action_item(item, &text, &entry, id))
    });
    // These aliases are for focus only. Never widen the set of windows
    // that Restart may close.
    let mut identity = build_restart_match_spec(item);
    if let Some(class) = entry.get("StartupWMClass").filter(|s| !s.is_empty()) {
        identity
            .app_ids
            .push(unescape_desktop_string(class).to_ascii_lowercase());
    }
    if identity
        .exec_names
        .iter()
        .any(|name| name == "kanso-settings")
    {
        identity.app_ids.push("org.kansoos.settings".into());
    }
    WindowHints {
        identity,
        single: item.id == "kanso-settings.desktop"
            || is_true(entry.get("SingleMainWindow"))
            || is_true(entry.get("X-GNOME-SingleWindow")),
        new_window,
    }
}

fn parse_desktop_file(
    desktop_id: &str,
    path: &Path,
    content: &str,
    desktops: &[String],
) -> ParsedEntry {
    let Some(values) = section_values(content, "Desktop Entry") else {
        return ParsedEntry::Ignored;
    };

    // Other desktop clients see the exported file. Launcher already has
    // the original shortcut and must never index its own launch trampoline.
    if is_true(values.get("X-Kanso-Shortcut")) || is_true(values.get("Hidden")) {
        return ParsedEntry::Hidden;
    }
    if is_true(values.get("NoDisplay")) {
        return ParsedEntry::Hidden;
    }

    if values.get("Type").map(|s| s.as_str()) != Some("Application") {
        return ParsedEntry::Ignored;
    }

    if let Some(only) = values.get("OnlyShowIn") {
        let allowed: Vec<String> = split_list(only)
            .into_iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        if !allowed.is_empty() && !desktops.iter().any(|d| allowed.contains(d)) {
            return ParsedEntry::Ignored;
        }
    }

    if let Some(not_in) = values.get("NotShowIn") {
        let denied: Vec<String> = split_list(not_in)
            .into_iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        if desktops.iter().any(|d| denied.contains(d)) {
            return ParsedEntry::Ignored;
        }
    }

    if let Some(try_exec) = values.get("TryExec").filter(|s| !s.is_empty()) {
        if !executable_exists(try_exec) {
            return ParsedEntry::Ignored;
        }
    }

    let Some(name) = values
        .get("Name")
        .map(|s| unescape_desktop_string(s))
        .filter(|s| !s.is_empty())
    else {
        return ParsedEntry::Ignored;
    };

    let Some(exec) = values
        .get("Exec")
        .map(|s| unescape_desktop_string(s))
        .filter(|s| !s.is_empty())
    else {
        return ParsedEntry::Ignored;
    };

    let generic_name = values
        .get("GenericName")
        .map(|s| unescape_desktop_string(s))
        .filter(|s| !s.is_empty());
    let comment = values
        .get("Comment")
        .map(|s| unescape_desktop_string(s))
        .filter(|s| !s.is_empty());
    let icon = values
        .get("Icon")
        .map(|s| unescape_desktop_string(s))
        .filter(|s| !s.is_empty());
    let working_dir = values
        .get("Path")
        .map(|s| unescape_desktop_string(s))
        .filter(|s| !s.is_empty());
    let terminal = is_true(values.get("Terminal"));
    let raw_categories = values
        .get("Categories")
        .map(|s| split_list(s))
        .unwrap_or_default();
    let categories = map_xdg_categories(&raw_categories);
    let keywords = values
        .get("Keywords")
        .map(|s| split_list(s))
        .unwrap_or_default();
    let appimage_id = values
        .get("X-Kanso-AppImage-Id")
        .map(|s| unescape_desktop_string(s))
        .filter(|s| !s.trim().is_empty());
    let flatpak_id = values
        .get("X-Flatpak")
        .map(|s| unescape_desktop_string(s))
        .filter(|s| !s.trim().is_empty());
    let (added_epoch_secs, modified_epoch_secs) = file_timestamps(path);

    ParsedEntry::App(Box::new(DesktopApp {
        desktop_id: desktop_id.to_string(),
        name,
        generic_name,
        comment,
        icon,
        exec,
        working_dir,
        terminal,
        categories,
        raw_categories,
        keywords,
        desktop_path: path.to_path_buf(),
        appimage_id,
        flatpak_id,
        added_epoch_secs,
        modified_epoch_secs,
    }))
}

fn file_timestamps(path: &Path) -> (u64, u64) {
    let Ok(meta) = fs::metadata(path) else {
        return (0, 0);
    };

    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let created = meta
        .created()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .filter(|&s| s > 0);

    #[cfg(unix)]
    let added = created.unwrap_or_else(|| {
        use std::os::unix::fs::MetadataExt;
        u64::try_from(meta.ctime()).unwrap_or(modified)
    });

    #[cfg(not(unix))]
    let added = created.unwrap_or(modified);

    (added, modified)
}

fn is_true(val: Option<&String>) -> bool {
    val.is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}

fn split_list(raw: &str) -> Vec<String> {
    raw.split(';')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(unescape_desktop_string)
        .collect()
}

fn unescape_desktop_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('s') => out.push(' '),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn executable_exists(cmd: &str) -> bool {
    let path = Path::new(cmd);
    if path.is_absolute() || cmd.contains('/') {
        return is_executable_file(path);
    }
    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            if is_executable_file(&dir.join(cmd)) {
                return true;
            }
        }
    }
    false
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

/// Tokenizes and expands a freedesktop `Exec=` line per the Desktop Entry Specification.
pub fn parse_exec_command(
    exec: &str,
    app_name: &str,
    icon: Option<&str>,
    desktop_path: &Path,
    terminal: bool,
) -> Option<Vec<String>> {
    let raw_tokens = tokenize_exec(exec);
    let mut expanded = Vec::with_capacity(raw_tokens.len());

    for token in raw_tokens {
        match token.as_str() {
            "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => continue,
            "%i" => {
                if let Some(icon_name) = icon.filter(|s| !s.is_empty()) {
                    expanded.push("--icon".to_string());
                    expanded.push(icon_name.to_string());
                }
            }
            "%c" => expanded.push(app_name.to_string()),
            "%k" => expanded.push(desktop_path.to_string_lossy().into_owned()),
            _ => {
                let replaced = expand_inline_field_codes(&token, app_name, desktop_path);
                if !replaced.is_empty() {
                    expanded.push(replaced);
                }
            }
        }
    }

    if expanded.is_empty() {
        return None;
    }

    if terminal {
        let term = env::var("TERMINAL")
            .ok()
            .filter(|t| !t.trim().is_empty() && executable_exists(t.trim()))
            .unwrap_or_else(|| "foot".to_string());
        let mut wrapped = Vec::with_capacity(expanded.len() + 2);
        wrapped.push(term);
        wrapped.push("-e".to_string());
        wrapped.extend(expanded);
        return Some(wrapped);
    }

    Some(expanded)
}

fn tokenize_exec(exec: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = exec.chars();

    while let Some(ch) = chars.next() {
        if in_quotes {
            match ch {
                '"' => in_quotes = false,
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                _ => current.push(ch),
            }
        } else {
            match ch {
                '"' => in_quotes = true,
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                c if c.is_ascii_whitespace() => {
                    if !current.is_empty() {
                        tokens.push(std::mem::take(&mut current));
                    }
                }
                _ => current.push(ch),
            }
        }
    }

    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn expand_inline_field_codes(token: &str, app_name: &str, desktop_path: &Path) -> String {
    let mut out = String::with_capacity(token.len());
    let mut chars = token.chars();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            match chars.next() {
                Some('%') => out.push('%'),
                Some('c') => out.push_str(app_name),
                Some('k') => out.push_str(&desktop_path.to_string_lossy()),
                Some('f' | 'F' | 'u' | 'U' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm' | 'i') => {}
                Some(other) => {
                    out.push('%');
                    out.push(other);
                }
                None => out.push('%'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn discovers_apps_respecting_priority_hidden_and_actions() {
        let tmp = TempDir::new().unwrap();
        let user_apps = tmp.path().join("user");
        let sys_apps = tmp.path().join("sys");
        fs::create_dir_all(&user_apps).unwrap();
        fs::create_dir_all(&sys_apps).unwrap();

        fs::write(
            sys_apps.join("firefox.desktop"),
            "[Desktop Entry]\nType=Application\nName=Firefox\nComment=Web Browser\nIcon=firefox\nExec=firefox %u\nCategories=Network;WebBrowser;\n\n[Desktop Action new-window]\nName=Open a New Window\nExec=firefox --new-window\n",
        )
        .unwrap();

        fs::write(
            sys_apps.join("hidden-me.desktop"),
            "[Desktop Entry]\nType=Application\nName=ShouldHide\nExec=true\nCategories=Utility;\n",
        )
        .unwrap();

        // User override hides hidden-me.desktop
        fs::write(
            user_apps.join("hidden-me.desktop"),
            "[Desktop Entry]\nType=Application\nName=ShouldHide\nExec=true\nHidden=true\n",
        )
        .unwrap();

        // Non-displayed helper must be excluded
        fs::write(
            sys_apps.join("helper.desktop"),
            "[Desktop Entry]\nType=Application\nName=Helper\nExec=true\nNoDisplay=true\n",
        )
        .unwrap();

        let apps = discover_desktop_apps(&[user_apps, sys_apps]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].desktop_id, "firefox.desktop");
        assert_eq!(apps[0].name, "Firefox");
        assert_eq!(apps[0].exec, "firefox %u");
        assert_eq!(apps[0].categories, vec![StandardCategory::Internet]);
    }

    #[test]
    fn taskbar_action_only_expands_advertised_actions_for_an_indexed_item() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("editor.desktop"),
            "[Desktop Entry]\nType=Application\nName=Editor\nExec=editor\nActions=new-window;\nPath=/tmp\n\n[Desktop Action new-window]\nExec=editor --new-window %U --name %c\n\n[Desktop Action private]\nExec=other\n"
        ).unwrap();
        let index =
            crate::provider::LauncherIndex::build(&[tmp.path().into()], &Default::default());
        let item = &index.items[0];
        let action = resolve_desktop_action(item, "new-window").unwrap();
        assert_eq!(
            action.action,
            LaunchAction::ExecCommand {
                argv: ["editor", "--new-window", "--name", "Editor"]
                    .map(String::from)
                    .to_vec(),
                working_dir: Some("/tmp".to_string()),
                display: Default::default(),
            }
        );
        assert!(resolve_desktop_action(item, "private").is_none());
        assert!(resolve_desktop_action(item, "missing").is_none());
    }

    #[test]
    fn compatibility_follows_the_desktop_id_and_preserves_the_restart_target() {
        use crate::config::LauncherConfig;
        use crate::provider::LauncherIndex;
        let tmp = TempDir::new().unwrap();
        for id in ["editor.desktop", "Editor.desktop"] {
            fs::write(tmp.path().join(id),
                "[Desktop Entry]\nType=Application\nName=Editor\nExec=editor\nActions=new-window;sandbox;\n[Desktop Action new-window]\nExec=editor --new\n[Desktop Action sandbox]\nExec=flatpak run org.test.Editor\n"
            ).unwrap();
        }
        let dirs = [tmp.path().into()];
        let mut cfg = LauncherConfig::default();
        let original = LauncherIndex::build(&dirs, &cfg);
        cfg.xwayland_apps.insert("editor.desktop".into());
        let index = LauncherIndex::build(&dirs, &cfg);
        for item in &index.items {
            let before = original.items.iter().find(|i| i.id == item.id).unwrap();
            assert_eq!(
                build_restart_match_spec(before),
                build_restart_match_spec(item)
            );
            let expected = if item.id == "editor.desktop" {
                DisplayMode::Xwayland
            } else {
                DisplayMode::Automatic
            };
            for app in [item, &window_hints(item).new_window.unwrap()] {
                assert!(
                    matches!(app.action, LaunchAction::ExecCommand { display, .. } if display == expected)
                );
            }
            let sandbox = resolve_desktop_action(item, "sandbox").unwrap();
            assert!(!matches!(
                sandbox.action,
                LaunchAction::ExecCommand {
                    display: DisplayMode::Xwayland,
                    ..
                }
            ));
        }
        assert_eq!(index.items.len(), 2);
    }

    #[test]
    fn focus_hints_are_scoped_to_the_entry_and_public_window_actions() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("editor.desktop");
        let entry =
            "[Desktop Entry]\nType=Application\nName=Editor\nExec=editor\nStartupWMClass=Writer\n";
        fs::write(&path, format!("{entry}SingleMainWindow=true\nActions=new-private-window;\n[Desktop Action new-window]\nExec=unlisted\n")).unwrap();
        let index =
            crate::provider::LauncherIndex::build(&[tmp.path().into()], &Default::default());
        let item = &index.items[0];
        let hints = window_hints(item);
        assert!(hints.single && hints.new_window.is_none());
        assert!(hints.identity.app_ids.contains(&"writer".into()));
        assert!(!build_restart_match_spec(item)
            .app_ids
            .contains(&"writer".into()));

        fs::write(&path, format!("{entry}Actions=New-Empty-Window;\n[Desktop Action New-Empty-Window]\nExec=editor --empty\n")).unwrap();
        let hints = window_hints(item);
        assert!(!hints.single);
        assert_eq!(
            hints.new_window.unwrap().action,
            LaunchAction::ExecCommand {
                argv: vec!["editor".into(), "--empty".into()],
                working_dir: None,
                display: Default::default(),
            }
        );
    }

    #[test]
    fn expands_exec_field_codes_and_terminal_flag() {
        let path = PathBuf::from("/usr/share/applications/btop.desktop");
        let argv =
            parse_exec_command("btop %U --title %c", "btop++", Some("btop"), &path, true).unwrap();
        assert_eq!(argv[0], "foot");
        assert_eq!(argv[1], "-e");
        assert_eq!(argv[2], "btop");
        assert_eq!(argv[3], "--title");
        assert_eq!(argv[4], "btop++");

        let quoted = parse_exec_command(
            "\"/usr/bin/my app\" --file=%u --pct=100%%",
            "My App",
            None,
            &path,
            false,
        )
        .unwrap();
        assert_eq!(quoted, vec!["/usr/bin/my app", "--file=", "--pct=100%"]);
    }

    #[test]
    fn parses_kanso_appimage_id_from_managed_desktop_entry() {
        let tmp = TempDir::new().unwrap();
        let user_apps = tmp.path().join("user");
        fs::create_dir_all(&user_apps).unwrap();

        fs::write(
            user_apps.join("kanso-appimage-obsidian-12345678.desktop"),
            "[Desktop Entry]\nType=Application\nName=Obsidian\nExec=/bin/true\nIcon=obsidian\nCategories=Office;\nX-Kanso-AppImage-Id=obsidian-12345678\n",
        )
        .unwrap();

        let apps = discover_desktop_apps(&[user_apps]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].appimage_id.as_deref(), Some("obsidian-12345678"));
        assert_eq!(apps[0].flatpak_id, None);
    }

    #[test]
    fn parses_x_flatpak_id_from_exported_flatpak_desktop_entry() {
        let tmp = TempDir::new().unwrap();
        let fp_apps = tmp.path().join("flatpak-apps");
        fs::create_dir_all(&fp_apps).unwrap();

        fs::write(
            fp_apps.join("org.telegram.desktop.desktop"),
            "[Desktop Entry]\nType=Application\nName=Telegram\nExec=/usr/bin/flatpak run org.telegram.desktop\nIcon=org.telegram.desktop\nCategories=Network;\nX-Flatpak=org.telegram.desktop\n",
        )
        .unwrap();

        let apps = discover_desktop_apps(&[fp_apps]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].flatpak_id.as_deref(), Some("org.telegram.desktop"));
        assert_eq!(apps[0].appimage_id, None);
    }
}
