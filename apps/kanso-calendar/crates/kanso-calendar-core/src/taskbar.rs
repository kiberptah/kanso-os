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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskbarHints {
    pub edge: TaskbarEdge,
    pub layer: SurfaceLayer,
    pub margin_px: i32,
    pub size_pct: i32,
    pub thickness_px: i32,
    pub week_starts_on_sunday: bool,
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

    /// True when the icon rail should sit on the left side (left-anchored bar or left half)
    /// so the calendar slides cleanly away from the anchored rail into open desktop space.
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
            }
        }

        brace_depth += opens - closes;
        if brace_depth <= 0 {
            break;
        }
    }

    hints
}

pub fn load_taskbar_hints(paths: &KansoCalendarPaths) -> TaskbarHints {
    match fs::read_to_string(paths.sfwbar_config()) {
        Ok(content) => parse_sfwbar_hints(&content),
        Err(_) => TaskbarHints::default(),
    }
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

pub fn resolve_anchor_geometry(hints: &TaskbarHints) -> AnchorGeometry {
    let floating = hints.margin_px > 0 || hints.size_pct < 100;
    let bar_gap = if floating { 6 } else { 0 };
    let tray_inset = 8;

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
            if floating {
                [12, 12, 12, 12]
            } else {
                [10, 10, 0, 0]
            },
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
            if floating {
                [12, 12, 12, 12]
            } else {
                [0, 0, 10, 10]
            },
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
            if floating {
                [12, 12, 12, 12]
            } else {
                [10, 0, 0, 10]
            },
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
            if floating {
                [12, 12, 12, 12]
            } else {
                [0, 10, 10, 0]
            },
            if floating { [1, 1, 1, 1] } else { [1, 1, 1, 0] },
            BevelSide::Right,
        ),
    };

    AnchorGeometry {
        edge: hints.edge,
        layer: hints.layer,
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
    week_starts_on_sunday = true
  }
}
"#;
        let hints = parse_sfwbar_hints(cfg);
        assert_eq!(hints.edge, TaskbarEdge::Top);
        assert_eq!(hints.layer, SurfaceLayer::Overlay);
        assert_eq!(hints.thickness_px, 48);
        assert!(hints.week_starts_on_sunday);
    }

    #[test]
    fn aligns_to_clock_pill_and_keeps_rail_pinned_on_right() {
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
        let geo = resolve_aligned_anchor_geometry(&hints, Some(&widget), 340, 360);
        assert!(geo.anchor_right && !geo.anchor_left);
        assert!(!geo.rail_on_left());
        assert_eq!(geo.margin_right, 80);
        let span = geo.bar_gap_span(340, 360, Some(&widget), 1920).unwrap();
        assert_eq!(span, (1500, 1840));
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
}
