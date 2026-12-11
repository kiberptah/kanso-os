use crate::fs_util::write_or_plan;
use crate::ini::{
    get_key, get_key_with_multiline_flag, list_section_entries, remove_keys_matching,
    update_sections,
};
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const MIN_GRID_AXIS: i32 = 1;
pub const MAX_GRID_AXIS: i32 = 10;
pub const MAX_GRID_UI_AXIS: i32 = 8;
pub const MAX_NAMED_WORKSPACES: usize = 12;

pub const DEFAULT_VWIDTH: i32 = 2;
pub const DEFAULT_VHEIGHT: i32 = 2;

pub const DEFAULT_SWITCH_DURATION_MS: i32 = 250;
pub const DEFAULT_SWITCH_GAP_PX: i32 = 20;

pub const DEFAULT_EDGE_DRAG_SWITCH: bool = true;
pub const DEFAULT_EDGE_DRAG_DELAY_MS: i32 = 400;

pub const DEFAULT_EXPO_DURATION_MS: i32 = 250;
pub const DEFAULT_EXPO_OFFSET_PX: i32 = 10;
pub const DEFAULT_EXPO_INACTIVE_BRIGHTNESS: f64 = 0.70;
pub const DEFAULT_EXPO_KEYBOARD_INTERACTION: bool = true;

pub const DEFAULT_SCALE_WORKSPACE_SELECTOR: bool = true;

pub const DEFAULT_VSWIPE_ENABLED: bool = false;
pub const DEFAULT_VSWIPE_FINGERS: i32 = 4;
pub const DEFAULT_VSWIPE_SMOOTH_TRANSITION: bool = false;
pub const DEFAULT_VSWIPE_FREE_MOVEMENT: bool = false;

pub const DEFAULT_OSD_ENABLED: bool = false;
pub const DEFAULT_OSD_DISPLAY_DURATION_MS: i32 = 500;

const PLUGIN_VSWIPE: &str = "vswipe";
const PLUGIN_WORKSPACE_NAMES: &str = "workspace-names";

/// High-level workspace arrangement derived from Wayfire `[core]` `vwidth` × `vheight`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspaceLayoutMode {
    HorizontalStrip,
    VerticalStrip,
    Grid,
}

impl WorkspaceLayoutMode {
    pub const ALL: [Self; 3] = [Self::HorizontalStrip, Self::VerticalStrip, Self::Grid];

    pub fn label(self) -> &'static str {
        match self {
            Self::HorizontalStrip => "Horizontal Strip",
            Self::VerticalStrip => "Vertical Strip",
            Self::Grid => "2D Grid",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::HorizontalStrip => "Horizontal",
            Self::VerticalStrip => "Vertical",
            Self::Grid => "2D Grid",
        }
    }

    pub fn from_dimensions(vwidth: i32, vheight: i32) -> Self {
        let w = vwidth.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
        let h = vheight.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
        if w >= 2 && h >= 2 {
            Self::Grid
        } else if h > 1 && w == 1 {
            Self::VerticalStrip
        } else {
            Self::HorizontalStrip
        }
    }
}

/// Converts `(vwidth, vheight)` cleanly when the user switches layout mode while preserving
/// the workspace count as closely as possible.
pub fn convert_dimensions_for_mode(
    vwidth: i32,
    vheight: i32,
    target: WorkspaceLayoutMode,
) -> (i32, i32) {
    let w = vwidth.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
    let h = vheight.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
    let total = (w * h).max(1);

    match target {
        WorkspaceLayoutMode::HorizontalStrip => (total.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS), 1),
        WorkspaceLayoutMode::VerticalStrip => (1, total.clamp(2, MAX_GRID_AXIS)),
        WorkspaceLayoutMode::Grid => {
            if w >= 2 && h >= 2 {
                return (w, h);
            }
            if total <= 4 {
                return (2, 2);
            }
            if total <= 6 {
                return (3, 2);
            }
            if total <= 8 {
                return (4, 2);
            }
            if total == 9 {
                return (3, 3);
            }
            let cols = ((total as f64).sqrt().ceil() as i32).clamp(2, MAX_GRID_UI_AXIS);
            let rows = ((total + cols - 1) / cols).clamp(2, MAX_GRID_UI_AXIS);
            (cols, rows)
        }
    }
}

/// Wayfire `[vswitch] wraparound` policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspaceWraparound {
    #[default]
    Disabled,
    GridEdge,
    Continuous,
}

impl WorkspaceWraparound {
    pub const ALL: [Self; 3] = [Self::Disabled, Self::GridEdge, Self::Continuous];

    pub fn as_wayfire_str(self) -> &'static str {
        match self {
            Self::Disabled => "false",
            Self::GridEdge => "true",
            Self::Continuous => "on_end",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Off (Stop at Edges)",
            Self::GridEdge => "Wrap Grid Edges",
            Self::Continuous => "Continuous (First ↔ Last)",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "false" | "off" | "disabled" | "none" | "0" => Some(Self::Disabled),
            "true" | "grid" | "edge" | "edges" | "grid-edge" | "1" => Some(Self::GridEdge),
            "on_end" | "on-end" | "continuous" | "numeric" | "wrap" => Some(Self::Continuous),
            _ => None,
        }
    }
}

/// Screen anchor position for Wayfire's `[workspace-names]` on-screen switch indicator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceOsdPosition {
    TopLeft,
    TopCenter,
    TopRight,
    CenterLeft,
    #[default]
    Center,
    CenterRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl WorkspaceOsdPosition {
    pub const ALL: [Self; 9] = [
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
        Self::CenterLeft,
        Self::Center,
        Self::CenterRight,
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
    ];

    pub fn as_wayfire_str(self) -> &'static str {
        match self {
            Self::TopLeft => "top_left",
            Self::TopCenter => "top_center",
            Self::TopRight => "top_right",
            Self::CenterLeft => "center_left",
            Self::Center => "center",
            Self::CenterRight => "center_right",
            Self::BottomLeft => "bottom_left",
            Self::BottomCenter => "bottom_center",
            Self::BottomRight => "bottom_right",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top Left",
            Self::TopCenter => "Top Center",
            Self::TopRight => "Top Right",
            Self::CenterLeft => "Center Left",
            Self::Center => "Center",
            Self::CenterRight => "Center Right",
            Self::BottomLeft => "Bottom Left",
            Self::BottomCenter => "Bottom Center",
            Self::BottomRight => "Bottom Right",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "top_left" => Some(Self::TopLeft),
            "top_center" => Some(Self::TopCenter),
            "top_right" => Some(Self::TopRight),
            "center_left" => Some(Self::CenterLeft),
            "center" => Some(Self::Center),
            "center_right" => Some(Self::CenterRight),
            "bottom_left" => Some(Self::BottomLeft),
            "bottom_center" => Some(Self::BottomCenter),
            "bottom_right" => Some(Self::BottomRight),
            _ => None,
        }
    }
}

