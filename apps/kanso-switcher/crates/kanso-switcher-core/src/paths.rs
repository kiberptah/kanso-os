use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone)]
pub struct KansoSwitcherPaths {
    home_override: Option<PathBuf>,
    home_dir: PathBuf,
    runtime_dir: PathBuf,
}

impl KansoSwitcherPaths {
    pub fn new(home_override: Option<PathBuf>) -> Self {
        let home_dir = home_override
            .clone()
            .or_else(|| env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/tmp"));

        let runtime_dir = if let Some(ref home) = home_override {
            home.join(".cache").join("kanso-switcher-runtime")
        } else {
            env::var_os("XDG_RUNTIME_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    let uid = unsafe { libc::geteuid() };
                    PathBuf::from(format!("/tmp/kanso-switcher-{uid}"))
                })
        };

        Self {
            home_override,
            home_dir,
            runtime_dir,
        }
    }

    pub fn home_dir(&self) -> &Path {
        &self.home_dir
    }

    pub fn config_dir(&self) -> PathBuf {
        if self.home_override.is_none() {
            if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
                return PathBuf::from(xdg);
            }
        }
        self.home_dir.join(".config")
    }

    pub fn kanso_dir(&self) -> PathBuf {
        self.config_dir().join("kanso")
    }

    pub fn switcher_config(&self) -> PathBuf {
        self.kanso_dir().join("switcher.json")
    }

    pub fn tokens_css(&self) -> PathBuf {
        self.kanso_dir().join("tokens.css")
    }

    pub fn tokens_dark_css(&self) -> PathBuf {
        self.kanso_dir().join("tokens-dark.css")
    }

    pub fn tokens_light_css(&self) -> PathBuf {
        self.kanso_dir().join("tokens-light.css")
    }

    pub fn typography_css(&self) -> PathBuf {
        self.kanso_dir().join("typography.css")
    }

    pub fn appearance_ini(&self) -> PathBuf {
        self.kanso_dir().join("appearance.ini")
    }

    pub fn geometry_css(&self) -> PathBuf {
        self.kanso_dir().join("geometry.css")
    }

    pub fn wayfire_ini(&self) -> PathBuf {
        self.config_dir().join("wayfire.ini")
    }

    pub fn theme_state(&self) -> PathBuf {
        self.kanso_dir().join("theme-state")
    }

    pub fn socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-switcher.sock")
    }

    /// Directories containing `switcher.json` config (monitored via `gio::FileMonitor`).
    pub fn watched_config_dirs(&self) -> Vec<PathBuf> {
        vec![self.kanso_dir()]
    }

    /// Directories containing Kanso Acrylic theme/tokens CSS and GTK3 icon/font settings.
    pub fn watched_style_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = vec![self.kanso_dir()];
        let gtk3_dir = self.config_dir().join("gtk-3.0");
        if !dirs.contains(&gtk3_dir) {
            dirs.push(gtk3_dir);
        }
        dirs
    }

    /// Fast mtime + file-length fingerprint of `switcher.json`.
    pub fn fingerprint_config_file(&self) -> u64 {
        use std::time::UNIX_EPOCH;

        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        if let Ok(meta) = fs::metadata(self.switcher_config()) {
            hash ^= meta.len();
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            if let Ok(modified) = meta.modified() {
                if let Ok(dur) = modified.duration_since(UNIX_EPOCH) {
                    hash ^= dur.as_secs();
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                    hash ^= u64::from(dur.subsec_nanos());
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
        hash
    }

    /// Standard XDG `.desktop` application directories in priority order.
    pub fn application_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();

        let data_home = if self.home_override.is_none() {
            env::var_os("XDG_DATA_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| self.home_dir.join(".local").join("share"))
        } else {
            self.home_dir.join(".local").join("share")
        };
        dirs.push(data_home.join("applications"));

        if self.home_override.is_none() {
            if let Some(data_dirs) = env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty()) {
                for entry in env::split_paths(&data_dirs) {
                    if !entry.as_os_str().is_empty() {
                        dirs.push(entry.join("applications"));
                    }
                }
            } else {
                dirs.push(PathBuf::from("/usr/local/share/applications"));
                dirs.push(PathBuf::from("/usr/share/applications"));
            }
        } else {
            dirs.push(PathBuf::from("/usr/local/share/applications"));
            dirs.push(PathBuf::from("/usr/share/applications"));
        }

        // Deduplicate while preserving priority order.
        let mut unique = Vec::with_capacity(dirs.len());
        for d in dirs {
            if !unique.contains(&d) {
                unique.push(d);
            }
        }
        unique
    }

    /// Locate the active Wayfire IPC Unix socket.
    pub fn wayfire_socket(&self) -> Option<PathBuf> {
        if self.home_override.is_none() {
            if let Some(env_sock) = env::var_os("WAYFIRE_SOCKET").filter(|v| !v.is_empty()) {
                let p = PathBuf::from(env_sock);
                if p.exists() {
                    return Some(p);
                }
            }
        }

        let wayland_display = if self.home_override.is_none() {
            env::var("WAYLAND_DISPLAY").ok().filter(|v| !v.is_empty())
        } else {
            None
        };

        let mut search_dirs = Vec::new();
        if self.home_override.is_none() {
            if let Some(xdg_rt) = env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
                search_dirs.push(PathBuf::from(xdg_rt));
            }
            if !search_dirs.contains(&self.runtime_dir) {
                search_dirs.push(self.runtime_dir.clone());
            }
            search_dirs.push(PathBuf::from("/tmp"));
        } else {
            search_dirs.push(self.runtime_dir.clone());
        }

        let mut fallback: Option<PathBuf> = None;
        for dir in search_dirs {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            let mut names: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with("wayfire-") && n.ends_with(".socket"))
                        .unwrap_or(false)
                })
                .collect();
            names.sort();

            for path in names {
                if let Some(ref wl) = wayland_display {
                    let prefix = format!("wayfire-{wl}-");
                    if path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with(&prefix))
                        .unwrap_or(false)
                    {
                        return Some(path);
                    }
                }
                if fallback.is_none() {
                    fallback = Some(path);
                }
            }
        }

        fallback
    }
}

