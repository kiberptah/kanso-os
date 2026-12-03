use crate::paths::KansoSwitcherPaths;
use serde::{Deserialize, Serialize};
use std::fs;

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
    pub preview_width_px: i32,
    pub preview_height_px: i32,
    pub preview_min_width_px: i32,
    pub preview_corner_radius_px: i32,
    pub icon_size_px: i32,
    pub card_spacing_px: i32,
    pub max_visible_width_ratio: f64,
    pub workspace_filter: WorkspaceFilter,
    pub include_minimized: bool,
    pub show_selected_title: bool,
    pub capture_fps: u32,
}

impl Default for SwitcherConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            preview_width_px: 248,
            preview_height_px: 148,
            preview_min_width_px: 120,
            preview_corner_radius_px: 10,
            icon_size_px: 36,
            card_spacing_px: 14,
            max_visible_width_ratio: 0.62,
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
        self.max_visible_width_ratio = self.max_visible_width_ratio.clamp(0.30, 0.96);
        self.capture_fps = self.capture_fps.clamp(1, 30);
        self
    }

    pub fn capture_interval_ms(&self) -> u32 {
        (1000 / self.capture_fps.max(1)).clamp(33, 1000)
    }
}

pub fn load_switcher_config(paths: &KansoSwitcherPaths) -> SwitcherConfig {
    let cfg_path = paths.switcher_config();
    match fs::read_to_string(&cfg_path) {
        Ok(raw) => serde_json::from_str::<SwitcherConfig>(&raw)
            .unwrap_or_default()
            .sanitized(),
        Err(_) => SwitcherConfig::default().sanitized(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_sane() {
        let cfg = SwitcherConfig::default().sanitized();
        assert_eq!(cfg.schema_version, 1);
        assert_eq!(cfg.preview_width_px, 248);
        assert_eq!(cfg.preview_height_px, 148);
        assert_eq!(cfg.preview_corner_radius_px, 10);
        assert_eq!(cfg.icon_size_px, 36);
        assert_eq!(cfg.workspace_filter, WorkspaceFilter::Current);
        assert!(cfg.include_minimized);
        assert_eq!(cfg.capture_interval_ms(), 83);
    }

    #[test]
    fn clamps_extreme_values() {
        let raw = r#"{
            "preview_width_px": 9999,
            "preview_height_px": 10,
            "preview_corner_radius_px": 999,
            "icon_size_px": 2,
            "capture_fps": 0,
            "workspace_filter": "all"
        }"#;
        let parsed: SwitcherConfig = serde_json::from_str(raw).unwrap();
        let clean = parsed.sanitized();
        assert_eq!(clean.preview_width_px, 480);
        assert_eq!(clean.preview_height_px, 80);
        assert_eq!(clean.preview_corner_radius_px, 40);
        assert_eq!(clean.icon_size_px, 16);
        assert_eq!(clean.capture_fps, 1);
        assert_eq!(clean.workspace_filter, WorkspaceFilter::All);
    }
}
