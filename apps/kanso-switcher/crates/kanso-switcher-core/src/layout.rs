use crate::config::SwitcherConfig;
use crate::model::WindowEntry;
use serde::Serialize;

/// Extra horizontal padding + border inside each card container (left + right combined:
/// 8px padding + 1px border on each side).
pub const CARD_PADDING_X_PX: i32 = 18;
/// Extra horizontal padding inside the outer switcher frame (left + right combined).
pub const FRAME_PADDING_X_PX: i32 = 36;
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
        max_viewport_width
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
}