/// Screen anchor position for the interactive workspace schematic selector dock in
/// Wayfire's `[scale]` (`Super + Tab`) window overview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScaleWorkspaceSelectorPosition {
    TopLeft,
    Top,
    TopRight,
    Left,
    Right,
    BottomLeft,
    Bottom,
    #[default]
    BottomRight,
}

impl ScaleWorkspaceSelectorPosition {
    pub const ALL: [Self; 8] = [
        Self::TopLeft,
        Self::Top,
        Self::TopRight,
        Self::Left,
        Self::Right,
        Self::BottomLeft,
        Self::Bottom,
        Self::BottomRight,
    ];

    pub fn as_wayfire_str(self) -> &'static str {
        match self {
            Self::TopLeft => "top_left",
            Self::Top => "top",
            Self::TopRight => "top_right",
            Self::Left => "left",
            Self::Right => "right",
            Self::BottomLeft => "bottom_left",
            Self::Bottom => "bottom",
            Self::BottomRight => "bottom_right",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top Left",
            Self::Top => "Top",
            Self::TopRight => "Top Right",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::BottomLeft => "Bottom Left",
            Self::Bottom => "Bottom",
            Self::BottomRight => "Bottom Right",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let norm = raw.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        match norm.as_str() {
            "top_left" | "topleft" => Some(Self::TopLeft),
            "top" | "top_center" | "topcenter" => Some(Self::Top),
            "top_right" | "topright" => Some(Self::TopRight),
            "left" | "center_left" | "centerleft" => Some(Self::Left),
            "right" | "center_right" | "centerright" => Some(Self::Right),
            "bottom_left" | "bottomleft" => Some(Self::BottomLeft),
            "bottom" | "bottom_center" | "bottomcenter" => Some(Self::Bottom),
            "bottom_right" | "bottomright" => Some(Self::BottomRight),
            _ => None,
        }
    }
}

/// Complete workspace configuration managed natively via `~/.config/wayfire.ini`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspacesConfig {
    // [core]
    pub vwidth: i32,
    pub vheight: i32,

    // [vswitch]
    pub wraparound: WorkspaceWraparound,
    pub switch_duration_ms: i32,
    pub switch_gap_px: i32,

    // [move]
    pub edge_drag_switch: bool,
    pub edge_drag_delay_ms: i32,

    // [scale]
    pub scale_workspace_selector: bool,
    pub scale_workspace_selector_position: ScaleWorkspaceSelectorPosition,

    // [expo]
    pub expo_duration_ms: i32,
    pub expo_offset_px: i32,
    pub expo_inactive_brightness: f64,
    pub expo_keyboard_interaction: bool,

    // [vswipe] + [core] plugins
    pub vswipe_enabled: bool,
    pub vswipe_fingers: i32,
    pub vswipe_smooth_transition: bool,
    pub vswipe_free_movement: bool,

    // [workspace-names] + [core] plugins
    pub osd_enabled: bool,
    pub osd_position: WorkspaceOsdPosition,
    pub osd_display_duration_ms: i32,
    /// Optional 1-indexed custom workspace names (`1 => "Main"`, `2 => "Code"`, ...).
    pub workspace_names: BTreeMap<usize, String>,
}

impl Default for WorkspacesConfig {
    fn default() -> Self {
        Self {
            vwidth: DEFAULT_VWIDTH,
            vheight: DEFAULT_VHEIGHT,
            wraparound: WorkspaceWraparound::Disabled,
            switch_duration_ms: DEFAULT_SWITCH_DURATION_MS,
            switch_gap_px: DEFAULT_SWITCH_GAP_PX,
            edge_drag_switch: DEFAULT_EDGE_DRAG_SWITCH,
            edge_drag_delay_ms: DEFAULT_EDGE_DRAG_DELAY_MS,
            scale_workspace_selector: DEFAULT_SCALE_WORKSPACE_SELECTOR,
            scale_workspace_selector_position: ScaleWorkspaceSelectorPosition::BottomRight,
            expo_duration_ms: DEFAULT_EXPO_DURATION_MS,
            expo_offset_px: DEFAULT_EXPO_OFFSET_PX,
            expo_inactive_brightness: DEFAULT_EXPO_INACTIVE_BRIGHTNESS,
            expo_keyboard_interaction: DEFAULT_EXPO_KEYBOARD_INTERACTION,
            vswipe_enabled: DEFAULT_VSWIPE_ENABLED,
            vswipe_fingers: DEFAULT_VSWIPE_FINGERS,
            vswipe_smooth_transition: DEFAULT_VSWIPE_SMOOTH_TRANSITION,
            vswipe_free_movement: DEFAULT_VSWIPE_FREE_MOVEMENT,
            osd_enabled: DEFAULT_OSD_ENABLED,
            osd_position: WorkspaceOsdPosition::Center,
            osd_display_duration_ms: DEFAULT_OSD_DISPLAY_DURATION_MS,
            workspace_names: BTreeMap::new(),
        }
    }
}

impl WorkspacesConfig {
    pub fn layout_mode(&self) -> WorkspaceLayoutMode {
        WorkspaceLayoutMode::from_dimensions(self.vwidth, self.vheight)
    }

    pub fn total_workspaces(&self) -> usize {
        let w = self.vwidth.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS) as usize;
        let h = self.vheight.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS) as usize;
        w * h
    }

    pub fn workspace_display_name(&self, index_1based: usize) -> String {
        if let Some(custom) = self.workspace_names.get(&index_1based) {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        format!("Workspace {index_1based}")
    }

    pub fn layout_summary(&self) -> String {
        let total = self.total_workspaces();
        let noun = if total == 1 {
            "workspace"
        } else {
            "workspaces"
        };
        match self.layout_mode() {
            WorkspaceLayoutMode::HorizontalStrip => {
                format!("Horizontal Strip • {total} {noun}")
            }
            WorkspaceLayoutMode::VerticalStrip => {
                format!("Vertical Strip • {total} {noun}")
            }
            WorkspaceLayoutMode::Grid => {
                format!(
                    "{} × {} Grid • {total} {noun}",
                    self.vwidth.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS),
                    self.vheight.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS)
                )
            }
        }
    }
}

/// Live workspace snapshot returned by Wayfire IPC for the interactive workspace preview.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveWorkspaceState {
    pub output_id: i64,
    pub output_name: String,
    pub output_width: f64,
    pub output_height: f64,
    pub active_x: i32,
    pub active_y: i32,
    pub grid_width: i32,
    pub grid_height: i32,
    /// Open mapped non-minimized toplevel window counts keyed by `(x, y)`.
    pub window_counts: BTreeMap<(i32, i32), usize>,
}

