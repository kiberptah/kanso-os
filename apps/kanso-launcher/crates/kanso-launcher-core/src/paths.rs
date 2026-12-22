use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::env;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone)]
pub struct KansoLauncherPaths {
    home: PathBuf,
    explicit_home: bool,
    runtime_dir: PathBuf,
}

impl KansoLauncherPaths {
    pub fn new(home_override: Option<PathBuf>) -> Self {
        let explicit_home = home_override.is_some();
        let home = home_override
            .or_else(|| env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/tmp"));

        let runtime_dir = if explicit_home {
            home.join(".cache").join("kanso-launcher-runtime")
        } else {
            env::var_os("XDG_RUNTIME_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/tmp"))
        };

        Self {
            home,
            explicit_home,
            runtime_dir,
        }
    }

    pub fn home_dir(&self) -> &PathBuf {
        &self.home
    }

    pub fn is_explicit_home(&self) -> bool {
        self.explicit_home
    }

    fn xdg_home(&self, variable: &str, fallback: &str) -> PathBuf {
        if !self.explicit_home {
            if let Some(path) = env::var_os(variable).filter(|p| Path::new(p).is_absolute()) {
                return PathBuf::from(path);
            }
        }
        self.home.join(fallback)
    }

    pub fn data_home(&self) -> PathBuf {
        self.xdg_home("XDG_DATA_HOME", ".local/share")
    }

    pub fn state_home(&self) -> PathBuf {
        self.xdg_home("XDG_STATE_HOME", ".local/state")
    }

