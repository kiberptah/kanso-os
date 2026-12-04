use std::time::Duration;

/// Duration of the middle-click window-close collapse & fade-out animation (synced to VSync).
pub const CLOSE_COLLAPSE_DURATION: Duration = Duration::from_millis(200);
/// Safety watchdog slack so active collapse animations always complete cleanly even if
/// the compositor pauses `wl_surface.frame` delivery.
pub const CLOSE_COLLAPSE_WATCHDOG_SLACK: Duration = Duration::from_millis(90);
/// Normalized progress at which the closing element reaches full transparency (`0.0`).
/// Finishing the opacity fade slightly ahead of the final 1–2 px of geometric collapse
/// ensures the closing slot disappears seamlessly with zero visible pop.
pub const CLOSE_FADE_END_RATIO: f64 = 0.85;

/// Smooth ease-out quadratic curve (`1 - (1 - t)^2`) delivering immediate motion on
/// frame 1 and gentle deceleration into the final resized geometry.
pub fn ease_out_quad(t: f64) -> f64 {
    let clamped = t.clamp(0.0, 1.0);
    let inv = 1.0 - clamped;
    1.0 - inv * inv
}

/// Compute the unscaled content draw offset along the main axis inside a collapsing slot
/// so the closing element's contents stay stationary in screen space as its clip bounds
/// collapse symmetrically around it (with zero scaling).
pub fn collapse_content_offset(
    full_slot_px: f64,
    current_slot_px: f64,
    item_offset_in_slot_px: f64,
) -> f64 {
    let shrunk = (full_slot_px - current_slot_px).max(0.0);
    item_offset_in_slot_px - shrunk * 0.5
}

/// Snapshot of a collapsing element's geometric and visual state at normalized time `t`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollapseSample {
    /// Remaining slot size along the main axis in logical pixels (`0..=full_slot_px`).
    pub slot_px: i32,
    /// Remaining opacity in `[0.0, 1.0]`.
    pub opacity: f64,
    /// Unscaled content draw offset along the main axis inside the collapsing slot.
    pub content_offset_px: f64,
    /// Whether the collapse has reached completion (`t >= 1.0` or `slot_px == 0`).
    pub finished: bool,
}

/// Sample a collapsing element's unscaled clip size, draw offset, and opacity at normalized
/// time `t` in `[0.0, 1.0]`.
///
/// - `full_slot_px`: initial total slot extent along the main axis (`item_extent + spacing`).
/// - `item_offset_in_slot_px`: initial offset of the item inside its slot (`0.0` when the
///   closed item was first and absorbed trailing spacing; `spacing` when it absorbed its
///   own leading spacing).
pub fn sample_close_collapse(
    full_slot_px: i32,
    item_offset_in_slot_px: f64,
    t: f64,
) -> CollapseSample {
    let clamped_t = t.clamp(0.0, 1.0);
    if full_slot_px <= 0 || clamped_t >= 1.0 {
        let full = f64::from(full_slot_px.max(0));
        return CollapseSample {
            slot_px: 0,
            opacity: 0.0,
            content_offset_px: collapse_content_offset(full, 0.0, item_offset_in_slot_px),
            finished: true,
        };
    }

    let size_ratio = (1.0 - ease_out_quad(clamped_t)).clamp(0.0, 1.0);
    let slot_px = ((f64::from(full_slot_px) * size_ratio).round() as i32).clamp(0, full_slot_px);
    let fade_t = (clamped_t / CLOSE_FADE_END_RATIO).clamp(0.0, 1.0);
    let opacity = (1.0 - fade_t).clamp(0.0, 1.0);
    let content_offset_px = collapse_content_offset(
        f64::from(full_slot_px),
        f64::from(slot_px),
        item_offset_in_slot_px,
    );
    let finished = slot_px <= 0;

    CollapseSample {
        slot_px,
        opacity: if finished { 0.0 } else { opacity },
        content_offset_px,
        finished,
    }
}

