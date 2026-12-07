use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Pure headless index mapping Wayland `app_id`, desktop file stems, `StartupWMClass`,
/// and `Exec` basenames to XDG icon names/paths and friendly human-readable app names.
#[derive(Debug, Clone, Default)]
pub struct DesktopAppIndex {
    by_desktop_id: HashMap<String, AppEntry>,
    by_wm_class: HashMap<String, AppEntry>,
    by_exec: HashMap<String, AppEntry>,
    by_name: HashMap<String, AppEntry>,
    desktop_count: usize,
}

#[derive(Debug, Clone)]
struct AppEntry {
    icon: Option<String>,
    display_name: Option<String>,
}

impl DesktopAppIndex {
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
                if let Some(parsed) = parse_desktop_entry(&path) {
                    index.desktop_count += 1;
                    let entry = AppEntry {
                        icon: parsed.icon,
                        display_name: parsed.name.clone(),
                    };

                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        let key = stem.to_ascii_lowercase();
                        index.by_desktop_id.insert(key.clone(), entry.clone());
                        if let Some(last) = key.rsplit('.').next() {
                            if last != key && !last.is_empty() {
                                index
                                    .by_desktop_id
                                    .entry(last.to_string())
                                    .or_insert_with(|| entry.clone());
                            }
                        }
                    }
                    if let Some(wm) = parsed.startup_wm_class {
                        index
                            .by_wm_class
                            .insert(wm.to_ascii_lowercase(), entry.clone());
                    }
                    if let Some(exec_bin) = parsed.exec_bin {
                        index
                            .by_exec
                            .entry(exec_bin.to_ascii_lowercase())
                            .or_insert_with(|| entry.clone());
                    }
                    if let Some(name) = parsed.name {
                        index
                            .by_name
                            .entry(name.to_ascii_lowercase())
                            .or_insert_with(|| entry.clone());
                    }
                }
            }
        }

        index
    }

    pub fn desktop_count(&self) -> usize {
        self.desktop_count
    }

    fn lookup(&self, app_id: &str) -> Option<&AppEntry> {
        let raw = app_id.trim();
        if raw.is_empty() || raw == "nil" {
            return None;
        }
        let stripped = raw.strip_suffix(".desktop").unwrap_or(raw);
        let lower = stripped.to_ascii_lowercase();

        if let Some(entry) = self
            .by_desktop_id
            .get(&lower)
            .or_else(|| self.by_wm_class.get(&lower))
            .or_else(|| self.by_exec.get(&lower))
            .or_else(|| self.by_name.get(&lower))
        {
            return Some(entry);
        }

        let parts: Vec<&str> = lower.split('.').filter(|p| !p.is_empty()).collect();
        if parts.len() >= 2 {
            for candidate in parts.iter().rev() {
                if matches!(*candidate, "desktop" | "app" | "org" | "com" | "io" | "net") {
                    continue;
                }
                if let Some(entry) = self
                    .by_desktop_id
                    .get(*candidate)
                    .or_else(|| self.by_wm_class.get(*candidate))
                    .or_else(|| self.by_exec.get(*candidate))
                    .or_else(|| self.by_name.get(*candidate))
                {
                    return Some(entry);
                }
            }
        }

        None
    }

    /// Resolve a friendly display name (e.g. `"com.discordapp.Discord"` -> `"Discord"`).
    pub fn resolve_display_name(&self, app_id: &str) -> Option<String> {
        if let Some(name) = self.lookup(app_id).and_then(|e| e.display_name.clone()) {
            return Some(name);
        }
        humanize_app_id(app_id)
    }

    /// Ordered deduplicated list of icon candidates for GTK IconTheme fallback probing.
    pub fn icon_candidates(&self, app_id: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut push_unique = |val: String| {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing == trimmed) {
                out.push(trimmed.to_string());
            }
        };

        if let Some(icon) = self.lookup(app_id).and_then(|e| e.icon.clone()) {
            push_unique(icon);
        }

        let raw = app_id
            .trim()
            .strip_suffix(".desktop")
            .unwrap_or(app_id.trim());
        if !raw.is_empty() && raw != "nil" {
            push_unique(raw.to_string());
            push_unique(raw.to_ascii_lowercase());
            for seg in raw.split('.').rev() {
                let s = seg.to_ascii_lowercase();
                if !s.is_empty()
                    && !matches!(s.as_str(), "desktop" | "app" | "org" | "com" | "io" | "net")
                {
                    push_unique(s);
                }
            }
        }

        out
    }
}

pub fn humanize_app_id(app_id: &str) -> Option<String> {
    let raw = app_id
        .trim()
        .strip_suffix(".desktop")
        .unwrap_or(app_id.trim());
    if raw.is_empty() || raw == "nil" {
        return None;
    }

    let candidate = raw
        .split('.')
        .rev()
        .find(|seg| {
            let s = seg.to_ascii_lowercase();
            !s.is_empty() && !matches!(s.as_str(), "desktop" | "app" | "org" | "com" | "io" | "net")
        })
        .unwrap_or(raw);

    let mut chars = candidate.chars();
    let first = chars.next()?;
    if first.is_ascii_lowercase() && !candidate.chars().any(|c| c.is_ascii_uppercase()) {
        let mut s = String::with_capacity(candidate.len());
        s.push(first.to_ascii_uppercase());
        s.push_str(chars.as_str());
        Some(s)
    } else {
        Some(candidate.to_string())
    }
}

struct ParsedDesktop {
    icon: Option<String>,
    startup_wm_class: Option<String>,
    exec_bin: Option<String>,
    name: Option<String>,
}

fn parse_desktop_entry(path: &Path) -> Option<ParsedDesktop> {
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

    if icon.is_none() && name.is_none() {
        return None;
    }

    Some(ParsedDesktop {
        icon,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn humanizes_reverse_dns_and_lowercase_app_ids() {
        assert_eq!(
            humanize_app_id("com.discordapp.Discord").as_deref(),
            Some("Discord")
        );
        assert_eq!(
            humanize_app_id("org.telegram.desktop").as_deref(),
            Some("Telegram")
        );
        assert_eq!(humanize_app_id("firefox").as_deref(), Some("Firefox"));
        assert_eq!(humanize_app_id("nil"), None);
        assert_eq!(humanize_app_id("   "), None);
    }

    #[test]
    fn icon_candidates_strip_desktop_suffix_and_reverse_dns() {
        let idx = DesktopAppIndex::default();
        let cands = idx.icon_candidates("org.mozilla.firefox.desktop");
        assert!(cands.iter().any(|c| c == "org.mozilla.firefox"));
        assert!(cands.iter().any(|c| c == "firefox"));
    }
}
