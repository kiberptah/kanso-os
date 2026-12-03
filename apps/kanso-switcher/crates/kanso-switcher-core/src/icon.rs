use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Pure headless index mapping Wayland `app_id`, desktop file stems, `StartupWMClass`,
/// and `Exec` basenames to XDG icon names or absolute icon file paths.
#[derive(Debug, Clone, Default)]
pub struct DesktopIconIndex {
    by_desktop_id: HashMap<String, String>,
    by_wm_class: HashMap<String, String>,
    by_exec: HashMap<String, String>,
    by_name: HashMap<String, String>,
    desktop_count: usize,
}

impl DesktopIconIndex {
    pub fn build(app_dirs: &[PathBuf]) -> Self {
        let mut index = Self::default();

        // Scan lowest-priority dirs first so higher-priority user overrides win cleanly.
        for dir in app_dirs.iter().rev() {
            if !dir.is_dir() {
                continue;
            }
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            let mut paths: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .map(|e| e.eq_ignore_ascii_case("desktop"))
                            .unwrap_or(false)
                })
                .collect();
            paths.sort();

            for path in paths {
                if let Some(entry) = parse_desktop_icon_entry(&path) {
                    index.desktop_count += 1;
                    let icon = entry.icon;
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        let key = stem.to_ascii_lowercase();
                        index.by_desktop_id.insert(key.clone(), icon.clone());
                        if let Some(last) = key.rsplit('.').next() {
                            if last != key && !last.is_empty() {
                                index
                                    .by_desktop_id
                                    .entry(last.to_string())
                                    .or_insert_with(|| icon.clone());
                            }
                        }
                    }
                    if let Some(wm) = entry.startup_wm_class {
                        index
                            .by_wm_class
                            .insert(wm.to_ascii_lowercase(), icon.clone());
                    }
                    if let Some(exec_bin) = entry.exec_bin {
                        index
                            .by_exec
                            .entry(exec_bin.to_ascii_lowercase())
                            .or_insert_with(|| icon.clone());
                    }
                    if let Some(name) = entry.name {
                        index
                            .by_name
                            .entry(name.to_ascii_lowercase())
                            .or_insert_with(|| icon.clone());
                    }
                }
            }
        }

        index
    }

    pub fn desktop_count(&self) -> usize {
        self.desktop_count
    }

    /// Resolve the best icon name/path for a Wayland `app_id` (and optional title fallback).
    pub fn resolve_icon(&self, app_id: &str) -> Option<String> {
        let raw = app_id.trim();
        if raw.is_empty() || raw == "nil" {
            return None;
        }
        let stripped = raw.strip_suffix(".desktop").unwrap_or(raw);
        let lower = stripped.to_ascii_lowercase();

        if let Some(icon) = self.by_desktop_id.get(&lower) {
            return Some(icon.clone());
        }
        if let Some(icon) = self.by_wm_class.get(&lower) {
            return Some(icon.clone());
        }
        if let Some(icon) = self.by_exec.get(&lower) {
            return Some(icon.clone());
        }
        if let Some(icon) = self.by_name.get(&lower) {
            return Some(icon.clone());
        }

        // Handle reverse-DNS IDs (e.g. "org.telegram.desktop" -> "telegram")
        // or hyphenated/space variants.
        let parts: Vec<&str> = lower.split('.').filter(|p| !p.is_empty()).collect();
        if parts.len() >= 2 {
            for candidate in parts.iter().rev() {
                if *candidate == "desktop"
                    || *candidate == "app"
                    || *candidate == "org"
                    || *candidate == "com"
                {
                    continue;
                }
                if let Some(icon) = self
                    .by_desktop_id
                    .get(*candidate)
                    .or_else(|| self.by_wm_class.get(*candidate))
                    .or_else(|| self.by_exec.get(*candidate))
                    .or_else(|| self.by_name.get(*candidate))
                {
                    return Some(icon.clone());
                }
            }
        }

        // Fall back to the raw app_id itself so GTK IconTheme can still attempt a direct lookup.
        Some(stripped.to_string())
    }

    /// Return an ordered deduplicated list of icon candidates for GTK IconTheme fallback probing.
    pub fn icon_candidates(&self, app_id: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut push_unique = |val: String| {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing == trimmed) {
                out.push(trimmed.to_string());
            }
        };

        if let Some(resolved) = self.resolve_icon(app_id) {
            push_unique(resolved);
        }

        let raw = app_id
            .trim()
            .strip_suffix(".desktop")
            .unwrap_or(app_id.trim());
        if !raw.is_empty() && raw != "nil" {
            push_unique(raw.to_string());
            push_unique(raw.to_ascii_lowercase());
            if let Some(last) = raw.rsplit('.').next() {
                if last != raw && !last.eq_ignore_ascii_case("desktop") {
                    push_unique(last.to_ascii_lowercase());
                }
            }
            for seg in raw.split('.').rev() {
                let s = seg.to_ascii_lowercase();
                if !s.is_empty()
                    && s != "desktop"
                    && s != "org"
                    && s != "com"
                    && s != "io"
                    && s != "net"
                {
                    push_unique(s);
                }
            }
        }

        out
    }
}

