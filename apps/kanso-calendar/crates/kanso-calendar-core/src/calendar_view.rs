use crate::calendar::{step_month, CivilDate};

/// Active zoom level of the calendar date canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalendarZoom {
    Days,
    Months,
    Years,
}

/// Logical rectangle in CSS pixels inside the calendar canvas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl CanvasRect {
    /// Position a text layout by its visible ink, including glyph bearings.
    pub fn centered_origin(self, ink: CanvasRect) -> (f64, f64) {
        (
            self.x + (self.w - ink.w) * 0.5 - ink.x,
            self.y + (self.h - ink.h) * 0.5 - ink.y,
        )
    }

    pub fn contains(self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// Smooth month prominence bracket around a continuous `scroll_row`.
///
/// `scroll_row` satisfies `prev_anchor <= scroll_row < next_anchor`, where
/// `blend` smoothly transitions from `0.0` (purely `prev_ym`) to `1.0`
/// (purely `next_ym`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollMonthBracket {
    pub prev_year: i32,
    pub prev_month: u8,
    pub prev_anchor: i64,
    pub next_year: i32,
    pub next_month: u8,
    pub next_anchor: i64,
    /// `0.0` at `prev_anchor` -> `1.0` at `next_anchor`.
    pub blend: f64,
}

impl ScrollMonthBracket {
    /// Returns the dominant month `(year, month)` that should appear in the header.
    pub fn dominant_month(self) -> (i32, u8) {
        if self.blend >= 0.5 {
            (self.next_year, self.next_month)
        } else {
            (self.prev_year, self.prev_month)
        }
    }

    /// Returns smooth prominence in `[0.0, 1.0]` for any `(year, month)` cell.
    ///
    /// At a resting month anchor (`blend == 0.0`), the focal month has prominence `1.0`
    /// and all neighboring months have prominence `0.0`. While scrolling between two
    /// adjacent months, prominence smoothly crossfades from `prev` to `next`.
    pub fn prominence_for(self, year: i32, month: u8) -> f64 {
        if year == self.prev_year && month == self.prev_month {
            1.0 - self.blend
        } else if year == self.next_year && month == self.next_month {
            self.blend
        } else {
            0.0
        }
    }
}

/// Returns the continuous week-row index for `date`.
///
/// Week row `0` starts on Monday 1969-12-29 (Monday-first) or Sunday 1969-12-28 (Sunday-first).
pub fn week_index_of(date: CivilDate, week_starts_on_sunday: bool) -> i64 {
    let offset = if week_starts_on_sunday { 4 } else { 3 };
    (date.days_since_epoch() + offset).div_euclid(7)
}

/// Returns the column (`0..=6`) of `date` within its week row.
pub fn week_col_of(date: CivilDate, week_starts_on_sunday: bool) -> u8 {
    let offset = if week_starts_on_sunday { 4 } else { 3 };
    (date.days_since_epoch() + offset).rem_euclid(7) as u8
}

/// Inverse of [`week_index_of`] + [`week_col_of`]: returns the civil date at `(week_idx, col)`.
pub fn date_for_week_col(week_idx: i64, col: u8, week_starts_on_sunday: bool) -> CivilDate {
    let offset = if week_starts_on_sunday { 4 } else { 3 };
    let z = week_idx * 7 - offset + i64::from(col);
    CivilDate::from_days_since_epoch(z)
}

/// Returns the ISO-8601 week number for a week row using the row's Thursday cell.
pub fn row_iso_week_for_index(week_idx: i64, week_starts_on_sunday: bool) -> u8 {
    let thu_col = if week_starts_on_sunday { 4 } else { 3 };
    date_for_week_col(week_idx, thu_col, week_starts_on_sunday).iso_week()
}

/// Canonical top week-row index for `(year, month)` — the week containing the 1st of that month.
///
/// Resting at `scroll_row = month_anchor_week(y, m, sun) as f64` displays the exact same
/// 6-week (42-day) grid as `build_month_grid(y, m, sun)`.
pub fn month_anchor_week(year: i32, month: u8, week_starts_on_sunday: bool) -> i64 {
    week_index_of(
        CivilDate {
            year,
            month,
            day: 1,
        },
        week_starts_on_sunday,
    )
}

