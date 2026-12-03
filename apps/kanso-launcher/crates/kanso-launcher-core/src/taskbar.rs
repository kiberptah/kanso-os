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

/// Computes `gtk-layer-shell` anchors, margins, and corner rounding so the launcher
/// attaches cleanly to the configured taskbar edge (and respects `exclusive_zone = 0`).
pub fn resolve_anchor_geometry(cfg: &LauncherConfig, hints: &TaskbarHints) -> AnchorGeometry {
    let edge = match cfg.anchor_mode {
        AnchorMode::FollowTaskbar => hints.edge,
        AnchorMode::FixedEdge(fixed) => fixed,
    };

    let bar_gap = cfg.edge_gap_px.max(0);
    let side_margin = cfg.screen_margin_px.max(hints.margin_px).max(0);
    let r = cfg.corner_radius_px.max(0);
    let floating = bar_gap > 0 || side_margin > 0;

    match edge {
        TaskbarEdge::Bottom => AnchorGeometry {
            edge,
            layer: hints.layer,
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
        },
        TaskbarEdge::Top => AnchorGeometry {
            edge,
            layer: hints.layer,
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
        },
        TaskbarEdge::Left => AnchorGeometry {
            edge,
            layer: hints.layer,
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
        },
        TaskbarEdge::Right => AnchorGeometry {
            edge,
            layer: hints.layer,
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
        assert!(geo.anchor_bottom && geo.anchor_left);
        assert!(!geo.anchor_top && !geo.anchor_right);
        assert_eq!(geo.margin_bottom, 0);
        assert_eq!(geo.margin_left, 0);
        assert_eq!(geo.corner_radii, [0, 12, 0, 0]);
        assert_eq!(geo.border_widths, [1, 1, 0, 0]);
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
        assert_eq!(geo.corner_radii, [12, 12, 12, 12]);
        assert_eq!(geo.border_widths, [1, 1, 1, 1]);
    }
}
