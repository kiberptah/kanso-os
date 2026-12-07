use crate::protocol::{MonitorSource, SourceTab};
use serde::{Deserialize, Serialize};

/// Computed responsive dialog and preview-card grid metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickerGridLayout {
    pub columns: usize,
    pub card_width: i32,
    pub preview_width: i32,
    pub preview_height: i32,
    pub card_spacing: i32,
    pub dialog_width: i32,
    pub max_scroll_height: i32,
    pub show_arrangement_map: bool,
    pub show_search_bar: bool,
}

/// Computes balanced Acrylic grid geometry for screens or windows, safely clamped to monitor bounds.
pub fn compute_grid_layout(
    active_tab: SourceTab,
    item_count: usize,
    total_window_count: usize,
    monitor_count: usize,
    monitor_width: i32,
    monitor_height: i32,
) -> PickerGridLayout {
    let mon_w = monitor_width.max(800);
    let mon_h = monitor_height.max(600);
    let max_dialog_w = ((f64::from(mon_w) * 0.80) as i32).clamp(520, 860);
    let card_spacing = 12;
    let outer_pad_x = 44; // 22px start + 22px end

    let show_arrangement_map = active_tab == SourceTab::Screens && monitor_count >= 2;
    let show_search_bar = active_tab == SourceTab::Windows && total_window_count >= 5;

    let (columns, ideal_card_w, aspect_h_ratio) = match active_tab {
        SourceTab::Screens => match item_count {
            0 | 1 => (1usize, 460i32, 0.58f64),
            2 => (2usize, 280i32, 0.58f64),
            _ => (3usize, 240i32, 0.58f64),
        },
        SourceTab::Windows => match item_count {
            0 | 1 => (1usize, 420i32, 0.60f64),
            2..=4 => (2usize, 272i32, 0.60f64),
            _ => (3usize, 244i32, 0.60f64),
        },
    };

    // Ensure requested columns fit comfortably inside max_dialog_w; step down columns on small monitors.
    let mut cols = columns.max(1);
    let min_card_w = 212;
    while cols > 1 {
        let needed = outer_pad_x + (cols as i32) * min_card_w + ((cols as i32) - 1) * card_spacing;
        if needed <= max_dialog_w {
            break;
        }
        cols -= 1;
    }

    let max_card_for_cols =
        (max_dialog_w - outer_pad_x - ((cols as i32) - 1) * card_spacing) / (cols as i32);
    let card_width = ideal_card_w.min(max_card_for_cols).max(min_card_w);
    let preview_width = (card_width - 16).max(180);
    let preview_height =
        ((f64::from(preview_width) * aspect_h_ratio).round() as i32).clamp(112, 266);

    let natural_dialog_w =
        outer_pad_x + (cols as i32) * card_width + ((cols as i32) - 1) * card_spacing;
    let dialog_width = natural_dialog_w.clamp(500, max_dialog_w);

    let chrome_reserve = if show_arrangement_map { 320 } else { 220 };
    let max_scroll_height = (mon_h - chrome_reserve).clamp(240, 520);

    PickerGridLayout {
        columns: cols,
        card_width,
        preview_width,
        preview_height,
        card_spacing,
        dialog_width,
        max_scroll_height,
        show_arrangement_map,
        show_search_bar,
    }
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
    fn single_screen_uses_centered_hero_card_without_arrangement_map() {
        let layout = compute_grid_layout(SourceTab::Screens, 1, 0, 1, 1920, 1080);
        assert_eq!(layout.columns, 1);
        assert!(!layout.show_arrangement_map);
        assert!(!layout.show_search_bar);
        assert!(layout.preview_width >= 400);
    }

    #[test]
    fn multi_monitor_enables_arrangement_map_and_side_by_side_grid() {
        let layout = compute_grid_layout(SourceTab::Screens, 2, 0, 2, 1920, 1080);
        assert_eq!(layout.columns, 2);
        assert!(layout.show_arrangement_map);
        assert!(layout.dialog_width <= 860);
    }

    #[test]
    fn large_window_list_enables_three_columns_and_search_bar() {
        let layout = compute_grid_layout(SourceTab::Windows, 8, 8, 1, 1920, 1080);
        assert_eq!(layout.columns, 3);
        assert!(layout.show_search_bar);
        assert!(layout.dialog_width <= 860);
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
}
