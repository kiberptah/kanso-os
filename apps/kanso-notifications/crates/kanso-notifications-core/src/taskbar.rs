use crate::config::ToastCorner;
use crate::paths::KansoNotificationPaths;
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
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    pub fn inset_offset_px(self) -> (i32, i32) {
        match self {
            Self::Top => (0, 2),
            Self::Bottom => (0, -2),
            Self::Left => (2, 0),
            Self::Right => (-2, 0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskbarHints {
    pub edge: TaskbarEdge,
    pub layer: SurfaceLayer,
    pub margin_px: i32,
    pub thickness_px: i32,
    pub shell_radius_px: i32,
}

impl Default for TaskbarHints {
    fn default() -> Self {
        Self {
            edge: TaskbarEdge::Bottom,
            layer: SurfaceLayer::Top,
            margin_px: 0,
            thickness_px: 53,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToastAnchorGeometry {
    pub corner: ToastCorner,
    pub anchor_left: bool,
    pub anchor_right: bool,
    pub anchor_top: bool,
    pub anchor_bottom: bool,
    pub margin_left: i32,
    pub margin_right: i32,
    pub margin_top: i32,
    pub margin_bottom: i32,
    /// True when the newest toast should appear at the bottom of the stack (pushing older up).
    pub newest_at_bottom: bool,
}

pub fn parse_sfwbar_hints(content: &str) -> TaskbarHints {
    let mut hints = TaskbarHints::default();
    let mut in_bar = false;
    let mut brace_depth: i32 = 0;

    for raw_line in content.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if raw_line.trim_start().starts_with("#CSS") {
            break;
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

        if brace_depth == 1 {
            if let Some((lhs, rhs)) = line.split_once('=') {
                let key = lhs.trim();
                let val = rhs.trim().trim_matches('"');
                match key {
                    "edge" => {
                        if let Some(edge) = TaskbarEdge::parse(val) {
                            hints.edge = edge;
                        }
                    }
                    "layer" => {
                        if val.eq_ignore_ascii_case("overlay") {
                            hints.layer = SurfaceLayer::Overlay;
                        } else {
                            hints.layer = SurfaceLayer::Top;
                        }
                    }
                    "margin" => {
                        if let Ok(px) = val.parse::<i32>() {
                            hints.margin_px = px.clamp(0, 64);
                        }
                    }
                    _ => {}
                }
            }
        }

        brace_depth += opens - closes;
        if brace_depth <= 0 {
            break;
        }
    }

    hints
}

fn read_shell_radius_px(paths: &KansoNotificationPaths) -> i32 {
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
                            return (parsed.clamp(0, 20) + 1) / 2;
                        }
                    }
                }
            }
        }
    }
    10
}

pub fn load_taskbar_hints(paths: &KansoNotificationPaths) -> TaskbarHints {
    let mut hints = match fs::read_to_string(paths.sfwbar_config()) {
        Ok(content) => parse_sfwbar_hints(&content),
        Err(_) => TaskbarHints::default(),
    };
    hints.shell_radius_px = read_shell_radius_px(paths);
    hints
}

pub fn load_widget_anchor_hint(paths: &KansoNotificationPaths) -> Option<WidgetAnchorHint> {
    let raw = fs::read_to_string(paths.anchor_hint_path()).ok()?;
    let hint: WidgetAnchorHint = serde_json::from_str(&raw).ok()?;
    if hint.bar_width <= 0 || hint.bar_height <= 0 {
        return None;
    }
    Some(hint)
}

