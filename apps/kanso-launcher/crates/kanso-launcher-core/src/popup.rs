/// Minimum padding kept between any popup menu frame and the launcher's outer border
/// so menus never touch the launcher border, clip rounded corners, or cross into `sfwbar`.
pub const POPUP_EDGE_INSET_PX: i32 = 6;

/// Slight pointer offset so opening a context menu on right-click does not place
/// the first or last menu item directly underneath the mouse pointer.
pub const CONTEXT_MENU_CURSOR_GAP_PX: i32 = 1;

/// Which corner of the popup menu attaches to `(anchor_x, anchor_y)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupMenuAnchor {
    /// Menu extends rightward and downward from `(anchor_x, anchor_y)`.
    NorthWest,
    /// Menu extends leftward and downward from `(anchor_x, anchor_y)`.
    NorthEast,
    /// Menu extends rightward and upward from `(anchor_x, anchor_y)`.
    SouthWest,
    /// Menu extends leftward and upward from `(anchor_x, anchor_y)`.
    SouthEast,
}

/// Preferred opening direction before flipping or clamping to stay inside the launcher bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupPlacementPreference {
    pub prefer_left: bool,
    pub prefer_up: bool,
    /// Pixel offset pushed away from the anchor point along the resolved opening direction.
    pub cursor_gap_px: i32,
}

impl PopupPlacementPreference {
    /// Standard pointer-triggered context menu: open down-right with a 1px cursor gap.
    pub const CONTEXT_MENU: Self = Self {
        prefer_left: false,
        prefer_up: false,
        cursor_gap_px: CONTEXT_MENU_CURSOR_GAP_PX,
    };

    /// Power menu anchored at the bottom-left utility rail button: open up-right, flush.
    pub const POWER_MENU: Self = Self {
        prefer_left: false,
        prefer_up: true,
        cursor_gap_px: 0,
    };
}

/// Resolved in-window placement for a Wayland `xdg_popup` `GtkMenu`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupPlacement {
    /// Anchor point inside the launcher window (`rect = (anchor_x, anchor_y, 1, 1)` with
    /// `rect_anchor = Gravity::NorthWest`).
    pub anchor_x: i32,
    pub anchor_y: i32,
    /// Corner of the menu aligned to `(anchor_x, anchor_y)`.
    pub menu_anchor: PopupMenuAnchor,
    /// Resulting menu top-left X coordinate in launcher window coordinates.
    pub rect_x: i32,
    /// Resulting menu top-left Y coordinate in launcher window coordinates.
    pub rect_y: i32,
    /// Menu width used for bounds resolution.
    pub rect_width: i32,
    /// Menu height used for bounds resolution.
    pub rect_height: i32,
}

impl PopupPlacement {
    pub fn rect_right(self) -> i32 {
        self.rect_x + self.rect_width
    }

