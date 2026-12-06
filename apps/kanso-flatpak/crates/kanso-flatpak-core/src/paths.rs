//! User, XDG, system asset, Flatpak installation, and theme path resolution for `kanso-flatpak`.

use std::fs;
use std::path::{Path, PathBuf};

pub const DESKTOP_HANDLER_PATH: &str = "/usr/share/applications/kanso-flatpak.desktop";
pub const THUMBNAILER_PATH: &str = "/usr/share/thumbnailers/kanso-flatpak.thumbnailer";
pub const SYSTEM_MIMEAPPS_PATH: &str = "/etc/xdg/mimeapps.list";
pub const SYSTEM_FLATHUB_REPO_SEED: &str = "/usr/share/flatpak/remotes.d/flathub.flatpakrepo";
pub const SYSTEM_FLATPAK_DIR: &str = "/var/lib/flatpak";
pub const FLATPAK_POLKIT_RULES_PATH: &str =
    "/usr/share/polkit-1/rules.d/org.freedesktop.Flatpak.rules";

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
pub struct KansoFlatpakPaths {
    home: PathBuf,
    xdg_data_home: Option<PathBuf>,
    xdg_config_home: Option<PathBuf>,
}

impl KansoFlatpakPaths {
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

    pub fn user_flatpak_dir(&self) -> PathBuf {
        self.data_home().join("flatpak")
    }

    pub fn user_app_data_dir(&self, app_id: &str) -> PathBuf {
        self.home.join(".var").join("app").join(app_id)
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

    /// Searches exported Flatpak icon directories (user & system) for a high-resolution icon file.
    pub fn find_exported_icon(&self, app_id: &str) -> Option<PathBuf> {
        let roots = [
            self.user_flatpak_dir().join("exports/share/icons/hicolor"),
            PathBuf::from(SYSTEM_FLATPAK_DIR).join("exports/share/icons/hicolor"),
        ];
        let subdirs = [
            ("scalable/apps", "svg"),
            ("256x256/apps", "png"),
            ("128x128/apps", "png"),
            ("64x64/apps", "png"),
        ];
        for root in &roots {
            for (sub, ext) in &subdirs {
                let candidate = root.join(sub).join(format!("{app_id}.{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    /// Searches local Flatpak AppStream icon caches (user & system) for an app icon.
    pub fn find_cached_appstream_icon(&self, remote: &str, app_id: &str) -> Option<PathBuf> {
        let arch = std::env::consts::ARCH;
        let bases = [
            self.user_flatpak_dir()
                .join("appstream")
                .join(remote)
                .join(arch)
                .join("active/icons"),
            PathBuf::from(SYSTEM_FLATPAK_DIR)
                .join("appstream")
                .join(remote)
                .join(arch)
                .join("active/icons"),
        ];
        for base in &bases {
            for size in ["128x128", "64x64"] {
                let candidate = base.join(size).join(format!("{app_id}.png"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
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

    pub fn flathub_seed_available() -> bool {
        Path::new(SYSTEM_FLATHUB_REPO_SEED).is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_default_user_paths_and_dark_fallback() {
        let paths = KansoFlatpakPaths::from_home(PathBuf::from("/tmp/kanso-flatpak-nonexistent"));
        assert_eq!(
            paths.user_flatpak_dir(),
            PathBuf::from("/tmp/kanso-flatpak-nonexistent/.local/share/flatpak")
        );
        assert_eq!(
            paths.user_app_data_dir("org.telegram.desktop"),
            PathBuf::from("/tmp/kanso-flatpak-nonexistent/.var/app/org.telegram.desktop")
        );
        assert_eq!(paths.read_theme_mode(), ThemeMode::Dark);
        assert!(paths.active_tokens_css().ends_with("tokens-dark.css"));
    }
}
