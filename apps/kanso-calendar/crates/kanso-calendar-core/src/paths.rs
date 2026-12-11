use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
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
pub struct KansoCalendarPaths {
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    pub runtime_dir: PathBuf,
}

impl KansoCalendarPaths {
    pub fn detect() -> Self {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));

        let config_dir = env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));

        let state_dir = env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("state"));

        let runtime_dir = env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));

        Self {
            config_dir,
            state_dir,
            runtime_dir,
        }
    }

    pub fn from_roots(config_dir: PathBuf, state_dir: PathBuf, runtime_dir: PathBuf) -> Self {
        Self {
            config_dir,
            state_dir,
            runtime_dir,
        }
    }

    pub fn kanso_config_dir(&self) -> PathBuf {
        self.config_dir.join("kanso")
    }

    pub fn sfwbar_config_dir(&self) -> PathBuf {
        self.config_dir.join("sfwbar")
    }

    pub fn gtk3_config_dir(&self) -> PathBuf {
        self.config_dir.join("gtk-3.0")
    }

    pub fn kanso_state_dir(&self) -> PathBuf {
        self.state_dir.join("kanso")
    }

    pub fn theme_state_path(&self) -> PathBuf {
        self.kanso_config_dir().join("theme-state")
    }

    pub fn tokens_css_path(&self) -> PathBuf {
        self.kanso_config_dir().join("tokens.css")
    }

    pub fn tokens_dark_css_path(&self) -> PathBuf {
        self.kanso_config_dir().join("tokens-dark.css")
    }

    pub fn tokens_light_css_path(&self) -> PathBuf {
        self.kanso_config_dir().join("tokens-light.css")
    }

    pub fn typography_css_path(&self) -> PathBuf {
        self.kanso_config_dir().join("typography.css")
    }

    pub fn appearance_ini_path(&self) -> PathBuf {
        self.kanso_config_dir().join("appearance.ini")
    }

    pub fn geometry_css_path(&self) -> PathBuf {
        self.kanso_config_dir().join("geometry.css")
    }

    pub fn wayfire_ini_path(&self) -> PathBuf {
        self.config_dir.join("wayfire.ini")
    }

    pub fn extruded_css_path(&self) -> PathBuf {
        self.kanso_config_dir().join("extruded.css")
    }

    pub fn gtk3_settings_ini(&self) -> PathBuf {
        self.config_dir.join("gtk-3.0").join("settings.ini")
    }

    pub fn sfwbar_config(&self) -> PathBuf {
        self.config_dir.join("sfwbar").join("sfwbar.config")
    }

    pub fn calendar_ini_path(&self) -> PathBuf {
        self.kanso_config_dir().join("calendar.ini")
    }

    pub fn plans_store_path(&self) -> PathBuf {
        self.kanso_state_dir().join("calendar-plans.json")
    }

    pub fn socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-calendar.sock")
    }

    pub fn launcher_socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-launcher.sock")
    }

    pub fn volume_socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-volume.sock")
    }

    pub fn notifications_socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-notifications.sock")
    }

    pub fn anchor_hint_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-calendar-anchor.json")
    }

    pub fn extruded_state_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-extruded-calendar.json")
    }
}

pub fn read_theme_mode(paths: &KansoCalendarPaths) -> ThemeMode {
    if let Ok(raw) = fs::read_to_string(paths.theme_state_path()) {
        if raw.trim().eq_ignore_ascii_case("light") {
            return ThemeMode::Light;
        }
        if raw.trim().eq_ignore_ascii_case("dark") {
            return ThemeMode::Dark;
        }
    }
    if let Ok(raw) = fs::read_to_string(paths.tokens_css_path()) {
        if raw.contains("tokens-light.css") {
            return ThemeMode::Light;
        }
    }
    ThemeMode::Dark
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn reads_theme_mode_from_state_and_tokens() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoCalendarPaths::from_roots(
            tmp.path().join("cfg"),
            tmp.path().join("state"),
            tmp.path().join("run"),
        );
        assert_eq!(read_theme_mode(&paths), ThemeMode::Dark);

        fs::create_dir_all(paths.kanso_config_dir()).unwrap();
        fs::write(paths.theme_state_path(), "light\n").unwrap();
        assert_eq!(read_theme_mode(&paths), ThemeMode::Light);

        fs::remove_file(paths.theme_state_path()).unwrap();
        fs::write(
            paths.tokens_css_path(),
            "@import url(\"tokens-light.css\");\n",
        )
        .unwrap();
        assert_eq!(read_theme_mode(&paths), ThemeMode::Light);
    }
}
