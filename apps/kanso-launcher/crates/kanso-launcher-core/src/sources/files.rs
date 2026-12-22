use crate::model::{ItemKind, LaunchAction, LauncherItem};
use crate::paths::KansoLauncherPaths;
use quick_xml::{events::Event, Reader};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use url::Url;

const PLACE_LIMIT: usize = 128;
const RECENT_LIMIT: usize = 128;
const FILE_LIMIT: usize = 20;

fn file_item(home: &Path, path: PathBuf, title: &str, folder: bool) -> LauncherItem {
    let subtitle = match path.strip_prefix(home) {
        Ok(name) => format!("~/{}", name.display()),
        Err(_) => path.display().to_string(),
    };
    let (kind, icon) = if folder {
        (ItemKind::Place, "folder-symbolic")
    } else {
        (ItemKind::File, "text-x-generic-symbolic")
    };
    LauncherItem::result(
        format!("path:{}", path.display()),
        kind,
        title,
        subtitle,
        icon,
        LaunchAction::OpenPath { path },
    )
}

pub fn local_path(uri: &str) -> Option<PathBuf> {
    let url = Url::parse(uri).ok()?;
    if url.scheme() != "file"
        || url.host_str().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let path = url.to_file_path().ok()?;
    if path.to_str()?.contains(char::is_control) {
        return None;
    }
    Some(path)
}

fn user_dir(config: &str, home: &Path, key: &str, fallback: &str) -> PathBuf {
    let setting = config.lines().rev().find_map(|line| {
        let (name, raw) = line.split_once('=')?;
        if name.trim() != key {
            return None;
        }
        let quoted = raw.trim().strip_prefix('"')?.strip_suffix('"')?;
        let mut value = String::new();
        let mut chars = quoted.chars();
        while let Some(ch) = chars.next() {
            value.push(if ch == '\\' { chars.next()? } else { ch });
        }
        if value == "$HOME" {
            return Some(home.to_owned());
        }
        if let Some(rel) = value.strip_prefix("$HOME/") {
            return Some(home.join(rel.trim_start_matches('/')));
        }
        Path::new(&value)
            .is_absolute()
            .then(|| PathBuf::from(value))
    });
    setting.unwrap_or_else(|| home.join(fallback))
}

// mountinfo fields escape whitespace and backslashes as octal sequences.
fn mounts(text: &str) -> impl Iterator<Item = (PathBuf, bool)> + '_ {
    text.lines().filter_map(|line| {
        let (fields, device) = line.split_once(" - ")?;
        let dir = fields
            .split_whitespace()
            .nth(4)?
            .replace(r"\040", " ")
            .replace(r"\134", "\\");
        let local = device.split_whitespace().nth(1)?.starts_with("/dev/");
        Some((PathBuf::from(dir), local))
    })
}

pub(super) fn places(paths: &KansoLauncherPaths) -> Vec<LauncherItem> {
    let home = paths.home_dir();
    let mut items: Vec<LauncherItem> = Vec::new();
    let mut seen = HashMap::<PathBuf, usize>::new();
    let mut push = |path: PathBuf, label: &str, alias: &str| {
        // A GTK bookmark can add a memorable name to an existing XDG folder.
        if let Some(&index) = seen.get(&path) {
            if !label.is_empty() {
                items[index].keywords.push(label.to_lowercase());
            }
            return;
        }
        if items.len() >= PLACE_LIMIT
            || !path.is_absolute()
            || (paths.is_explicit_home() && !path.starts_with(home))
            || !path.is_dir()
        {
            return;
        }
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("/");
        let title = if label.is_empty() { name } else { label };
        let mut item = file_item(home, path.clone(), title, true);
        if !alias.is_empty() {
            item.keywords.push(alias.to_lowercase());
        }
        if title != name {
            item.keywords.push(name.to_lowercase());
        }
        seen.insert(path, items.len());
        items.push(item);
    };
    push(home.clone(), "Home", "");
    let config = fs::read_to_string(paths.config_dir().join("user-dirs.dirs")).unwrap_or_default();
    for (key, dir) in [
        ("XDG_DESKTOP_DIR", "Desktop"),
        ("XDG_DOWNLOAD_DIR", "Downloads"),
        ("XDG_DOCUMENTS_DIR", "Documents"),
        ("XDG_MUSIC_DIR", "Music"),
        ("XDG_PICTURES_DIR", "Pictures"),
        ("XDG_VIDEOS_DIR", "Videos"),
        ("XDG_TEMPLATES_DIR", "Templates"),
        ("XDG_PUBLICSHARE_DIR", "Public"),
    ] {
        push(user_dir(&config, home, key, dir), "", dir);
    }
    let bookmarks =
        fs::read_to_string(paths.config_dir().join("gtk-3.0/bookmarks")).unwrap_or_default();
    for line in bookmarks.lines().take(PLACE_LIMIT) {
        let (uri, label) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        if let Some(path) = local_path(uri) {
            push(path, label.trim(), "");
        }
    }
    if !paths.is_explicit_home() {
        let info = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        for (path, local) in mounts(&info) {
            if local
                && ["/run/media", "/mnt", "/media"]
                    .iter()
                    .any(|prefix| path.starts_with(prefix))
            {
                push(path, "", "");
            }
        }
    }
    items
}

