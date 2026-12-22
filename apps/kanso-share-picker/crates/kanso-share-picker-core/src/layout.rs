use crate::protocol::{MonitorSource, SourceTab};
use serde::{Deserialize, Serialize};

/// Per-tab card grid dimensions computed to fit cleanly inside the locked outer dialog frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabGridMetrics {
    pub columns: usize,
    pub card_width: i32,
    pub preview_width: i32,
    pub preview_height: i32,
    pub card_spacing: i32,
    /// Center cards vertically inside the fixed body viewport when all rows fit comfortably.
    pub center_vertically: bool,
    pub show_arrangement_map: bool,
    pub show_search_bar: bool,
}

/// Session-wide fixed geometry locked once at picker startup so switching between
/// Screens and Windows tabs (or typing in search) never resizes the overlay window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickerSessionLayout {
    pub dialog_width: i32,
    pub inner_width: i32,
    pub body_height: i32,
    pub screens: TabGridMetrics,
    pub windows: TabGridMetrics,
}

impl PickerSessionLayout {
    pub fn tab(&self, tab: SourceTab) -> TabGridMetrics {
        match tab {
            SourceTab::Screens => self.screens,
            SourceTab::Windows => self.windows,
        }
    }
}

const OUTER_PAD_X: i32 = 44; // 22px start + 22px end inside frame body
const CARD_SPACING: i32 = 12;
const SCROLLBAR_WIDTH: i32 = 14;
const CARD_PAD_X: i32 = 18; // 8 px padding and 1 px border on each side
const CARD_FOOTER_HEIGHT: i32 = 54; // 8px top + 8px gap + ~30px icon/2-line text + 8px bottom
const ARRANGEMENT_BLOCK_HEIGHT: i32 = 124; // arrangement card (caption + 84px map + padding) + 12px gap
const SEARCH_BLOCK_HEIGHT: i32 = 48; // search entry + 12px gap

/// Target frame interval (ms) for live monitor previews: `60 / screen_count` FPS
/// (e.g., 1 screen → 60 FPS / 16 ms, 2 screens → 30 FPS / 33 ms, 3 screens → 20 FPS / 50 ms).
pub fn screen_capture_interval_ms(monitor_count: usize) -> u32 {
    let count = monitor_count.max(1) as u32;
    (1000u32.saturating_mul(count) / 60).clamp(16, 1000)
}

/// Target frame interval (ms) for live window previews:
/// `min(120, display_refresh_hz) / visible_window_count` FPS, with a 4 FPS (`250 ms`) floor.
pub fn window_capture_interval_ms(visible_window_count: usize, display_refresh_mhz: i32) -> u32 {
    let count = visible_window_count.max(1) as u32;
    let refresh_hz = if display_refresh_mhz >= 1000 {
        ((display_refresh_mhz + 500) / 1000).clamp(30, 360) as u32
    } else {
        60
    };
    let budget_fps = 120u32.min(refresh_hz);
    (1000u32.saturating_mul(count) / budget_fps).clamp(8, 250)
}