/// Formatted shortcut summary entry read directly from `~/.config/wayfire.ini`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceShortcutSummary {
    pub action: String,
    pub description: String,
    pub keycaps: Vec<String>,
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

/// Parses a Wayfire animation option such as `"250ms circle"`, `"250ms"`, or `"300"` into ms.
pub fn parse_animation_duration_ms(raw: &str) -> Option<i32> {
    let first = raw.split_whitespace().next()?;
    let numeric = first
        .strip_suffix("ms")
        .or_else(|| first.strip_suffix("MS"))
        .unwrap_or(first);
    numeric.parse::<i32>().ok()
}

/// Formats a Wayfire animation duration while preserving any existing easing curve suffix
/// (e.g. `circle`, `linear`, `sigmoid`).
pub fn format_animation_duration(
    ms: i32,
    existing_raw: Option<&str>,
    default_easing: Option<&str>,
) -> String {
    let existing_easing = existing_raw.and_then(|raw| {
        let mut parts = raw.split_whitespace();
        let _first = parts.next()?;
        let rest: Vec<&str> = parts.collect();
        if rest.is_empty() {
            None
        } else {
            Some(rest.join(" "))
        }
    });

    if let Some(easing) = existing_easing {
        format!("{ms}ms {easing}")
    } else if existing_raw.is_some() {
        format!("{ms}ms")
    } else if let Some(def) = default_easing {
        format!("{ms}ms {def}")
    } else {
        format!("{ms}ms")
    }
}

/// Parses a `[workspace-names]` key like `HDMI-A-2_workspace_1` into `("HDMI-A-2", 1)`.
pub fn parse_workspace_name_key(key: &str) -> Option<(&str, usize)> {
    let (prefix, num_str) = key.rsplit_once("_workspace_")?;
    if prefix.is_empty() || num_str.is_empty() {
        return None;
    }
    let idx = num_str.parse::<usize>().ok()?;
    if (1..=100).contains(&idx) {
        Some((prefix, idx))
    } else {
        None
    }
}

/// Updates a space-separated Wayfire `[core] plugins` list by toggling specific plugins
/// without disturbing the order of any other plugins. Preserves multiline backslash formatting
/// when `multiline` is `true`.
pub fn update_wayfire_plugin_list(
    existing_plugins: &str,
    toggles: &[(&str, bool)],
    multiline: bool,
) -> String {
    let mut plugins: Vec<String> = Vec::new();
    for tok in existing_plugins.split_whitespace() {
        if tok == "\\" {
            continue;
        }
        if !plugins.iter().any(|p| p == tok) {
            plugins.push(tok.to_string());
        }
    }

    for &(name, enabled) in toggles {
        if enabled {
            if !plugins.iter().any(|p| p == name) {
                plugins.push(name.to_string());
            }
        } else {
            plugins.retain(|p| p != name);
        }
    }

    if multiline && !plugins.is_empty() {
        let mut out = String::from("\\");
        for (idx, plugin) in plugins.iter().enumerate() {
            out.push_str("\n  ");
            out.push_str(plugin);
            if idx + 1 < plugins.len() {
                out.push_str(" \\");
            }
        }
        out
    } else {
        plugins.join(" ")
    }
}

fn plugin_list_contains(plugins_raw: &str, target: &str) -> bool {
    plugins_raw
        .split_whitespace()
        .any(|tok| tok != "\\" && tok == target)
}

/// Loads `WorkspacesConfig` from `~/.config/wayfire.ini`, filling any absent keys with
/// Kanso OS's current default values.
pub fn load_workspaces_config(paths: &KansoPaths) -> WorkspacesConfig {
    let preferred_output = if paths.is_live_home() {
        query_live_workspace_state().map(|st| st.output_name)
    } else {
        None
    };
    load_workspaces_config_with_preferred_output(paths, preferred_output.as_deref())
}

