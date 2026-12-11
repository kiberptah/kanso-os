use crate::config::{AnchorMode, LauncherConfig};
use crate::paths::KansoLauncherPaths;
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

/// Which edge of the launcher frame receives the Kanso 2px inset light bevel.
/// Always sits on the side opposite the active taskbar edge:
/// - `Top` when the taskbar is on the `Bottom` edge.
/// - `Bottom` when the taskbar is on the `Top` edge.
/// - `Right` when the taskbar is on the `Left` edge.
/// - `Left` when the taskbar is on the `Right` edge.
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
    pub size_percent: i32,
}

impl Default for TaskbarHints {
    fn default() -> Self {
        Self {
            edge: TaskbarEdge::Bottom,
            layer: SurfaceLayer::Top,
            margin_px: 0,
            thickness_px: 38,
            size_percent: 100,
        }
    }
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
    /// Horizontal edge receiving the Kanso 2px inset light bevel (in sync with `corner_radii`).
    #[serde(default)]
    pub bevel_side: BevelSide,
}

/// Direction from which the launcher slides into view (and returns when closing).
/// Always slides from the adjacent physical screen edge so it never overlaps `sfwbar`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlideDirection {
    /// Slides rightward from the left screen edge (for `Bottom` and `Top` taskbars).
    FromLeft,
    /// Slides downward from the top screen edge (for `Right` and `Left` taskbars).
    FromTop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlideSpec {
    pub direction: SlideDirection,
    pub hidden_margin_px: i32,
    pub resting_margin_px: i32,
}

impl SlideSpec {
    /// Margin used on the initial map frame (1 px touching the screen edge so the
    /// Wayland compositor considers the surface visible on the output and fires
    /// `wl_surface.frame` callbacks immediately).
    pub fn initial_mapped_margin_px(self) -> i32 {
        (self.hidden_margin_px + 1).min(self.resting_margin_px)
    }

    /// Computes the signed layer-shell margin for a normalized progress in `[0.0, 1.0]`,
    /// where `0.0` is fully off-screen and `1.0` is the resting on-screen position.
    pub fn margin_for_progress(self, progress: f64) -> i32 {
        let p = progress.clamp(0.0, 1.0);
        let start = f64::from(self.hidden_margin_px);
        let end = f64::from(self.resting_margin_px);
        (start + (end - start) * p).round() as i32
    }
}

/// Smooth ease-out cubic curve (`1 - (1 - t)^3`) for swift, immediate visual response.
pub fn ease_out_cubic(t: f64) -> f64 {
    let clamped = t.clamp(0.0, 1.0);
    let inv = 1.0 - clamped;
    1.0 - inv * inv * inv
}

/// Interpolates animation progress between `start` and `target` at normalized time `t`.
pub fn interpolate_slide_progress(start: f64, target: f64, t: f64) -> f64 {
    (start + (target - start) * ease_out_cubic(t)).clamp(0.0, 1.0)
}

/// Axis-aligned pixel rectangle inside the usable desktop area covered by the
/// full-screen `kanso-launcher-backdrop` layer-shell surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl SurfaceRect {
    pub fn contains_point(self, px: f64, py: f64) -> bool {
        let x0 = f64::from(self.x);
        let y0 = f64::from(self.y);
        let x1 = f64::from(self.x + self.width);
        let y1 = f64::from(self.y + self.height);
        px >= x0 && px < x1 && py >= y0 && py < y1
    }
}

impl AnchorGeometry {
    pub fn is_extruded(&self) -> bool {
        self.border_widths.contains(&0)
    }

    /// Computes the `(start, end)` span along the taskbar axis (in bar-local pixels)
    /// where `sfwbar` opens its seamless border outline cutout for the extruded launcher.
    pub fn bar_gap_span(&self, width_px: i32, height_px: i32) -> Option<(i32, i32)> {
        if !self.is_extruded() || width_px <= 0 || height_px <= 0 {
            return None;
        }
        let (start, span) = match self.edge {
            TaskbarEdge::Bottom | TaskbarEdge::Top => (self.margin_left.max(0), width_px),
            TaskbarEdge::Left | TaskbarEdge::Right => (self.margin_top.max(0), height_px),
        };
        let end = start + span;
        (end - start > 2).then_some((start, end))
    }