    pub fn rect_bottom(self) -> i32 {
        self.rect_y + self.rect_height
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AxisPlacement {
    anchor: i32,
    attach_end: bool,
    rect_start: i32,
}

fn resolve_axis(
    point: i32,
    menu_size: i32,
    window_size: i32,
    inset: i32,
    prefer_backward: bool,
    gap_px: i32,
) -> AxisPlacement {
    let win = window_size.max(1);
    let size = menu_size.max(1);
    let pad = inset.clamp(0, (win - 1) / 2);
    let min_edge = pad;
    let max_edge = win - pad;
    let usable = max_edge - min_edge;
    let gap = gap_px.max(0);

    if size >= usable {
        let start = ((win - size) / 2).max(0);
        return AxisPlacement {
            anchor: start,
            attach_end: false,
            rect_start: start,
        };
    }

    let fwd_anchor = point.saturating_add(gap).clamp(min_edge, max_edge);
    let bwd_anchor = point.saturating_sub(gap).clamp(min_edge, max_edge);
    let fits_forward = fwd_anchor.saturating_add(size) <= max_edge;
    let fits_backward = bwd_anchor.saturating_sub(size) >= min_edge;

    if prefer_backward {
        if fits_backward {
            AxisPlacement {
                anchor: bwd_anchor,
                attach_end: true,
                rect_start: bwd_anchor - size,
            }
        } else if fits_forward {
            AxisPlacement {
                anchor: fwd_anchor,
                attach_end: false,
                rect_start: fwd_anchor,
            }
        } else {
            AxisPlacement {
                anchor: min_edge,
                attach_end: false,
                rect_start: min_edge,
            }
        }
    } else if fits_forward {
        AxisPlacement {
            anchor: fwd_anchor,
            attach_end: false,
            rect_start: fwd_anchor,
        }
    } else if fits_backward {
        AxisPlacement {
            anchor: bwd_anchor,
            attach_end: true,
            rect_start: bwd_anchor - size,
        }
    } else {
        AxisPlacement {
            anchor: max_edge,
            attach_end: true,
            rect_start: max_edge - size,
        }
    }
}

/// Computes an `xdg_popup` anchor point and corner gravity that keeps a popup menu of size
/// `(menu_width, menu_height)` strictly inside the launcher window `(window_width, window_height)`
/// with `inset` pixel breathing room on all four sides.
///
/// Keeping every launcher popup strictly within the launcher window guarantees that it can never
/// cross any launcher border or slide behind `sfwbar` on any taskbar edge (`bottom`, `top`,
/// `left`, or `right`), even when the compositor constrains `xdg_popup` only against the full
/// monitor output box.
pub fn resolve_popup_placement(
    point: (i32, i32),
    menu_size: (i32, i32),
    window_size: (i32, i32),
    inset: i32,
    pref: PopupPlacementPreference,
) -> PopupPlacement {
    let (point_x, point_y) = point;
    let rect_width = menu_size.0.max(1);
    let rect_height = menu_size.1.max(1);
    let (window_width, window_height) = window_size;

    let x = resolve_axis(
        point_x,
        rect_width,
        window_width,
        inset,
        pref.prefer_left,
        pref.cursor_gap_px,
    );
    let y = resolve_axis(
        point_y,
        rect_height,
        window_height,
        inset,
        pref.prefer_up,
        pref.cursor_gap_px,
    );

    let menu_anchor = match (x.attach_end, y.attach_end) {
        (false, false) => PopupMenuAnchor::NorthWest,
        (true, false) => PopupMenuAnchor::NorthEast,
        (false, true) => PopupMenuAnchor::SouthWest,
        (true, true) => PopupMenuAnchor::SouthEast,
    };

    PopupPlacement {
        anchor_x: x.anchor,
        anchor_y: y.anchor,
        menu_anchor,
        rect_x: x.rect_start,
        rect_y: y.rect_start,
        rect_width,
        rect_height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_strictly_inside(p: PopupPlacement, win_w: i32, win_h: i32, inset: i32) {
        assert!(
            p.rect_x >= inset,
            "rect_x {} < inset {} ({:?})",
            p.rect_x,
            inset,
            p
        );
        assert!(
            p.rect_y >= inset,
            "rect_y {} < inset {} ({:?})",
            p.rect_y,
            inset,
            p
        );
        assert!(
            p.rect_right() <= win_w - inset,
            "rect_right {} > {} ({:?})",
            p.rect_right(),
            win_w - inset,
            p
        );
        assert!(
            p.rect_bottom() <= win_h - inset,
            "rect_bottom {} > {} ({:?})",
            p.rect_bottom(),
            win_h - inset,
            p
        );
    }

    #[test]
    fn opens_down_right_when_plenty_of_room() {
        let p = resolve_popup_placement(
            (120, 150),
            (158, 162),
            (704, 580),
            POPUP_EDGE_INSET_PX,
            PopupPlacementPreference::CONTEXT_MENU,
        );
        assert_eq!(p.menu_anchor, PopupMenuAnchor::NorthWest);
        assert_eq!(p.anchor_x, 121);
        assert_eq!(p.anchor_y, 151);
        assert_eq!(p.rect_x, 121);
        assert_eq!(p.rect_y, 151);
        assert_strictly_inside(p, 704, 580, POPUP_EDGE_INSET_PX);
    }

    #[test]
    fn flips_left_for_right_edge_pinned_tile_never_crossing_into_right_taskbar() {
        // Reproduces right-clicking Firefox tile in col 4 (~win_x = 585) inside a 704x580 launcher
        // attached flush against a right-edge taskbar.
        let p = resolve_popup_placement(
            (585, 200),
            (158, 162),
            (704, 580),
            POPUP_EDGE_INSET_PX,
            PopupPlacementPreference::CONTEXT_MENU,
        );
        assert_eq!(p.menu_anchor, PopupMenuAnchor::NorthEast);
        assert_eq!(p.anchor_x, 584);
        assert_eq!(p.anchor_y, 201);
        assert_eq!(p.rect_x, 584 - 158);
        assert_eq!(p.rect_right(), 584);
        assert_strictly_inside(p, 704, 580, POPUP_EDGE_INSET_PX);
    }

    #[test]
    fn flips_up_near_bottom_border_never_crossing_into_bottom_taskbar() {
        let p = resolve_popup_placement(
            (140, 530),
            (158, 162),
            (704, 580),
            POPUP_EDGE_INSET_PX,
            PopupPlacementPreference::CONTEXT_MENU,
        );
        assert_eq!(p.menu_anchor, PopupMenuAnchor::SouthWest);
        assert_eq!(p.anchor_x, 141);
        assert_eq!(p.anchor_y, 529);
        assert_eq!(p.rect_bottom(), 529);
        assert_strictly_inside(p, 704, 580, POPUP_EDGE_INSET_PX);
    }

    #[test]
    fn flips_up_and_left_near_bottom_right_corner() {
        let p = resolve_popup_placement(
            (640, 555),
            (158, 162),
            (704, 580),
            POPUP_EDGE_INSET_PX,
            PopupPlacementPreference::CONTEXT_MENU,
        );
        assert_eq!(p.menu_anchor, PopupMenuAnchor::SouthEast);
        assert_eq!(p.anchor_x, 639);
        assert_eq!(p.anchor_y, 554);
        assert_strictly_inside(p, 704, 580, POPUP_EDGE_INSET_PX);
    }

    #[test]
    fn clamps_clicks_right_on_every_outer_border() {
        for (px, py) in [
            (0, 0),
            (2, 2),
            (703, 0),
            (704, 580),
            (0, 580),
            (-10, -10),
            (800, 700),
        ] {
            let p = resolve_popup_placement(
                (px, py),
                (158, 162),
                (704, 580),
                POPUP_EDGE_INSET_PX,
                PopupPlacementPreference::CONTEXT_MENU,
            );
            assert_strictly_inside(p, 704, 580, POPUP_EDGE_INSET_PX);
        }
    }

    #[test]
    fn sweeps_all_coordinates_in_default_and_narrow_windows() {
        for &(win_w, win_h, menu_w, menu_h) in &[
            (704, 580, 158, 162),
            (704, 580, 205, 45),
            (380, 320, 220, 200),
            (380, 320, 360, 300),
        ] {
            for px in (-10..=win_w + 10).step_by(17) {
                for py in (-10..=win_h + 10).step_by(17) {
                    let p = resolve_popup_placement(
                        (px, py),
                        (menu_w, menu_h),
                        (win_w, win_h),
                        POPUP_EDGE_INSET_PX,
                        PopupPlacementPreference::CONTEXT_MENU,
                    );
                    assert_strictly_inside(p, win_w, win_h, POPUP_EDGE_INSET_PX);
                }
            }
        }
    }

    #[test]
    fn power_menu_opens_up_right_and_stays_in_bounds() {
        let p = resolve_popup_placement(
            (41, 572),
            (148, 196),
            (704, 580),
            POPUP_EDGE_INSET_PX,
            PopupPlacementPreference::POWER_MENU,
        );
        assert_eq!(p.menu_anchor, PopupMenuAnchor::SouthWest);
        assert_eq!(p.anchor_x, 41);
        assert_eq!(p.anchor_y, 572);
        assert_eq!(p.rect_x, 41);
        assert_eq!(p.rect_bottom(), 572);
        assert_strictly_inside(p, 704, 580, POPUP_EDGE_INSET_PX);

        // Even on the smallest legal launcher height (320px) with large font power menu:
        let tight = resolve_popup_placement(
            (41, 318),
            (180, 280),
            (380, 320),
            POPUP_EDGE_INSET_PX,
            PopupPlacementPreference::POWER_MENU,
        );
        assert_strictly_inside(tight, 380, 320, POPUP_EDGE_INSET_PX);
    }

    #[test]
    fn handles_degenerate_oversized_menu_gracefully() {
        let p = resolve_popup_placement(
            (200, 150),
            (400, 350),
            (380, 320),
            POPUP_EDGE_INSET_PX,
            PopupPlacementPreference::CONTEXT_MENU,
        );
        assert_eq!(p.menu_anchor, PopupMenuAnchor::NorthWest);
        assert_eq!(p.rect_x, 0);
        assert_eq!(p.rect_y, 0);
    }
}