    pub fn config_dir(&self) -> PathBuf {
        if !self.explicit_home {
            if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
                return PathBuf::from(xdg);
            }
        }
        self.home.join(".config")
    }

    pub fn kanso_config_dir(&self) -> PathBuf {
        self.config_dir().join("kanso")
    }

    pub fn launcher_config(&self) -> PathBuf {
        self.kanso_config_dir().join("launcher.json")
    }

    pub fn appearance_ini(&self) -> PathBuf {
        self.kanso_config_dir().join("appearance.ini")
    }

    pub fn geometry_css(&self) -> PathBuf {
        self.kanso_config_dir().join("geometry.css")
    }

    pub fn theme_state(&self) -> PathBuf {
        self.kanso_config_dir().join("theme-state")
    }

    pub fn tokens_css(&self) -> PathBuf {
        self.kanso_config_dir().join("tokens.css")
    }

    pub fn tokens_dark_css(&self) -> PathBuf {
        self.kanso_config_dir().join("tokens-dark.css")
    }

    pub fn tokens_light_css(&self) -> PathBuf {
        self.kanso_config_dir().join("tokens-light.css")
    }

    pub fn typography_css(&self) -> PathBuf {
        self.kanso_config_dir().join("typography.css")
    }

    pub fn extruded_css(&self) -> PathBuf {
        self.kanso_config_dir().join("extruded.css")
    }

    pub fn sfwbar_config(&self) -> PathBuf {
        self.config_dir().join("sfwbar").join("sfwbar.config")
    }

    pub fn sfwbar_pinned(&self) -> PathBuf {
        self.config_dir().join("sfwbar").join("pinned.conf")
    }

    pub fn gtk3_settings_ini(&self) -> PathBuf {
        self.config_dir().join("gtk-3.0").join("settings.ini")
    }

    pub fn wayfire_ini(&self) -> PathBuf {
        self.config_dir().join("wayfire.ini")
    }

    pub fn socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-launcher.sock")
    }

    pub fn volume_socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-volume.sock")
    }

    pub fn notifications_socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-notifications.sock")
    }

    pub fn calendar_socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-calendar.sock")
    }

    pub fn extruded_state_file_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-extruded-launcher.json")
    }

    /// Directories holding launcher/taskbar/compositor config files watched for live reload.
    pub fn watched_config_dirs(&self) -> Vec<PathBuf> {
        vec![
            self.config_dir(),
            self.kanso_config_dir(),
            self.config_dir().join("sfwbar"),
        ]
    }

    /// Directories holding theme/style files watched for live CSS & GTK reload.
    pub fn watched_style_dirs(&self) -> Vec<PathBuf> {
        vec![self.kanso_config_dir(), self.config_dir().join("gtk-3.0")]
    }

    /// Lightweight metadata fingerprint covering `launcher.json`, `sfwbar.config`, and `wayfire.ini`.
    pub fn config_fingerprint(&self) -> u64 {
        fingerprint_files(&[
            self.launcher_config(),
            self.sfwbar_config(),
            self.wayfire_ini(),
        ])
    }

    /// Lightweight metadata fingerprint covering theme state, CSS tokens, typography, and GTK3 settings.
    pub fn style_fingerprint(&self) -> u64 {
        fingerprint_files(&[
            self.theme_state(),
            self.tokens_css(),
            self.tokens_dark_css(),
            self.tokens_light_css(),
            self.typography_css(),
            self.extruded_css(),
            self.gtk3_settings_ini(),
        ])
    }

    /// Returns XDG application directories ordered from highest to lowest precedence.
    pub fn application_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        let mut seen = HashSet::new();

        let mut push_unique = |p: PathBuf| {
            if seen.insert(p.clone()) {
                dirs.push(p);
            }
        };

        push_unique(self.data_home().join("applications"));

        if self.explicit_home {
            push_unique(
                self.home
                    .join(".local/share/flatpak/exports/share/applications"),
            );
            return dirs;
        }

        let xdg_data_dirs = env::var("XDG_DATA_DIRS")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".to_string());

        for raw in xdg_data_dirs.split(':') {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                push_unique(PathBuf::from(trimmed).join("applications"));
            }
        }

        // Ensure Flatpak and standard system locations are covered even if XDG_DATA_DIRS is minimal.
        push_unique(
            self.home
                .join(".local/share/flatpak/exports/share/applications"),
        );
        push_unique(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
        push_unique(PathBuf::from("/usr/local/share/applications"));
        push_unique(PathBuf::from("/usr/share/applications"));

        dirs
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

pub fn read_theme_mode(paths: &KansoLauncherPaths) -> ThemeMode {
    let raw = std::fs::read_to_string(paths.theme_state()).unwrap_or_default();
    if raw.trim().eq_ignore_ascii_case("light") {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    }
}

/// Computes a fast stat-based fingerprint across a list of files (including symlink targets)
/// so the resident daemon only re-reads configs/CSS when files actually change on disk.
pub fn fingerprint_files(files: &[PathBuf]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for path in files {
        hash_file_metadata(path, &mut hasher);
    }
    hasher.finish()
}

fn hash_file_metadata(path: &Path, hasher: &mut DefaultHasher) {
    path.hash(hasher);
    if let Ok(target) = fs::read_link(path) {
        1u8.hash(hasher);
        target.hash(hasher);
    } else {
        0u8.hash(hasher);
    }

    match fs::metadata(path) {
        Ok(meta) => {
            1u8.hash(hasher);
            meta.len().hash(hasher);
            if let Ok(modified) = meta.modified() {
                if let Ok(dur) = modified.duration_since(UNIX_EPOCH) {
                    dur.as_secs().hash(hasher);
                    dur.subsec_nanos().hash(hasher);
                }
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                meta.ino().hash(hasher);
                meta.ctime().hash(hasher);
                meta.ctime_nsec().hash(hasher);
            }
        }
        Err(_) => {
            0u8.hash(hasher);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn explicit_home_isolates_paths_and_app_dirs() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoLauncherPaths::new(Some(tmp.path().to_path_buf()));
        assert!(paths.is_explicit_home());
        assert_eq!(paths.data_home(), tmp.path().join(".local/share"));
        assert_eq!(paths.state_home(), tmp.path().join(".local/state"));
        assert_eq!(
            paths.launcher_config(),
            tmp.path().join(".config/kanso/launcher.json")
        );
        assert_eq!(
            paths.sfwbar_config(),
            tmp.path().join(".config/sfwbar/sfwbar.config")
        );
        let app_dirs = paths.application_dirs();
        assert_eq!(app_dirs[0], tmp.path().join(".local/share/applications"));
        assert!(!app_dirs.contains(&PathBuf::from("/usr/share/applications")));
    }

    #[test]
    fn reads_dark_and_light_theme_modes() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoLauncherPaths::new(Some(tmp.path().to_path_buf()));
        assert_eq!(read_theme_mode(&paths), ThemeMode::Dark);

        std::fs::create_dir_all(paths.kanso_config_dir()).unwrap();
        std::fs::write(paths.theme_state(), "light\n").unwrap();
        assert_eq!(read_theme_mode(&paths), ThemeMode::Light);
    }

    #[test]
    fn config_and_style_fingerprints_detect_changes_and_remain_stable() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoLauncherPaths::new(Some(tmp.path().to_path_buf()));

        let cfg_fp0 = paths.config_fingerprint();
        assert_eq!(cfg_fp0, paths.config_fingerprint());

        std::fs::create_dir_all(paths.kanso_config_dir()).unwrap();
        std::fs::write(paths.launcher_config(), "{\"width_px\":668}\n").unwrap();
        let cfg_fp1 = paths.config_fingerprint();
        assert_ne!(cfg_fp0, cfg_fp1);
        assert_eq!(cfg_fp1, paths.config_fingerprint());

        let style_fp0 = paths.style_fingerprint();
        std::fs::write(paths.theme_state(), "light\n").unwrap();
        let style_fp1 = paths.style_fingerprint();
        assert_ne!(style_fp0, style_fp1);

        #[cfg(unix)]
        {
            std::fs::write(paths.tokens_dark_css(), "@define-color kanso_fg #fff;\n").unwrap();
            std::fs::write(paths.tokens_light_css(), "@define-color kanso_fg #111;\n").unwrap();
            std::os::unix::fs::symlink(paths.tokens_dark_css(), paths.tokens_css()).unwrap();
            let sym_fp0 = paths.style_fingerprint();
            std::fs::remove_file(paths.tokens_css()).unwrap();
            std::os::unix::fs::symlink(paths.tokens_light_css(), paths.tokens_css()).unwrap();
            let sym_fp1 = paths.style_fingerprint();
            assert_ne!(sym_fp0, sym_fp1);
        }
    }
}
