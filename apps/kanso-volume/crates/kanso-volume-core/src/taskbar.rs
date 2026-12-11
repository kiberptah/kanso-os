use crate::paths::KansoVolumePaths;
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

    /// CSS `box-shadow: inset <x>px <y>px 0` offset in pixels.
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
    /// Returns true when the surface extrudes seamlessly from the taskbar (omitting the
    /// taskbar-touching border edge) rather than floating with a gap.
    pub fn is_extruded(&self) -> bool {
        self.border_widths.contains(&0)
    }

    /// Computes the `(start, end)` span along the taskbar axis (in bar-local pixels)
    /// where `sfwbar` should open its live Cairo outline gap so the volume surface
    /// extrudes seamlessly from the taskbar border.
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

    /// Computes the volume popup's rectangle inside the usable desktop area covered by
    /// the full-screen `kanso-volume-backdrop` surface so the backdrop never intercepts
    /// clicks or pointer events meant for the popup itself.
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

fn read_shell_radius_px(paths: &KansoVolumePaths) -> i32 {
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

pub fn load_taskbar_hints(paths: &KansoVolumePaths) -> TaskbarHints {
    let mut hints = match fs::read_to_string(paths.sfwbar_config()) {
        Ok(content) => parse_sfwbar_hints(&content),
        Err(_) => TaskbarHints::default(),
    };
    hints.shell_radius_px = read_shell_radius_px(paths);
    hints
}

pub fn load_widget_anchor_hint(paths: &KansoVolumePaths) -> Option<WidgetAnchorHint> {
    let raw = fs::read_to_string(paths.anchor_hint_path()).ok()?;
    let hint: WidgetAnchorHint = serde_json::from_str(&raw).ok()?;
    if hint.bar_width <= 0 || hint.bar_height <= 0 {
        return None;
    }
    Some(hint)
}

/// Resolves the layer-shell anchor geometry so the popup's outer side/bottom edge
/// aligns directly with the taskbar Sound widget icon's corresponding edge:
/// - Horizontal bars (`bottom`/`top`): aligns right-to-right when the widget is in the
///   right half of the bar, or left-to-left when in the left half.
/// - Vertical bars (`left`/`right`): aligns bottom-to-bottom when the widget is in the
///   bottom half of the bar (putting the Master slider beside the icon), or top-to-top
///   when in the top half.
///
/// Clamps within the bar's screen span and falls back to tray-corner anchoring when
/// no widget hint is available.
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
            let max_span = (w.bar_width - pop_w).max(0);
            if center_x >= w.bar_width / 2 {
                let desired_right = w.bar_width - (w.widget_x + w.widget_width);
                geo.anchor_left = false;
                geo.anchor_right = true;
                geo.margin_left = 0;
                geo.margin_right = desired_right.clamp(0, max_span);
            } else {
                geo.anchor_left = true;
                geo.anchor_right = false;
                geo.margin_left = w.widget_x.clamp(0, max_span);
                geo.margin_right = 0;
            }
        }
        TaskbarEdge::Right | TaskbarEdge::Left => {
            let center_y = w.widget_y + w.widget_height / 2;
            let max_span = (w.bar_height - pop_h).max(0);
            if center_y >= w.bar_height / 2 {
                let desired_bottom = w.bar_height - (w.widget_y + w.widget_height);
                geo.anchor_top = false;
                geo.anchor_bottom = true;
                geo.margin_top = 0;
                geo.margin_bottom = desired_bottom.clamp(0, max_span);
            } else {
                geo.anchor_top = true;
                geo.anchor_bottom = false;
                geo.margin_top = w.widget_y.clamp(0, max_span);
                geo.margin_bottom = 0;
            }
        }
    }

    geo
}

