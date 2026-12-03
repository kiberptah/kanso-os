use crate::paths::KansoLauncherPaths;
use crate::taskbar::TaskbarEdge;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;

pub const LAUNCHER_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LayoutMode {
    /// Classic vertical app list (MVP default).
    #[default]
    List,
    /// Future: Windows 10-style resizable/reorderable pinned tile grid.
    Grid,
    /// Future: Free-placement 2D desktop-like canvas inside the launcher area.
    FreeCanvas,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AnchorMode {
    /// Automatically read edge, margin, and layer from ~/.config/sfwbar/sfwbar.config.
    #[default]
    FollowTaskbar,
    /// Pin to a specific screen edge regardless of sfwbar.config.
    FixedEdge(TaskbarEdge),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomCategoryConfig {
    pub id: String,
    pub label: String,
    #[serde(default = "default_custom_category_icon")]
    pub icon: String,
    #[serde(default)]
    pub desktop_ids: Vec<String>,
}

fn default_custom_category_icon() -> String {
    "folder-symbolic".to_string()
}

/// Persisted coordinates for future `LayoutMode::FreeCanvas` item arrangement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeCanvasItemPosition {
    pub item_id: String,
    pub x: i32,
    pub y: i32,
    #[serde(default = "default_tile_span")]
    pub width: i32,
    #[serde(default = "default_tile_span")]
    pub height: i32,
}

fn default_tile_span() -> i32 {
    1
}

/// Forward-compatible toggles for upcoming launcher modules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeatureFlags {
    pub show_search: bool,
    pub enable_smart_math: bool,
    pub show_power_controls: bool,
    pub enable_clipboard: bool,
}

impl Default for FeatureFlags {
    fn default() -> Self {
        Self {
            show_search: true,
            enable_smart_math: false,
            show_power_controls: true,
            enable_clipboard: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    pub schema_version: u32,
    pub width_px: i32,
    pub height_px: i32,
    pub sidebar_width_px: i32,
    pub action_rail_width_px: i32,
    pub edge_gap_px: i32,
    pub screen_margin_px: i32,
    pub corner_radius_px: i32,
    pub icon_size_px: i32,
    pub show_descriptions: bool,
    pub default_category: String,
    pub anchor_mode: AnchorMode,
    pub layout_mode: LayoutMode,
    pub custom_categories: Vec<CustomCategoryConfig>,
    pub free_positions: Vec<FreeCanvasItemPosition>,
    pub features: FeatureFlags,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            schema_version: LAUNCHER_SCHEMA_VERSION,
            width_px: 668,
            height_px: 560,
            sidebar_width_px: 224,
            action_rail_width_px: 48,
            edge_gap_px: 0,
            screen_margin_px: 0,
            corner_radius_px: 12,
            icon_size_px: 26,
            show_descriptions: true,
            default_category: "all".to_string(),
            anchor_mode: AnchorMode::FollowTaskbar,
            layout_mode: LayoutMode::List,
            custom_categories: Vec::new(),
            free_positions: Vec::new(),
            features: FeatureFlags::default(),
        }
    }
}

impl LauncherConfig {
    pub fn sanitized(mut self) -> Self {
        self.schema_version = LAUNCHER_SCHEMA_VERSION;
        self.width_px = self.width_px.clamp(380, 1400);
        self.height_px = self.height_px.clamp(320, 1200);
        self.sidebar_width_px = self
            .sidebar_width_px
            .clamp(120, (self.width_px / 2).max(140));
        self.action_rail_width_px = self.action_rail_width_px.clamp(36, 72);
        self.edge_gap_px = self.edge_gap_px.clamp(0, 64);
        self.screen_margin_px = self.screen_margin_px.clamp(0, 64);
        self.corner_radius_px = self.corner_radius_px.clamp(0, 28);
        self.icon_size_px = self.icon_size_px.clamp(16, 48);
        if self.default_category.trim().is_empty() {
            self.default_category = "all".to_string();
        }
        self
    }
}

pub fn load_launcher_config(paths: &KansoLauncherPaths) -> LauncherConfig {
    let path = paths.launcher_config();
    match fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str::<LauncherConfig>(&raw)
            .unwrap_or_default()
            .sanitized(),
        Err(_) => LauncherConfig::default(),
    }
}

pub fn save_launcher_config(paths: &KansoLauncherPaths, cfg: &LauncherConfig) -> io::Result<()> {
    let path = paths.launcher_config();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let clean = cfg.clone().sanitized();
    let payload = serde_json::to_string_pretty(&clean)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    fs::write(path, format!("{payload}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn defaults_and_roundtrip_preserve_custom_categories_and_future_fields() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoLauncherPaths::new(Some(tmp.path().to_path_buf()));
        let default_cfg = load_launcher_config(&paths);
        assert_eq!(default_cfg.default_category, "all");
        assert_eq!(default_cfg.layout_mode, LayoutMode::List);
        assert_eq!(default_cfg.edge_gap_px, 0);

        let mut custom = default_cfg;
        custom.width_px = 640;
        custom.custom_categories.push(CustomCategoryConfig {
            id: "work".to_string(),
            label: "Work".to_string(),
            icon: "folder-symbolic".to_string(),
            desktop_ids: vec!["firefox.desktop".to_string()],
        });
        save_launcher_config(&paths, &custom).unwrap();

        let reloaded = load_launcher_config(&paths);
        assert_eq!(reloaded.width_px, 640);
        assert_eq!(reloaded.custom_categories.len(), 1);
        assert_eq!(reloaded.custom_categories[0].id, "work");
    }

    #[test]
    fn sanitizes_extreme_dimensions() {
        let cfg = LauncherConfig {
            width_px: 10,
            height_px: 99999,
            sidebar_width_px: 999,
            edge_gap_px: -5,
            ..LauncherConfig::default()
        }
        .sanitized();
        assert_eq!(cfg.width_px, 380);
        assert_eq!(cfg.height_px, 1200);
        assert_eq!(cfg.sidebar_width_px, 190);
        assert_eq!(cfg.edge_gap_px, 0);
    }
}