pub fn load_workspaces_config_with_preferred_output(
    paths: &KansoPaths,
    preferred_output: Option<&str>,
) -> WorkspacesConfig {
    let mut cfg = WorkspacesConfig::default();

    let Ok(wf_text) = fs::read_to_string(paths.wayfire_ini()) else {
        return cfg;
    };

    if let Some(v) = get_key(&wf_text, "core", "vwidth").and_then(|s| s.parse::<i32>().ok()) {
        cfg.vwidth = v.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
    }
    if let Some(v) = get_key(&wf_text, "core", "vheight").and_then(|s| s.parse::<i32>().ok()) {
        cfg.vheight = v.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
    }
    if let Some(plugins) = get_key(&wf_text, "core", "plugins") {
        cfg.vswipe_enabled = plugin_list_contains(&plugins, PLUGIN_VSWIPE);
        cfg.osd_enabled = plugin_list_contains(&plugins, PLUGIN_WORKSPACE_NAMES);
    }

    if let Some(w) =
        get_key(&wf_text, "vswitch", "wraparound").and_then(|s| WorkspaceWraparound::parse(&s))
    {
        cfg.wraparound = w;
    }
    if let Some(ms) =
        get_key(&wf_text, "vswitch", "duration").and_then(|s| parse_animation_duration_ms(&s))
    {
        cfg.switch_duration_ms = ms.clamp(0, 1000);
    }
    if let Some(gap) = get_key(&wf_text, "vswitch", "gap").and_then(|s| s.parse::<i32>().ok()) {
        cfg.switch_gap_px = gap.clamp(0, 100);
    }

    if let Some(ms) =
        get_key(&wf_text, "move", "workspace_switch_after").and_then(|s| s.parse::<i32>().ok())
    {
        if ms < 0 {
            cfg.edge_drag_switch = false;
            cfg.edge_drag_delay_ms = DEFAULT_EDGE_DRAG_DELAY_MS;
        } else {
            cfg.edge_drag_switch = true;
            cfg.edge_drag_delay_ms = ms.clamp(0, 1500);
        }
    }

    if let Some(show) =
        get_key(&wf_text, "scale", "show_workspace_selector").and_then(|s| parse_bool(&s))
    {
        cfg.scale_workspace_selector = show;
    }
    if let Some(pos) = get_key(&wf_text, "scale", "workspace_selector_position")
        .and_then(|s| ScaleWorkspaceSelectorPosition::parse(&s))
    {
        cfg.scale_workspace_selector_position = pos;
    }

    if let Some(ms) =
        get_key(&wf_text, "expo", "duration").and_then(|s| parse_animation_duration_ms(&s))
    {
        cfg.expo_duration_ms = ms.clamp(0, 1000);
    }
    if let Some(offset) = get_key(&wf_text, "expo", "offset").and_then(|s| s.parse::<i32>().ok()) {
        cfg.expo_offset_px = offset.clamp(0, 60);
    }
    if let Some(b) =
        get_key(&wf_text, "expo", "inactive_brightness").and_then(|s| s.parse::<f64>().ok())
    {
        if b.is_finite() {
            cfg.expo_inactive_brightness = (b.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        }
    }
    if let Some(kb) = get_key(&wf_text, "expo", "keyboard_interaction").and_then(|s| parse_bool(&s))
    {
        cfg.expo_keyboard_interaction = kb;
    }

    if let Some(f) = get_key(&wf_text, "vswipe", "fingers").and_then(|s| s.parse::<i32>().ok()) {
        cfg.vswipe_fingers = if f <= 3 { 3 } else { 4 };
    }
    if let Some(b) =
        get_key(&wf_text, "vswipe", "enable_smooth_transition").and_then(|s| parse_bool(&s))
    {
        cfg.vswipe_smooth_transition = b;
    }
    if let Some(b) =
        get_key(&wf_text, "vswipe", "enable_free_movement").and_then(|s| parse_bool(&s))
    {
        cfg.vswipe_free_movement = b;
    }

    if let Some(pos) = get_key(&wf_text, "workspace-names", "position")
        .and_then(|s| WorkspaceOsdPosition::parse(&s))
    {
        cfg.osd_position = pos;
    }
    if let Some(ms) =
        get_key(&wf_text, "workspace-names", "display_duration").and_then(|s| s.parse::<i32>().ok())
    {
        cfg.osd_display_duration_ms = ms.clamp(100, 3000);
    }

    let mut fallback_names: BTreeMap<usize, String> = BTreeMap::new();
    let mut preferred_names: BTreeMap<usize, String> = BTreeMap::new();
    for (k, v) in list_section_entries(&wf_text, "workspace-names") {
        let trimmed = v.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((prefix, idx)) = parse_workspace_name_key(&k) {
            if preferred_output.is_some_and(|pref| pref == prefix) {
                preferred_names.insert(idx, trimmed.to_string());
            } else {
                fallback_names
                    .entry(idx)
                    .or_insert_with(|| trimmed.to_string());
            }
        }
    }
    for (idx, name) in fallback_names {
        cfg.workspace_names.insert(idx, name);
    }
    for (idx, name) in preferred_names {
        cfg.workspace_names.insert(idx, name);
    }

    cfg
}

/// Applies `WorkspacesConfig` atomically to `~/.config/wayfire.ini`, letting Wayfire live-reload
/// grid size, plugin activation, transitions, Expo, vswipe, and workspace names.
pub fn apply_workspaces_config(
    paths: &KansoPaths,
    cfg: &WorkspacesConfig,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    let live_outputs = if paths.is_live_home() {
        query_live_output_names()
    } else {
        Vec::new()
    };
    apply_workspaces_config_with_outputs(paths, cfg, &live_outputs, dry_run)
}

pub fn apply_workspaces_config_with_outputs(
    paths: &KansoPaths,
    cfg: &WorkspacesConfig,
    live_outputs: &[String],
    dry_run: bool,
) -> io::Result<Vec<String>> {
    let wf_path = paths.wayfire_ini();
    let existing_wf = fs::read_to_string(&wf_path).unwrap_or_default();

    let vwidth = cfg.vwidth.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
    let vheight = cfg.vheight.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
    let switch_duration = cfg.switch_duration_ms.clamp(0, 1000);
    let switch_gap = cfg.switch_gap_px.clamp(0, 100);
    let move_switch_after = if cfg.edge_drag_switch {
        cfg.edge_drag_delay_ms.clamp(0, 1500)
    } else {
        -1
    };
    let expo_duration = cfg.expo_duration_ms.clamp(0, 1000);
    let expo_offset = cfg.expo_offset_px.clamp(0, 60);
    let expo_brightness = (cfg.expo_inactive_brightness.clamp(0.0, 1.0) * 100.0).round() / 100.0;
    let vswipe_fingers = if cfg.vswipe_fingers <= 3 { 3 } else { 4 };
    let osd_duration = cfg.osd_display_duration_ms.clamp(100, 3000);

    let mut core_map = BTreeMap::from([
        ("vwidth".to_string(), vwidth.to_string()),
        ("vheight".to_string(), vheight.to_string()),
    ]);

    // Update [core] plugins only when plugin membership actually changes, preserving
    // single-line vs multiline formatting and all other active plugins verbatim.
    if let Some((existing_plugins, was_multiline)) =
        get_key_with_multiline_flag(&existing_wf, "core", "plugins")
    {
        let has_vswipe = plugin_list_contains(&existing_plugins, PLUGIN_VSWIPE);
        let has_osd = plugin_list_contains(&existing_plugins, PLUGIN_WORKSPACE_NAMES);
        if has_vswipe != cfg.vswipe_enabled || has_osd != cfg.osd_enabled {
            let next_plugins = update_wayfire_plugin_list(
                &existing_plugins,
                &[
                    (PLUGIN_VSWIPE, cfg.vswipe_enabled),
                    (PLUGIN_WORKSPACE_NAMES, cfg.osd_enabled),
                ],
                was_multiline,
            );
            core_map.insert("plugins".to_string(), next_plugins);
        }
    } else if cfg.vswipe_enabled || cfg.osd_enabled {
        let next_plugins = update_wayfire_plugin_list(
            "expo move vswitch",
            &[
                (PLUGIN_VSWIPE, cfg.vswipe_enabled),
                (PLUGIN_WORKSPACE_NAMES, cfg.osd_enabled),
            ],
            false,
        );
        core_map.insert("plugins".to_string(), next_plugins);
    }

    let existing_vswitch_dur = get_key(&existing_wf, "vswitch", "duration");
    let vswitch_map = BTreeMap::from([
        (
            "wraparound".to_string(),
            cfg.wraparound.as_wayfire_str().to_string(),
        ),
        (
            "duration".to_string(),
            format_animation_duration(switch_duration, existing_vswitch_dur.as_deref(), None),
        ),
        ("gap".to_string(), switch_gap.to_string()),
    ]);

    let move_map = BTreeMap::from([(
        "workspace_switch_after".to_string(),
        move_switch_after.to_string(),
    )]);

    let scale_map = BTreeMap::from([
        (
            "show_workspace_selector".to_string(),
            cfg.scale_workspace_selector.to_string(),
        ),
        (
            "workspace_selector_position".to_string(),
            cfg.scale_workspace_selector_position
                .as_wayfire_str()
                .to_string(),
        ),
    ]);

    let existing_expo_dur = get_key(&existing_wf, "expo", "duration");
    let expo_map = BTreeMap::from([
        (
            "duration".to_string(),
            format_animation_duration(expo_duration, existing_expo_dur.as_deref(), Some("circle")),
        ),
        ("offset".to_string(), expo_offset.to_string()),
        (
            "inactive_brightness".to_string(),
            format!("{expo_brightness:.2}"),
        ),
        (
            "keyboard_interaction".to_string(),
            cfg.expo_keyboard_interaction.to_string(),
        ),
    ]);

    let vswipe_map = BTreeMap::from([
        ("fingers".to_string(), vswipe_fingers.to_string()),
        (
            "enable_smooth_transition".to_string(),
            cfg.vswipe_smooth_transition.to_string(),
        ),
        (
            "enable_free_movement".to_string(),
            cfg.vswipe_free_movement.to_string(),
        ),
    ]);

    // Collect existing output prefixes from [workspace-names] so custom names stay synced
    // across connected outputs and previously configured outputs.
    let mut target_prefixes: BTreeSet<String> = live_outputs
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    for (k, _) in list_section_entries(&existing_wf, "workspace-names") {
        if let Some((prefix, _)) = parse_workspace_name_key(&k) {
            target_prefixes.insert(prefix.to_string());
        }
    }

    let non_empty_names: Vec<(usize, String)> = cfg
        .workspace_names
        .iter()
        .filter_map(|(&idx, name)| {
            let trimmed = name.trim();
            if idx >= 1 && !trimmed.is_empty() {
                Some((idx, trimmed.to_string()))
            } else {
                None
            }
        })
        .collect();

    if !non_empty_names.is_empty() && target_prefixes.is_empty() {
        target_prefixes.insert("default".to_string());
    }

    let mut ws_names_map = BTreeMap::from([
        (
            "position".to_string(),
            cfg.osd_position.as_wayfire_str().to_string(),
        ),
        ("display_duration".to_string(), osd_duration.to_string()),
    ]);
    for prefix in &target_prefixes {
        for (idx, name) in &non_empty_names {
            ws_names_map.insert(format!("{prefix}_workspace_{idx}"), name.clone());
        }
    }

    // Clear stale <prefix>_workspace_<N> entries before writing active custom names.
    let cleaned_wf = remove_keys_matching(&existing_wf, "workspace-names", |k| {
        parse_workspace_name_key(k).is_some()
    });

    let updates = BTreeMap::from([
        ("core".to_string(), core_map),
        ("vswitch".to_string(), vswitch_map),
        ("move".to_string(), move_map),
        ("scale".to_string(), scale_map),
        ("expo".to_string(), expo_map),
        ("vswipe".to_string(), vswipe_map),
        ("workspace-names".to_string(), ws_names_map),
    ]);

    let updated_wf = update_sections(&cleaned_wf, &updates, true);
    let action = write_or_plan(&wf_path, &updated_wf, dry_run)?;
    Ok(vec![action])
}

/// Formats a single Wayfire activator string (e.g. `<ctrl> <super> KEY_LEFT`) into human-readable
/// keycap labels (`["Ctrl", "Super", "←"]`).
pub fn format_wayfire_binding_keycaps(raw: &str) -> Vec<String> {
    let primary = raw.split('|').next().unwrap_or("").trim();
    if primary.is_empty() || primary.eq_ignore_ascii_case("none") {
        return vec!["Unbound".to_string()];
    }

    let mut caps = Vec::new();
    for tok in primary.split_whitespace() {
        let label = match tok.to_ascii_lowercase().as_str() {
            "<super>" => "Super".to_string(),
            "<ctrl>" | "<control>" => "Ctrl".to_string(),
            "<alt>" => "Alt".to_string(),
            "<shift>" => "Shift".to_string(),
            "key_left" => "←".to_string(),
            "key_right" => "→".to_string(),
            "key_up" => "↑".to_string(),
            "key_down" => "↓".to_string(),
            "key_tab" => "Tab".to_string(),
            "key_space" => "Space".to_string(),
            "key_enter" => "Enter".to_string(),
            "key_esc" => "Esc".to_string(),
            "key_grave" => "`".to_string(),
            "key_minus" => "-".to_string(),
            "key_equal" => "=".to_string(),
            _ => {
                if let Some(rest) = tok.strip_prefix("KEY_") {
                    if rest.len() == 1 {
                        rest.to_ascii_uppercase()
                    } else {
                        rest.replace('_', " ")
                    }
                } else {
                    tok.trim_matches(|c| c == '<' || c == '>').to_string()
                }
            }
        };
        if !label.is_empty() {
            caps.push(label);
        }
    }

    if caps.is_empty() {
        vec!["Unbound".to_string()]
    } else {
        caps
    }
}

fn common_modifier_prefix(bindings: &[Option<String>], fallback: &[&str]) -> Vec<String> {
    let parsed: Vec<Vec<String>> = bindings
        .iter()
        .filter_map(|b| b.as_deref())
        .filter(|s| !s.trim().is_empty() && !s.trim().eq_ignore_ascii_case("none"))
        .map(format_wayfire_binding_keycaps)
        .filter(|caps| caps.len() >= 2)
        .collect();
    if let Some(first) = parsed.first() {
        return first[..first.len() - 1].to_vec();
    }
    fallback.iter().map(|s| (*s).to_string()).collect()
}

/// Reads active workspace shortcuts directly from `~/.config/wayfire.ini` (falling back to
/// Kanso OS defaults) and adapts directional/numeric labels to the current workspace layout.
pub fn load_workspace_shortcuts(
    paths: &KansoPaths,
    cfg: &WorkspacesConfig,
) -> Vec<WorkspaceShortcutSummary> {
    let wf_text = fs::read_to_string(paths.wayfire_ini()).unwrap_or_default();

    let b_left = get_key(&wf_text, "vswitch", "binding_left");
    let b_right = get_key(&wf_text, "vswitch", "binding_right");
    let b_up = get_key(&wf_text, "vswitch", "binding_up");
    let b_down = get_key(&wf_text, "vswitch", "binding_down");

    let w_left = get_key(&wf_text, "vswitch", "with_win_left");
    let w_right = get_key(&wf_text, "vswitch", "with_win_right");
    let w_up = get_key(&wf_text, "vswitch", "with_win_up");
    let w_down = get_key(&wf_text, "vswitch", "with_win_down");

    let b_1 = get_key(&wf_text, "vswitch", "binding_1");
    let expo_toggle =
        get_key(&wf_text, "expo", "toggle").unwrap_or_else(|| "<super> KEY_ESC".to_string());

    let mode = cfg.layout_mode();
    let dir_cap = match mode {
        WorkspaceLayoutMode::HorizontalStrip => "← / →",
        WorkspaceLayoutMode::VerticalStrip => "↑ / ↓",
        WorkspaceLayoutMode::Grid => "Arrows",
    };

    let mut switch_caps =
        common_modifier_prefix(&[b_left, b_right, b_up, b_down], &["Ctrl", "Super"]);
    switch_caps.push(dir_cap.to_string());

    let mut move_win_caps = common_modifier_prefix(
        &[w_left, w_right, w_up, w_down],
        &["Ctrl", "Super", "Shift"],
    );
    let has_vert_move = get_key(&wf_text, "vswitch", "with_win_up")
        .is_some_and(|s| !s.trim().is_empty())
        && get_key(&wf_text, "vswitch", "with_win_down").is_some_and(|s| !s.trim().is_empty());
    move_win_caps.push(if mode == WorkspaceLayoutMode::Grid && has_vert_move {
        "Arrows".to_string()
    } else {
        "← / →".to_string()
    });

    let total = cfg.total_workspaces();
    let jump_range = match total {
        1 => "1".to_string(),
        2..=9 => format!("1–{total}"),
        _ => "1–0".to_string(),
    };
    let mut jump_caps = common_modifier_prefix(&[b_1], &["Super"]);
    jump_caps.push(jump_range);

    let expo_caps = format_wayfire_binding_keycaps(&expo_toggle);

    vec![
        WorkspaceShortcutSummary {
            action: "Switch Workspace".to_string(),
            description: "Move to an adjacent workspace.".to_string(),
            keycaps: switch_caps,
        },
        WorkspaceShortcutSummary {
            action: "Move Window to Workspace".to_string(),
            description: "Carry the focused window to a neighboring workspace.".to_string(),
            keycaps: move_win_caps,
        },
        WorkspaceShortcutSummary {
            action: "Jump to Workspace".to_string(),
            description: "Switch directly by workspace number.".to_string(),
            keycaps: jump_caps,
        },
        WorkspaceShortcutSummary {
            action: "Workspace Overview (Expo)".to_string(),
            description: "Zoom out to view and organize all workspaces.".to_string(),
            keycaps: expo_caps,
        },
    ]
}

fn discover_wayfire_socket() -> Option<PathBuf> {
    if let Some(sock) = env::var_os("WAYFIRE_SOCKET") {
        let p = PathBuf::from(sock);
        if p.exists() {
            return Some(p);
        }
    }
    let runtime_dir = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    let wl_display = env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-1".to_string());
    let candidate = runtime_dir.join(format!("wayfire-{wl_display}-.socket"));
    if candidate.exists() {
        return Some(candidate);
    }
    if let Ok(entries) = fs::read_dir(&runtime_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.starts_with("wayfire-") && s.ends_with(".socket") {
                return Some(entry.path());
            }
        }
    }
    None
}