/// Resolves the layer-shell anchor geometry so `kanso-volume` docks cleanly at the
/// tray end of `sfwbar` on any configured screen edge (`bottom`, `top`, `left`, `right`).
pub fn resolve_anchor_geometry(hints: &TaskbarHints) -> AnchorGeometry {
    let floating = hints.margin_px > 0;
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
    fn parses_sfwbar_edge_margin_and_thickness() {
        let cfg = r#"
Set ThicknessHint = "57px"
bar {
  edge = "right"
  layer = "top"
  margin = 4
  button {
    style = "tray_btn"
  }
}
#CSS
window { min-height: 57px; }
"#;
        let hints = parse_sfwbar_hints(cfg);
        assert_eq!(hints.edge, TaskbarEdge::Right);
        assert_eq!(hints.layer, SurfaceLayer::Top);
        assert_eq!(hints.margin_px, 4);
        assert_eq!(hints.thickness_px, 57);
    }

    #[test]
    fn anchors_flush_to_tray_end_for_all_four_edges() {
        for (edge, expected_radii, expected_bevel) in [
            (TaskbarEdge::Bottom, [10, 10, 0, 0], BevelSide::Top),
            (TaskbarEdge::Top, [0, 0, 10, 10], BevelSide::Bottom),
            (TaskbarEdge::Right, [10, 0, 0, 10], BevelSide::Left),
            (TaskbarEdge::Left, [0, 10, 10, 0], BevelSide::Right),
        ] {
            let geo = resolve_anchor_geometry(&TaskbarHints {
                edge,
                margin_px: 0,
                ..TaskbarHints::default()
            });
            assert!(geo.is_extruded());
            assert_eq!(geo.corner_radii, expected_radii);
            assert_eq!(geo.bevel_side, expected_bevel);
            assert_eq!(geo.layer, SurfaceLayer::Overlay);
        }

        let floating = resolve_anchor_geometry(&TaskbarHints {
            edge: TaskbarEdge::Bottom,
            margin_px: 4,
            ..TaskbarHints::default()
        });
        assert!(!floating.is_extruded());
        assert_eq!(floating.corner_radii, [10, 10, 10, 10]);
    }

    #[test]
    fn computes_backdrop_cutout_for_bottom_right_and_right_bottom() {
        let geo = resolve_anchor_geometry(&TaskbarHints {
            edge: TaskbarEdge::Bottom,
            margin_px: 0,
            ..TaskbarHints::default()
        });
        let cutout = geo.backdrop_cutout_rect(1920, 1027, 340, 220).unwrap();
        assert_eq!(cutout.x, 1920 - 8 - 340);
        assert_eq!(cutout.y, 1027 - 220);
        assert_eq!(cutout.width, 340);
        assert_eq!(cutout.height, 220);
    }

    #[test]
    fn aligns_popup_edge_with_widget_icon_based_on_bar_and_widget_position() {
        // Right vertical bar, widget in bottom half (y=760..795 on 1080px screen, popup height=220)
        // -> bottom edge of popup aligns with bottom edge of icon (795 - 220 = 575)
        let right_bottom = WidgetAnchorHint {
            edge: TaskbarEdge::Right,
            output: Some("DP-1".into()),
            margin_px: 0,
            bar_width: 57,
            bar_height: 1080,
            widget_x: 4,
            widget_y: 760,
            widget_width: 49,
            widget_height: 35,
        };
        let geo = resolve_aligned_anchor_geometry(
            &TaskbarHints::default(),
            Some(&right_bottom),
            356,
            220,
        );
        assert!(geo.anchor_right && !geo.anchor_left);
        assert!(geo.anchor_bottom && !geo.anchor_top);
        assert_eq!(geo.margin_right, 0);
        assert_eq!(geo.margin_bottom, 285);

        let cutout = geo.backdrop_cutout_rect(1863, 1080, 356, 220).unwrap();
        assert_eq!(cutout.x, 1863 - 356);
        assert_eq!(cutout.y, 575);

        // Left vertical bar, widget in top half (y=120..155) -> top edge aligns with icon top (120)
        let left_top = WidgetAnchorHint {
            edge: TaskbarEdge::Left,
            output: Some("DP-1".into()),
            margin_px: 0,
            bar_width: 57,
            bar_height: 1080,
            widget_x: 4,
            widget_y: 120,
            widget_width: 49,
            widget_height: 35,
        };
        let geo_lt =
            resolve_aligned_anchor_geometry(&TaskbarHints::default(), Some(&left_top), 356, 220);
        assert!(geo_lt.anchor_left && !geo_lt.anchor_right);
        assert!(geo_lt.anchor_top && !geo_lt.anchor_bottom);
        assert_eq!(geo_lt.margin_top, 120);

        // Bottom horizontal bar, widget in right half (x=1720..1755) -> right edge pinned (1920 - 1755 = 165)
        let bottom_right = WidgetAnchorHint {
            edge: TaskbarEdge::Bottom,
            output: Some("DP-1".into()),
            margin_px: 0,
            bar_width: 1920,
            bar_height: 53,
            widget_x: 1720,
            widget_y: 4,
            widget_width: 35,
            widget_height: 45,
        };
        let geo_br = resolve_aligned_anchor_geometry(
            &TaskbarHints::default(),
            Some(&bottom_right),
            356,
            220,
        );
        assert!(geo_br.anchor_bottom && !geo_br.anchor_top);
        assert!(geo_br.anchor_right && !geo_br.anchor_left);
        assert_eq!(geo_br.margin_bottom, 0);
        assert_eq!(geo_br.margin_right, 165);
        let cutout_br = geo_br.backdrop_cutout_rect(1920, 1027, 356, 220).unwrap();
        assert_eq!(cutout_br.x, 1399);

        // Bottom horizontal bar, widget in left half (x=100..135) -> left edge aligns (100)
        let bottom_left = WidgetAnchorHint {
            widget_x: 100,
            ..bottom_right.clone()
        };
        let geo_bl =
            resolve_aligned_anchor_geometry(&TaskbarHints::default(), Some(&bottom_left), 356, 220);
        assert!(geo_bl.anchor_left && !geo_bl.anchor_right);
        assert_eq!(geo_bl.margin_left, 100);
        assert_eq!(
            geo_bl.bar_gap_span(356, 220, Some(&bottom_left), 1920),
            Some((100, 456))
        );
        assert_eq!(
            geo_br.bar_gap_span(356, 220, Some(&bottom_right), 1920),
            Some((1399, 1755))
        );
        assert_eq!(
            geo_lt.bar_gap_span(356, 220, Some(&left_top), 1080),
            Some((120, 340))
        );

        let left_bottom = WidgetAnchorHint {
            edge: TaskbarEdge::Left,
            output: Some("HDMI-A-2".into()),
            margin_px: 0,
            bar_width: 54,
            bar_height: 1080,
            widget_x: 1,
            widget_y: 907,
            widget_width: 51,
            widget_height: 37,
        };
        let geo_lb =
            resolve_aligned_anchor_geometry(&TaskbarHints::default(), Some(&left_bottom), 356, 235);
        assert_eq!(
            geo_lb.bar_gap_span(356, 235, Some(&left_bottom), 1080),
            Some((709, 944))
        );

        // Floating bar (margin_px > 0) is not docked, so no outline gap should be opened.
        let floating_hint = WidgetAnchorHint {
            margin_px: 6,
            ..left_bottom
        };
        let geo_float = resolve_aligned_anchor_geometry(
            &TaskbarHints::default(),
            Some(&floating_hint),
            356,
            235,
        );
        assert_eq!(
            geo_float.bar_gap_span(356, 235, Some(&floating_hint), 1080),
            None
        );
    }
}
