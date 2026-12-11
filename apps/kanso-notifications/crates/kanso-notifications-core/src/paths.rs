use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::PathBuf;

/// File-stem suffix for bounded raw `image-data` previews (`<id>-preview.png`).
pub const PREVIEW_FILE_SUFFIX: &str = "-preview";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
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
pub struct KansoNotificationPaths {
    pub home: PathBuf,
    pub runtime_dir: PathBuf,
    pub state_home: PathBuf,
}

impl KansoNotificationPaths {
    pub fn new(home_override: Option<PathBuf>) -> Self {
        let has_override = home_override.is_some();
        let home = home_override
            .or_else(|| env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let runtime_dir = env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(env::temp_dir);
        let state_home = if has_override {
            home.join(".local").join("state")
        } else {
            env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| home.join(".local").join("state"))
        };
        Self {
            home,
            runtime_dir,
            state_home,
        }
    }

    pub fn config_dir(&self) -> PathBuf {
        self.home.join(".config")
    }

    pub fn kanso_dir(&self) -> PathBuf {
        self.config_dir().join("kanso")
    }

    pub fn notifications_config(&self) -> PathBuf {
        self.kanso_dir().join("notifications.json")
    }

    pub fn state_dir(&self) -> PathBuf {
        self.state_home.join("kanso")
    }

    pub fn history_file_path(&self) -> PathBuf {
        self.state_dir().join("notifications-history.json")
    }

    pub fn thumbs_dir(&self) -> PathBuf {
        self.state_dir().join("notification-thumbs")
    }

    pub fn thumb_path(&self, id: u32) -> PathBuf {
        self.thumbs_dir().join(format!("{id}.png"))
    }

    /// Bounded (<= 512px, aspect-preserving) preview PNG cached for raw `image-data`.
    pub fn preview_path(&self, id: u32) -> PathBuf {
        self.thumbs_dir()
            .join(format!("{id}{PREVIEW_FILE_SUFFIX}.png"))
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

    pub fn appearance_ini(&self) -> PathBuf {
        self.kanso_dir().join("appearance.ini")
    }

    pub fn geometry_css(&self) -> PathBuf {
        self.kanso_dir().join("geometry.css")
    }

    pub fn wayfire_ini(&self) -> PathBuf {
        self.config_dir().join("wayfire.ini")
    }

    pub fn typography_css(&self) -> PathBuf {
        self.kanso_dir().join("typography.css")
    }

    pub fn extruded_css(&self) -> PathBuf {
        self.kanso_dir().join("extruded.css")
    }

    pub fn theme_state(&self) -> PathBuf {
        self.kanso_dir().join("theme-state")
    }

    pub fn sfwbar_dir(&self) -> PathBuf {
        self.config_dir().join("sfwbar")
    }

    pub fn sfwbar_config(&self) -> PathBuf {
        self.sfwbar_dir().join("sfwbar.config")
    }

    pub fn gtk3_dir(&self) -> PathBuf {
        self.config_dir().join("gtk-3.0")
    }

    pub fn socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-notifications.sock")
    }

    pub fn anchor_hint_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-notifications-anchor.json")
    }

    pub fn state_file_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-notifications-state.json")
    }

    pub fn extruded_state_file_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-extruded-notifications.json")
    }

    pub fn launcher_socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-launcher.sock")
    }

    pub fn volume_socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-volume.sock")
    }

    pub fn calendar_socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-calendar.sock")
    }
}

pub fn read_theme_mode(paths: &KansoNotificationPaths) -> ThemeMode {
    match fs::read_to_string(paths.theme_state()) {
        Ok(raw) if raw.trim().eq_ignore_ascii_case("light") => ThemeMode::Light,
        _ => ThemeMode::Dark,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn resolves_default_paths_and_theme_mode() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoNotificationPaths::new(Some(tmp.path().to_path_buf()));
        assert_eq!(read_theme_mode(&paths), ThemeMode::Dark);
        assert!(paths
            .notifications_config()
            .ends_with(".config/kanso/notifications.json"));
        assert!(paths
            .history_file_path()
            .ends_with(".local/state/kanso/notifications-history.json"));
        assert!(paths
            .thumb_path(42)
            .ends_with(".local/state/kanso/notification-thumbs/42.png"));
        assert!(paths
            .preview_path(42)
            .ends_with(".local/state/kanso/notification-thumbs/42-preview.png"));
        assert!(paths.tokens_css().ends_with(".config/kanso/tokens.css"));
        assert!(paths
            .sfwbar_config()
            .ends_with(".config/sfwbar/sfwbar.config"));

        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(paths.theme_state(), "light\n").unwrap();
        assert_eq!(read_theme_mode(&paths), ThemeMode::Light);
    }
}