/// Start year of the 12-year picker block containing `year`.
pub fn year_block_start(year: i32) -> i32 {
    year.div_euclid(12) * 12
}

/// Finds the unique pair of consecutive months bracketing `scroll_row`.
pub fn scroll_month_bracket(scroll_row: f64, week_starts_on_sunday: bool) -> ScrollMonthBracket {
    // Seed with the month of the final day of the floor week row (guaranteed close to the bracket).
    let base_week = scroll_row.floor() as i64;
    let seed = date_for_week_col(base_week, 6, week_starts_on_sunday);
    let mut y = seed.year;
    let mut m = seed.month;

    // Step backward while anchor(y, m) > scroll_row.
    while (month_anchor_week(y, m, week_starts_on_sunday) as f64) > scroll_row {
        let (py, pm) = step_month(y, m, -1);
        y = py;
        m = pm;
    }

    // Step forward while anchor(next) <= scroll_row.
    loop {
        let (ny, nm) = step_month(y, m, 1);
        let next_a = month_anchor_week(ny, nm, week_starts_on_sunday);
        if (next_a as f64) <= scroll_row {
            y = ny;
            m = nm;
            continue;
        }
        let prev_a = month_anchor_week(y, m, week_starts_on_sunday);
        let span = (next_a - prev_a).max(1) as f64;
        let blend = ((scroll_row - prev_a as f64) / span).clamp(0.0, 1.0);
        return ScrollMonthBracket {
            prev_year: y,
            prev_month: m,
            prev_anchor: prev_a,
            next_year: ny,
            next_month: nm,
            next_anchor: next_a,
            blend,
        };
    }
}

/// Chooses the target month to magnetically snap to after continuous trackpad scrolling stops.
///
/// Uses a directional momentum bias so even a short deliberate swipe advances cleanly to the
/// next/previous month instead of rubber-banding back.
pub fn snap_month_for_scroll(
    scroll_row: f64,
    last_velocity_rows: f64,
    week_starts_on_sunday: bool,
) -> (i32, u8) {
    let b = scroll_month_bracket(scroll_row, week_starts_on_sunday);
    if last_velocity_rows > 0.04 {
        if b.blend >= 0.16 {
            (b.next_year, b.next_month)
        } else {
            (b.prev_year, b.prev_month)
        }
    } else if last_velocity_rows < -0.04 {
        if b.blend <= 0.84 {
            (b.prev_year, b.prev_month)
        } else {
            (b.next_year, b.next_month)
        }
    } else {
        b.dominant_month()
    }
}

/// Clamps the starting scroll row for very long jumps (e.g. clicking Today from 2 years away)
/// so the glide remains crisp and readable (~2 months of sweep) instead of blurring wildly.
pub fn clamped_glide_start(current_row: f64, target_row: f64) -> f64 {
    let diff = target_row - current_row;
    const MAX_GLIDE_ROWS: f64 = 10.5;
    const CLAMPED_SWEEP_ROWS: f64 = 7.5;
    if diff.abs() <= MAX_GLIDE_ROWS {
        current_row
    } else {
        target_row - diff.signum() * CLAMPED_SWEEP_ROWS
    }
}

/// Quartic ease-out curve (`0.0 -> 1.0`): immediate response with feather-soft deceleration.
pub fn ease_out_quart(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    let inv2 = inv * inv;
    1.0 - inv2 * inv2
}

