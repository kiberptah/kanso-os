//! Lightweight XDG `.desktop` lookup for resolving `desktop-entry` hints and
//! fallback app display names / icons.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopAppMeta {
    pub desktop_id: String,
    pub name: String,
    pub icon: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub struct DesktopAppIndex {
    by_id: HashMap<String, DesktopAppMeta>,
    by_name: HashMap<String, DesktopAppMeta>,
}

impl DesktopAppIndex {
    pub fn load_default(home: &Path) -> Self {
        let mut dirs = Vec::new();
        dirs.push(home.join(".local/share/applications"));
        dirs.push(home.join(".local/share/flatpak/exports/share/applications"));

        if let Ok(xdg_data_dirs) = env::var("XDG_DATA_DIRS") {
            for part in xdg_data_dirs.split(':').filter(|s| !s.is_empty()) {
                dirs.push(PathBuf::from(part).join("applications"));
            }
        } else {
            dirs.push(PathBuf::from("/usr/local/share/applications"));
            dirs.push(PathBuf::from("/usr/share/applications"));
            dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
        }

        Self::load_from_dirs(&dirs)
    }

    pub fn load_from_dirs(dirs: &[PathBuf]) -> Self {
        let mut index = Self::default();
        // Walk from lowest-precedence to highest-precedence so user overrides win.
        for dir in dirs.iter().rev() {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) != Some("desktop") {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if let Some(meta) = parse_desktop_file(&path, stem) {
                    let id_key = stem.to_ascii_lowercase();
                    let name_key = meta.name.to_ascii_lowercase();
                    index.by_id.insert(id_key.clone(), meta.clone());
                    // Also index short suffix of reverse-DNS IDs (e.g. `org.telegram.desktop` -> `telegram`)
                    if let Some(last) = id_key.rsplit('.').next() {
                        if last != "desktop" && !last.is_empty() {
                            index
                                .by_id
                                .entry(last.to_string())
                                .or_insert_with(|| meta.clone());
                        }
                    }
                    index.by_name.insert(name_key, meta);
                }
            }
        }
        index
    }

    pub fn lookup(&self, desktop_entry: Option<&str>, app_name: &str) -> Option<&DesktopAppMeta> {
        if let Some(de) = desktop_entry.map(str::trim).filter(|s| !s.is_empty()) {
            let lower = de.to_ascii_lowercase();
            if let Some(meta) = self.by_id.get(&lower) {
                return Some(meta);
            }
            if let Some(stripped) = lower.strip_suffix(".desktop") {
                if let Some(meta) = self.by_id.get(stripped) {
                    return Some(meta);
                }
                if let Some(meta) = self.by_name.get(stripped) {
                    return Some(meta);
                }
            }
            if let Some(meta) = self.by_name.get(&lower) {
                return Some(meta);
            }
        }

        let name_clean = app_name.trim().to_ascii_lowercase();
        if !name_clean.is_empty() {
            if let Some(meta) = self.by_id.get(&name_clean) {
                return Some(meta);
            }
            if let Some(meta) = self.by_name.get(&name_clean) {
                return Some(meta);
            }
        }
        None
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }
}

fn parse_desktop_file(path: &Path, stem: &str) -> Option<DesktopAppMeta> {
    let raw = fs::read_to_string(path).ok()?;
    let mut in_desktop_entry = false;
    let mut name: Option<String> = None;
    let mut icon: Option<String> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_desktop_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if val.is_empty() {
                continue;
            }
            match key {
                "Name" if name.is_none() => name = Some(val.to_string()),
                "Icon" if icon.is_none() => icon = Some(val.to_string()),
                _ => {}
            }
        }
    }

    let name = name?;
    Some(DesktopAppMeta {
        desktop_id: stem.to_string(),
        name,
        icon,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn resolves_desktop_entry_and_app_name() {
        let tmp = TempDir::new().unwrap();
        let apps = tmp.path().join("applications");
        fs::create_dir_all(&apps).unwrap();
        fs::write(
            apps.join("org.telegram.desktop.desktop"),
            "[Desktop Entry]\nType=Application\nName=Telegram\nIcon=telegram\n",
        )
        .unwrap();

        let index = DesktopAppIndex::load_from_dirs(&[apps]);
        let found = index
            .lookup(Some("org.telegram.desktop"), "telegram-desktop")
            .unwrap();
        assert_eq!(found.name, "Telegram");
        assert_eq!(found.icon.as_deref(), Some("telegram"));

        let by_name = index.lookup(None, "Telegram").unwrap();
        assert_eq!(by_name.icon.as_deref(), Some("telegram"));
    }
}