/// GTK stores private flags inside the bookmark, so wait for its closing tag
/// before accepting the path. Ignore non-file URIs without probing them.
fn xbel_entries(xml: &str) -> Vec<(i64, PathBuf)> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut entries = Vec::new();
    let mut current = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(tag)) if tag.name().as_ref() == b"bookmark" => {
                let attr = |key| {
                    tag.try_get_attribute(key)
                        .ok()??
                        .decode_and_unescape_value(reader.decoder())
                        .ok()
                };
                let time = ["visited", "modified", "added"]
                    .iter()
                    .filter_map(|name| attr(*name)?.parse::<jiff::Timestamp>().ok())
                    .map(|stamp| stamp.as_second())
                    .max()
                    .unwrap_or(0);
                current = attr("href")
                    .and_then(|uri| local_path(&uri))
                    .map(|path| (time, path));
            }
            Ok(Event::Start(tag)) if tag.local_name().as_ref() == b"private" => current = None,
            Ok(Event::End(tag)) if tag.name().as_ref() == b"bookmark" => {
                if let Some(entry) = current.take() {
                    entries.push(entry);
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => return vec![],
            _ => {}
        }
    }
    entries.sort_by_key(|(time, _)| Reverse(*time));
    entries
}

pub(super) fn recent(paths: &KansoLauncherPaths) -> Vec<LauncherItem> {
    let settings = fs::read_to_string(paths.gtk3_settings_ini()).unwrap_or_default();
    if settings
        .lines()
        .filter_map(|s| s.split_once('='))
        .any(|(key, value)| {
            matches!(
                (key.trim(), value.trim().to_lowercase().as_str()),
                ("gtk-enable-recent-files", "0" | "false") | ("gtk-recent-files-max-age", "0")
            )
        })
    {
        return vec![];
    }
    let Ok(file) = fs::File::open(paths.data_home().join("recently-used.xbel")) else {
        return vec![];
    };
    let mut xml = String::new();
    if file.take(8 * 1024 * 1024).read_to_string(&mut xml).is_err() {
        return vec![];
    }
    let mut seen = HashSet::new();
    let home = paths.home_dir();
    xbel_entries(&xml)
        .into_iter()
        .filter_map(|(_, path)| {
            let relative = path.strip_prefix(home).ok();
            if (paths.is_explicit_home() && relative.is_none())
                || relative
                    .unwrap_or(&path)
                    .iter()
                    .any(|s| s.as_encoded_bytes().starts_with(b"."))
                || !seen.insert(path.clone())
            {
                return None;
            }
            Some(path)
        })
        .take(RECENT_LIMIT)
        .filter_map(|path| {
            let meta = path.symlink_metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let title = path.file_name()?.to_str()?.to_owned();
            let mut item = file_item(home, path, &title, false);
            item.modified_epoch_secs = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |duration| duration.as_secs());
            Some(item)
        })
        .collect()
}