/// Computes a locked outer dialog size (`dialog_width`, `body_height`) and harmonious
/// per-tab card metrics for both `Screens` and `Windows` across any display/window counts.
pub fn compute_session_layout(
    monitor_count: usize,
    window_count: usize,
    monitor_width: i32,
    monitor_height: i32,
) -> PickerSessionLayout {
    let mon_w = monitor_width.max(800);
    let mon_h = monitor_height.max(600);
    let max_dialog_w = ((f64::from(mon_w) * 0.80) as i32).clamp(520, 860);
    let max_body_h = (mon_h - 270).clamp(280, 500);

    let has_screens = monitor_count > 0;
    let has_windows = window_count > 0;

    // 1. Choose a single locked outer dialog width accommodating whichever tab needs more columns.
    let screen_desired_cols = match monitor_count {
        0 | 1 => 1usize,
        2 => 2usize,
        _ => 3usize,
    };
    let window_desired_cols = match window_count {
        0 | 1 => 1usize,
        2..=4 => 2usize,
        _ => 3usize,
    };
    let peak_cols = match (has_screens, has_windows) {
        (true, true) => screen_desired_cols.max(window_desired_cols),
        (true, false) => screen_desired_cols,
        (false, true) => window_desired_cols,
        (false, false) => 1,
    };

    let mut max_cols = peak_cols.max(1);
    let min_card_w = 216;
    while max_cols > 1 {
        let needed = OUTER_PAD_X
            + SCROLLBAR_WIDTH
            + (max_cols as i32) * min_card_w
            + ((max_cols as i32) - 1) * CARD_SPACING;
        if needed <= max_dialog_w {
            break;
        }
        max_cols -= 1;
    }

    let ideal_dialog_w = match max_cols {
        1 => {
            if has_screens {
                560
            } else {
                520
            }
        }
        2 => 652,
        _ => 820,
    };
    let dialog_width = ideal_dialog_w.min(max_dialog_w).max(500);
    let inner_width = (dialog_width - OUTER_PAD_X).max(440);

    // 2. Compute each tab's card sizing inside the exact same locked `inner_width`.
    // Keep the same columns and card sizes when filtering hides the scrollbar.
    let grid_width = inner_width - SCROLLBAR_WIDTH;
    let screens = build_screens_metrics(monitor_count, grid_width, max_cols);
    let windows = build_windows_metrics(window_count, grid_width, max_cols);

    // 3. Compute each tab's natural body height and lock `body_height` once for both tabs.
    let screens_nat_h = if has_screens {
        natural_tab_height(monitor_count, screens)
    } else {
        0
    };
    let windows_nat_h = if has_windows {
        natural_tab_height(window_count, windows)
    } else {
        0
    };

    let body_height = screens_nat_h.max(windows_nat_h).clamp(280, max_body_h);

    // Re-evaluate vertical centering now that `body_height` is locked.
    let mut screens_final = screens;
    screens_final.center_vertically = screens_nat_h <= body_height;
    let mut windows_final = windows;
    windows_final.center_vertically = !windows.show_search_bar && windows_nat_h <= body_height;

    // On a single-monitor tab inside a tall dual-tab frame (e.g. 1 screen + 13 windows),
    // scale the single hero monitor preview up gracefully so it fills the canvas cleanly.
    if has_screens && monitor_count == 1 && body_height >= 390 {
        let hero_card_w = (inner_width - 120).clamp(440, 560);
        let hero_prev_w = hero_card_w - CARD_PAD_X;
        let max_prev_h = (body_height - CARD_FOOTER_HEIGHT - 28).clamp(220, 310);
        let hero_prev_h = ((f64::from(hero_prev_w) * 0.5625).round() as i32).min(max_prev_h);
        screens_final.card_width = hero_card_w;
        screens_final.preview_width = hero_prev_w;
        screens_final.preview_height = hero_prev_h;
    }

    // Similarly, if the Windows tab has only 1 window inside a wide dual-tab frame,
    // give it a balanced centered hero card.
    if has_windows && window_count == 1 && body_height >= 360 {
        let hero_card_w = (inner_width - 160).clamp(420, 520);
        let hero_prev_w = hero_card_w - CARD_PAD_X;
        let max_prev_h = (body_height - CARD_FOOTER_HEIGHT - 28).clamp(210, 290);
        let hero_prev_h = ((f64::from(hero_prev_w) * 0.58).round() as i32).min(max_prev_h);
        windows_final.card_width = hero_card_w;
        windows_final.preview_width = hero_prev_w;
        windows_final.preview_height = hero_prev_h;
    }

    PickerSessionLayout {
        dialog_width,
        inner_width,
        body_height,
        screens: screens_final,
        windows: windows_final,
    }
}