fn wayfire_ipc_call(sock_path: &Path, method: &str, data: Option<Value>) -> io::Result<Value> {
    let mut stream = UnixStream::connect(sock_path)?;
    stream.set_read_timeout(Some(Duration::from_millis(250)))?;
    stream.set_write_timeout(Some(Duration::from_millis(250)))?;

    let payload = match data {
        Some(d) => json!({ "method": method, "data": d }),
        None => json!({ "method": method }),
    };
    let bytes =
        serde_json::to_vec(&payload).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let len_hdr = (bytes.len() as u32).to_le_bytes();
    stream.write_all(&len_hdr)?;
    stream.write_all(&bytes)?;

    let mut resp_hdr = [0u8; 4];
    stream.read_exact(&mut resp_hdr)?;
    let resp_len = u32::from_le_bytes(resp_hdr) as usize;
    if resp_len == 0 || resp_len > 2 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Wayfire IPC response size",
        ));
    }
    let mut buf = vec![0u8; resp_len];
    stream.read_exact(&mut buf)?;
    serde_json::from_slice(&buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Queries connected Wayfire output names (e.g. `["HDMI-A-2", "DP-1"]`).
pub fn query_live_output_names() -> Vec<String> {
    let Some(sock) = discover_wayfire_socket() else {
        return Vec::new();
    };
    let Ok(val) = wayfire_ipc_call(&sock, "window-rules/list-outputs", None) else {
        return Vec::new();
    };
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|o| o.get("name").and_then(|n| n.as_str()))
        .map(|s| s.to_string())
        .collect()
}

