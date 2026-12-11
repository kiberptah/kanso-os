use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::PathBuf;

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
pub struct KansoVolumePaths {
    pub home: PathBuf,
    pub runtime_dir: PathBuf,
}

impl KansoVolumePaths {
    pub fn new(home_override: Option<PathBuf>) -> Self {
        let home = home_override
            .or_else(|| env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let runtime_dir = env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(env::temp_dir);
        Self { home, runtime_dir }
    }

    pub fn config_dir(&self) -> PathBuf {
        self.home.join(".config")
    }

    pub fn kanso_dir(&self) -> PathBuf {
        self.config_dir().join("kanso")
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

    pub fn extruded_css(&self) -> PathBuf {
        self.kanso_dir().join("extruded.css")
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

    pub fn sound_ini(&self) -> PathBuf {
        self.kanso_dir().join("sound.ini")
    }

    pub fn audio_routing_json(&self) -> PathBuf {
        self.kanso_dir().join("audio-routing.json")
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
        self.runtime_dir.join("kanso-volume.sock")
    }

    pub fn anchor_hint_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-volume-anchor.json")
    }

    pub fn state_file_path(&self) -> PathBuf {
        self.runtime_dir.join("kanso-extruded-volume.json")
    }
}

pub fn read_theme_mode(paths: &KansoVolumePaths) -> ThemeMode {
    match fs::read_to_string(paths.theme_state()) {
        Ok(raw) if raw.trim().eq_ignore_ascii_case("light") => ThemeMode::Light,
        _ => ThemeMode::Dark,
    }
}

fn parse_ini_bool(raw: Option<&str>, default: bool) -> bool {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("1" | "true" | "yes" | "on") => true,
        Some("0" | "false" | "no" | "off") => false,
        _ => default,
    }
}

fn read_ini_key(raw: &str, target_section: &str, target_key: &str) -> Option<String> {
    let mut section = String::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed[1..trimmed.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        if section != target_section {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim().eq_ignore_ascii_case(target_key) {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// Reads `[sound] over_amplification` from `~/.config/kanso/sound.ini` (defaults to `false`).
pub fn read_over_amplification(paths: &KansoVolumePaths) -> bool {
    let Ok(raw) = fs::read_to_string(paths.sound_ini()) else {
        return false;
    };
    parse_ini_bool(
        read_ini_key(&raw, "sound", "over_amplification").as_deref(),
        false,
    )
}

#[derive(Deserialize)]
struct AudioRoutingPolicyFile {
    #[serde(default)]
    policy: AudioRoutingPolicySection,
}

#[derive(Deserialize)]
struct AudioRoutingPolicySection {
    #[serde(default = "default_hide_split_parent_nodes")]
    hide_split_parent_nodes: bool,
}

impl Default for AudioRoutingPolicySection {
    fn default() -> Self {
        Self {
            hide_split_parent_nodes: default_hide_split_parent_nodes(),
        }
    }
}

fn default_hide_split_parent_nodes() -> bool {
    true
}

/// Reads `policy.hide_split_parent_nodes` from `~/.config/kanso/audio-routing.json` (defaults to `true`).
pub fn read_hide_split_parent_nodes(paths: &KansoVolumePaths) -> bool {
    let Ok(raw) = fs::read_to_string(paths.audio_routing_json()) else {
        return true;
    };
    match serde_json::from_str::<AudioRoutingPolicyFile>(&raw) {
        Ok(parsed) => parsed.policy.hide_split_parent_nodes,
        Err(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn resolves_default_paths_and_theme_mode() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoVolumePaths::new(Some(tmp.path().to_path_buf()));
        assert_eq!(read_theme_mode(&paths), ThemeMode::Dark);
        assert!(paths.tokens_css().ends_with(".config/kanso/tokens.css"));
        assert!(paths.sound_ini().ends_with(".config/kanso/sound.ini"));
        assert!(paths
            .audio_routing_json()
            .ends_with(".config/kanso/audio-routing.json"));
        assert!(paths
            .sfwbar_config()
            .ends_with(".config/sfwbar/sfwbar.config"));

        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(paths.theme_state(), "light\n").unwrap();
        assert_eq!(read_theme_mode(&paths), ThemeMode::Light);
    }

    #[test]
    fn reads_over_amplification_from_sound_ini() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoVolumePaths::new(Some(tmp.path().to_path_buf()));
        assert!(!read_over_amplification(&paths));

        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(
            paths.sound_ini(),
            "# comment\n[other]\nover_amplification = true\n[sound]\nover_amplification = true\n",
        )
        .unwrap();
        assert!(read_over_amplification(&paths));

        fs::write(paths.sound_ini(), "[sound]\nover_amplification=false\n").unwrap();
        assert!(!read_over_amplification(&paths));
    }

    #[test]
    fn reads_hide_split_parent_nodes_policy_with_graceful_defaults() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoVolumePaths::new(Some(tmp.path().to_path_buf()));
        // Missing file -> true
        assert!(read_hide_split_parent_nodes(&paths));

        fs::create_dir_all(paths.kanso_dir()).unwrap();
        // Invalid JSON -> true
        fs::write(paths.audio_routing_json(), "{not-json").unwrap();
        assert!(read_hide_split_parent_nodes(&paths));

        // Missing policy field -> true
        fs::write(paths.audio_routing_json(), "{}").unwrap();
        assert!(read_hide_split_parent_nodes(&paths));

        // Explicit false -> false
        fs::write(
            paths.audio_routing_json(),
            r#"{"policy":{"hide_split_parent_nodes":false}}"#,
        )
        .unwrap();
        assert!(!read_hide_split_parent_nodes(&paths));

        // Explicit true -> true
        fs::write(
            paths.audio_routing_json(),
            r#"{"policy":{"hide_split_parent_nodes":true}}"#,
        )
        .unwrap();
        assert!(read_hide_split_parent_nodes(&paths));
    }
}
