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
pub struct KansoWindowMenuPaths {
    pub home: PathBuf,
    pub runtime_dir: PathBuf,
}

impl KansoWindowMenuPaths {
    pub fn resolve() -> Self {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let runtime_dir = env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        Self { home, runtime_dir }
    }

    pub fn from_roots(home: PathBuf, runtime_dir: PathBuf) -> Self {
        Self { home, runtime_dir }
    }

    pub fn config_dir(&self) -> PathBuf {
        self.home.join(".config")
    }

    pub fn kanso_dir(&self) -> PathBuf {
        self.config_dir().join("kanso")
    }

    pub fn gtk3_dir(&self) -> PathBuf {
        self.config_dir().join("gtk-3.0")
    }

    pub fn tokens_css(&self) -> PathBuf {
        self.kanso_dir().join("tokens.css")
    }

    pub fn typography_css(&self) -> PathBuf {
        self.kanso_dir().join("typography.css")
    }

    pub fn extruded_css(&self) -> PathBuf {
        self.kanso_dir().join("extruded.css")
    }

    pub fn geometry_css(&self) -> PathBuf {
        self.kanso_dir().join("geometry.css")
    }

    pub fn theme_state_file(&self) -> PathBuf {
        self.kanso_dir().join("theme-state")
    }

    pub fn socket_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-window-menu.sock")
    }

    pub fn discover_wayfire_socket(&self) -> Option<PathBuf> {
        if let Some(sock) = env::var_os("WAYFIRE_SOCKET") {
            let p = PathBuf::from(sock);
            if p.exists() {
                return Some(p);
            }
        }

        if let Some(wl_display) = env::var_os("WAYLAND_DISPLAY") {
            let wl = wl_display.to_string_lossy();
            let candidate = self.runtime_dir.join(format!("wayfire-{wl}-.socket"));
            if candidate.exists() {
                return Some(candidate);
            }
        }

        let entries = fs::read_dir(&self.runtime_dir).ok()?;
        let mut candidates: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|s| s.starts_with("wayfire-") && s.ends_with(".socket"))
            })
            .collect();
        candidates.sort();
        candidates.into_iter().next()
    }
}

pub fn read_theme_mode(paths: &KansoWindowMenuPaths) -> ThemeMode {
    match fs::read_to_string(paths.theme_state_file()) {
        Ok(raw) if raw.trim().eq_ignore_ascii_case("light") => ThemeMode::Light,
        _ => ThemeMode::Dark,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn resolves_paths_and_reads_theme_mode() {
        let dir = TempDir::new().unwrap();
        let home = dir.path().join("home");
        let rt = dir.path().join("run");
        fs::create_dir_all(home.join(".config/kanso")).unwrap();
        fs::create_dir_all(&rt).unwrap();

        let paths = KansoWindowMenuPaths::from_roots(home.clone(), rt.clone());
        assert_eq!(read_theme_mode(&paths), ThemeMode::Dark);
        assert_eq!(paths.socket_path(), rt.join("kanso-window-menu.sock"));

        fs::write(paths.theme_state_file(), "light\n").unwrap();
        assert_eq!(read_theme_mode(&paths), ThemeMode::Light);
    }
}