/// Queries the focused output's active workspace coordinates, grid dimensions, and per-workspace
/// mapped window counts from Wayfire IPC.
pub fn query_live_workspace_state() -> Option<LiveWorkspaceState> {
    let sock = discover_wayfire_socket()?;
    let focused = wayfire_ipc_call(&sock, "window-rules/get-focused-output", None).ok()?;
    let info = focused.get("info")?;
    let output_id = info.get("id")?.as_i64()?;
    let output_name = info
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Display")
        .to_string();
    let geo = info.get("geometry")?;
    let output_width = geo
        .get("width")
        .and_then(|v| v.as_f64())
        .unwrap_or(1920.0)
        .max(1.0);
    let output_height = geo
        .get("height")
        .and_then(|v| v.as_f64())
        .unwrap_or(1080.0)
        .max(1.0);
    let ws = info.get("workspace")?;
    let active_x = ws.get("x")?.as_i64()? as i32;
    let active_y = ws.get("y")?.as_i64()? as i32;
    let grid_width = ws
        .get("grid_width")?
        .as_i64()?
        .clamp(1, MAX_GRID_AXIS as i64) as i32;
    let grid_height = ws
        .get("grid_height")?
        .as_i64()?
        .clamp(1, MAX_GRID_AXIS as i64) as i32;

    let mut window_counts: BTreeMap<(i32, i32), usize> = BTreeMap::new();
    if let Ok(views_val) = wayfire_ipc_call(&sock, "window-rules/list-views", None) {
        if let Some(views) = views_val.as_array() {
            for view in views {
                let is_mapped = view
                    .get("mapped")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let is_minimized = view
                    .get("minimized")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let is_sticky = view
                    .get("sticky")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let is_toplevel = view
                    .get("type")
                    .and_then(|v| v.as_str())
                    .is_some_and(|t| t == "toplevel");
                let view_out = view.get("output-id").and_then(|v| v.as_i64());
                if !is_mapped
                    || is_minimized
                    || is_sticky
                    || !is_toplevel
                    || view_out != Some(output_id)
                {
                    continue;
                }
                let Some(vgeo) = view.get("geometry") else {
                    continue;
                };
                let vx = vgeo.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let vy = vgeo.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let vw = vgeo.get("width").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let vh = vgeo.get("height").and_then(|v| v.as_f64()).unwrap_or(0.0);
                if vw <= 1.0 || vh <= 1.0 {
                    continue;
                }
                let cx = vx + vw * 0.5;
                let cy = vy + vh * 0.5;
                let wx = (active_x + (cx / output_width).floor() as i32).clamp(0, grid_width - 1);
                let wy = (active_y + (cy / output_height).floor() as i32).clamp(0, grid_height - 1);
                *window_counts.entry((wx, wy)).or_insert(0) += 1;
            }
        }
    }

    Some(LiveWorkspaceState {
        output_id,
        output_name,
        output_width,
        output_height,
        active_x,
        active_y,
        grid_width,
        grid_height,
        window_counts,
    })
}

