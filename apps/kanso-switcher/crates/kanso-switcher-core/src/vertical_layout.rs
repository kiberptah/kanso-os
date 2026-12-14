use crate::config::SwitcherConfig;
use crate::model::WindowEntry;
use serde::Serialize;

/// Vertical padding + border inside each row card (6px top + 6px bottom + 1px top/bottom border).
pub const VERTICAL_ROW_PADDING_Y_PX: i32 = 14;
/// Horizontal padding + border of the outer frame (12px left + 12px right + 1px left/right border).
pub const VERTICAL_FRAME_CHROME_X_PX: i32 = 26;
/// Vertical padding + border of the outer frame when not scrolling (12px top + 12px bottom + 2px border).
pub const VERTICAL_FRAME_CHROME_Y_NO_SCROLL_PX: i32 = 26;
/// Vertical padding + border of the outer frame when scrolling (8px top + 8px bottom + 2px border).
pub const VERTICAL_FRAME_CHROME_Y_SCROLL_PX: i32 = 18;
/// Height of each top/bottom scroll indicator button bar when scrolling is active.
pub const VERTICAL_NAV_BAR_HEIGHT_PX: i32 = 34;
/// Vertical gap between each top/bottom nav button and the scroll viewport.
pub const VERTICAL_NAV_GAP_PX: i32 = 4;
/// Combined vertical reserve for top + bottom arrow bars and their gaps when scrolling.
pub const VERTICAL_NAV_TOTAL_RESERVE_Y_PX: i32 =
    (VERTICAL_NAV_BAR_HEIGHT_PX + VERTICAL_NAV_GAP_PX) * 2;
