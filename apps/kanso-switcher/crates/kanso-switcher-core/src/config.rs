use crate::paths::KansoSwitcherPaths;
use serde::{Deserialize, Serialize};
use std::fs;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SwitcherLayoutMode {
    Horizontal,
    #[default]
    Vertical,
}

impl SwitcherLayoutMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Horizontal => Self::Vertical,
            Self::Vertical => Self::Horizontal,
        }
    }
}

impl FromStr for SwitcherLayoutMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "horizontal" | "h" | "strip" | "classic" => Ok(Self::Horizontal),
            "vertical" | "v" | "list" => Ok(Self::Vertical),
            other => Err(format!(
                "invalid layout mode '{other}' (expected 'vertical' or 'horizontal')"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceFilter {
    #[default]
    Current,
    All,
}

impl WorkspaceFilter {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::All => "all",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SwitcherConfig {
    pub schema_version: u32,
    pub layout_mode: SwitcherLayoutMode,
    pub preview_width_px: i32,
    pub preview_height_px: i32,
    pub preview_min_width_px: i32,
    pub preview_corner_radius_px: i32,
    pub icon_size_px: i32,
    pub card_spacing_px: i32,
    pub max_visible_width_ratio: f64,
    pub vertical_width_px: i32,
    pub vertical_icon_size_px: i32,
    pub vertical_row_spacing_px: i32,
    pub vertical_max_height_ratio: f64,
    pub workspace_filter: WorkspaceFilter,
    pub include_minimized: bool,
    pub show_selected_title: bool,
    pub capture_fps: u32,
}

impl Default for SwitcherConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            layout_mode: SwitcherLayoutMode::Vertical,
            preview_width_px: 248,
            preview_height_px: 148,
            preview_min_width_px: 120,
            preview_corner_radius_px: 10,
            icon_size_px: 36,
            card_spacing_px: 14,
            max_visible_width_ratio: 0.80,
            vertical_width_px: 560,
            vertical_icon_size_px: 72,
            vertical_row_spacing_px: 6,
            vertical_max_height_ratio: 0.50,
            workspace_filter: WorkspaceFilter::Current,
            include_minimized: true,
            show_selected_title: true,
            capture_fps: 12,
        }
    }
}

impl SwitcherConfig {
    pub fn sanitized(mut self) -> Self {
        if self.schema_version == 0 {
            self.schema_version = 1;
        }
        self.preview_width_px = self.preview_width_px.clamp(120, 480);
        self.preview_height_px = self.preview_height_px.clamp(80, 320);
        self.preview_min_width_px = self.preview_min_width_px.clamp(72, self.preview_width_px);
        self.preview_corner_radius_px = self
            .preview_corner_radius_px
            .clamp(0, self.preview_height_px / 2);
        self.icon_size_px = self.icon_size_px.clamp(16, 64);
        self.card_spacing_px = self.card_spacing_px.clamp(4, 40);
        self.max_visible_width_ratio = self.max_visible_width_ratio.clamp(0.30, 0.98);
        self.vertical_width_px = self.vertical_width_px.clamp(320, 1200);
        self.vertical_icon_size_px = self.vertical_icon_size_px.clamp(32, 128);
        self.vertical_row_spacing_px = self.vertical_row_spacing_px.clamp(2, 24);
        self.vertical_max_height_ratio = self.vertical_max_height_ratio.clamp(0.25, 0.85);
        self.capture_fps = self.capture_fps.clamp(1, 30);
        self
    }

    pub fn capture_interval_ms(&self) -> u32 {
        (1000 / self.capture_fps.max(1)).clamp(33, 1000)
    }
}

fn read_appearance_radii(paths: &KansoSwitcherPaths) -> Option<(i32, i32)> {
    if let Ok(raw) = fs::read_to_string(paths.appearance_ini()) {
        let mut in_geometry = false;
        let mut corner_r = None;
        let mut shell_r = None;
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
                    match k.trim() {
                        "corner_radius" => {
                            if let Ok(parsed) = v.trim().parse::<i32>() {
                                corner_r = Some(parsed.clamp(0, 20));
                            }
                        }
                        "shell_radius" => {
                            if let Ok(parsed) = v.trim().parse::<i32>() {
                                shell_r = Some(parsed.clamp(0, 10));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Some(r) = corner_r {
            let s = shell_r.unwrap_or_else(|| (r + 1) / 2);
            return Some((r, s));
        }
    }
    if let Ok(raw) = fs::read_to_string(paths.wayfire_ini()) {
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
                            let r = parsed.clamp(0, 20);
                            return Some((r, (r + 1) / 2));
                        }
                    }
                }
            }
        }
    }
    None
}

pub fn load_switcher_config(paths: &KansoSwitcherPaths) -> SwitcherConfig {
    let cfg_path = paths.switcher_config();
    let (mut cfg, has_explicit_preview_radius) = match fs::read_to_string(&cfg_path) {
        Ok(raw) => {
            let explicit = serde_json::from_str::<serde_json::Value>(&raw)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .is_some_and(|map| map.contains_key("preview_corner_radius_px"));
            let parsed = serde_json::from_str::<SwitcherConfig>(&raw)
                .unwrap_or_default()
                .sanitized();
            (parsed, explicit)
        }
        Err(_) => (SwitcherConfig::default().sanitized(), false),
    };
    if let Some((win_r, shell_r)) = read_appearance_radii(paths) {
        if win_r == 0 {
            cfg.preview_corner_radius_px = 0;
        } else if !has_explicit_preview_radius {
            cfg.preview_corner_radius_px = shell_r;
        }
    }
    cfg.sanitized()
}

