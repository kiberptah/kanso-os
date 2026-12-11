use std::env;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone)]
pub struct KansoSharePickerPaths {
    pub home_dir: PathBuf,
    pub config_home: PathBuf,
    pub data_home: PathBuf,
    pub data_dirs: Vec<PathBuf>,
}

impl KansoSharePickerPaths {
    pub fn discover() -> Self {
        let home_dir = env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));

        let config_home = env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".config"));

        let data_home = env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".local/share"));

        let data_dirs = match env::var_os("XDG_DATA_DIRS") {
            Some(raw) if !raw.is_empty() => env::split_paths(&raw)
                .filter(|p| !p.as_os_str().is_empty())
                .collect(),
            _ => vec![
                PathBuf::from("/usr/local/share"),
                PathBuf::from("/usr/share"),
            ],
        };

        Self {
            home_dir,
            config_home,
            data_home,
            data_dirs,
        }
    }

    pub fn theme_state_file(&self) -> PathBuf {
        self.config_home.join("kanso/theme-state")
    }

    pub fn tokens_css(&self) -> PathBuf {
        self.config_home.join("kanso/tokens.css")
    }

    pub fn active_tokens_css(&self) -> PathBuf {
        match self.read_theme_mode() {
            ThemeMode::Light => self.config_home.join("kanso/tokens-light.css"),
            ThemeMode::Dark => self.config_home.join("kanso/tokens-dark.css"),
        }
    }

    pub fn typography_css(&self) -> PathBuf {
        self.config_home.join("kanso/typography.css")
    }

    pub fn appearance_ini(&self) -> PathBuf {
        self.config_home.join("kanso/appearance.ini")
    }

    pub fn geometry_css(&self) -> PathBuf {
        self.config_home.join("kanso/geometry.css")
    }

    pub fn wayfire_ini(&self) -> PathBuf {
        self.config_home.join("wayfire.ini")
    }

    pub fn read_window_radius(&self) -> i32 {
        if let Ok(raw) = fs::read_to_string(self.appearance_ini()) {
            let mut in_geometry = false;
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
                    continue;
                }
                if trimmed.starts_with('[') && trimmed.ends_with(']') {
                    in_geometry = trimmed[1..trimmed.len() - 1]
                        .trim()
                        .eq_ignore_ascii_case("geometry");
                    continue;
                }
                if in_geometry {
                    if let Some((k, v)) = trimmed.split_once('=') {
                        if k.trim() == "corner_radius" {
                            if let Ok(parsed) = v.trim().parse::<i32>() {
                                return parsed.clamp(0, 20);
                            }
                        }
                    }
                }
            }
        }
        if let Ok(raw) = fs::read_to_string(self.wayfire_ini()) {
            let mut in_pixdecor = false;
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with('[') && trimmed.ends_with(']') {
                    in_pixdecor = trimmed[1..trimmed.len() - 1]
                        .trim()
                        .eq_ignore_ascii_case("pixdecor");
                    continue;
                }
                if in_pixdecor {
                    if let Some((k, v)) = trimmed.split_once('=') {
                        if k.trim() == "rounded_corner_radius" {
                            if let Ok(parsed) = v.trim().parse::<i32>() {
                                return parsed.clamp(0, 20);
                            }
                        }
                    }
                }
            }
        }
        20
    }

    pub fn gtk3_settings_ini(&self) -> PathBuf {
        self.config_home.join("gtk-3.0/settings.ini")
    }

    pub fn read_theme_mode(&self) -> ThemeMode {
        let Ok(raw) = fs::read_to_string(self.theme_state_file()) else {
            return ThemeMode::Dark;
        };
        if raw.trim().eq_ignore_ascii_case("light") {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        }
    }

    /// Ordered XDG `applications/` directories (highest priority first), including Flatpak exports.
    pub fn application_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        let mut push_unique = |p: PathBuf| {
            if !dirs.iter().any(|existing: &PathBuf| existing == &p) {
                dirs.push(p);
            }
        };

        push_unique(self.data_home.join("applications"));
        push_unique(self.data_home.join("flatpak/exports/share/applications"));
        push_unique(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
        for base in &self.data_dirs {
            push_unique(base.join("applications"));
        }
        dirs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn application_dirs_deduplicates_and_prioritizes_user_dir() {
        let paths = KansoSharePickerPaths {
            home_dir: PathBuf::from("/home/tester"),
            config_home: PathBuf::from("/home/tester/.config"),
            data_home: PathBuf::from("/home/tester/.local/share"),
            data_dirs: vec![
                PathBuf::from("/var/lib/flatpak/exports/share"),
                PathBuf::from("/usr/share"),
                PathBuf::from("/usr/share"),
            ],
        };
        let dirs = paths.application_dirs();
        assert_eq!(
            dirs[0],
            PathBuf::from("/home/tester/.local/share/applications")
        );
        assert_eq!(
            dirs.iter()
                .filter(|d| *d == &PathBuf::from("/usr/share/applications"))
                .count(),
            1
        );
        assert_eq!(
            dirs.iter()
                .filter(|d| *d == &PathBuf::from("/var/lib/flatpak/exports/share/applications"))
                .count(),
            1
        );
    }
}