/// Explicit file search only. Never follow symlinks or descend into mounts.
/// Keep at most 20 candidates regardless of the size of the home directory.
pub fn find_files(home: &Path, query: &str, cancel: impl Fn() -> bool) -> Vec<LauncherItem> {
    let query = query.trim().to_lowercase();
    if query.is_empty() || cancel() {
        return vec![];
    }
    let terms: Vec<_> = query.split_whitespace().collect();
    let info = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let excluded: HashSet<_> = mounts(&info)
        .map(|(path, _)| path)
        .filter(|p| p.starts_with(home))
        .collect();
    let mut pending = vec![home.to_owned()];
    let mut best = BinaryHeap::new();
    while let Some(dir) = pending.pop() {
        if cancel() {
            return vec![];
        }
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if cancel() {
                return vec![];
            }
            let filename = entry.file_name();
            let Some(name) = filename.to_str() else {
                continue;
            };
            if name.starts_with('.') || name.contains(char::is_control) {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if matches!(name, "build" | "target" | "node_modules" | "__pycache__")
                    || excluded.contains(&entry.path())
                {
                    continue;
                }
                pending.push(entry.path());
            } else if !kind.is_file() {
                continue;
            }
            let lowered = name.to_lowercase();
            let score = if lowered == query {
                4
            } else if lowered.starts_with(&query) {
                3
            } else if lowered.contains(&query) {
                2
            } else if terms.iter().all(|t| lowered.contains(t)) {
                1
            } else {
                continue;
            };
            let Ok(meta) = entry.metadata() else { continue };
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            best.push((
                Reverse(score),
                Reverse(modified),
                entry.path(),
                kind.is_dir(),
            ));
            if best.len() > FILE_LIMIT {
                best.pop();
            }
        }
    }
    best.into_sorted_vec()
        .into_iter()
        .filter_map(|(_, Reverse(modified), path, folder)| {
            let title = path.file_name()?.to_str()?.to_owned();
            let mut item = file_item(home, path, &title, folder);
            item.modified_epoch_secs = modified
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            Some(item)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::{LocalSources, Usage};
    use kanso_search_config::SearchConfig;
    use std::cell::Cell;
    use std::os::unix::fs::symlink;

    #[test]
    fn places_use_localized_folders_and_local_gtk_bookmarks_without_listing_contents() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let paths = KansoLauncherPaths::new(Some(home.to_owned()));
        fs::create_dir_all(paths.config_dir().join("gtk-3.0")).unwrap();
        fs::create_dir(home.join("Мои документы")).unwrap();
        fs::create_dir(home.join("Work folder")).unwrap();
        fs::create_dir(home.join("Downloads")).unwrap();
        fs::write(home.join("Downloads/unlisted.txt"), "").unwrap();
        fs::write(
            paths.config_dir().join("user-dirs.dirs"),
            "XDG_DOCUMENTS_DIR=\"$HOME/Мои документы\"\nXDG_DOWNLOAD_DIR=\"$HOME/\"",
        )
        .unwrap();
        let uri = Url::from_file_path(home.join("Work folder")).unwrap();
        fs::write(
            paths.config_dir().join("gtk-3.0/bookmarks"),
            format!("{uri} My bookmarks\n{uri} Workspace files\nsmb://server/share\nfile://server/share"),
        )
        .unwrap();
        let mut cfg = SearchConfig::default();
        let local = LocalSources::load(&paths, &cfg);
        assert_eq!(local.places.len(), 3);
        let usage = Usage::default();
        let search = |q| local.search(&[], q, &cfg, &usage);
        assert_eq!(search("documents")[0].items[0].title, "Мои документы");
        assert_eq!(
            search("ДОКУМЕНТЫ")[0].items[0].subtitle.as_deref(),
            Some("~/Мои документы")
        );
        assert_eq!(search("work folder")[0].items[0].title, "My bookmarks");
        assert_eq!(search("workspace files")[0].items[0].title, "My bookmarks");
        assert_eq!(
            search("bookmarks")[0].items[0].action,
            LaunchAction::OpenPath {
                path: home.join("Work folder")
            }
        );
        assert!(search("unlisted").is_empty());
        cfg.places = false;
        assert!(local.search(&[], "bookmarks", &cfg, &usage).is_empty());
        assert!(LocalSources::load(&paths, &cfg).places.is_empty());
    }

    #[test]
    fn recent_sorts_by_visit_deduplicates_honors_privacy_and_caps_display() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let paths = KansoLauncherPaths::new(Some(home.to_owned()));
        fs::create_dir_all(paths.data_home()).unwrap();
        fs::create_dir_all(paths.config_dir().join("gtk-3.0")).unwrap();
        for name in [
            "plan & info",
            "plan alpha",
            "plan beta",
            "plan gamma",
            "plan private",
            ".plan",
        ] {
            fs::write(home.join(name), "").unwrap();
        }
        let uri = Url::from_file_path(home).unwrap();
        fs::write(paths.data_home().join("recently-used.xbel"), format!(r#"
            <xbel xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks">
              <bookmark href="{uri}/plan%20alpha" modified="2026-01-01T10:00:00Z"/>
              <bookmark href="{uri}/plan%20beta" visited="2026-01-02T10:00:00Z"/>
              <bookmark href="{uri}/plan%20alpha" visited="2026-01-03T10:00:00Z"/>
              <bookmark href="{uri}/plan%20gamma" visited="2026-01-01T08:00:00Z"/>
              <bookmark href="{uri}/plan%20&amp;%20info" visited="2026-01-04T10:00:00Z"/>
              <bookmark href="{uri}/plan%20private"><info><metadata><bookmark:private/></metadata></info></bookmark>
              <bookmark href="{uri}/.plan"/>
              <bookmark href="{uri}/plan%20missing"/>
              <bookmark href="https://example.test/plan"/>
            </xbel>"#)).unwrap();
        let mut cfg = SearchConfig::default();
        let local = LocalSources::load(&paths, &cfg);
        assert_eq!(local.recent.len(), 4);
        let usage = Usage::default();
        let matches = local.search(&[], "plan", &cfg, &usage);
        assert_eq!(
            matches[0]
                .items
                .iter()
                .map(|it| it.title.as_str())
                .collect::<Vec<_>>(),
            ["plan & info", "plan alpha", "plan beta"]
        );
        cfg.recent = false;
        assert!(local.search(&[], "plan", &cfg, &usage).is_empty());
        assert!(LocalSources::load(&paths, &cfg).recent.is_empty());
        fs::write(
            paths.gtk3_settings_ini(),
            "[Settings]\ngtk-enable-recent-files=false\n",
        )
        .unwrap();
        assert!(recent(&paths).is_empty());
    }

    #[test]
    fn explicit_walk_limits_results_and_stops_without_partial_output() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        for dir in [
            "build",
            "target",
            "node_modules",
            ".git",
            ".cache",
            ".hidden",
        ] {
            fs::create_dir(home.join(dir)).unwrap();
            fs::write(home.join(dir).join("excluded"), "").unwrap();
        }
        fs::create_dir(home.join("Documents")).unwrap();
        symlink(home, home.join("Documents/loop")).unwrap();
        symlink(home.join("Documents"), home.join("excluded")).unwrap();
        fs::write(home.join("Documents/Report"), "").unwrap();
        for i in 0..40 {
            fs::write(home.join(format!("report {i}.txt")), "").unwrap();
        }
        assert!(find_files(home, "", || false).is_empty());
        assert!(find_files(home, "excluded", || false).is_empty());
        let results = find_files(home, "report", || false);
        assert_eq!(results.len(), FILE_LIMIT);
        assert_eq!(results[0].subtitle.as_deref(), Some("~/Documents/Report"));
        let steps = Cell::new(0);
        let cancelled = find_files(home, "report", || {
            steps.set(steps.get() + 1);
            steps.get() >= 15
        });
        assert!(cancelled.is_empty());
        assert_eq!(steps.get(), 15);
    }

    #[test]
    fn mount_fields_distinguish_local_volumes_and_network_shares() {
        let info = r"1 2 8:3 / /run/media/user/Backup\040SSD rw - ext4 /dev/sda3 rw
3 4 0:50 / /mnt/share rw - cifs //server/share rw";
        assert_eq!(
            mounts(info).collect::<Vec<_>>(),
            [
                (PathBuf::from("/run/media/user/Backup SSD"), true),
                (PathBuf::from("/mnt/share"), false),
            ]
        );
    }
}
