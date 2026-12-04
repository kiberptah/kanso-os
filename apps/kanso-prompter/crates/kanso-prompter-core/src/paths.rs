//! Theme, configuration, and D-Bus service path resolution for `kanso-prompter`.

use std::fs;
use std::path::{Path, PathBuf};

pub const DBUS_SERVICE_PATH: &str =
    "/usr/share/dbus-1/services/org.gnome.keyring.SystemPrompter.service";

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
pub struct KansoPrompterPaths {
    home: PathBuf,
}

impl KansoPrompterPaths {
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/root"));
        Self { home }
    }

    pub fn from_home(home: PathBuf) -> Self {
        Self { home }
    }

    pub fn config_dir(&self) -> PathBuf {
        self.home.join(".config")
    }

    pub fn kanso_dir(&self) -> PathBuf {
        self.config_dir().join("kanso")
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
        self.config_dir().join("gtk-3.0").join("settings.ini")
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

    pub fn dbus_service_installed() -> bool {
        Path::new(DBUS_SERVICE_PATH).is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_dark_when_theme_state_missing() {
        let paths = KansoPrompterPaths::from_home(PathBuf::from("/nonexistent-kanso-home"));
        assert_eq!(paths.read_theme_mode(), ThemeMode::Dark);
        assert!(paths.active_tokens_css().ends_with("tokens-dark.css"));
    }
}
