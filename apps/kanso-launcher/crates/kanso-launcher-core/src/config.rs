use crate::paths::KansoLauncherPaths;
use crate::taskbar::TaskbarEdge;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io;

pub const LAUNCHER_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppGroupingMode {
    /// "Recently added" followed by `#` and `A–Z` sections (default).
    #[default]
    Alphabetical,
    /// All populated categories expanded inline (not collapsed), preserving category label look.
    Categories,
}

impl AppGroupingMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Alphabetical => "alphabetical",
            Self::Categories => "categories",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PinnedTileSize {
    /// 1x1 grid unit, icon-only (current list icon size), no label.
    Small,
    /// 2x2 grid units (x2), larger icon + left-aligned truncated label underneath (default).
    #[default]
    Big,
}

impl PinnedTileSize {
    pub fn cell_span(self) -> i32 {
        match self {
            Self::Small => 1,
            Self::Big => 2,
        }
    }
}

/// A single pinned application on the right Start pane.
/// Tracks both cell coordinates (grid mode, supporting skipped empty space)
/// and pixel coordinates (free-placement mode when grid is disabled).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedAppEntry {
    pub desktop_id: String,
    #[serde(default)]
    pub size: PinnedTileSize,
    #[serde(default)]
    pub grid_col: i32,
    #[serde(default)]
    pub grid_row: i32,
    #[serde(default)]
    pub free_x: i32,
    #[serde(default)]
    pub free_y: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LayoutMode {
    /// Classic vertical app list (MVP default).
    #[default]
    List,
    /// Windows 10-style resizable/reorderable pinned tile grid.
    Grid,
    /// Free-placement 2D desktop-like canvas inside the launcher area.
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
    pub default_grouping: AppGroupingMode,
    pub pinned_grid_enabled: bool,
    pub pinned_initialized: bool,
    pub pinned_items: Vec<PinnedAppEntry>,
    pub anchor_mode: AnchorMode,
    pub layout_mode: LayoutMode,
    pub custom_categories: Vec<CustomCategoryConfig>,
    /// Exact desktop IDs whose GUI should prefer XWayland on the next launch.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub xwayland_apps: BTreeSet<String>,
    pub free_positions: Vec<FreeCanvasItemPosition>,
    pub features: FeatureFlags,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            schema_version: LAUNCHER_SCHEMA_VERSION,
            width_px: 704,
            height_px: 580,
            sidebar_width_px: 272,
            action_rail_width_px: 48,
            edge_gap_px: 0,
            screen_margin_px: 0,
            corner_radius_px: 10,
            icon_size_px: 26,
            show_descriptions: true,
            default_category: "all".to_string(),
            default_grouping: AppGroupingMode::Alphabetical,
            pinned_grid_enabled: true,
            pinned_initialized: false,
            pinned_items: Vec::new(),
            anchor_mode: AnchorMode::FollowTaskbar,
            layout_mode: LayoutMode::Grid,
            custom_categories: Vec::new(),
            xwayland_apps: BTreeSet::new(),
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
        // Deduplicate pinned desktop IDs (case-insensitive) and clamp negative coordinates.
        let mut seen = std::collections::HashSet::new();
        self.pinned_items.retain_mut(|entry| {
            let trimmed = entry.desktop_id.trim();
            if trimmed.is_empty() {
                return false;
            }
            if trimmed.len() != entry.desktop_id.len() {
                entry.desktop_id = trimmed.to_string();
            }
            let key = entry.desktop_id.to_ascii_lowercase();
            if !seen.insert(key) {
                return false;
            }
            entry.grid_col = entry.grid_col.max(0);
            entry.grid_row = entry.grid_row.max(0);
            entry.free_x = entry.free_x.max(0);
            entry.free_y = entry.free_y.max(0);
            true
        });
        self
    }
}

/// Parses `[pixdecor] rounded_corner_radius` from a `wayfire.ini` document.
pub fn parse_wayfire_corner_radius(ini_text: &str) -> Option<i32> {
    let mut in_pixdecor = false;
    let mut radius: Option<i32> = None;

    for raw_line in ini_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            in_pixdecor = section.eq_ignore_ascii_case("pixdecor");
            continue;
        }
        if !in_pixdecor {
            continue;
        }
        if let Some((key, val)) = line.split_once('=') {
            if key.trim().eq_ignore_ascii_case("rounded_corner_radius") {
                if let Ok(parsed) = val.trim().parse::<i32>() {
                    radius = Some(parsed.clamp(0, 28));
                }
            }
        }
    }

    radius
}

/// Parses `[geometry] corner_radius` from `~/.config/kanso/appearance.ini`.
pub fn parse_appearance_corner_radius(raw: &str) -> Option<i32> {
    let mut in_geometry = false;
    let mut radius = None;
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
            if let Some((key, val)) = trimmed.split_once('=') {
                if key.trim() == "corner_radius" {
                    if let Ok(parsed) = val.trim().parse::<i32>() {
                        radius = Some(parsed.clamp(0, 20));
                    }
                }
            }
        }
    }
    radius
}