pub fn resolve_anchor_geometry(hints: &TaskbarHints) -> AnchorGeometry {
    let floating = hints.margin_px > 0;
    let gap = if floating { 6 } else { 0 };
    let r = hints.shell_radius_px.clamp(0, 10);

    match hints.edge {
        TaskbarEdge::Bottom => AnchorGeometry {
            edge: TaskbarEdge::Bottom,
            layer: SurfaceLayer::Overlay,
            anchor_left: false,
            anchor_right: true,
            anchor_top: false,
            anchor_bottom: true,
            margin_left: 0,
            margin_right: if floating { hints.margin_px } else { 8 },
            margin_top: 0,
            margin_bottom: gap,
            corner_radii: if floating { [r, r, r, r] } else { [r, r, 0, 0] },
            border_widths: if floating { [1, 1, 1, 1] } else { [1, 1, 0, 1] },
            bevel_side: BevelSide::Top,
        },
        TaskbarEdge::Top => AnchorGeometry {
            edge: TaskbarEdge::Top,
            layer: SurfaceLayer::Overlay,
            anchor_left: false,
            anchor_right: true,
            anchor_top: true,
            anchor_bottom: false,
            margin_left: 0,
            margin_right: if floating { hints.margin_px } else { 8 },
            margin_top: gap,
            margin_bottom: 0,
            corner_radii: if floating { [r, r, r, r] } else { [0, 0, r, r] },
            border_widths: if floating { [1, 1, 1, 1] } else { [0, 1, 1, 1] },
            bevel_side: BevelSide::Bottom,
        },
        TaskbarEdge::Right => AnchorGeometry {
            edge: TaskbarEdge::Right,
            layer: SurfaceLayer::Overlay,
            anchor_left: false,
            anchor_right: true,
            anchor_top: false,
            anchor_bottom: true,
            margin_left: 0,
            margin_right: gap,
            margin_top: 0,
            margin_bottom: if floating { hints.margin_px } else { 8 },
            corner_radii: if floating { [r, r, r, r] } else { [r, 0, 0, r] },
            border_widths: if floating { [1, 1, 1, 1] } else { [1, 0, 1, 1] },
            bevel_side: BevelSide::Left,
        },
        TaskbarEdge::Left => AnchorGeometry {
            edge: TaskbarEdge::Left,
            layer: SurfaceLayer::Overlay,
            anchor_left: true,
            anchor_right: false,
            anchor_top: false,
            anchor_bottom: true,
            margin_left: gap,
            margin_right: 0,
            margin_top: 0,
            margin_bottom: if floating { hints.margin_px } else { 8 },
            corner_radii: if floating { [r, r, r, r] } else { [0, r, r, 0] },
            border_widths: if floating { [1, 1, 1, 1] } else { [1, 1, 1, 0] },
            bevel_side: BevelSide::Right,
        },
    }
}

pub fn resolve_aligned_anchor_geometry(
    hints: &TaskbarHints,
    widget: Option<&WidgetAnchorHint>,
    popup_width_px: i32,
    popup_height_px: i32,
) -> AnchorGeometry {
    let Some(w) = widget else {
        return resolve_anchor_geometry(hints);
    };
    let effective_hints = TaskbarHints {
        edge: w.edge,
        margin_px: w.margin_px.max(hints.margin_px),
        ..hints.clone()
    };
    let mut geo = resolve_anchor_geometry(&effective_hints);
    let pop_w = popup_width_px.max(1);
    let pop_h = popup_height_px.max(1);

    match w.edge {
        TaskbarEdge::Bottom | TaskbarEdge::Top => {
            let center_x = w.widget_x + w.widget_width / 2;
            let max_offset = (w.bar_width - pop_w).max(0);
            if center_x >= w.bar_width / 2 {
                let desired_right = w.bar_width - (w.widget_x + w.widget_width);
                geo.anchor_left = false;
                geo.anchor_right = true;
                geo.margin_left = 0;
                geo.margin_right = desired_right.clamp(0, max_offset);
            } else {
                geo.anchor_left = true;
                geo.anchor_right = false;
                geo.margin_left = w.widget_x.clamp(0, max_offset);
                geo.margin_right = 0;
            }
        }
        TaskbarEdge::Right | TaskbarEdge::Left => {
            let center_y = w.widget_y + w.widget_height / 2;
            let max_offset = (w.bar_height - pop_h).max(0);
            if center_y >= w.bar_height / 2 {
                let desired_bottom = w.bar_height - (w.widget_y + w.widget_height);
                geo.anchor_top = false;
                geo.anchor_bottom = true;
                geo.margin_top = 0;
                geo.margin_bottom = desired_bottom.clamp(0, max_offset);
            } else {
                geo.anchor_top = true;
                geo.anchor_bottom = false;
                geo.margin_top = w.widget_y.clamp(0, max_offset);
                geo.margin_bottom = 0;
            }
        }
    }

    if geo.is_extruded() {
        if geo.anchor_left && !geo.anchor_right && geo.margin_left == 0 {
            geo.border_widths[3] = 0;
            geo.corner_radii[0] = 0;
            geo.corner_radii[3] = 0;
        }
        if geo.anchor_right && !geo.anchor_left && geo.margin_right == 0 {
            geo.border_widths[1] = 0;
            geo.corner_radii[1] = 0;
            geo.corner_radii[2] = 0;
        }
        if geo.anchor_top && !geo.anchor_bottom && geo.margin_top == 0 {
            geo.border_widths[0] = 0;
            geo.corner_radii[0] = 0;
            geo.corner_radii[1] = 0;
        }
        if geo.anchor_bottom && !geo.anchor_top && geo.margin_bottom == 0 {
            geo.border_widths[2] = 0;
            geo.corner_radii[2] = 0;
            geo.corner_radii[3] = 0;
        }
    }

    geo
}

