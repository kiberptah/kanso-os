use crate::paths::KansoCalendarPaths;
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaskbarEdge {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl TaskbarEdge {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().trim_matches('"').to_ascii_lowercase().as_str() {
            "bottom" => Some(Self::Bottom),
            "top" => Some(Self::Top),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Top => "top",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceLayer {
    #[default]
    Top,
    Overlay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BevelSide {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

impl BevelSide {
    pub fn inset_offset_px(self) -> (i32, i32) {
        match self {
            Self::Top => (0, 2),
            Self::Bottom => (0, -2),
            Self::Left => (2, 0),
            Self::Right => (-2, 0),
        }
    }
}

/// Adaptive placement for the Plans/Timer/Zones toggle rail so it sits along
/// a screen edge perpendicular to the taskbar rather than beside a vertical bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RailPlacement {
    Right,
    Left,
    Bottom,
    Top,
}

impl RailPlacement {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Right => "right",
            Self::Left => "left",
            Self::Bottom => "bottom",
            Self::Top => "top",
        }
    }

    pub fn is_horizontal(self) -> bool {
        matches!(self, Self::Bottom | Self::Top)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskbarHints {
    pub edge: TaskbarEdge,
    pub layer: SurfaceLayer,
    pub margin_px: i32,
    pub size_pct: i32,
    pub thickness_px: i32,
    pub week_starts_on_sunday: bool,
    pub clock_24h: bool,
    pub clock_show_seconds: bool,
    pub shell_radius_px: i32,
}

impl Default for TaskbarHints {
    fn default() -> Self {
        Self {
            edge: TaskbarEdge::Bottom,
            layer: SurfaceLayer::Top,
            margin_px: 0,
            size_pct: 100,
            thickness_px: 53,
            week_starts_on_sunday: false,
            clock_24h: true,
            clock_show_seconds: false,
            shell_radius_px: 10,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetAnchorHint {
    pub edge: TaskbarEdge,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub margin_px: i32,
    pub bar_width: i32,
    pub bar_height: i32,
    pub widget_x: i32,
    pub widget_y: i32,
    pub widget_width: i32,
    pub widget_height: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtrudedSurfaceState {
    pub visible: bool,
    pub extruded: bool,
    pub output: Option<String>,
    pub edge: TaskbarEdge,
    pub start: i32,
    pub end: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnchorGeometry {
    pub edge: TaskbarEdge,
    pub layer: SurfaceLayer,
    pub anchor_left: bool,
    pub anchor_right: bool,
    pub anchor_top: bool,
    pub anchor_bottom: bool,
    pub margin_left: i32,
    pub margin_right: i32,
    pub margin_top: i32,
    pub margin_bottom: i32,
    /// CSS border-radius order: [top-left, top-right, bottom-right, bottom-left].
    pub corner_radii: [i32; 4],
    /// CSS border-width order: [top, right, bottom, left].
    pub border_widths: [i32; 4],
    /// Edge receiving the Kanso 2px inset light bevel (opposite the taskbar edge).
    pub bevel_side: BevelSide,
}

impl AnchorGeometry {
    pub fn is_extruded(&self) -> bool {
        self.border_widths.contains(&0)
    }

    /// Adaptive placement for the Plans/Timer/Zones toggle rail:
    /// - On horizontal taskbars (Bottom/Top), sits vertically along the Right (or Left) screen edge.
    /// - On vertical taskbars (Right/Left), sits horizontally along the Bottom (or Top) screen edge
    ///   so buttons stay cleanly readable away from the vertical taskbar column.
    pub fn rail_placement(&self) -> RailPlacement {
        match self.edge {
            TaskbarEdge::Bottom | TaskbarEdge::Top => {
                if self.anchor_left && !self.anchor_right {
                    RailPlacement::Left
                } else {
                    RailPlacement::Right
                }
            }
            TaskbarEdge::Right | TaskbarEdge::Left => {
                if self.anchor_top && !self.anchor_bottom {
                    RailPlacement::Top
                } else {
                    RailPlacement::Bottom
                }
            }
        }
    }

    /// True when expanding the slide-over panel grows rightward (left-anchored popup).
    pub fn expands_right(&self) -> bool {
        self.anchor_left && !self.anchor_right
    }

    /// True when the icon rail sits on the left side (left-anchored horizontal bar).
    pub fn rail_on_left(&self) -> bool {
        self.anchor_left && !self.anchor_right
    }

    pub fn bar_gap_span(
        &self,
        popup_width_px: i32,
        popup_height_px: i32,
        widget: Option<&WidgetAnchorHint>,
        fallback_axis_len: i32,
    ) -> Option<(i32, i32)> {
        if !self.is_extruded() || popup_width_px <= 0 || popup_height_px <= 0 {
            return None;
        }
        let (axis_len, pop_span, from_far_edge, near_margin, far_margin) = match self.edge {
            TaskbarEdge::Bottom | TaskbarEdge::Top => (
                widget
                    .map(|w| w.bar_width)
                    .filter(|&v| v > 0)
                    .unwrap_or(fallback_axis_len),
                popup_width_px,
                self.anchor_right && !self.anchor_left,
                self.margin_left,
                self.margin_right,
            ),
            TaskbarEdge::Left | TaskbarEdge::Right => (
                widget
                    .map(|w| w.bar_height)
                    .filter(|&v| v > 0)
                    .unwrap_or(fallback_axis_len),
                popup_height_px,
                self.anchor_bottom && !self.anchor_top,
                self.margin_top,
                self.margin_bottom,
            ),
        };
        if axis_len <= 0 {
            return None;
        }
        let raw_start = if from_far_edge {
            axis_len - far_margin - pop_span
        } else {
            near_margin
        };
        let start = raw_start.clamp(0, axis_len);
        let end = (raw_start + pop_span).clamp(0, axis_len);
        (end - start > 2).then_some((start, end))
    }

    pub fn backdrop_cutout_rect(
        &self,
        backdrop_width_px: i32,
        backdrop_height_px: i32,
        window_width_px: i32,
        window_height_px: i32,
    ) -> Option<SurfaceRect> {
        if backdrop_width_px <= 0 || backdrop_height_px <= 0 {
            return None;
        }
        let win_w = window_width_px.max(0);
        let win_h = window_height_px.max(0);
        if win_w == 0 || win_h == 0 {
            return None;
        }

        let raw_x = if self.anchor_right && !self.anchor_left {
            backdrop_width_px - self.margin_right - win_w
        } else {
            self.margin_left
        };
        let raw_y = if self.anchor_bottom && !self.anchor_top {
            backdrop_height_px - self.margin_bottom - win_h
        } else {
            self.margin_top
        };

        let x0 = raw_x.clamp(0, backdrop_width_px);
        let y0 = raw_y.clamp(0, backdrop_height_px);
        let x1 = (raw_x + win_w).clamp(0, backdrop_width_px);
        let y1 = (raw_y + win_h).clamp(0, backdrop_height_px);

        let width = x1 - x0;
        let height = y1 - y0;
        if width <= 0 || height <= 0 {
            return None;
        }
        Some(SurfaceRect {
            x: x0,
            y: y0,
            width,
            height,
        })
    }
}

pub fn parse_sfwbar_hints(content: &str) -> TaskbarHints {
    let mut hints = TaskbarHints::default();
    let mut in_bar = false;
    let mut brace_depth: i32 = 0;

    for raw_line in content.lines() {
        if raw_line.trim_start().starts_with("#CSS") {
            break;
        }
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }

        if let Some(rest) = line.strip_prefix("Set ThicknessHint") {
            if let Some((_, rhs)) = rest.split_once('=') {
                let digits: String = rhs.chars().filter(|c| c.is_ascii_digit()).collect();
                if let Ok(px) = digits.parse::<i32>() {
                    hints.thickness_px = px.clamp(24, 96);
                }
            }
            continue;
        }

        if !in_bar {
            if line.starts_with("bar") && line.contains('{') {
                in_bar = true;
                brace_depth = 1;
            }
            continue;
        }

        let opens = line.chars().filter(|&c| c == '{').count() as i32;
        let closes = line.chars().filter(|&c| c == '}').count() as i32;

        if let Some((lhs, rhs)) = line.split_once('=') {
            let key = lhs.trim();
            let val = rhs.trim().trim_matches('"');
            if brace_depth == 1 {
                match key {
                    "edge" => {
                        if let Some(edge) = TaskbarEdge::parse(val) {
                            hints.edge = edge;
                        }
                    }
                    "layer" => {
                        hints.layer = if val.eq_ignore_ascii_case("overlay") {
                            SurfaceLayer::Overlay
                        } else {
                            SurfaceLayer::Top
                        };
                    }
                    "margin" => {
                        let digits: String = val.chars().filter(|c| c.is_ascii_digit()).collect();
                        if let Ok(px) = digits.parse::<i32>() {
                            hints.margin_px = px.clamp(0, 64);
                        }
                    }
                    "size" if val.ends_with('%') => {
                        let digits: String = val.chars().filter(|c| c.is_ascii_digit()).collect();
                        if let Ok(pct) = digits.parse::<i32>() {
                            hints.size_pct = pct.clamp(10, 100);
                        }
                    }
                    _ => {}
                }
            } else if key == "week_starts_on_sunday" {
                hints.week_starts_on_sunday = val.eq_ignore_ascii_case("true") || val == "1";
            } else if key == "time_format" {
                hints.clock_24h = !(val.contains("%I")
                    || val.contains("%l")
                    || val.contains("%r")
                    || val.contains("%p"));
                hints.clock_show_seconds =
                    val.contains("%S") || val.contains("%T") || val.contains("%r");
            }
        }

        brace_depth += opens - closes;
        if brace_depth <= 0 {
            break;
        }
    }

    hints
}

fn read_shell_radius_px(paths: &KansoCalendarPaths) -> i32 {
    if let Ok(raw) = fs::read_to_string(paths.appearance_ini_path()) {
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
                        "shell_radius" => {
                            if let Ok(parsed) = v.trim().parse::<i32>() {
                                shell_r = Some(parsed.clamp(0, 10));
                            }
                        }
                        "corner_radius" => {
                            if let Ok(parsed) = v.trim().parse::<i32>() {
                                corner_r = Some(parsed.clamp(0, 20));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Some(s) = shell_r {
            return s;
        }
        if let Some(r) = corner_r {
            return (r + 1) / 2;
        }
    }
    if let Ok(raw) = fs::read_to_string(paths.wayfire_ini_path()) {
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
                            return (parsed.clamp(0, 20) + 1) / 2;
                        }
                    }
                }
            }
        }
    }
    10
}

pub fn load_taskbar_hints(paths: &KansoCalendarPaths) -> TaskbarHints {
    let mut hints = match fs::read_to_string(paths.sfwbar_config()) {
        Ok(content) => parse_sfwbar_hints(&content),
        Err(_) => TaskbarHints::default(),
    };
    hints.shell_radius_px = read_shell_radius_px(paths);
    hints
}

pub fn load_widget_anchor_hint(paths: &KansoCalendarPaths) -> Option<WidgetAnchorHint> {
    let raw = fs::read_to_string(paths.anchor_hint_path()).ok()?;
    let hint: WidgetAnchorHint = serde_json::from_str(&raw).ok()?;
    if hint.bar_width <= 0 || hint.bar_height <= 0 {
        return None;
    }
    Some(hint)
}

pub fn resolve_aligned_anchor_geometry(
    hints: &TaskbarHints,
    widget: Option<&WidgetAnchorHint>,
    popup_width_px: i32,
    popup_height_px: i32,
) -> AnchorGeometry {
    resolve_aligned_anchor_geometry_with_snap_ref(
        hints,
        widget,
        popup_width_px,
        popup_height_px,
        popup_width_px,
        popup_height_px,
    )
}

/// Resolves anchor geometry using a stable reference size (`snap_ref_width_px`,
/// `snap_ref_height_px`, typically the resting collapsed popup footprint) for the
/// flush-to-screen-edge decision so expanding or collapsing a side panel never
/// flips `.flush-*` and jumps the window horizontally mid-animation.
pub fn resolve_aligned_anchor_geometry_with_snap_ref(
    hints: &TaskbarHints,
    widget: Option<&WidgetAnchorHint>,
    popup_width_px: i32,
    popup_height_px: i32,
    snap_ref_width_px: i32,
    snap_ref_height_px: i32,
) -> AnchorGeometry {
    let Some(w) = widget else {
        return resolve_anchor_geometry(hints);
    };
    // Discard stale runtime anchor hints if the taskbar moved to another screen edge
    // before the clock was clicked again.
    if w.edge != hints.edge {
        return resolve_anchor_geometry(hints);
    }
    let effective_hints = TaskbarHints {
        edge: w.edge,
        margin_px: w.margin_px.max(hints.margin_px),
        ..hints.clone()
    };
    let mut geo = resolve_anchor_geometry(&effective_hints);
    let pop_w = popup_width_px.max(1);
    let pop_h = popup_height_px.max(1);
    let ref_w = snap_ref_width_px.max(1);
    let ref_h = snap_ref_height_px.max(1);

    let extruded = geo.is_extruded();

    match w.edge {
        TaskbarEdge::Bottom | TaskbarEdge::Top => {
            let center_x = w.widget_x + w.widget_width / 2;
            let max_span = (w.bar_width - pop_w).max(0);
            if center_x >= w.bar_width / 2 {
                geo.anchor_left = false;
                geo.anchor_right = true;
                geo.margin_left = 0;
                // Offset flush to the right screen edge (and square the right corner)
                // whenever the resting extruded surface would still cover the taskbar widget.
                if extruded && w.bar_width - ref_w <= w.widget_x {
                    geo.margin_right = 0;
                    geo.border_widths[1] = 0;
                    geo.corner_radii[1] = 0;
                    geo.corner_radii[2] = 0;
                } else {
                    let desired_right = w.bar_width - (w.widget_x + w.widget_width);
                    geo.margin_right = desired_right.clamp(0, max_span);
                }
            } else {
                geo.anchor_left = true;
                geo.anchor_right = false;
                geo.margin_right = 0;
                // Offset flush to the left screen edge (and square the left corner)
                // whenever the resting extruded surface would still cover the taskbar widget.
                if extruded && w.widget_x + w.widget_width <= ref_w {
                    geo.margin_left = 0;
                    geo.border_widths[3] = 0;
                    geo.corner_radii[0] = 0;
                    geo.corner_radii[3] = 0;
                } else {
                    geo.margin_left = w.widget_x.clamp(0, max_span);
                }
            }
        }
        TaskbarEdge::Right | TaskbarEdge::Left => {
            let center_y = w.widget_y + w.widget_height / 2;
            let max_span = (w.bar_height - pop_h).max(0);
            if center_y >= w.bar_height / 2 {
                geo.anchor_top = false;
                geo.anchor_bottom = true;
                geo.margin_top = 0;
                // Offset flush to the bottom screen edge (and square the bottom corner)
                // whenever the resting extruded surface would still sit beside the taskbar widget.
                if extruded && w.bar_height - ref_h <= w.widget_y {
                    geo.margin_bottom = 0;
                    geo.border_widths[2] = 0;
                    geo.corner_radii[2] = 0;
                    geo.corner_radii[3] = 0;
                } else {
                    let desired_bottom = w.bar_height - (w.widget_y + w.widget_height);
                    geo.margin_bottom = desired_bottom.clamp(0, max_span);
                }
            } else {
                geo.anchor_top = true;
                geo.anchor_bottom = false;
                geo.margin_bottom = 0;
                // Offset flush to the top screen edge (and square the top corner)
                // whenever the resting extruded surface would still sit beside the taskbar widget.
                if extruded && w.widget_y + w.widget_height <= ref_h {
                    geo.margin_top = 0;
                    geo.border_widths[0] = 0;
                    geo.corner_radii[0] = 0;
                    geo.corner_radii[1] = 0;
                } else {
                    geo.margin_top = w.widget_y.clamp(0, max_span);
                }
            }
        }
    }

    geo
}

pub fn resolve_anchor_geometry(hints: &TaskbarHints) -> AnchorGeometry {
    let floating = hints.margin_px > 0 || hints.size_pct < 100;
    let bar_gap = if floating { 6 } else { 0 };
    let tray_inset = 8;
    let r = hints.shell_radius_px.clamp(0, 10);

    let (
        anchor_left,
        anchor_right,
        anchor_top,
        anchor_bottom,
        margin_left,
        margin_right,
        margin_top,
        margin_bottom,
        corner_radii,
        border_widths,
        bevel_side,
    ) = match hints.edge {
        TaskbarEdge::Bottom => (
            false,
            true,
            false,
            true,
            0,
            tray_inset,
            0,
            bar_gap,
            if floating { [r, r, r, r] } else { [r, r, 0, 0] },
            if floating { [1, 1, 1, 1] } else { [1, 1, 0, 1] },
            BevelSide::Top,
        ),
        TaskbarEdge::Top => (
            false,
            true,
            true,
            false,
            0,
            tray_inset,
            bar_gap,
            0,
            if floating { [r, r, r, r] } else { [0, 0, r, r] },
            if floating { [1, 1, 1, 1] } else { [0, 1, 1, 1] },
            BevelSide::Bottom,
        ),
        TaskbarEdge::Right => (
            false,
            true,
            false,
            true,
            0,
            bar_gap,
            0,
            tray_inset,
            if floating { [r, r, r, r] } else { [r, 0, 0, r] },
            if floating { [1, 1, 1, 1] } else { [1, 0, 1, 1] },
            BevelSide::Left,
        ),
        TaskbarEdge::Left => (
            true,
            false,
            false,
            true,
            bar_gap,
            0,
            0,
            tray_inset,
            if floating { [r, r, r, r] } else { [0, r, r, 0] },
            if floating { [1, 1, 1, 1] } else { [1, 1, 1, 0] },
            BevelSide::Right,
        ),
    };

    AnchorGeometry {
        edge: hints.edge,
        layer: SurfaceLayer::Overlay,
        anchor_left,
        anchor_right,
        anchor_top,
        anchor_bottom,
        margin_left,
        margin_right,
        margin_top,
        margin_bottom,
        corner_radii,
        border_widths,
        bevel_side,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sfwbar_edge_thickness_and_week_start() {
        let cfg = r#"
Set ThicknessHint = "48px"
bar {
  edge = "top"
  layer = "overlay"
  widget "clock.widget" {
    time_format = "%a, %b %-d  %I:%M:%S %p"
    week_starts_on_sunday = true
  }
}
"#;
        let hints = parse_sfwbar_hints(cfg);
        assert_eq!(hints.edge, TaskbarEdge::Top);
        assert_eq!(hints.layer, SurfaceLayer::Overlay);
        assert_eq!(hints.thickness_px, 48);
        assert!(hints.week_starts_on_sunday);
        assert!(!hints.clock_24h);
        assert!(hints.clock_show_seconds);
    }

    #[test]
    fn snap_ref_width_prevents_horizontal_jump_when_panel_expands() {
        let hints = TaskbarHints::default();
        let mid_right_widget = WidgetAnchorHint {
            edge: TaskbarEdge::Bottom,
            output: Some("DP-1".into()),
            margin_px: 0,
            bar_width: 1920,
            bar_height: 53,
            widget_x: 1350,
            widget_y: 4,
            widget_width: 140,
            widget_height: 45,
        };
        let collapsed = resolve_aligned_anchor_geometry_with_snap_ref(
            &hints,
            Some(&mid_right_widget),
            350,
            360,
            350,
            360,
        );
        let expanded = resolve_aligned_anchor_geometry_with_snap_ref(
            &hints,
            Some(&mid_right_widget),
            662,
            360,
            350,
            360,
        );
        assert_eq!(collapsed.margin_right, 430);
        assert_eq!(expanded.margin_right, 430);
        assert_eq!(collapsed.border_widths, [1, 1, 0, 1]);
        assert_eq!(expanded.border_widths, [1, 1, 0, 1]);
    }

    #[test]
    fn snaps_flush_to_screen_edge_when_surface_still_covers_clock_widget() {
        let hints = TaskbarHints::default();
        let widget = WidgetAnchorHint {
            edge: TaskbarEdge::Bottom,
            output: Some("DP-1".into()),
            margin_px: 0,
            bar_width: 1920,
            bar_height: 53,
            widget_x: 1700,
            widget_y: 4,
            widget_width: 140,
            widget_height: 45,
        };
        // 1920 - 340 = 1580 <= 1700 -> snapping flush to the right screen edge still
        // covers the entire clock widget [1700, 1840], so attach flush & square top-right.
        let geo = resolve_aligned_anchor_geometry(&hints, Some(&widget), 340, 360);
        assert_eq!(geo.layer, SurfaceLayer::Overlay);
        assert!(geo.anchor_right && !geo.anchor_left);
        assert!(!geo.rail_on_left());
        assert_eq!(geo.margin_right, 0);
        assert_eq!(geo.border_widths, [1, 0, 0, 1]);
        assert_eq!(geo.corner_radii, [10, 0, 0, 0]);
        let span = geo.bar_gap_span(340, 360, Some(&widget), 1920).unwrap();
        assert_eq!(span, (1580, 1920));

        // Left-side clock near left screen edge snaps flush-left & squares top-left.
        let left_widget = WidgetAnchorHint {
            widget_x: 40,
            widget_width: 140,
            ..widget.clone()
        };
        let geo_l = resolve_aligned_anchor_geometry(&hints, Some(&left_widget), 340, 360);
        assert!(geo_l.anchor_left && !geo_l.anchor_right);
        assert_eq!(geo_l.margin_left, 0);
        assert_eq!(geo_l.border_widths, [1, 1, 0, 0]);
        assert_eq!(geo_l.corner_radii, [0, 10, 0, 0]);
    }

    #[test]
    fn stays_widget_aligned_when_screen_edge_snap_would_miss_widget_or_bar_floats() {
        let hints = TaskbarHints::default();
        let mid_widget = WidgetAnchorHint {
            edge: TaskbarEdge::Bottom,
            output: Some("DP-1".into()),
            margin_px: 0,
            bar_width: 1920,
            bar_height: 53,
            widget_x: 1000,
            widget_y: 4,
            widget_width: 140,
            widget_height: 45,
        };
        // 1920 - 340 = 1580 > 1000 -> would not cover the widget; keep widget-aligned & both corners rounded.
        let geo = resolve_aligned_anchor_geometry(&hints, Some(&mid_widget), 340, 360);
        assert_eq!(geo.margin_right, 780);
        assert_eq!(geo.border_widths, [1, 1, 0, 1]);
        assert_eq!(geo.corner_radii, [10, 10, 0, 0]);

        // Floating taskbar never snaps flush or strips corners.
        let float_hints = TaskbarHints {
            margin_px: 8,
            ..TaskbarHints::default()
        };
        let edge_widget = WidgetAnchorHint {
            widget_x: 1700,
            widget_width: 140,
            ..mid_widget
        };
        let geo_f = resolve_aligned_anchor_geometry(&float_hints, Some(&edge_widget), 340, 360);
        assert!(!geo_f.is_extruded());
        assert_eq!(geo_f.margin_right, 80);
        assert_eq!(geo_f.border_widths, [1, 1, 1, 1]);
        assert_eq!(geo_f.corner_radii, [10, 10, 10, 10]);
    }

    #[test]
    fn stops_parsing_at_css_and_detects_partial_width_floating_bar() {
        let cfg = r#"
bar {
  edge = "top"
  size = "80%"
  margin = "0px"
}
#CSS
bar {
  edge = "left"
}
"#;
        let hints = parse_sfwbar_hints(cfg);
        assert_eq!(hints.edge, TaskbarEdge::Top);
        assert_eq!(hints.size_pct, 80);
        let geo = resolve_anchor_geometry(&hints);
        assert!(!geo.is_extruded());
    }

    #[test]
    fn ignores_stale_widget_hint_when_taskbar_edge_changed() {
        let hints = TaskbarHints {
            edge: TaskbarEdge::Top,
            ..TaskbarHints::default()
        };
        let stale_widget = WidgetAnchorHint {
            edge: TaskbarEdge::Bottom,
            output: Some("DP-1".into()),
            margin_px: 0,
            bar_width: 1920,
            bar_height: 50,
            widget_x: 1700,
            widget_y: 2,
            widget_width: 140,
            widget_height: 46,
        };
        let geo = resolve_aligned_anchor_geometry(&hints, Some(&stale_widget), 340, 360);
        assert_eq!(geo.edge, TaskbarEdge::Top);
        assert!(geo.anchor_top && !geo.anchor_bottom);
    }

    #[test]
    fn rail_placement_adapts_away_from_taskbar_on_all_edges() {
        // Horizontal bottom/top bars keep a vertical rail on the screen side edge.
        let bottom_right = resolve_anchor_geometry(&TaskbarHints {
            edge: TaskbarEdge::Bottom,
            ..TaskbarHints::default()
        });
        assert_eq!(bottom_right.rail_placement(), RailPlacement::Right);
        assert!(!bottom_right.rail_placement().is_horizontal());
        assert!(!bottom_right.expands_right());

        let bottom_left = resolve_aligned_anchor_geometry(
            &TaskbarHints::default(),
            Some(&WidgetAnchorHint {
                edge: TaskbarEdge::Bottom,
                output: None,
                margin_px: 0,
                bar_width: 1920,
                bar_height: 53,
                widget_x: 32,
                widget_y: 4,
                widget_width: 120,
                widget_height: 45,
            }),
            384,
            400,
        );
        assert_eq!(bottom_left.rail_placement(), RailPlacement::Left);
        assert!(!bottom_left.rail_placement().is_horizontal());
        assert!(bottom_left.expands_right());

        let top_right = resolve_anchor_geometry(&TaskbarHints {
            edge: TaskbarEdge::Top,
            ..TaskbarHints::default()
        });
        assert_eq!(top_right.rail_placement(), RailPlacement::Right);
        assert!(!top_right.expands_right());

        // Vertical right/left bars move the rail horizontally onto the bottom/top screen edge.
        let right_bottom = resolve_anchor_geometry(&TaskbarHints {
            edge: TaskbarEdge::Right,
            ..TaskbarHints::default()
        });
        assert_eq!(right_bottom.rail_placement(), RailPlacement::Bottom);
        assert!(right_bottom.rail_placement().is_horizontal());
        assert!(!right_bottom.expands_right());

        let right_top = resolve_aligned_anchor_geometry(
            &TaskbarHints {
                edge: TaskbarEdge::Right,
                ..TaskbarHints::default()
            },
            Some(&WidgetAnchorHint {
                edge: TaskbarEdge::Right,
                output: None,
                margin_px: 0,
                bar_width: 53,
                bar_height: 1080,
                widget_x: 2,
                widget_y: 40,
                widget_width: 49,
                widget_height: 70,
            }),
            332,
            420,
        );
        assert_eq!(right_top.rail_placement(), RailPlacement::Top);
        assert!(right_top.rail_placement().is_horizontal());
        assert!(!right_top.expands_right());

        let left_bottom = resolve_anchor_geometry(&TaskbarHints {
            edge: TaskbarEdge::Left,
            ..TaskbarHints::default()
        });
        assert_eq!(left_bottom.rail_placement(), RailPlacement::Bottom);
        assert!(left_bottom.rail_placement().is_horizontal());
        assert!(left_bottom.expands_right());
    }
}
