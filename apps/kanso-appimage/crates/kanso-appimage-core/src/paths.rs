//! User, XDG, system asset, and theme path resolution for `kanso-appimage`.

use std::fs;
use std::path::{Path, PathBuf};

pub const DESKTOP_HANDLER_PATH: &str = "/usr/share/applications/kanso-appimage.desktop";
pub const THUMBNAILER_PATH: &str = "/usr/share/thumbnailers/kanso-appimage.thumbnailer";
pub const SYSTEM_MIMEAPPS_PATH: &str = "/etc/xdg/mimeapps.list";
pub const PRUNE_PATH_UNIT: &str = "/usr/lib/systemd/user/kanso-appimage-prune.path";
pub const PRUNE_SERVICE_UNIT: &str = "/usr/lib/systemd/user/kanso-appimage-prune.service";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

#[derive(Debug, Clone)]
pub struct KansoAppImagePaths {
    home: PathBuf,
    xdg_data_home: Option<PathBuf>,
    xdg_config_home: Option<PathBuf>,
}

impl KansoAppImagePaths {
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/root"));
        let xdg_data_home = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        Self {
            home,
            xdg_data_home,
            xdg_config_home,
        }
    }

    pub fn from_home(home: PathBuf) -> Self {
        Self {
            home,
            xdg_data_home: None,
            xdg_config_home: None,
        }
    }

    pub fn home_dir(&self) -> &Path {
        &self.home
    }

    pub fn applications_storage_dir(&self) -> PathBuf {
        self.home.join("Applications")
    }

    pub fn data_home(&self) -> PathBuf {
        self.xdg_data_home
            .clone()
            .unwrap_or_else(|| self.home.join(".local").join("share"))
    }

    pub fn config_home(&self) -> PathBuf {
        self.xdg_config_home
            .clone()
            .unwrap_or_else(|| self.home.join(".config"))
    }

    pub fn desktop_entries_dir(&self) -> PathBuf {
        self.data_home().join("applications")
    }

    pub fn managed_icons_dir(&self) -> PathBuf {
        self.data_home().join("icons").join("kanso-appimage")
    }

    pub fn kanso_dir(&self) -> PathBuf {
        self.config_home().join("kanso")
    }

    pub fn theme_state(&self) -> PathBuf {
        self.kanso_dir().join("theme-state")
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

    pub fn gtk3_settings_ini(&self) -> PathBuf {
        self.config_home().join("gtk-3.0").join("settings.ini")
    }

    pub fn read_theme_mode(&self) -> ThemeMode {
        match fs::read_to_string(self.theme_state()) {
            Ok(raw) if raw.trim().eq_ignore_ascii_case("light") => ThemeMode::Light,
            _ => ThemeMode::Dark,
        }
    }

    pub fn active_tokens_css(&self) -> PathBuf {
        match self.read_theme_mode() {
            ThemeMode::Dark => self.tokens_dark_css(),
            ThemeMode::Light => self.tokens_light_css(),
        }
    }

    pub fn desktop_file_for_id(&self, id: &str) -> PathBuf {
        self.desktop_entries_dir()
            .join(format!("kanso-appimage-{id}.desktop"))
    }

    pub fn desktop_handler_installed() -> bool {
        Path::new(DESKTOP_HANDLER_PATH).is_file()
    }

    pub fn thumbnailer_installed() -> bool {
        Path::new(THUMBNAILER_PATH).is_file()
    }

    pub fn system_mimeapps_installed() -> bool {
        Path::new(SYSTEM_MIMEAPPS_PATH).is_file()
    }

    pub fn prune_units_installed() -> bool {
        Path::new(PRUNE_PATH_UNIT).is_file() && Path::new(PRUNE_SERVICE_UNIT).is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_default_user_paths_and_dark_fallback() {
        let paths = KansoAppImagePaths::from_home(PathBuf::from("/tmp/kanso-home-nonexistent"));
        assert_eq!(
            paths.applications_storage_dir(),
            PathBuf::from("/tmp/kanso-home-nonexistent/Applications")
        );
        assert_eq!(
            paths.desktop_entries_dir(),
            PathBuf::from("/tmp/kanso-home-nonexistent/.local/share/applications")
        );
        assert_eq!(
            paths.managed_icons_dir(),
            PathBuf::from("/tmp/kanso-home-nonexistent/.local/share/icons/kanso-appimage")
        );
        assert_eq!(paths.read_theme_mode(), ThemeMode::Dark);
        assert!(paths.active_tokens_css().ends_with("tokens-dark.css"));
    }
}