pub fn read_theme_mode(paths: &KansoSwitcherPaths) -> ThemeMode {
    if let Ok(raw) = fs::read_to_string(paths.theme_state()) {
        if raw.trim().eq_ignore_ascii_case("light") {
            return ThemeMode::Light;
        }
    }
    ThemeMode::Dark
}

/// Fast mtime + file-length fingerprint over Kanso theme/accent token files and GTK3 settings
/// so the resident daemon reloads immediately when `kanso-settings` or `kanso-theme-toggle`
/// updates accent color, Acrylic opacity, fonts, or Dark/Light mode.
pub fn fingerprint_theme_files(paths: &KansoSwitcherPaths) -> u64 {
    use std::time::UNIX_EPOCH;

    let candidates = [
        paths.theme_state(),
        paths.tokens_css(),
        paths.tokens_dark_css(),
        paths.tokens_light_css(),
        paths.typography_css(),
        paths.config_dir().join("gtk-3.0").join("settings.ini"),
    ];

    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for path in &candidates {
        if let Ok(meta) = fs::metadata(path) {
            hash ^= meta.len();
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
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

    #[test]
    fn resolves_paths_under_home_override() {
        let paths = KansoSwitcherPaths::new(Some(PathBuf::from("/tmp/fake-kanso-home")));
        assert_eq!(
            paths.switcher_config(),
            PathBuf::from("/tmp/fake-kanso-home/.config/kanso/switcher.json")
        );
        assert_eq!(
            paths.tokens_css(),
            PathBuf::from("/tmp/fake-kanso-home/.config/kanso/tokens.css")
        );
        assert!(paths
            .socket_path()
            .to_string_lossy()
            .ends_with("kanso-switcher.sock"));
    }

    #[test]
    fn defaults_to_dark_theme_when_state_missing() {
        let paths = KansoSwitcherPaths::new(Some(PathBuf::from("/tmp/nonexistent-kanso-home-xyz")));
        assert_eq!(read_theme_mode(&paths), ThemeMode::Dark);
    }

    #[test]
    fn theme_fingerprint_changes_when_tokens_updated() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("kanso-switcher-theme-fp-{uniq}"));
        let paths = KansoSwitcherPaths::new(Some(home.clone()));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(
            paths.tokens_dark_css(),
            "@define-color kanso_accent #3584e4;\n",
        )
        .unwrap();

        let fp1 = fingerprint_theme_files(&paths);
        fs::write(
            paths.tokens_dark_css(),
            "@define-color kanso_accent #2ec27e;\n/* updated */\n",
        )
        .unwrap();
        let fp2 = fingerprint_theme_files(&paths);
        assert_ne!(fp1, fp2);

        let _ = fs::remove_dir_all(&home);
    }
}