fn build_screens_metrics(
    monitor_count: usize,
    inner_width: i32,
    max_cols: usize,
) -> TabGridMetrics {
    let show_arrangement_map = monitor_count >= 2;
    let columns = match monitor_count {
        0 | 1 => 1,
        2 => 2.min(max_cols),
        _ => 3.min(max_cols),
    };
    let max_card_for_cols =
        (inner_width - ((columns as i32) - 1) * CARD_SPACING) / (columns as i32);
    let card_width = match columns {
        1 => max_card_for_cols.clamp(420, 500),
        2 => max_card_for_cols.clamp(240, 380),
        _ => max_card_for_cols.clamp(216, 260),
    };
    let preview_width = (card_width - CARD_PAD_X).max(180);
    let preview_height = ((f64::from(preview_width) * 0.5625).round() as i32).clamp(118, 280);

    TabGridMetrics {
        columns,
        card_width,
        preview_width,
        preview_height,
        card_spacing: CARD_SPACING,
        center_vertically: true,
        show_arrangement_map,
        show_search_bar: false,
    }
}

fn build_windows_metrics(window_count: usize, inner_width: i32, max_cols: usize) -> TabGridMetrics {
    let show_search_bar = window_count >= 5;
    let columns = match window_count {
        0 | 1 => 1,
        2..=4 => 2.min(max_cols),
        _ => 3.min(max_cols),
    };
    let max_card_for_cols =
        (inner_width - ((columns as i32) - 1) * CARD_SPACING) / (columns as i32);
    let card_width = match columns {
        1 => max_card_for_cols.clamp(400, 480),
        2 => max_card_for_cols.clamp(250, 356),
        _ => max_card_for_cols.clamp(216, 256),
    };
    let preview_width = (card_width - CARD_PAD_X).max(180);
    let preview_height = ((f64::from(preview_width) * 0.58).round() as i32).clamp(118, 260);

    TabGridMetrics {
        columns,
        card_width,
        preview_width,
        preview_height,
        card_spacing: CARD_SPACING,
        center_vertically: !show_search_bar,
        show_arrangement_map: false,
        show_search_bar,
    }
}

fn natural_tab_height(item_count: usize, m: TabGridMetrics) -> i32 {
    let cols = m.columns.max(1);
    let rows = item_count.max(1).div_ceil(cols) as i32;
    let card_h = m.preview_height + CARD_FOOTER_HEIGHT;
    let grid_h = rows * card_h + (rows - 1).max(0) * m.card_spacing;
    let extra = if m.show_arrangement_map {
        ARRANGEMENT_BLOCK_HEIGHT
    } else if m.show_search_bar {
        SEARCH_BLOCK_HEIGHT
    } else {
        0
    };
    grid_h + extra + 8
}