/// Minimum fixed outer panel width.
pub const MIN_VERTICAL_PANEL_WIDTH_PX: i32 = 320;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VerticalRowLayout {
    pub preview_size: i32,
    pub icon_size: i32,
    pub row_height: i32,
    pub y_offset: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerticalListLayout {
    pub rows: Vec<VerticalRowLayout>,
    pub panel_width: i32,
    pub viewport_width: i32,
    pub content_height: i32,
    pub viewport_height: i32,
    pub max_panel_height: i32,
    pub panel_height: i32,
    pub needs_scroll: bool,
}

/// Compute the full vertical switcher geometry on a monitor of size
/// `(monitor_width_px, monitor_height_px)`.
///
/// Guarantees:
/// - `panel_width` is strictly fixed (independent of window count or title lengths),
///   only clamped to fit inside the monitor with horizontal margin.
/// - `panel_height <= max_panel_height`, where `max_panel_height` is at most
///   `floor(monitor_height_px * cfg.vertical_max_height_ratio)` (default 60%).
/// - Every row pairs a square preview of size `cfg.vertical_icon_size_px` alongside
///   an icon of the exact same size (`72px` default = 2× horizontal `36px`).
pub fn compute_vertical_layout(
    windows: &[WindowEntry],
    monitor_width_px: i32,
    monitor_height_px: i32,
    cfg: &SwitcherConfig,
) -> VerticalListLayout {
    let mon_w = monitor_width_px.max(640);
    let mon_h = monitor_height_px.max(480);

    let panel_width = cfg.vertical_width_px.clamp(
        MIN_VERTICAL_PANEL_WIDTH_PX,
        (mon_w - 48).max(MIN_VERTICAL_PANEL_WIDTH_PX),
    );
    let viewport_width = (panel_width - VERTICAL_FRAME_CHROME_X_PX).max(200);

    let icon_size = cfg.vertical_icon_size_px.clamp(32, 128);
    let preview_size = icon_size;
    let row_height = icon_size + VERTICAL_ROW_PADDING_Y_PX;
    let row_spacing = cfg.vertical_row_spacing_px.clamp(2, 24);

    let max_panel_height = ((f64::from(mon_h) * cfg.vertical_max_height_ratio).floor() as i32)
        .clamp(
            row_height + VERTICAL_FRAME_CHROME_Y_NO_SCROLL_PX,
            mon_h - 32,
        );

    let mut rows = Vec::with_capacity(windows.len());
    let mut cursor_y = 0i32;

    for idx in 0..windows.len() {
        if idx > 0 {
            cursor_y += row_spacing;
        }
        rows.push(VerticalRowLayout {
            preview_size,
            icon_size,
            row_height,
            y_offset: cursor_y,
        });
        cursor_y += row_height;
    }

    let content_height = cursor_y;
    let natural_panel_height = content_height + VERTICAL_FRAME_CHROME_Y_NO_SCROLL_PX;
    let needs_scroll = natural_panel_height > max_panel_height;

    let (viewport_height, panel_height) = if needs_scroll {
        let scroll_chrome = VERTICAL_FRAME_CHROME_Y_SCROLL_PX + VERTICAL_NAV_TOTAL_RESERVE_Y_PX;
        let vp_h = (max_panel_height - scroll_chrome).max(row_height);
        (vp_h, (vp_h + scroll_chrome).min(max_panel_height))
    } else {
        let vp_h = content_height.max(row_height);
        (vp_h, vp_h + VERTICAL_FRAME_CHROME_Y_NO_SCROLL_PX)
    };

    VerticalListLayout {
        rows,
        panel_width,
        viewport_width,
        content_height,
        viewport_height,
        max_panel_height,
        panel_height,
        needs_scroll,
    }
}

/// Compute the target vertical scroll offset that keeps the selected row cleanly
/// visible and centered inside the vertical viewport when scrolling is active.
pub fn scroll_offset_for_row(layout: &VerticalListLayout, selected: usize) -> f64 {
    if !layout.needs_scroll {
        return 0.0;
    }
    let Some(row) = layout.rows.get(selected) else {
        return 0.0;
    };
    let max_scroll = f64::from((layout.content_height - layout.viewport_height).max(0));
    if selected == 0 {
        return 0.0;
    }
    if selected + 1 >= layout.rows.len() {
        return max_scroll;
    }
    let row_center = f64::from(row.y_offset) + f64::from(row.row_height) * 0.5;
    (row_center - f64::from(layout.viewport_height) * 0.5).clamp(0.0, max_scroll)
}

/// Count how many rows extend past the top and bottom edges of the visible vertical viewport.
/// `intervals` contains `(row_top, row_bottom)` coordinates in list space.
pub fn compute_vertical_overflow_counts(
    intervals: &[(f64, f64)],
    view_top: f64,
    view_height: f64,
    total_height: f64,
) -> (usize, usize) {
    if intervals.is_empty() || view_height <= 1.0 || total_height <= view_height + 1.0 {
        return (0, 0);
    }

    let view_bottom = view_top + view_height;
    let edge_tol = 4.0;

    let top_count = if view_top <= 1.0 {
        0
    } else {
        intervals
            .iter()
            .filter(|&&(top, _)| top < view_top - edge_tol)
            .count()
    };

    let bottom_count = if view_bottom >= total_height - 1.0 {
        0
    } else {
        intervals
            .iter()
            .filter(|&&(_, bottom)| bottom > view_bottom + edge_tol)
            .count()
    };

    (top_count, bottom_count)
}

/// Compute the vertical baseline Y coordinate (in title DrawingArea coordinates) that centers
/// a single-line window title vertically using the primary UI font's reference metrics.
pub fn vertical_title_baseline(area_height: f64, ref_height: f64, ref_baseline: f64) -> f64 {
    ((area_height - ref_height) * 0.5 + ref_baseline).round()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WindowGeometry;

    fn sample_win(id: i64, title: &str) -> WindowEntry {
        WindowEntry {
            id,
            app_id: format!("app-{id}"),
            title: title.to_string(),
            output_id: 1,
            output_name: "HDMI-A-2".to_string(),
            geometry: WindowGeometry {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1080.0,
            },
            last_focus_timestamp: id as u64,
            activated: id == 0,
            minimized: false,
            sticky: false,
            fullscreen: false,
            wset_index: 1,
            icon_name: None,
        }
    }

    #[test]
    fn enforces_fixed_width_regardless_of_window_count_or_titles() {
        let cfg = SwitcherConfig::default();
        let one_short = vec![sample_win(1, "A")];
        let many_long: Vec<WindowEntry> = (0..15)
            .map(|i| sample_win(i, &"Very Long Window Title ".repeat(12)))
            .collect();

        let l1 = compute_vertical_layout(&one_short, 1920, 1080, &cfg);
        let l2 = compute_vertical_layout(&many_long, 1920, 1080, &cfg);

        assert_eq!(l1.panel_width, cfg.vertical_width_px);
        assert_eq!(l2.panel_width, cfg.vertical_width_px);
        assert_eq!(l1.viewport_width, l2.viewport_width);
    }

    #[test]
    fn preview_matches_double_sized_icon() {
        let cfg = SwitcherConfig::default();
        let wins = vec![sample_win(1, "Foot"), sample_win(2, "Firefox")];
        let layout = compute_vertical_layout(&wins, 1920, 1080, &cfg);

        assert_eq!(layout.rows.len(), 2);
        for row in &layout.rows {
            assert_eq!(row.icon_size, 72);
            assert_eq!(row.preview_size, row.icon_size);
            assert_eq!(row.row_height, 72 + VERTICAL_ROW_PADDING_Y_PX);
        }
    }

    #[test]
    fn never_exceeds_max_height_ratio_of_vertical_screen_space() {
        let cfg = SwitcherConfig::default();
        for &(mw, mh) in &[(1366, 768), (1920, 1080), (2560, 1440), (3840, 2160)] {
            let max_allowed = (f64::from(mh) * cfg.vertical_max_height_ratio).floor() as i32;
            for count in 1..=24 {
                let wins: Vec<WindowEntry> = (0..count)
                    .map(|i| sample_win(i, &format!("Window {i}")))
                    .collect();
                let layout = compute_vertical_layout(&wins, mw, mh, &cfg);
                assert!(
                    layout.panel_height <= max_allowed,
                    "panel_height {} exceeded max ratio ({}) on {}x{} with {} windows",
                    layout.panel_height,
                    max_allowed,
                    mw,
                    mh,
                    count
                );
                assert_eq!(layout.max_panel_height, max_allowed);
            }
        }
    }

    #[test]
    fn engages_scroll_only_when_exceeding_max_height() {
        let cfg = SwitcherConfig::default();
        // On 1080p (60% = 648px):
        // 6 rows = 6*86 + 5*6 + 26 = 572 <= 648 -> no scroll
        let six: Vec<WindowEntry> = (0..6).map(|i| sample_win(i, "W")).collect();
        let l6 = compute_vertical_layout(&six, 1920, 1080, &cfg);
        assert!(!l6.needs_scroll);
        assert_eq!(l6.panel_height, 572);

        // 7 rows = 7*86 + 6*6 + 26 = 664 > 648 -> scroll engaged, capped at 648
        let seven: Vec<WindowEntry> = (0..7).map(|i| sample_win(i, "W")).collect();
        let l7 = compute_vertical_layout(&seven, 1920, 1080, &cfg);
        assert!(l7.needs_scroll);
        assert_eq!(l7.panel_height, 648);
        assert_eq!(l7.viewport_height, 554);
        assert_eq!(scroll_offset_for_row(&l7, 0), 0.0);
        assert!(scroll_offset_for_row(&l7, 6) > 0.0);
    }

    #[test]
    fn overflow_counts_track_hidden_rows_at_top_middle_and_bottom() {
        // 8 rows of height 86, spacing 6 -> step 92
        let intervals: Vec<(f64, f64)> = (0..8)
            .map(|i| {
                let top = (i * 92) as f64;
                (top, top + 86.0)
            })
            .collect();
        let total = 7.0 * 92.0 + 86.0; // 730.0
        let view_h = 446.0;

        // At top: 0 hidden above, rows 4 (bot 454), 5, 6, 7 extend past 446 -> 4 below
        assert_eq!(
            compute_vertical_overflow_counts(&intervals, 0.0, view_h, total),
            (0, 4)
        );
        // Scrolled to middle (view_top = 140, view_bottom = 586):
        // rows 0 (top 0) & 1 (top 92) above; rows 6 (bot 638) & 7 (bot 730) below
        assert_eq!(
            compute_vertical_overflow_counts(&intervals, 140.0, view_h, total),
            (2, 2)
        );
        // At bottom (view_top = 284, view_bottom = 730):
        // rows 0, 1, 2, 3 have top < 280 -> 4 above, 0 below
        assert_eq!(
            compute_vertical_overflow_counts(&intervals, total - view_h, view_h, total),
            (4, 0)
        );
    }

    #[test]
    fn title_baseline_centers_reference_metrics() {
        // area_height = 72, ref_height = 22, ref_baseline = 17
        // top = (72 - 22) / 2 = 25 -> baseline = 42
        let bl = vertical_title_baseline(72.0, 22.0, 17.0);
        assert_eq!(bl, 42.0);
        let y = bl - 17.0;
        assert_eq!(y, 25.0);
        assert_eq!(72.0 - (y + 22.0), 25.0);
    }
}