/// Compute the animated viewport extent along the main axis (height in vertical layout,
/// width in horizontal layout) from the live remaining content extent plus any currently
/// collapsing slots, clamped to `[min_viewport_px, max_viewport_px]`.
pub fn animated_viewport_extent(
    live_content_px: i32,
    collapsing_extra_px: i32,
    min_viewport_px: i32,
    max_viewport_px: i32,
) -> i32 {
    let total = live_content_px.max(0) + collapsing_extra_px.max(0);
    let upper = max_viewport_px.max(min_viewport_px);
    total.clamp(min_viewport_px, upper)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_quad_endpoints_and_monotonicity() {
        assert_eq!(ease_out_quad(-0.5), 0.0);
        assert_eq!(ease_out_quad(0.0), 0.0);
        assert!((ease_out_quad(0.5) - 0.75).abs() < 1e-9);
        assert_eq!(ease_out_quad(1.0), 1.0);
        assert_eq!(ease_out_quad(1.5), 1.0);

        let mut prev = 0.0;
        for step in 1..=20 {
            let cur = ease_out_quad(f64::from(step) / 20.0);
            assert!(cur >= prev);
            prev = cur;
        }
    }

    #[test]
    fn sample_close_collapse_is_exact_at_start_monotonic_and_finishes_cleanly() {
        let start = sample_close_collapse(92, 6.0, 0.0);
        assert_eq!(start.slot_px, 92);
        assert_eq!(start.opacity, 1.0);
        assert_eq!(start.content_offset_px, 6.0);
        assert!(!start.finished);

        let mut prev_slot = start.slot_px;
        let mut prev_opacity = start.opacity;
        for step in 1..=20 {
            let t = f64::from(step) / 20.0;
            let s = sample_close_collapse(92, 6.0, t);
            assert!(s.slot_px <= prev_slot);
            assert!(s.opacity <= prev_opacity + 1e-9);
            assert!(s.opacity >= 0.0);
            prev_slot = s.slot_px;
            prev_opacity = s.opacity;
        }

        // Opacity reaches 0 before the very end while the final pixels finish collapsing.
        let near_end = sample_close_collapse(92, 6.0, 0.85);
        assert_eq!(near_end.opacity, 0.0);
        assert!(near_end.slot_px <= 3);

        let end = sample_close_collapse(92, 6.0, 1.0);
        assert_eq!(end.slot_px, 0);
        assert_eq!(end.opacity, 0.0);
        assert!(end.finished);
    }

    #[test]
    fn content_offset_keeps_closing_element_centered_without_scaling() {
        // First item (offset 0) collapsing from 92 -> 46 shifts draw origin by -23px
        // so top & bottom clip equally and screen-space center stays locked as the
        // centered switcher window shrinks by 46px (top moves down +23px).
        assert_eq!(collapse_content_offset(92.0, 92.0, 0.0), 0.0);
        assert_eq!(collapse_content_offset(92.0, 46.0, 0.0), -23.0);

        // Non-first item (leading spacing 6px) starts at +6px and shifts by -23px -> -17px.
        assert_eq!(collapse_content_offset(92.0, 92.0, 6.0), 6.0);
        assert_eq!(collapse_content_offset(92.0, 46.0, 6.0), -17.0);
    }

    #[test]
    fn animated_viewport_extent_clamps_within_bounds() {
        // Normal shrink from 4 rows (362px) to 3 rows (270px) on 1080p (max_vp = 514):
        assert_eq!(animated_viewport_extent(270, 92, 86, 514), 362);
        assert_eq!(animated_viewport_extent(270, 46, 86, 514), 316);
        assert_eq!(animated_viewport_extent(270, 0, 86, 514), 270);

        // Transitioning from 6 rows (546px, scrolled) to 5 rows (454px, no scroll)
        // never exceeds the 50% monitor cap (514px viewport).
        assert_eq!(animated_viewport_extent(454, 92, 86, 514), 514);
        assert_eq!(animated_viewport_extent(454, 40, 86, 514), 494);
        assert_eq!(animated_viewport_extent(454, 0, 86, 514), 454);

        // Single narrow horizontal card respects minimum strip viewport width.
        assert_eq!(animated_viewport_extent(138, 0, 184, 1500), 184);
    }
}