/// Reads `[geometry] corner_radius` from `~/.config/kanso/appearance.ini`, if present.
pub fn load_appearance_corner_radius(paths: &KansoLauncherPaths) -> Option<i32> {
    let raw = fs::read_to_string(paths.appearance_ini()).ok()?;
    parse_appearance_corner_radius(&raw)
}

/// Reads `[pixdecor] rounded_corner_radius` from the user's `wayfire.ini`, if present.
pub fn load_wayfire_corner_radius(paths: &KansoLauncherPaths) -> Option<i32> {
    let raw = fs::read_to_string(paths.wayfire_ini()).ok()?;
    parse_wayfire_corner_radius(&raw)
}

pub fn load_launcher_config(paths: &KansoLauncherPaths) -> LauncherConfig {
    let path = paths.launcher_config();
    let mut cfg = match fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str::<LauncherConfig>(&raw)
            .unwrap_or_default()
            .sanitized(),
        Err(_) => LauncherConfig::default(),
    };
    if let Some(radius) =
        load_appearance_corner_radius(paths).or_else(|| load_wayfire_corner_radius(paths))
    {
        cfg.corner_radius_px = radius;
    }
    cfg.sanitized()
}

pub fn save_launcher_config(paths: &KansoLauncherPaths, cfg: &LauncherConfig) -> io::Result<()> {
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    let path = paths.launcher_config();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let clean = cfg.clone().sanitized();
    let payload = serde_json::to_string_pretty(&clean)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "launcher.json".to_string());
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = path.with_file_name(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));
    if let Err(err) = fs::write(&tmp_path, format!("{payload}\n")) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, &path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn defaults_and_roundtrip_preserve_custom_categories_and_pinned_state() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoLauncherPaths::new(Some(tmp.path().to_path_buf()));
        let default_cfg = load_launcher_config(&paths);
        assert_eq!(default_cfg.default_category, "all");
        assert_eq!(default_cfg.default_grouping, AppGroupingMode::Alphabetical);
        assert!(default_cfg.pinned_grid_enabled);
        assert!(!default_cfg.pinned_initialized);
        assert_eq!(default_cfg.layout_mode, LayoutMode::Grid);
        assert_eq!(default_cfg.edge_gap_px, 0);

        assert!(default_cfg.xwayland_apps.is_empty());
        let mut custom = default_cfg;
        custom.xwayland_apps.insert("example.desktop".into());
        custom.width_px = 760;
        custom.default_grouping = AppGroupingMode::Categories;
        custom.pinned_grid_enabled = false;
        custom.pinned_initialized = true;
        custom.pinned_items.push(PinnedAppEntry {
            desktop_id: "firefox.desktop".to_string(),
            size: PinnedTileSize::Big,
            grid_col: 2,
            grid_row: 0,
            free_x: 130,
            free_y: 14,
        });
        custom.pinned_items.push(PinnedAppEntry {
            desktop_id: "FIREFOX.DESKTOP".to_string(),
            size: PinnedTileSize::Small,
            grid_col: 0,
            grid_row: 0,
            free_x: 0,
            free_y: 0,
        });
        custom.custom_categories.push(CustomCategoryConfig {
            id: "work".to_string(),
            label: "Work".to_string(),
            icon: "folder-symbolic".to_string(),
            desktop_ids: vec!["firefox.desktop".to_string()],
        });
        save_launcher_config(&paths, &custom).unwrap();

        let reloaded = load_launcher_config(&paths);
        assert_eq!(reloaded.width_px, 760);
        assert_eq!(reloaded.xwayland_apps, custom.xwayland_apps);
        assert_eq!(reloaded.default_grouping, AppGroupingMode::Categories);
        assert!(!reloaded.pinned_grid_enabled);
        assert!(reloaded.pinned_initialized);
        assert_eq!(reloaded.pinned_items.len(), 1);
        assert_eq!(reloaded.pinned_items[0].desktop_id, "firefox.desktop");
        assert_eq!(reloaded.pinned_items[0].size, PinnedTileSize::Big);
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

    #[test]
    fn follows_wayfire_pixdecor_rounded_corner_radius() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoLauncherPaths::new(Some(tmp.path().to_path_buf()));
        fs::create_dir_all(paths.config_dir()).unwrap();
        fs::write(
            paths.wayfire_ini(),
            "[blur]\nmethod = kawase\n\n[pixdecor]\n# Kanso Settings corner radius\nrounded_corner_radius = 18\n",
        )
        .unwrap();

        let cfg = load_launcher_config(&paths);
        assert_eq!(cfg.corner_radius_px, 18);

        fs::write(
            paths.wayfire_ini(),
            "[pixdecor]\nrounded_corner_radius = 0\n",
        )
        .unwrap();
        let square = load_launcher_config(&paths);
        assert_eq!(square.corner_radius_px, 0);
    }
}