/// Switches the active workspace on `output_id` via Wayfire `vswitch/set-workspace`.
pub fn switch_live_workspace(output_id: i64, x: i32, y: i32) -> io::Result<()> {
    let sock = discover_wayfire_socket()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Wayfire IPC socket unavailable"))?;
    let resp = wayfire_ipc_call(
        &sock,
        "vswitch/set-workspace",
        Some(json!({
            "x": x,
            "y": y,
            "output-id": output_id,
        })),
    )?;
    if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
        return Err(io::Error::other(err.to_string()));
    }
    Ok(())
}

/// Toggles Wayfire Expo workspace overview via IPC.
pub fn toggle_live_expo() -> io::Result<()> {
    let sock = discover_wayfire_socket()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Wayfire IPC socket unavailable"))?;
    let resp = wayfire_ipc_call(&sock, "expo/toggle", None)?;
    if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
        return Err(io::Error::other(err.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn defaults_match_current_kanso_wayfire_configuration() {
        let cfg = WorkspacesConfig::default();
        assert_eq!(cfg.vwidth, 2);
        assert_eq!(cfg.vheight, 2);
        assert_eq!(cfg.layout_mode(), WorkspaceLayoutMode::Grid);
        assert_eq!(cfg.total_workspaces(), 4);
        assert_eq!(cfg.wraparound, WorkspaceWraparound::Disabled);
        assert_eq!(cfg.switch_duration_ms, 250);
        assert_eq!(cfg.switch_gap_px, 20);
        assert!(cfg.edge_drag_switch);
        assert_eq!(cfg.edge_drag_delay_ms, 400);
        assert!(cfg.scale_workspace_selector);
        assert_eq!(
            cfg.scale_workspace_selector_position,
            ScaleWorkspaceSelectorPosition::BottomRight
        );
        assert_eq!(cfg.expo_duration_ms, 250);
        assert_eq!(cfg.expo_offset_px, 10);
        assert!((cfg.expo_inactive_brightness - 0.70).abs() < 1e-9);
        assert!(cfg.expo_keyboard_interaction);
        assert!(!cfg.vswipe_enabled);
        assert_eq!(cfg.vswipe_fingers, 4);
        assert!(!cfg.vswipe_smooth_transition);
        assert!(!cfg.vswipe_free_movement);
        assert!(!cfg.osd_enabled);
        assert_eq!(cfg.osd_position, WorkspaceOsdPosition::Center);
        assert_eq!(cfg.osd_display_duration_ms, 500);
        assert!(cfg.workspace_names.is_empty());
    }

    #[test]
    fn layout_mode_detection_and_conversions_preserve_counts() {
        assert_eq!(
            WorkspaceLayoutMode::from_dimensions(4, 1),
            WorkspaceLayoutMode::HorizontalStrip
        );
        assert_eq!(
            WorkspaceLayoutMode::from_dimensions(1, 1),
            WorkspaceLayoutMode::HorizontalStrip
        );
        assert_eq!(
            WorkspaceLayoutMode::from_dimensions(1, 3),
            WorkspaceLayoutMode::VerticalStrip
        );
        assert_eq!(
            WorkspaceLayoutMode::from_dimensions(2, 2),
            WorkspaceLayoutMode::Grid
        );

        assert_eq!(
            convert_dimensions_for_mode(2, 2, WorkspaceLayoutMode::HorizontalStrip),
            (4, 1)
        );
        assert_eq!(
            convert_dimensions_for_mode(2, 2, WorkspaceLayoutMode::VerticalStrip),
            (1, 4)
        );
        assert_eq!(
            convert_dimensions_for_mode(1, 1, WorkspaceLayoutMode::VerticalStrip),
            (1, 2)
        );
        assert_eq!(
            convert_dimensions_for_mode(4, 1, WorkspaceLayoutMode::Grid),
            (2, 2)
        );
        assert_eq!(
            convert_dimensions_for_mode(6, 1, WorkspaceLayoutMode::Grid),
            (3, 2)
        );
        assert_eq!(
            convert_dimensions_for_mode(9, 1, WorkspaceLayoutMode::Grid),
            (3, 3)
        );
    }

    #[test]
    fn animation_duration_parser_and_formatter_preserve_easing() {
        assert_eq!(parse_animation_duration_ms("250ms circle"), Some(250));
        assert_eq!(parse_animation_duration_ms("250ms"), Some(250));
        assert_eq!(parse_animation_duration_ms("300"), Some(300));
        assert_eq!(parse_animation_duration_ms("0ms linear"), Some(0));

        assert_eq!(
            format_animation_duration(180, Some("250ms circle"), None),
            "180ms circle"
        );
        assert_eq!(
            format_animation_duration(180, Some("250ms"), Some("circle")),
            "180ms"
        );
        assert_eq!(
            format_animation_duration(180, None, Some("circle")),
            "180ms circle"
        );
        assert_eq!(format_animation_duration(180, None, None), "180ms");
    }

    #[test]
    fn plugin_list_updater_handles_single_and_multiline_without_duplicates() {
        let single = "alpha blur expo move vswitch";
        let added = update_wayfire_plugin_list(
            single,
            &[("vswipe", true), ("workspace-names", true)],
            false,
        );
        assert_eq!(added, "alpha blur expo move vswitch vswipe workspace-names");

        let removed = update_wayfire_plugin_list(&added, &[("vswipe", false)], false);
        assert_eq!(removed, "alpha blur expo move vswitch workspace-names");

        let multi = update_wayfire_plugin_list("alpha blur", &[("vswipe", true)], true);
        assert_eq!(multi, "\\\n  alpha \\\n  blur \\\n  vswipe");
    }

    #[test]
    fn round_trips_multiline_skel_wayfire_ini_and_custom_names() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), "/");
        fs::create_dir_all(paths.config_dir()).unwrap();

        let skel_wf = "\
[core]
plugins = \\
  alpha \\
  blur \\
  expo \\
  move \\
  vswitch
vwidth = 2
vheight = 2

[move]
workspace_switch_after = 400

[expo]
toggle = <super> KEY_ESC
duration = 250ms circle

[scale]
toggle = <super> KEY_TAB
layout_mode = mosaic
show_workspace_selector = true
workspace_selector_position = bottom_right

[vswitch]
binding_left = <ctrl> <super> KEY_LEFT
binding_right = <ctrl> <super> KEY_RIGHT
binding_1 = <super> KEY_1
with_win_left = <ctrl> <super> <shift> KEY_LEFT
duration = 250ms
";
        fs::write(paths.wayfire_ini(), skel_wf).unwrap();

        let loaded = load_workspaces_config_with_preferred_output(&paths, Some("HDMI-A-2"));
        assert_eq!(loaded, WorkspacesConfig::default());

        let mut updated = loaded.clone();
        updated.vwidth = 3;
        updated.vheight = 2;
        updated.wraparound = WorkspaceWraparound::Continuous;
        updated.switch_duration_ms = 180;
        updated.switch_gap_px = 32;
        updated.edge_drag_switch = false;
        updated.scale_workspace_selector = false;
        updated.scale_workspace_selector_position = ScaleWorkspaceSelectorPosition::TopLeft;
        updated.expo_duration_ms = 200;
        updated.expo_offset_px = 16;
        updated.expo_inactive_brightness = 0.60;
        updated.expo_keyboard_interaction = false;
        updated.vswipe_enabled = true;
        updated.vswipe_fingers = 3;
        updated.vswipe_smooth_transition = true;
        updated.vswipe_free_movement = true;
        updated.osd_enabled = true;
        updated.osd_position = WorkspaceOsdPosition::TopCenter;
        updated.osd_display_duration_ms = 800;
        updated.workspace_names.insert(1, "Main".to_string());
        updated.workspace_names.insert(2, "Code".to_string());

        let outputs = vec!["HDMI-A-2".to_string()];
        apply_workspaces_config_with_outputs(&paths, &updated, &outputs, false).unwrap();

        let raw = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert!(raw.contains("vwidth = 3"));
        assert!(raw.contains("vheight = 2"));
        assert!(raw.contains("workspace_switch_after = -1"));
        assert!(raw.contains("toggle = <super> KEY_TAB"));
        assert!(raw.contains("layout_mode = mosaic"));
        assert!(raw.contains("show_workspace_selector = false"));
        assert!(raw.contains("workspace_selector_position = top_left"));
        assert!(raw.contains("duration = 200ms circle"));
        assert!(raw.contains("duration = 180ms"));
        assert!(raw.contains("HDMI-A-2_workspace_1 = Main"));
        assert!(raw.contains("HDMI-A-2_workspace_2 = Code"));
        // Multiline plugin style must be preserved with no orphaned lines
        assert_eq!(raw.matches("alpha").count(), 1);
        assert!(raw.contains("vswipe"));
        assert!(raw.contains("workspace-names"));

        let reloaded = load_workspaces_config_with_preferred_output(&paths, Some("HDMI-A-2"));
        assert_eq!(reloaded.vwidth, 3);
        assert_eq!(reloaded.vheight, 2);
        assert_eq!(reloaded.wraparound, WorkspaceWraparound::Continuous);
        assert_eq!(reloaded.switch_duration_ms, 180);
        assert_eq!(reloaded.switch_gap_px, 32);
        assert!(!reloaded.edge_drag_switch);
        assert_eq!(reloaded.edge_drag_delay_ms, DEFAULT_EDGE_DRAG_DELAY_MS);
        assert!(!reloaded.scale_workspace_selector);
        assert_eq!(
            reloaded.scale_workspace_selector_position,
            ScaleWorkspaceSelectorPosition::TopLeft
        );
        assert_eq!(reloaded.expo_duration_ms, 200);
        assert_eq!(reloaded.expo_offset_px, 16);
        assert!((reloaded.expo_inactive_brightness - 0.60).abs() < 1e-9);
        assert!(!reloaded.expo_keyboard_interaction);
        assert!(reloaded.vswipe_enabled);
        assert_eq!(reloaded.vswipe_fingers, 3);
        assert!(reloaded.vswipe_smooth_transition);
        assert!(reloaded.vswipe_free_movement);
        assert!(reloaded.osd_enabled);
        assert_eq!(reloaded.osd_position, WorkspaceOsdPosition::TopCenter);
        assert_eq!(reloaded.osd_display_duration_ms, 800);
        assert_eq!(
            reloaded.workspace_names.get(&1).map(String::as_str),
            Some("Main")
        );
        assert_eq!(
            reloaded.workspace_names.get(&2).map(String::as_str),
            Some("Code")
        );

        let shortcuts = load_workspace_shortcuts(&paths, &reloaded);
        assert_eq!(shortcuts.len(), 4);
        assert_eq!(shortcuts[0].keycaps, vec!["Ctrl", "Super", "Arrows"]);
        assert_eq!(shortcuts[2].keycaps, vec!["Super", "1–6"]);
        assert_eq!(shortcuts[3].keycaps, vec!["Super", "Esc"]);
    }

    #[test]
    fn dry_run_does_not_modify_wayfire_ini() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), "/");
        fs::create_dir_all(paths.config_dir()).unwrap();
        let orig = "[core]\nvwidth = 2\nvheight = 2\n";
        fs::write(paths.wayfire_ini(), orig).unwrap();

        let cfg = WorkspacesConfig {
            vwidth: 4,
            vheight: 1,
            ..WorkspacesConfig::default()
        };
        let actions = apply_workspaces_config(&paths, &cfg, true).unwrap();
        assert_eq!(actions.len(), 1);
        assert!(actions[0].contains("[DRY-RUN]"));
        assert_eq!(fs::read_to_string(paths.wayfire_ini()).unwrap(), orig);
    }

    #[test]
    fn scale_selector_position_parses_all_eight_anchors_and_aliases() {
        assert_eq!(ScaleWorkspaceSelectorPosition::ALL.len(), 8);
        for pos in ScaleWorkspaceSelectorPosition::ALL {
            assert_eq!(
                ScaleWorkspaceSelectorPosition::parse(pos.as_wayfire_str()),
                Some(pos)
            );
            assert_eq!(
                ScaleWorkspaceSelectorPosition::parse(pos.label()),
                Some(pos)
            );
        }
        assert_eq!(
            ScaleWorkspaceSelectorPosition::parse("top-center"),
            Some(ScaleWorkspaceSelectorPosition::Top)
        );
        assert_eq!(
            ScaleWorkspaceSelectorPosition::parse("bottom_center"),
            Some(ScaleWorkspaceSelectorPosition::Bottom)
        );
        assert_eq!(
            ScaleWorkspaceSelectorPosition::parse("center-left"),
            Some(ScaleWorkspaceSelectorPosition::Left)
        );
        assert_eq!(
            ScaleWorkspaceSelectorPosition::parse("center_right"),
            Some(ScaleWorkspaceSelectorPosition::Right)
        );
        assert_eq!(ScaleWorkspaceSelectorPosition::parse("center"), None);
    }
}