struct ParsedDesktop {
    icon: String,
    startup_wm_class: Option<String>,
    exec_bin: Option<String>,
    name: Option<String>,
}

fn parse_desktop_icon_entry(path: &Path) -> Option<ParsedDesktop> {
    let raw = fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut icon: Option<String> = None;
    let mut startup_wm_class: Option<String> = None;
    let mut exec_bin: Option<String> = None;
    let mut name: Option<String> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if val.is_empty() {
            continue;
        }
        match key {
            "Icon" => icon = Some(val.to_string()),
            "StartupWMClass" => startup_wm_class = Some(val.to_string()),
            "Name" => name = Some(val.to_string()),
            "Exec" => exec_bin = extract_exec_binary(val),
            _ => {}
        }
    }

    Some(ParsedDesktop {
        icon: icon?,
        startup_wm_class,
        exec_bin,
        name,
    })
}

fn extract_exec_binary(exec_line: &str) -> Option<String> {
    for token in exec_line.split_whitespace() {
        let cleaned = token.trim_matches('"').trim_matches('\'');
        if cleaned == "env" || cleaned.contains('=') {
            continue;
        }
        let base = Path::new(cleaned).file_name()?.to_str()?;
        if !base.is_empty() {
            return Some(base.to_string());
        }
    }
    None
}

/// Fast directory fingerprint to detect newly installed `.desktop` entries without re-parsing.
pub fn fingerprint_app_dirs(dirs: &[PathBuf]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for dir in dirs {
        if let Ok(meta) = fs::metadata(dir) {
            if let Ok(modified) = meta.modified() {
                if let Ok(dur) = modified.duration_since(UNIX_EPOCH) {
                    hash ^= dur.as_secs();
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                    hash ^= u64::from(dur.subsec_nanos());
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn resolves_desktop_id_wm_class_and_reverse_dns() {
        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("kanso-switcher-icon-test-{uniq}"));
        fs::create_dir_all(&dir).unwrap();

        fs::write(
            dir.join("org.telegram.desktop.desktop"),
            "[Desktop Entry]\nType=Application\nName=Telegram\nExec=telegram-desktop -- %u\nIcon=telegram\nStartupWMClass=TelegramDesktop\n",
        )
        .unwrap();
        fs::write(
            dir.join("foot.desktop"),
            "[Desktop Entry]\nType=Application\nName=Foot\nExec=/usr/bin/foot\nIcon=foot\n",
        )
        .unwrap();

        let idx = DesktopIconIndex::build(std::slice::from_ref(&dir));
        assert_eq!(idx.desktop_count(), 2);
        assert_eq!(
            idx.resolve_icon("org.telegram.desktop").as_deref(),
            Some("telegram")
        );
        assert_eq!(
            idx.resolve_icon("TelegramDesktop").as_deref(),
            Some("telegram")
        );
        assert_eq!(idx.resolve_icon("foot").as_deref(), Some("foot"));

        let _ = fs::remove_dir_all(&dir);
    }
}
