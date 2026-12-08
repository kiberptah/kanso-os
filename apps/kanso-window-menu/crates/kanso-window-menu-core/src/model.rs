use serde::{Deserialize, Serialize};

/// wlroots `WLR_EDGE_*` bitmask for a fully maximized toplevel (`TOP | BOTTOM | LEFT | RIGHT`).
pub const TILED_EDGES_ALL: u32 = 1 | 2 | 4 | 8;

/// Minimum screen-edge margin (in logical pixels) when clamping the menu popup.
pub const MENU_SCREEN_MARGIN_PX: i32 = 8;

/// Small offset below/beside the cursor so the pointer does not land directly on the first border pixel.
pub const MENU_CURSOR_OFFSET_PX: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowMenuTarget {
    pub view_id: u64,
    pub title: String,
    pub app_id: String,
    pub tiled_edges: u32,
    pub fullscreen: bool,
    pub minimized: bool,
    pub can_resize: bool,
    pub output_name: Option<String>,
    pub output_geometry: Rect,
    pub workarea: Rect,
    pub anchor_x: i32,
    pub anchor_y: i32,
}

impl WindowMenuTarget {
    pub fn is_maximized(&self) -> bool {
        (self.tiled_edges & TILED_EDGES_ALL) == TILED_EDGES_ALL
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindowMenuAction {
    ToggleMaximize,
    ComfortSize,
    Minimize,
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuItemSpec {
    pub action: WindowMenuAction,
    pub label: String,
    pub icon_name: String,
    pub sensitive: bool,
    pub danger: bool,
    pub separator_before: bool,
}

/// Build the ordered window header context menu items for a target window.
pub fn build_menu_items(target: &WindowMenuTarget) -> Vec<MenuItemSpec> {
    let maximized = target.is_maximized();
    vec![
        MenuItemSpec {
            action: WindowMenuAction::ToggleMaximize,
            label: if maximized {
                "Restore".to_string()
            } else {
                "Maximize".to_string()
            },
            icon_name: if maximized {
                "window-restore-symbolic".to_string()
            } else {
                "window-maximize-symbolic".to_string()
            },
            sensitive: target.can_resize && !target.fullscreen,
            danger: false,
            separator_before: false,
        },
        MenuItemSpec {
            action: WindowMenuAction::ComfortSize,
            label: "Comfort Size".to_string(),
            icon_name: "zoom-fit-best-symbolic".to_string(),
            sensitive: target.can_resize,
            danger: false,
            separator_before: false,
        },
        MenuItemSpec {
            action: WindowMenuAction::Minimize,
            label: "Minimize".to_string(),
            icon_name: "window-minimize-symbolic".to_string(),
            sensitive: true,
            danger: false,
            separator_before: false,
        },
        MenuItemSpec {
            action: WindowMenuAction::Close,
            label: "Close".to_string(),
            icon_name: "window-close-symbolic".to_string(),
            sensitive: true,
            danger: true,
            separator_before: true,
        },
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuPlacement {
    pub x: i32,
    pub y: i32,
}

/// Compute output-local `(x, y)` coordinates for the popup menu so it opens
/// right at the pointer click point while flipping/clamping cleanly inside the
/// output bounds when near the right or bottom screen edges.
pub fn compute_menu_placement(
    anchor_x: i32,
    anchor_y: i32,
    menu_w: i32,
    menu_h: i32,
    output_w: i32,
    output_h: i32,
) -> MenuPlacement {
    let w = menu_w.max(1);
    let h = menu_h.max(1);
    let out_w = output_w.max(w);
    let out_h = output_h.max(h);
    let margin = MENU_SCREEN_MARGIN_PX;

    let preferred_x = anchor_x + MENU_CURSOR_OFFSET_PX;
    let x = if preferred_x + w + margin <= out_w {
        preferred_x
    } else {
        anchor_x - w - MENU_CURSOR_OFFSET_PX
    };

    let preferred_y = anchor_y + MENU_CURSOR_OFFSET_PX;
    let y = if preferred_y + h + margin <= out_h {
        preferred_y
    } else {
        anchor_y - h - MENU_CURSOR_OFFSET_PX
    };

    let max_x = (out_w - w - margin).max(0);
    let max_y = (out_h - h - margin).max(0);
    let min_x = margin.min(max_x);
    let min_y = margin.min(max_y);

    MenuPlacement {
        x: x.clamp(min_x, max_x),
        y: y.clamp(min_y, max_y),
    }
}

/// Pure mirror of Wayfire's `wf::move_drag::compute_comfort_geometry()` for
/// headless diagnostics, CLI `--dry-run`, and parity testing.
pub fn compute_comfort_geometry(workarea: Rect) -> Rect {
    let max_w = f64::from(workarea.width.max(1));
    let max_h = f64::from(workarea.height.max(1));
    let three_quarter_w = (max_w * 0.75).round().max(1.0);
    let three_quarter_h = (max_h * 0.75).round().max(1.0);

    let target_h = three_quarter_h;
    let target_w = three_quarter_w.min((target_h * 4.0 / 3.0).round().max(1.0));
    let x = workarea.x + ((max_w - target_w) / 2.0).round() as i32;
    let y = workarea.y + ((max_h - target_h) / 2.0).round() as i32;

    Rect {
        x,
        y,
        width: target_w as i32,
        height: target_h as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_target(tiled_edges: u32, fullscreen: bool, can_resize: bool) -> WindowMenuTarget {
        WindowMenuTarget {
            view_id: 42,
            title: "Terminal".into(),
            app_id: "foot".into(),
            tiled_edges,
            fullscreen,
            minimized: false,
            can_resize,
            output_name: Some("DP-1".into()),
            output_geometry: Rect::new(0, 0, 1920, 1080),
            workarea: Rect::new(0, 0, 1920, 1027),
            anchor_x: 320,
            anchor_y: 18,
        }
    }

    #[test]
    fn floating_window_menu_items_have_expected_order_and_icons() {
        let items = build_menu_items(&sample_target(0, false, true));
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].action, WindowMenuAction::ToggleMaximize);
        assert_eq!(items[0].label, "Maximize");
        assert_eq!(items[0].icon_name, "window-maximize-symbolic");
        assert!(items[0].sensitive);

        assert_eq!(items[1].action, WindowMenuAction::ComfortSize);
        assert_eq!(items[1].label, "Comfort Size");
        assert!(items[1].sensitive);

        assert_eq!(items[2].action, WindowMenuAction::Minimize);
        assert_eq!(items[2].label, "Minimize");
        assert!(items[2].sensitive);

        assert_eq!(items[3].action, WindowMenuAction::Close);
        assert_eq!(items[3].label, "Close");
        assert!(items[3].danger);
        assert!(items[3].separator_before);
    }

    #[test]
    fn maximized_window_switches_maximize_item_to_restore() {
        let items = build_menu_items(&sample_target(TILED_EDGES_ALL, false, true));
        assert_eq!(items[0].label, "Restore");
        assert_eq!(items[0].icon_name, "window-restore-symbolic");
        assert!(items[0].sensitive);
        assert!(items[1].sensitive);
    }

    #[test]
    fn non_resizable_window_disables_maximize_and_comfort_size() {
        let items = build_menu_items(&sample_target(0, false, false));
        assert!(!items[0].sensitive);
        assert!(!items[1].sensitive);
        assert!(items[2].sensitive);
        assert!(items[3].sensitive);
    }

    #[test]
    fn placement_opens_at_cursor_and_flips_near_screen_edges() {
        // Normal top-left click
        let p = compute_menu_placement(300, 20, 200, 160, 1920, 1080);
        assert_eq!(p, MenuPlacement { x: 302, y: 22 });

        // Top-right corner (right-click close button of maximized window)
        let p_right = compute_menu_placement(1910, 16, 200, 160, 1920, 1080);
        assert_eq!(p_right, MenuPlacement { x: 1708, y: 18 });

        // Bottom-right corner flips both left and up
        let p_br = compute_menu_placement(1900, 1060, 200, 160, 1920, 1080);
        assert_eq!(p_br, MenuPlacement { x: 1698, y: 898 });

        // Far left edge clamps to margin
        let p_left = compute_menu_placement(0, 0, 200, 160, 1920, 1080);
        assert_eq!(p_left, MenuPlacement { x: 8, y: 8 });
    }

    #[test]
    fn comfort_geometry_matches_wayfire_formula() {
        assert_eq!(
            compute_comfort_geometry(Rect::new(0, 0, 1920, 1027)),
            Rect::new(447, 129, 1027, 770)
        );
        assert_eq!(
            compute_comfort_geometry(Rect::new(0, 0, 1080, 1867)),
            Rect::new(135, 234, 810, 1400)
        );
    }
}