/// Cubic ease-out curve (`0.0 -> 1.0`) for zoom crossfades.
pub fn ease_out_cubic(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

/// Formats the relative day distance between `selected` and `today` for the calendar footer.
pub fn format_relative_day(selected: CivilDate, today: CivilDate) -> String {
    let diff = selected.days_since_epoch() - today.days_since_epoch();
    match diff {
        0 => "Today".to_string(),
        1 => "Tomorrow".to_string(),
        -1 => "Yesterday".to_string(),
        2..=99 => format!("In {diff} days"),
        -99..=-2 => format!("{} days ago", -diff),
        d if d > 99 => format!("+{d}d"),
        d => format!("{d}d"),
    }
}

/// Pixel geometry & hit-testing metrics shared identically by rendering and input events.
#[derive(Debug, Clone, Copy)]
pub struct CalendarCanvasMetrics {
    pub width: f64,
    pub height: f64,
    pub show_week_numbers: bool,
    pub header_h: f64,
    pub wk_col_w: f64,
    pub grid_x: f64,
    pub grid_y: f64,
    pub grid_w: f64,
    pub grid_h: f64,
    pub col_w: f64,
    pub row_h: f64,
}

impl CalendarCanvasMetrics {
    pub const VISIBLE_ROWS: usize = 6;
    pub const HEADER_HEIGHT: f64 = 26.0;
    pub const WEEK_COL_WIDTH: f64 = 24.0;
    pub const WEEK_COL_GAP: f64 = 6.0;

    pub fn new(width: f64, height: f64, show_week_numbers: bool) -> Self {
        let w = width.max(1.0);
        let h = height.max(1.0);
        let header_h = Self::HEADER_HEIGHT;
        let wk_col_w = if show_week_numbers {
            Self::WEEK_COL_WIDTH
        } else {
            0.0
        };
        let grid_x = if show_week_numbers {
            wk_col_w + Self::WEEK_COL_GAP
        } else {
            0.0
        };
        let grid_y = header_h + 4.0;
        let grid_w = (w - grid_x).max(7.0);
        let grid_h = (h - grid_y).max(6.0);
        let col_w = grid_w / 7.0;
        let row_h = grid_h / (Self::VISIBLE_ROWS as f64);

        Self {
            width: w,
            height: h,
            show_week_numbers,
            header_h,
            wk_col_w,
            grid_x,
            grid_y,
            grid_w,
            grid_h,
            col_w,
            row_h,
        }
    }

    /// Returns the outer slot rectangle for a day at `(week_idx, col)` given continuous `scroll_row`.
    pub fn day_slot_rect(&self, week_idx: i64, col: u8, scroll_row: f64) -> CanvasRect {
        let rel_row = (week_idx as f64) - scroll_row;
        CanvasRect {
            x: self.grid_x + f64::from(col) * self.col_w,
            y: self.grid_y + rel_row * self.row_h,
            w: self.col_w,
            h: self.row_h,
        }
    }

    /// Returns the inset pill rectangle for drawing a day cell nicely spaced inside its slot.
    pub fn day_pill_rect(&self, week_idx: i64, col: u8, scroll_row: f64) -> CanvasRect {
        let slot = self.day_slot_rect(week_idx, col, scroll_row);
        let pad_x = 2.0;
        let pad_y = 2.0;
        CanvasRect {
            x: slot.x + pad_x,
            y: slot.y + pad_y,
            w: (slot.w - pad_x * 2.0).max(1.0),
            h: (slot.h - pad_y * 2.0).max(1.0),
        }
    }

    /// Returns the rectangle for the `idx`-th tile (`0..12`) in the 4x3 Months or Years grid.
    pub fn zoom_tile_rect(&self, idx: usize) -> CanvasRect {
        let col = (idx % 4) as f64;
        let row = (idx / 4) as f64;
        let gap = 8.0;
        let top_pad = 8.0;
        let bot_pad = 6.0;
        let usable_h = (self.height - top_pad - bot_pad).max(12.0);
        let tile_w = (self.width - gap * 3.0).max(4.0) / 4.0;
        let tile_h = (usable_h - gap * 2.0).max(3.0) / 3.0;
        CanvasRect {
            x: col * (tile_w + gap),
            y: top_pad + row * (tile_h + gap),
            w: tile_w,
            h: tile_h,
        }
    }

    /// Hit-tests `(x, y)` inside the continuous Days viewport.
    pub fn hit_test_day(
        &self,
        x: f64,
        y: f64,
        scroll_row: f64,
        week_starts_on_sunday: bool,
    ) -> Option<CivilDate> {
        if x < self.grid_x
            || x >= self.grid_x + self.grid_w
            || y < self.grid_y
            || y >= self.grid_y + self.grid_h
        {
            return None;
        }
        let col = (((x - self.grid_x) / self.col_w).floor() as i32).clamp(0, 6) as u8;
        let week_idx = (scroll_row + (y - self.grid_y) / self.row_h).floor() as i64;
        Some(date_for_week_col(week_idx, col, week_starts_on_sunday))
    }

    /// Hit-tests `(x, y)` inside the 4x3 Months picker (`1..=12`).
    pub fn hit_test_month(&self, x: f64, y: f64) -> Option<u8> {
        for idx in 0..12 {
            if self.zoom_tile_rect(idx).contains(x, y) {
                return Some((idx + 1) as u8);
            }
        }
        None
    }

    /// Hit-tests `(x, y)` inside the 4x3 Years picker (`block_start..block_start + 12`).
    pub fn hit_test_year(&self, x: f64, y: f64, block_start: i32) -> Option<i32> {
        for idx in 0..12 {
            if self.zoom_tile_rect(idx).contains(x, y) {
                return Some(block_start + idx as i32);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::build_month_grid;

    #[test]
    fn day_ink_stays_centered_with_asymmetric_bearings() {
        let grid = CalendarCanvasMetrics::new(252.0, 218.0, true);
        let pill = grid.day_pill_rect(2, 4, 0.5);
        for (x, w) in [(2.0, 5.0), (-1.0, 15.0)] {
            let ink = CanvasRect {
                x,
                y: 4.0,
                w,
                h: 10.0,
            };
            let (left, top) = pill.centered_origin(ink);
            assert!((left + x + w / 2.0 - (pill.x + pill.w / 2.0)).abs() < 1e-9);
            assert_eq!(top + ink.y + ink.h / 2.0, pill.y + pill.h / 2.0);
        }
    }

    #[test]
    fn week_index_and_date_roundtrip_mon_and_sun_first() {
        for sun in [false, true] {
            for days in [-5000, -10, 0, 1, 19_000, 20_797, 25_000] {
                let d = CivilDate::from_days_since_epoch(days);
                let w = week_index_of(d, sun);
                let c = week_col_of(d, sun);
                assert_eq!(date_for_week_col(w, c, sun), d);
            }
        }
    }

    #[test]
    fn month_anchor_week_matches_build_month_grid_exactly() {
        for sun in [false, true] {
            for (y, m) in [(2024, 2), (2026, 1), (2026, 12), (2027, 1), (2028, 2)] {
                let anchor = month_anchor_week(y, m, sun);
                let grid = build_month_grid(y, m, sun);
                for row in 0..6 {
                    for col in 0..7 {
                        let d = date_for_week_col(anchor + row as i64, col as u8, sun);
                        assert_eq!(d, grid[row * 7 + col].date);
                    }
                    assert_eq!(
                        row_iso_week_for_index(anchor + row as i64, sun),
                        crate::calendar::row_iso_week(&grid[row * 7..(row + 1) * 7], sun)
                    );
                }
            }
        }
    }

    #[test]
    fn scroll_month_bracket_blends_smoothly_across_adjacent_months() {
        let dec_a = month_anchor_week(2026, 12, false);
        let jan_a = month_anchor_week(2027, 1, false);
        assert!(jan_a > dec_a);

        // Resting exactly on Dec 2026
        let b0 = scroll_month_bracket(dec_a as f64, false);
        assert_eq!(b0.dominant_month(), (2026, 12));
        assert!((b0.prominence_for(2026, 12) - 1.0).abs() < 1e-9);
        assert!((b0.prominence_for(2027, 1) - 0.0).abs() < 1e-9);

        // Midway between Dec 2026 and Jan 2027
        let mid = (dec_a as f64 + jan_a as f64) * 0.5;
        let b_mid = scroll_month_bracket(mid, false);
        assert_eq!(b_mid.dominant_month(), (2027, 1));
        assert!((b_mid.prominence_for(2026, 12) - 0.5).abs() < 1e-9);
        assert!((b_mid.prominence_for(2027, 1) - 0.5).abs() < 1e-9);

        // Resting exactly on Jan 2027
        let b1 = scroll_month_bracket(jan_a as f64, false);
        assert_eq!(b1.dominant_month(), (2027, 1));
        assert!((b1.prominence_for(2027, 1) - 1.0).abs() < 1e-9);
        assert!((b1.prominence_for(2026, 12) - 0.0).abs() < 1e-9);
    }

    #[test]
    fn snap_month_uses_directional_bias_for_low_effort_swipes() {
        let dec_a = month_anchor_week(2026, 12, false);
        let jan_a = month_anchor_week(2027, 1, false);
        let span = (jan_a - dec_a) as f64;

        // Modest 25% downward swipe advances cleanly to January.
        assert_eq!(
            snap_month_for_scroll(dec_a as f64 + span * 0.25, 0.2, false),
            (2027, 1)
        );
        // Modest 25% upward swipe from January retreats cleanly to December.
        assert_eq!(
            snap_month_for_scroll(jan_a as f64 - span * 0.25, -0.2, false),
            (2026, 12)
        );
        // Zero velocity snaps to whichever month is closer.
        assert_eq!(
            snap_month_for_scroll(dec_a as f64 + span * 0.25, 0.0, false),
            (2026, 12)
        );
    }

    #[test]
    fn long_jumps_clamp_animation_distance_preserving_direction() {
        assert!((clamped_glide_start(100.0, 104.0) - 100.0).abs() < 1e-9);
        let fwd = clamped_glide_start(100.0, 200.0);
        assert!(fwd > 190.0 && fwd < 200.0);
        let back = clamped_glide_start(200.0, 100.0);
        assert!(back > 100.0 && back < 110.0);
    }

    #[test]
    fn relative_day_formatting_is_concise_and_accurate() {
        let today = CivilDate::new(2026, 12, 10).unwrap();
        assert_eq!(format_relative_day(today, today), "Today");
        assert_eq!(format_relative_day(today.add_days(1), today), "Tomorrow");
        assert_eq!(format_relative_day(today.add_days(-1), today), "Yesterday");
        assert_eq!(format_relative_day(today.add_days(5), today), "In 5 days");
        assert_eq!(
            format_relative_day(today.add_days(-12), today),
            "12 days ago"
        );
        assert_eq!(format_relative_day(today.add_days(150), today), "+150d");
        assert_eq!(format_relative_day(today.add_days(-150), today), "-150d");
    }

    #[test]
    fn metrics_hit_testing_matches_rendered_cell_positions() {
        let m = CalendarCanvasMetrics::new(276.0, 250.0, true);
        let dec_a = month_anchor_week(2026, 12, false);
        let dec_10 = CivilDate::new(2026, 12, 10).unwrap();
        let w = week_index_of(dec_10, false);
        let c = week_col_of(dec_10, false);
        let rect = m.day_pill_rect(w, c, dec_a as f64);
        assert_eq!(
            m.hit_test_day(
                rect.x + rect.w * 0.5,
                rect.y + rect.h * 0.5,
                dec_a as f64,
                false
            ),
            Some(dec_10)
        );
        // Header strip & week gutter do not hit-test as dates.
        assert_eq!(m.hit_test_day(rect.x + 2.0, 5.0, dec_a as f64, false), None);
        assert_eq!(m.hit_test_day(5.0, rect.y + 5.0, dec_a as f64, false), None);

        // Months & Years tiles round-trip cleanly.
        let mar_rect = m.zoom_tile_rect(2);
        assert_eq!(
            m.hit_test_month(mar_rect.x + mar_rect.w * 0.5, mar_rect.y + mar_rect.h * 0.5),
            Some(3)
        );
        assert_eq!(
            m.hit_test_year(
                mar_rect.x + mar_rect.w * 0.5,
                mar_rect.y + mar_rect.h * 0.5,
                2024
            ),
            Some(2026)
        );
    }
}