/// Persist `layout_mode` into `~/.config/kanso/switcher.json`, preserving any other
/// user-configured JSON fields cleanly via atomic temp-file + rename.
pub fn save_layout_mode(
    paths: &KansoSwitcherPaths,
    mode: SwitcherLayoutMode,
) -> Result<(), String> {
    let cfg_path = paths.switcher_config();
    if let Some(parent) = cfg_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }

    let mut obj = match fs::read_to_string(&cfg_path) {
        Ok(raw) => match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        },
        Err(_) => serde_json::Map::new(),
    };

    obj.entry("schema_version".to_string())
        .or_insert_with(|| serde_json::json!(1));
    obj.insert(
        "layout_mode".to_string(),
        serde_json::Value::String(mode.as_str().to_string()),
    );

    let mut serialized = serde_json::to_string_pretty(&serde_json::Value::Object(obj))
        .map_err(|e| format!("failed to encode switcher config: {e}"))?;
    serialized.push('\n');

    let tmp_path = cfg_path.with_extension("json.tmp");
    fs::write(&tmp_path, serialized.as_bytes())
        .map_err(|e| format!("failed to write {}: {e}", tmp_path.display()))?;
    fs::rename(&tmp_path, &cfg_path)
        .map_err(|e| format!("failed to replace {}: {e}", cfg_path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn default_config_is_sane() {
        let cfg = SwitcherConfig::default().sanitized();
        assert_eq!(cfg.schema_version, 1);
        assert_eq!(cfg.layout_mode, SwitcherLayoutMode::Vertical);
        assert_eq!(cfg.preview_width_px, 248);
        assert_eq!(cfg.preview_height_px, 148);
        assert_eq!(cfg.preview_corner_radius_px, 10);
        assert_eq!(cfg.icon_size_px, 36);
        assert_eq!(cfg.vertical_icon_size_px, 72);
        assert_eq!(cfg.vertical_icon_size_px, cfg.icon_size_px * 2);
        assert_eq!(cfg.vertical_width_px, 560);
        assert!((cfg.vertical_max_height_ratio - 0.50).abs() < f64::EPSILON);
        assert_eq!(cfg.workspace_filter, WorkspaceFilter::Current);
        assert!(cfg.include_minimized);
        assert_eq!(cfg.capture_interval_ms(), 83);
    }

    #[test]
    fn clamps_extreme_values() {
        let raw = r#"{
            "layout_mode": "horizontal",
            "preview_width_px": 9999,
            "preview_height_px": 10,
            "preview_corner_radius_px": 999,
            "icon_size_px": 2,
            "vertical_width_px": 100,
            "vertical_icon_size_px": 500,
            "vertical_row_spacing_px": 99,
            "vertical_max_height_ratio": 0.99,
            "capture_fps": 0,
            "workspace_filter": "all"
        }"#;
        let parsed: SwitcherConfig = serde_json::from_str(raw).unwrap();
        let clean = parsed.sanitized();
        assert_eq!(clean.layout_mode, SwitcherLayoutMode::Horizontal);
        assert_eq!(clean.preview_width_px, 480);
        assert_eq!(clean.preview_height_px, 80);
        assert_eq!(clean.preview_corner_radius_px, 40);
        assert_eq!(clean.icon_size_px, 16);
        assert_eq!(clean.vertical_width_px, 320);
        assert_eq!(clean.vertical_icon_size_px, 128);
        assert_eq!(clean.vertical_row_spacing_px, 24);
        assert!((clean.vertical_max_height_ratio - 0.85).abs() < f64::EPSILON);
        assert_eq!(clean.capture_fps, 1);
        assert_eq!(clean.workspace_filter, WorkspaceFilter::All);
    }

    #[test]
    fn save_layout_mode_preserves_existing_keys_and_roundtrips() {
        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("kanso-switcher-cfg-test-{uniq}"));
        let paths = KansoSwitcherPaths::new(Some(home.clone()));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(
            paths.switcher_config(),
            "{\n  \"capture_fps\": 20,\n  \"vertical_width_px\": 600\n}\n",
        )
        .unwrap();

        save_layout_mode(&paths, SwitcherLayoutMode::Horizontal).unwrap();
        let loaded = load_switcher_config(&paths);
        assert_eq!(loaded.layout_mode, SwitcherLayoutMode::Horizontal);
        assert_eq!(loaded.capture_fps, 20);
        assert_eq!(loaded.vertical_width_px, 600);

        save_layout_mode(&paths, SwitcherLayoutMode::Vertical).unwrap();
        let loaded2 = load_switcher_config(&paths);
        assert_eq!(loaded2.layout_mode, SwitcherLayoutMode::Vertical);
        assert_eq!(loaded2.capture_fps, 20);

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn parses_layout_mode_aliases() {
        assert_eq!(
            "horizontal".parse::<SwitcherLayoutMode>().unwrap(),
            SwitcherLayoutMode::Horizontal
        );
        assert_eq!(
            "classic".parse::<SwitcherLayoutMode>().unwrap(),
            SwitcherLayoutMode::Horizontal
        );
        assert_eq!(
            "vertical".parse::<SwitcherLayoutMode>().unwrap(),
            SwitcherLayoutMode::Vertical
        );
        assert_eq!(
            "list".parse::<SwitcherLayoutMode>().unwrap(),
            SwitcherLayoutMode::Vertical
        );
        assert!("diagonal".parse::<SwitcherLayoutMode>().is_err());
    }
}