    /// Resolves the screen-edge slide trajectory for this launcher anchor geometry.
    pub fn slide_spec(&self, width_px: i32, height_px: i32) -> SlideSpec {
        match self.edge {
            TaskbarEdge::Bottom | TaskbarEdge::Top => SlideSpec {
                direction: SlideDirection::FromLeft,
                hidden_margin_px: -width_px.max(1),
                resting_margin_px: self.margin_left,
            },
            TaskbarEdge::Right | TaskbarEdge::Left => SlideSpec {
                direction: SlideDirection::FromTop,
                hidden_margin_px: -height_px.max(1),
                resting_margin_px: self.margin_top,
            },
        }
    }

    /// Computes the launcher window's resting rectangle inside the usable desktop
    /// area covered by the full-screen `kanso-launcher-backdrop` surface (both use
    /// `exclusive_zone = 0` on the same monitor). Subtracting this rectangle from
    /// the backdrop's Wayland input region guarantees the transparent backdrop can
    /// never intercept pointer hover or clicks meant for the launcher, even if the
    /// compositor stacks the two same-layer surfaces in arbitrary order.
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
                        let digits: String = val.chars().filter(|c| c.is_ascii_digit()).collect();
                        if let Ok(px) = digits.parse::<i32>() {
                            hints.margin_px = px.clamp(0, 64);
                        }
                    }
                    "size" => {
                        let digits: String = val.chars().filter(|c| c.is_ascii_digit()).collect();
                        if let Ok(pct) = digits.parse::<i32>() {
                            hints.size_percent = pct.clamp(30, 100);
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

pub fn load_taskbar_hints(paths: &KansoLauncherPaths) -> TaskbarHints {
    match fs::read_to_string(paths.sfwbar_config()) {
        Ok(content) => parse_sfwbar_hints(&content),
        Err(_) => TaskbarHints::default(),
    }
}

/// Computes `gtk-layer-shell` anchors, margins, corner rounding, and bevel side so the
/// launcher attaches cleanly to the configured taskbar edge (and respects `exclusive_zone = 0`).
pub fn resolve_anchor_geometry(cfg: &LauncherConfig, hints: &TaskbarHints) -> AnchorGeometry {
    let edge = match cfg.anchor_mode {
        AnchorMode::FollowTaskbar => hints.edge,
        AnchorMode::FixedEdge(fixed) => fixed,
    };

    let bar_gap = cfg.edge_gap_px.max(0);
    let side_margin = cfg.screen_margin_px.max(hints.margin_px).max(0);
    let floating = bar_gap > 0 || side_margin > 0;
    let r = cfg.corner_radius_px.max(0);

    match edge {
        TaskbarEdge::Bottom => AnchorGeometry {
            edge,
            layer: SurfaceLayer::Overlay,
            anchor_left: true,
            anchor_right: false,
            anchor_top: false,
            anchor_bottom: true,
            margin_left: side_margin,
            margin_right: 0,
            margin_top: 0,
            margin_bottom: bar_gap,
            corner_radii: if floating { [r, r, r, r] } else { [0, r, 0, 0] },
            border_widths: if floating { [1, 1, 1, 1] } else { [1, 1, 0, 0] },
            bevel_side: BevelSide::Top,
        },
        TaskbarEdge::Top => AnchorGeometry {
            edge,
            layer: SurfaceLayer::Overlay,
            anchor_left: true,
            anchor_right: false,
            anchor_top: true,
            anchor_bottom: false,
            margin_left: side_margin,
            margin_right: 0,
            margin_top: bar_gap,
            margin_bottom: 0,
            corner_radii: if floating { [r, r, r, r] } else { [0, 0, r, 0] },
            border_widths: if floating { [1, 1, 1, 1] } else { [0, 1, 1, 0] },
            bevel_side: BevelSide::Bottom,
        },
        TaskbarEdge::Left => AnchorGeometry {
            edge,
            layer: SurfaceLayer::Overlay,
            anchor_left: true,
            anchor_right: false,
            anchor_top: true,
            anchor_bottom: false,
            margin_left: bar_gap,
            margin_right: 0,
            margin_top: side_margin,
            margin_bottom: 0,
            corner_radii: if floating { [r, r, r, r] } else { [0, 0, r, 0] },
            border_widths: if floating { [1, 1, 1, 1] } else { [0, 1, 1, 0] },
            bevel_side: BevelSide::Right,
        },
        TaskbarEdge::Right => AnchorGeometry {
            edge,
            layer: SurfaceLayer::Overlay,
            anchor_left: false,
            anchor_right: true,
            anchor_top: true,
            anchor_bottom: false,
            margin_left: 0,
            margin_right: bar_gap,
            margin_top: side_margin,
            margin_bottom: 0,
            corner_radii: if floating { [r, r, r, r] } else { [0, 0, 0, r] },
            border_widths: if floating { [1, 1, 1, 1] } else { [0, 0, 1, 1] },
            bevel_side: BevelSide::Left,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sfwbar_config_edge_layer_margin_and_thickness() {
        let sample = r#"
#Api2
Set ThicknessHint = "69px"
bar {
  edge = "top"
  layer = "overlay"
  margin = 8
  size = "90%"
  button {
    edge = "bottom"
  }
}
#CSS
window { min-height: 69px; }
"#;
        let hints = parse_sfwbar_hints(sample);
        assert_eq!(hints.edge, TaskbarEdge::Top);
        assert_eq!(hints.layer, SurfaceLayer::Overlay);
        assert_eq!(hints.margin_px, 8);
        assert_eq!(hints.thickness_px, 69);
        assert_eq!(hints.size_percent, 90);
    }

    #[test]
    fn resolves_flush_bottom_left_anchor_by_default() {
        let cfg = LauncherConfig::default();
        let hints = TaskbarHints::default();
        let geo = resolve_anchor_geometry(&cfg, &hints);
        assert_eq!(geo.layer, SurfaceLayer::Overlay);
        assert!(geo.anchor_bottom && geo.anchor_left);
        assert!(!geo.anchor_top && !geo.anchor_right);
        assert_eq!(geo.margin_bottom, 0);
        assert_eq!(geo.margin_left, 0);
        assert_eq!(geo.corner_radii, [0, 10, 0, 0]);
        assert_eq!(geo.border_widths, [1, 1, 0, 0]);
        assert_eq!(geo.bevel_side, BevelSide::Top);
        assert_eq!(geo.bevel_side.inset_offset_px(), (0, 2));
    }

    #[test]
    fn resolves_floating_all_corners_when_bar_has_margin() {
        let cfg = LauncherConfig::default();
        let hints = TaskbarHints {
            edge: TaskbarEdge::Bottom,
            margin_px: 8,
            ..TaskbarHints::default()
        };
        let geo = resolve_anchor_geometry(&cfg, &hints);
        assert_eq!(geo.margin_left, 8);
        assert_eq!(geo.corner_radii, [10, 10, 10, 10]);
        assert_eq!(geo.border_widths, [1, 1, 1, 1]);
        assert_eq!(geo.bevel_side, BevelSide::Top);
    }

    #[test]
    fn resolves_dynamic_bevel_side_in_sync_with_rounded_corners_for_all_edges() {
        let cfg = LauncherConfig::default();
        let r = cfg.corner_radius_px;

        let docked_cases = [
            (
                TaskbarEdge::Bottom,
                [0, r, 0, 0],
                [1, 1, 0, 0],
                BevelSide::Top,
                (0, 2),
            ),
            (
                TaskbarEdge::Top,
                [0, 0, r, 0],
                [0, 1, 1, 0],
                BevelSide::Bottom,
                (0, -2),
            ),
            (
                TaskbarEdge::Left,
                [0, 0, r, 0],
                [0, 1, 1, 0],
                BevelSide::Right,
                (-2, 0),
            ),
            (
                TaskbarEdge::Right,
                [0, 0, 0, r],
                [0, 0, 1, 1],
                BevelSide::Left,
                (2, 0),
            ),
        ];

        for (edge, expected_radii, expected_borders, expected_bevel, expected_offset) in
            docked_cases
        {
            let hints = TaskbarHints {
                edge,
                ..TaskbarHints::default()
            };
            let geo = resolve_anchor_geometry(&cfg, &hints);
            assert_eq!(geo.corner_radii, expected_radii);
            assert_eq!(geo.border_widths, expected_borders);
            assert_eq!(geo.bevel_side, expected_bevel);
            assert_eq!(geo.bevel_side.inset_offset_px(), expected_offset);

            let floating_hints = TaskbarHints {
                edge,
                margin_px: 8,
                ..TaskbarHints::default()
            };
            let floating_geo = resolve_anchor_geometry(&cfg, &floating_hints);
            assert_eq!(floating_geo.corner_radii, [r, r, r, r]);
            assert_eq!(floating_geo.border_widths, [1, 1, 1, 1]);
            assert_eq!(floating_geo.bevel_side, expected_bevel);
            assert_eq!(floating_geo.bevel_side.inset_offset_px(), expected_offset);

            let fixed_cfg = LauncherConfig {
                anchor_mode: AnchorMode::FixedEdge(edge),
                ..LauncherConfig::default()
            };
            let fixed_geo = resolve_anchor_geometry(&fixed_cfg, &TaskbarHints::default());
            assert_eq!(fixed_geo.bevel_side, expected_bevel);
        }
    }

    #[test]
    fn resolves_perpendicular_screen_edge_slide_specs_for_all_taskbar_edges() {
        let cfg = LauncherConfig::default();

        for (edge, expected_dir, expected_hidden) in [
            (TaskbarEdge::Bottom, SlideDirection::FromLeft, -cfg.width_px),
            (TaskbarEdge::Top, SlideDirection::FromLeft, -cfg.width_px),
            (TaskbarEdge::Right, SlideDirection::FromTop, -cfg.height_px),
            (TaskbarEdge::Left, SlideDirection::FromTop, -cfg.height_px),
        ] {
            let hints = TaskbarHints {
                edge,
                margin_px: 6,
                ..TaskbarHints::default()
            };
            let geo = resolve_anchor_geometry(&cfg, &hints);
            let spec = geo.slide_spec(cfg.width_px, cfg.height_px);
            assert_eq!(spec.direction, expected_dir);
            assert_eq!(spec.hidden_margin_px, expected_hidden);
            assert_eq!(spec.resting_margin_px, 6);
            assert_eq!(spec.margin_for_progress(0.0), expected_hidden);
            assert_eq!(spec.margin_for_progress(1.0), 6);
            assert_eq!(spec.initial_mapped_margin_px(), expected_hidden + 1);
        }

        assert!((ease_out_cubic(0.0) - 0.0).abs() < f64::EPSILON);
        assert!((ease_out_cubic(1.0) - 1.0).abs() < f64::EPSILON);
        assert!(ease_out_cubic(0.5) > 0.8);
        assert!((interpolate_slide_progress(0.5, 0.0, 0.0) - 0.5).abs() < f64::EPSILON);
        assert!((interpolate_slide_progress(0.5, 0.0, 1.0) - 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn computes_backdrop_cutout_rect_for_all_taskbar_edges() {
        let cfg = LauncherConfig {
            width_px: 680,
            height_px: 560,
            edge_gap_px: 6,
            ..LauncherConfig::default()
        };

        // Bottom taskbar (anchored bottom-left)
        let bottom = resolve_anchor_geometry(
            &cfg,
            &TaskbarHints {
                edge: TaskbarEdge::Bottom,
                margin_px: 10,
                ..TaskbarHints::default()
            },
        );
        assert_eq!(
            bottom.backdrop_cutout_rect(1920, 1036, 680, 560),
            Some(SurfaceRect {
                x: 10,
                y: 470,
                width: 680,
                height: 560,
            })
        );

        // Top taskbar (anchored top-left)
        let top = resolve_anchor_geometry(
            &cfg,
            &TaskbarHints {
                edge: TaskbarEdge::Top,
                margin_px: 10,
                ..TaskbarHints::default()
            },
        );
        assert_eq!(
            top.backdrop_cutout_rect(1920, 1036, 680, 560),
            Some(SurfaceRect {
                x: 10,
                y: 6,
                width: 680,
                height: 560,
            })
        );

        // Left taskbar (anchored top-left)
        let left = resolve_anchor_geometry(
            &cfg,
            &TaskbarHints {
                edge: TaskbarEdge::Left,
                margin_px: 8,
                ..TaskbarHints::default()
            },
        );
        assert_eq!(
            left.backdrop_cutout_rect(1872, 1080, 680, 560),
            Some(SurfaceRect {
                x: 6,
                y: 8,
                width: 680,
                height: 560,
            })
        );

        // Right taskbar (anchored top-right)
        let right = resolve_anchor_geometry(
            &cfg,
            &TaskbarHints {
                edge: TaskbarEdge::Right,
                margin_px: 8,
                ..TaskbarHints::default()
            },
        );
        let right_cutout = right
            .backdrop_cutout_rect(1872, 1080, 680, 560)
            .expect("right cutout");
        assert_eq!(
            right_cutout,
            SurfaceRect {
                x: 1872 - 6 - 680,
                y: 8,
                width: 680,
                height: 560,
            }
        );
        assert!(right_cutout.contains_point(1200.0, 100.0));
        assert!(!right_cutout.contains_point(100.0, 100.0));

        // Zero-sized surfaces return None
        assert_eq!(bottom.backdrop_cutout_rect(0, 1036, 680, 560), None);
        assert_eq!(bottom.backdrop_cutout_rect(1920, 1036, 0, 560), None);
    }
}
