use std::collections::HashSet;
use std::env;
use std::path::PathBuf;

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

    pub fn sfwbar_config(&self) -> PathBuf {
        self.config_dir().join("sfwbar").join("sfwbar.config")
    }

    pub fn sfwbar_pinned(&self) -> PathBuf {
        self.config_dir().join("sfwbar").join("pinned.conf")
    }

    pub fn socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-launcher.sock")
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

        let data_home = if !self.explicit_home {
            env::var_os("XDG_DATA_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| self.home.join(".local/share"))
        } else {
            self.home.join(".local/share")
        };
        push_unique(data_home.join("applications"));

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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn explicit_home_isolates_paths_and_app_dirs() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoLauncherPaths::new(Some(tmp.path().to_path_buf()));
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
}