/// Normalized clickable rectangle inside the Multi-Monitor Arrangement Diagram.
#[derive(Debug, Clone, PartialEq)]
pub struct ArrangementRect {
    pub monitor_id: usize,
    pub display_number: usize,
    pub connector: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl ArrangementRect {
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

/// Projects physical/logical multi-monitor coordinates cleanly into a padded canvas rectangle.
/// Falls back to an even horizontal strip when Wayland logical coordinates are unavailable.
pub fn compute_arrangement_rects(
    monitors: &[MonitorSource],
    canvas_w: f64,
    canvas_h: f64,
    pad: f64,
) -> Vec<ArrangementRect> {
    if monitors.is_empty() || canvas_w <= pad * 2.0 || canvas_h <= pad * 2.0 {
        return Vec::new();
    }

    let raw_boxes: Vec<(f64, f64, f64, f64)> = if monitors.iter().all(|m| {
        m.wayland
            .as_ref()
            .is_some_and(|w| w.logical_width > 0 && w.logical_height > 0)
    }) {
        monitors
            .iter()
            .map(|m| {
                let w = m.wayland.as_ref().unwrap();
                (
                    f64::from(w.logical_x),
                    f64::from(w.logical_y),
                    f64::from(w.logical_width),
                    f64::from(w.logical_height),
                )
            })
            .collect()
    } else {
        // Synthetic side-by-side 16:9 arrangement when Wayland geometry isn't present.
        monitors
            .iter()
            .enumerate()
            .map(|(idx, _)| ((idx as f64) * 1920.0, 0.0, 1920.0, 1080.0))
            .collect()
    };

    let min_x = raw_boxes.iter().map(|b| b.0).fold(f64::INFINITY, f64::min);
    let min_y = raw_boxes.iter().map(|b| b.1).fold(f64::INFINITY, f64::min);
    let max_x = raw_boxes
        .iter()
        .map(|b| b.0 + b.2)
        .fold(f64::NEG_INFINITY, f64::max);
    let max_y = raw_boxes
        .iter()
        .map(|b| b.1 + b.3)
        .fold(f64::NEG_INFINITY, f64::max);

    let total_w = (max_x - min_x).max(1.0);
    let total_h = (max_y - min_y).max(1.0);

    let avail_w = (canvas_w - 2.0 * pad).max(1.0);
    let avail_h = (canvas_h - 2.0 * pad).max(1.0);
    let scale = (avail_w / total_w).min(avail_h / total_h);

    let scaled_w = total_w * scale;
    let scaled_h = total_h * scale;
    let offset_x = (canvas_w - scaled_w) * 0.5;
    let offset_y = (canvas_h - scaled_h) * 0.5;

    let gap_inset = 2.5;
    monitors
        .iter()
        .zip(raw_boxes.iter())
        .map(|(mon, &(bx, by, bw, bh))| {
            let rx = offset_x + (bx - min_x) * scale + gap_inset;
            let ry = offset_y + (by - min_y) * scale + gap_inset;
            let rw = (bw * scale - 2.0 * gap_inset).max(24.0);
            let rh = (bh * scale - 2.0 * gap_inset).max(18.0);
            ArrangementRect {
                monitor_id: mon.id,
                display_number: mon.display_number,
                connector: mon.connector.clone(),
                x: rx,
                y: ry,
                w: rw,
                h: rh,
            }
        })
        .collect()
}

/// Hit-test a pointer position inside the mini multi-monitor arrangement diagram.
pub fn hit_test_arrangement(rects: &[ArrangementRect], px: f64, py: f64) -> Option<usize> {
    rects
        .iter()
        .find(|r| r.contains(px, py))
        .map(|r| r.monitor_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{ParsedSources, WaylandOutputInfo};

    #[test]
    fn overflowing_grids_leave_the_full_scrollbar_target_clear() {
        for width in [800, 900, 920, 1024, 1920] {
            let layout = compute_session_layout(12, 60, width, 720);
            for grid in [layout.screens, layout.windows] {
                let cols = grid.columns as i32;
                let used = cols * grid.card_width + (cols - 1) * grid.card_spacing;
                assert!(used + SCROLLBAR_WIDTH <= layout.inner_width);
            }
        }
    }

    #[test]
    fn dual_tab_one_screen_and_many_windows_locks_single_outer_geometry() {
        let layout = compute_session_layout(1, 13, 1920, 1080);
        assert_eq!(layout.screens.columns, 1);
        assert_eq!(layout.windows.columns, 3);
        assert!(!layout.screens.show_arrangement_map);
        assert!(layout.windows.show_search_bar);
        // Single screen gets a generous centered hero card inside the locked tall dual-tab frame
        assert!(layout.screens.card_width >= 480);
        assert!(layout.screens.center_vertically);
        assert!(layout.screens.preview_height + CARD_FOOTER_HEIGHT <= layout.body_height);
        assert!(layout.dialog_width <= 860);
    }

    #[test]
    fn dual_tab_multi_monitor_and_few_windows_balances_both_tabs() {
        let layout = compute_session_layout(2, 2, 1920, 1080);
        assert_eq!(layout.screens.columns, 2);
        assert_eq!(layout.windows.columns, 2);
        assert!(layout.screens.show_arrangement_map);
        assert!(!layout.windows.show_search_bar);
        assert!(layout.screens.center_vertically);
        assert!(layout.windows.center_vertically);
        assert!(layout.screens.card_width * 2 + CARD_SPACING <= layout.inner_width);
        assert!(layout.windows.card_width * 2 + CARD_SPACING <= layout.inner_width);
    }

    #[test]
    fn single_screen_only_uses_compact_dialog_without_arrangement_map() {
        let layout = compute_session_layout(1, 0, 1920, 1080);
        assert_eq!(layout.screens.columns, 1);
        assert!(!layout.screens.show_arrangement_map);
        assert!(layout.dialog_width <= 560);
        assert!(layout.screens.preview_width >= 400);
    }

    #[test]
    fn windows_only_scales_cleanly_for_small_and_large_counts() {
        let small = compute_session_layout(0, 2, 1920, 1080);
        assert_eq!(small.windows.columns, 2);
        assert!(!small.windows.show_search_bar);
        assert!(small.dialog_width <= 660);

        let large = compute_session_layout(0, 10, 1920, 1080);
        assert_eq!(large.windows.columns, 3);
        assert!(large.windows.show_search_bar);
        assert!(large.dialog_width <= 860);
    }

    #[test]
    fn arrangement_rects_handle_negative_offsets_and_hit_testing() {
        let mut parsed = ParsedSources::parse_xdpw_stdin(
            "Monitor: DP-1 Left (DP-1)\nMonitor: HDMI-A-2 Right (HDMI-A-2)\n",
        );
        parsed.enrich_monitors(&[
            WaylandOutputInfo {
                name: "DP-1".into(),
                logical_x: -1920,
                logical_y: 120,
                logical_width: 1920,
                logical_height: 1080,
                ..Default::default()
            },
            WaylandOutputInfo {
                name: "HDMI-A-2".into(),
                logical_x: 0,
                logical_y: 0,
                logical_width: 2560,
                logical_height: 1440,
                ..Default::default()
            },
        ]);

        let rects = compute_arrangement_rects(&parsed.monitors, 520.0, 96.0, 8.0);
        assert_eq!(rects.len(), 2);
        assert!(rects[0].x < rects[1].x);
        assert!(rects[0].w < rects[1].w);

        let cx0 = rects[0].x + rects[0].w * 0.5;
        let cy0 = rects[0].y + rects[0].h * 0.5;
        assert_eq!(
            hit_test_arrangement(&rects, cx0, cy0),
            Some(rects[0].monitor_id)
        );

        let cx1 = rects[1].x + rects[1].w * 0.5;
        let cy1 = rects[1].y + rects[1].h * 0.5;
        assert_eq!(
            hit_test_arrangement(&rects, cx1, cy1),
            Some(rects[1].monitor_id)
        );
        assert_eq!(hit_test_arrangement(&rects, 0.0, 0.0), None);
    }

    #[test]
    fn screen_capture_interval_scales_as_60_divided_by_screen_count() {
        assert_eq!(screen_capture_interval_ms(0), 16);
        assert_eq!(screen_capture_interval_ms(1), 16); // 60 FPS
        assert_eq!(screen_capture_interval_ms(2), 33); // 30 FPS
        assert_eq!(screen_capture_interval_ms(3), 50); // 20 FPS
        assert_eq!(screen_capture_interval_ms(4), 66); // 15 FPS
        assert_eq!(screen_capture_interval_ms(6), 100); // 10 FPS
    }

    #[test]
    fn window_capture_interval_starts_at_120_capped_to_display_refresh() {
        // 144 Hz display caps budget at 120 FPS
        assert_eq!(window_capture_interval_ms(1, 144_000), 8); // 120 FPS
        assert_eq!(window_capture_interval_ms(2, 144_000), 16); // 60 FPS
        assert_eq!(window_capture_interval_ms(4, 144_000), 33); // 30 FPS
        assert_eq!(window_capture_interval_ms(10, 144_000), 83); // 12 FPS
        assert_eq!(window_capture_interval_ms(40, 144_000), 250); // 4 FPS floor

        // 60 Hz display caps budget at 60 FPS
        assert_eq!(window_capture_interval_ms(1, 60_000), 16); // 60 FPS
        assert_eq!(window_capture_interval_ms(2, 60_000), 33); // 30 FPS
        assert_eq!(window_capture_interval_ms(4, 60_000), 66); // 15 FPS
        assert_eq!(window_capture_interval_ms(20, 60_000), 250); // 4 FPS floor

        // Unknown refresh falls back to 60 Hz
        assert_eq!(window_capture_interval_ms(1, 0), 16);
    }
}