/// Computes `wlr-layer-shell` overlay anchor geometry for the floating toast stack.
///
/// Layer-shell `OVERLAY` windows with `exclusive_zone = 0` are automatically shifted
/// inside `sfwbar`'s reserved exclusive zone by Wayfire, so we only apply clean screen-edge
/// breathing room (`toast_margin_px`, plus floating bar margin when on the same edge).
pub fn resolve_toast_anchor_geometry(
    hints: &TaskbarHints,
    corner: ToastCorner,
    toast_margin_px: i32,
) -> ToastAnchorGeometry {
    let pad = toast_margin_px.clamp(4, 48);
    let bar_clearance = hints.margin_px.max(0);

    let (anchor_left, anchor_right, anchor_top, anchor_bottom) = match corner {
        ToastCorner::BottomRight => (false, true, false, true),
        ToastCorner::TopRight => (false, true, true, false),
        ToastCorner::BottomLeft => (true, false, false, true),
        ToastCorner::TopLeft => (true, false, true, false),
    };

    // Wayfire offsets exclusive_zone=0 overlay surfaces away from the taskbar edge,
    // so add extra floating bar margin only if the bar itself floats on the anchored edge.
    let margin_bottom = if anchor_bottom {
        pad + if hints.edge == TaskbarEdge::Bottom {
            bar_clearance
        } else {
            0
        }
    } else {
        0
    };
    let margin_top = if anchor_top {
        pad + if hints.edge == TaskbarEdge::Top {
            bar_clearance
        } else {
            0
        }
    } else {
        0
    };
    let margin_right = if anchor_right {
        pad + if hints.edge == TaskbarEdge::Right {
            bar_clearance
        } else {
            0
        }
    } else {
        0
    };
    let margin_left = if anchor_left {
        pad + if hints.edge == TaskbarEdge::Left {
            bar_clearance
        } else {
            0
        }
    } else {
        0
    };

    ToastAnchorGeometry {
        corner,
        anchor_left,
        anchor_right,
        anchor_top,
        anchor_bottom,
        margin_left,
        margin_right,
        margin_top,
        margin_bottom,
        newest_at_bottom: corner.is_bottom(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sfwbar_edge_and_margin() {
        let cfg = r#"
Set ThicknessHint = "48px"
bar {
  edge = "top"
  layer = "overlay"
  margin = 8
}
#CSS
window { min-height: 48px; }
"#;
        let hints = parse_sfwbar_hints(cfg);
        assert_eq!(hints.edge, TaskbarEdge::Top);
        assert_eq!(hints.layer, SurfaceLayer::Overlay);
        assert_eq!(hints.margin_px, 8);
        assert_eq!(hints.thickness_px, 48);
    }

    #[test]
    fn resolves_docked_center_and_toast_anchors_for_all_edges() {
        for edge in [
            TaskbarEdge::Bottom,
            TaskbarEdge::Top,
            TaskbarEdge::Left,
            TaskbarEdge::Right,
        ] {
            let hints = TaskbarHints {
                edge,
                ..TaskbarHints::default()
            };
            let geo = resolve_anchor_geometry(&hints);
            assert_eq!(geo.edge, edge);
            assert_eq!(geo.layer, SurfaceLayer::Overlay);
            let toast = resolve_toast_anchor_geometry(&hints, ToastCorner::BottomRight, 12);
            assert!(toast.anchor_bottom);
            assert!(toast.anchor_right);
            assert!(toast.newest_at_bottom);
            assert_eq!(toast.margin_bottom, 12);
            assert_eq!(toast.margin_right, 12);
        }
    }

    #[test]
    fn aligned_anchor_edges_align_with_notification_widget() {
        let hints = TaskbarHints::default();
        let widget = WidgetAnchorHint {
            edge: TaskbarEdge::Bottom,
            output: Some("HDMI-A-2".to_string()),
            margin_px: 0,
            bar_width: 1920,
            bar_height: 53,
            widget_x: 1840,
            widget_y: 4,
            widget_width: 36,
            widget_height: 45,
        };
        let geo = resolve_aligned_anchor_geometry(&hints, Some(&widget), 388, 300);
        assert!(!geo.anchor_left);
        assert!(geo.anchor_right);
        assert_eq!(geo.margin_right, 1920 - (1840 + 36));
        let cutout = geo.backdrop_cutout_rect(1920, 1027, 388, 300).unwrap();
        assert_eq!(cutout.x, 1840 + 36 - 388);
        assert_eq!(cutout.y, 1027 - 300);

        // Vertical right-edge bar bottom-half alignment anchors to bottom so height growth
        // expands smoothly upward without a 1-frame margin jump.
        let right_hints = TaskbarHints {
            edge: TaskbarEdge::Right,
            ..TaskbarHints::default()
        };
        let right_widget = WidgetAnchorHint {
            edge: TaskbarEdge::Right,
            output: Some("HDMI-A-2".to_string()),
            margin_px: 0,
            bar_width: 54,
            bar_height: 1080,
            widget_x: 4,
            widget_y: 1018,
            widget_width: 46,
            widget_height: 47,
        };
        let rgeo = resolve_aligned_anchor_geometry(&right_hints, Some(&right_widget), 388, 300);
        assert!(rgeo.anchor_bottom);
        assert!(!rgeo.anchor_top);
        assert_eq!(rgeo.margin_bottom, 1080 - (1018 + 47));
        let rcut = rgeo.backdrop_cutout_rect(1866, 1080, 388, 300).unwrap();
        assert_eq!(rcut.x, 1866 - 388);
        assert_eq!(rcut.y, 1018 + 47 - 300);

        // Flush right-edge alignment zeroes the screen-edge border and corners.
        let flush_widget = WidgetAnchorHint {
            edge: TaskbarEdge::Bottom,
            output: Some("HDMI-A-2".to_string()),
            margin_px: 0,
            bar_width: 1920,
            bar_height: 53,
            widget_x: 1884,
            widget_y: 4,
            widget_width: 36,
            widget_height: 45,
        };
        let fgeo = resolve_aligned_anchor_geometry(&hints, Some(&flush_widget), 388, 300);
        assert_eq!(fgeo.margin_right, 0);
        assert_eq!(fgeo.border_widths, [1, 0, 0, 1]);
        assert_eq!(fgeo.corner_radii, [10, 0, 0, 0]);
    }
}
