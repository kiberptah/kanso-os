use crate::config::SwitcherConfig;
use crate::model::WindowEntry;
use serde::Serialize;

/// Extra horizontal padding + border inside each card container (left + right combined:
/// 8px padding + 1px border on each side).
pub const CARD_PADDING_X_PX: i32 = 18;
/// Extra horizontal padding inside the outer switcher frame (left + right combined).
pub const FRAME_PADDING_X_PX: i32 = 36;
/// Horizontal width reserved for the left + right x2 scroll arrow & count columns when scrolling.
pub const SIDE_INDICATOR_RESERVE_X_PX: i32 = 188;
/// Minimum strip width so even a single small window looks balanced.
pub const MIN_STRIP_WIDTH_PX: i32 = 220;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CardLayout {
    pub preview_width: i32,
    pub preview_height: i32,
    pub card_width: i32,
    pub x_offset: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StripLayout {
    pub cards: Vec<CardLayout>,
    pub content_width: i32,
    pub viewport_width: i32,
    pub max_strip_width: i32,
    pub needs_scroll: bool,
}

/// Compute aspect-preserving preview dimensions for one window.
/// All previews share a uniform height (`cfg.preview_height_px`) so the horizontal row
/// aligns along a crisp baseline, while width adapts naturally to the window's aspect ratio
/// clamped to `[cfg.preview_min_width_px, cfg.preview_width_px]`.
pub fn card_preview_size(aspect_ratio: f64, cfg: &SwitcherConfig) -> (i32, i32) {
    let safe_aspect = if aspect_ratio.is_finite() && aspect_ratio > 0.05 {
        aspect_ratio
    } else {
        16.0 / 10.0
    };
    let h = cfg.preview_height_px.max(80);
    let ideal_w = (f64::from(h) * safe_aspect).round() as i32;
    let w = ideal_w.clamp(cfg.preview_min_width_px, cfg.preview_width_px);
    (w, h)
}

/// Compute the full horizontal strip layout for the given windows on a monitor of width
/// `monitor_width_px`.
pub fn compute_strip_layout(
    windows: &[WindowEntry],
    monitor_width_px: i32,
    cfg: &SwitcherConfig,
) -> StripLayout {
    let mon_w = monitor_width_px.max(640);
    let max_strip_width = ((f64::from(mon_w) * cfg.max_visible_width_ratio).round() as i32)
        .clamp(MIN_STRIP_WIDTH_PX, mon_w - 24);
    let max_viewport_width = (max_strip_width - FRAME_PADDING_X_PX).max(160);

    let mut cards = Vec::with_capacity(windows.len());
    let mut cursor_x = 0i32;

    for (idx, win) in windows.iter().enumerate() {
        let (pw, ph) = card_preview_size(win.geometry.aspect_ratio(), cfg);
        let cw = pw + CARD_PADDING_X_PX;
        if idx > 0 {
            cursor_x += cfg.card_spacing_px;
        }
        cards.push(CardLayout {
            preview_width: pw,
            preview_height: ph,
            card_width: cw,
            x_offset: cursor_x,
        });
        cursor_x += cw;
    }

    let content_width = cursor_x;
    let needs_scroll = content_width > max_viewport_width;
    let viewport_width = if needs_scroll {
        (max_viewport_width - SIDE_INDICATOR_RESERVE_X_PX).max(200)
    } else {
        content_width.max(MIN_STRIP_WIDTH_PX - FRAME_PADDING_X_PX)
    };

    StripLayout {
        cards,
        content_width,
        viewport_width,
        max_strip_width,
        needs_scroll,
    }
}

/// Compute the target horizontal scroll offset that keeps the selected card centered
/// inside the horizontal viewport when scrolling is active.
pub fn scroll_offset_for_card(layout: &StripLayout, selected: usize) -> f64 {
    if !layout.needs_scroll {
        return 0.0;
    }
    let Some(card) = layout.cards.get(selected) else {
        return 0.0;
    };
    let card_center = f64::from(card.x_offset) + f64::from(card.card_width) * 0.5;
    let max_scroll = f64::from((layout.content_width - layout.viewport_width).max(0));
    (card_center - f64::from(layout.viewport_width) * 0.5).clamp(0.0, max_scroll)
}

/// Count how many cards lie past the left and right edges of the visible horizontal viewport.
/// `intervals` contains `(card_left, card_right)` coordinates in row space.
pub fn compute_overflow_counts(
    intervals: &[(f64, f64)],
    view_left: f64,
    view_width: f64,
    total_width: f64,
) -> (usize, usize) {
    if intervals.is_empty() || view_width <= 1.0 || total_width <= view_width + 1.0 {
        return (0, 0);
    }

    let view_right = view_left + view_width;
    let edge_tol = 8.0;

    let left_count = if view_left <= 1.0 {
        0
    } else {
        intervals
            .iter()
            .filter(|&&(left, _)| left < view_left - edge_tol)
            .count()
    };

    let right_count = if view_right >= total_width - 1.0 {
        0
    } else {
        intervals
            .iter()
            .filter(|&&(_, right)| right > view_right + edge_tol)
            .count()
    };

    (left_count, right_count)
}

/// Compute the vertical baseline Y coordinate (in `caption_area` coordinates) that centers
/// a single-line caption vertically within the band spanning from `-top_above_area`
/// (e.g. the scrollbar slider's bottom edge above `caption_area`) to
/// `area_height + bottom_below_area` (the window's bottom edge below `caption_area`).
pub fn caption_target_baseline(
    area_height: f64,
    ref_height: f64,
    ref_baseline: f64,
    top_above_area: f64,
    bottom_below_area: f64,
) -> f64 {
    let band_center = (area_height + bottom_below_area - top_above_area) * 0.5;
    (band_center - ref_height * 0.5 + ref_baseline).round()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WindowGeometry;

    fn win_with_size(id: i64, w: f64, h: f64) -> WindowEntry {
        WindowEntry {
            id,
            app_id: "app".into(),
            title: "title".into(),
            output_id: 1,
            output_name: "HDMI-A-1".into(),
            geometry: WindowGeometry {
                x: 0.0,
                y: 0.0,
                width: w,
                height: h,
            },
            last_focus_timestamp: id as u64,
            activated: false,
            minimized: false,
            sticky: false,
            fullscreen: false,
            wset_index: 1,
            icon_name: None,
        }
    }

    #[test]
    fn preview_width_preserves_aspect_within_bounds() {
        let cfg = SwitcherConfig::default();
        // 16:9 widescreen -> clamped at max width 248
        assert_eq!(card_preview_size(1920.0 / 1080.0, &cfg), (248, 148));
        // 4:3 window -> ~197x148
        assert_eq!(card_preview_size(4.0 / 3.0, &cfg), (197, 148));
        // Very narrow tall window -> clamped at min width 120
        assert_eq!(card_preview_size(0.4, &cfg), (120, 148));
    }

    #[test]
    fn strip_enables_scroll_when_many_windows_exceed_monitor_width() {
        let cfg = SwitcherConfig::default();
        let few = vec![
            win_with_size(1, 1920.0, 1080.0),
            win_with_size(2, 800.0, 600.0),
        ];
        let layout_few = compute_strip_layout(&few, 1920, &cfg);
        assert!(!layout_few.needs_scroll);
        assert_eq!(layout_few.cards.len(), 2);

        let many: Vec<WindowEntry> = (0..12).map(|i| win_with_size(i, 1920.0, 1080.0)).collect();
        let layout_many = compute_strip_layout(&many, 1920, &cfg);
        assert!(layout_many.needs_scroll);
        assert!(scroll_offset_for_card(&layout_many, 0) == 0.0);
        assert!(scroll_offset_for_card(&layout_many, 11) > 0.0);
    }

    #[test]
    fn overflow_counts_track_hidden_cards_at_start_middle_and_end() {
        let intervals = vec![
            (0.0, 266.0),
            (280.0, 546.0),
            (560.0, 826.0),
            (840.0, 1106.0),
            (1120.0, 1386.0),
            (1400.0, 1666.0),
        ];
        let total = 1666.0;
        let view_w = 1000.0;

        // At far left: 0 hidden on left, 3 extending past x=1000 on right
        assert_eq!(
            compute_overflow_counts(&intervals, 0.0, view_w, total),
            (0, 3)
        );
        // Scrolled to middle: cards on both sides
        assert_eq!(
            compute_overflow_counts(&intervals, 350.0, view_w, total),
            (2, 2)
        );
        // At far right: 0 hidden on right, 3 extending before x=666 on left
        assert_eq!(
            compute_overflow_counts(&intervals, total - view_w, view_w, total),
            (3, 0)
        );
    }

    #[test]
    fn caption_baseline_centers_between_slider_and_window_bottom() {
        // area_height = 52, slider bottom is 2px above area, window bottom is 1px below area
        // -> total band is [-2, 53] (55px tall), center at y = 25.5.
        // With ref_height = 22 and ref_baseline = 17:
        // top of ref box = 25.5 - 11 = 14.5 -> baseline = 31.5 -> rounded 32.0 (y = 15.0).
        // Distance above ref box: 15 - (-2) = 17px; distance below: 53 - (15 + 22) = 16px.
        let baseline = caption_target_baseline(52.0, 22.0, 17.0, 2.0, 1.0);
        assert_eq!(baseline, 32.0);
        let y = baseline - 17.0;
        let gap_top = y - (-2.0);
        let gap_bottom = (52.0 + 1.0) - (y + 22.0);
        assert!((gap_top - gap_bottom).abs() <= 1.0);

        // Without scrollbar: band is [0, 53], center at 26.5 -> baseline 33.0 (y = 16.0).
        let baseline_no_scroll = caption_target_baseline(52.0, 22.0, 17.0, 0.0, 1.0);
        assert_eq!(baseline_no_scroll, 33.0);
        let y_no_scroll = baseline_no_scroll - 17.0;
        let gap_top_ns = y_no_scroll;
        let gap_bottom_ns = (52.0 + 1.0) - (y_no_scroll + 22.0);
        assert!((gap_top_ns - gap_bottom_ns).abs() <= 1.0);
    }
}
