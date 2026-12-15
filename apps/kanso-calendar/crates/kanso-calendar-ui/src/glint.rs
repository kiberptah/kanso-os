//! Reusable one-shot diagonal light glint highlight effect for any GTK3 widget.
//!
//! Renders a subtle, theme-aware specular sheen and beveled glass rim catch directly over a
//! widget via a temporary post-draw Cairo hook driven by GTK's vsync-locked frame clock
//! (`Widget::add_tick_callback`). When idle or once finished, every timer, tick callback,
//! and signal handler is disconnected so steady-state CPU and draw overhead is zero.
//!
//! # Reusability
//! This module depends solely on `gtk` / `cairo` / `glib` (no app-specific types), so any
//! GTK3 widget—cards, rows, buttons, or panels—can be highlighted with a single call:
//!
//! ```ignore
//! glint::trigger(&my_card);
//! glint::trigger_with_options(&my_row, GlintOptions::default().with_delay_ms(120));
//! ```

use gtk::cairo::{Context, LinearGradient};
use gtk::glib::{self, ControlFlow, SignalHandlerId, SourceId, WeakRef};
use gtk::prelude::*;
use gtk::{StateFlags, TickCallbackId, Widget};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::time::{Duration, Instant};

/// Default diagonal sweep normal angle in degrees (~24 degrees from horizontal),
/// producing a classic top-right-to-bottom-left (`/`) light band sweeping left-to-right.
const DEFAULT_ANGLE_DEG: f64 = 24.0;
const DEFAULT_DELAY_MS: u64 = 160;
const DEFAULT_DURATION_MS: u64 = 740;
const DEFAULT_CORNER_RADIUS: f64 = 12.0;

/// Configuration for a one-shot [`trigger_with_options`] glint highlight.
#[derive(Debug, Clone, Copy)]
pub struct GlintOptions {
    /// Delay before the glint begins sweeping (gives window presentation/scroll time to settle).
    pub delay_ms: u64,
    /// Total sweep duration in milliseconds.
    pub duration_ms: u64,
    /// Optional explicit corner radius override; when `None`, queried from CSS `border-radius`.
    pub corner_radius: Option<f64>,
    /// Intensity multiplier (`1.0` = subtle default, clamped to `0.1..=2.0`).
    pub intensity: f64,
    /// Sweep normal angle in degrees (`0.0` = vertical band moving right, `24.0` = `/` diagonal).
    pub angle_deg: f64,
}

impl Default for GlintOptions {
    fn default() -> Self {
        Self {
            delay_ms: DEFAULT_DELAY_MS,
            duration_ms: DEFAULT_DURATION_MS,
            corner_radius: None,
            intensity: 1.0,
            angle_deg: DEFAULT_ANGLE_DEG,
        }
    }
}

#[allow(dead_code)]
impl GlintOptions {
    pub const fn with_delay_ms(mut self, delay_ms: u64) -> Self {
        self.delay_ms = delay_ms;
        self
    }

    pub const fn with_duration_ms(mut self, duration_ms: u64) -> Self {
        self.duration_ms = duration_ms;
        self
    }

    pub const fn with_corner_radius(mut self, radius_px: f64) -> Self {
        self.corner_radius = Some(radius_px);
        self
    }

    pub const fn with_intensity(mut self, intensity: f64) -> Self {
        self.intensity = intensity;
        self
    }

    pub const fn with_angle_deg(mut self, angle_deg: f64) -> Self {
        self.angle_deg = angle_deg;
        self
    }
}

struct ActiveGlint {
    generation: u64,
    widget: WeakRef<Widget>,
    delay_source: Option<SourceId>,
    draw_handler: Option<SignalHandlerId>,
    destroy_handler: Option<SignalHandlerId>,
    tick_id: Option<TickCallbackId>,
    progress: f64,
}

thread_local! {
    static NEXT_GENERATION: Cell<u64> = const { Cell::new(1) };
    static ACTIVE_GLINTS: RefCell<HashMap<usize, ActiveGlint>> = RefCell::new(HashMap::new());
}

fn next_generation() -> u64 {
    NEXT_GENERATION.with(|cell| {
        let g = cell.get();
        cell.set(g.wrapping_add(1).max(1));
        g
    })
}

/// Triggers a subtle one-shot diagonal light glint over `widget` using default options.
#[allow(dead_code)]
pub fn trigger<W: IsA<Widget>>(widget: &W) {
    trigger_with_options(widget, GlintOptions::default());
}

/// Triggers a subtle one-shot diagonal light glint over `widget` with custom timing/styling.
///
/// Re-triggering the same widget cleanly cancels any in-flight glint first.
/// Respects GTK's `gtk-enable-animations` setting (no-ops if animations are disabled).
pub fn trigger_with_options<W: IsA<Widget>>(widget: &W, opts: GlintOptions) {
    if !animations_enabled() {
        return;
    }

    let widget = widget.upcast_ref::<Widget>().clone();
    let key = widget_key(&widget);
    cancel_by_key(key);

    let generation = next_generation();
    let weak = widget.downgrade();

    // Ensure dynamically destroyed widgets immediately prune their active entry and timers.
    let destroy_handler = widget.connect_destroy(move |_| {
        cancel_if_generation(key, generation);
    });

    if opts.delay_ms == 0 {
        start_sweep(key, generation, weak, Some(destroy_handler), opts);
        return;
    }

    let weak_for_timer = weak.clone();
    let source_id = glib::timeout_add_local_once(Duration::from_millis(opts.delay_ms), move || {
        let destroy_handler = ACTIVE_GLINTS.with(|map| {
            let mut guard = map.borrow_mut();
            let entry = guard.get_mut(&key)?;
            if entry.generation != generation {
                return None;
            }
            entry.delay_source = None;
            Some(entry.destroy_handler.take())
        });
        let Some(destroy_handler) = destroy_handler else {
            return;
        };
        start_sweep(key, generation, weak_for_timer, destroy_handler, opts);
    });

    ACTIVE_GLINTS.with(|map| {
        map.borrow_mut().insert(
            key,
            ActiveGlint {
                generation,
                widget: weak,
                delay_source: Some(source_id),
                draw_handler: None,
                destroy_handler: Some(destroy_handler),
                tick_id: None,
                progress: 0.0,
            },
        );
    });
}

/// Cancels any pending or active glint on `widget`.
#[allow(dead_code)]
pub fn cancel<W: IsA<Widget>>(widget: &W) {
    cancel_by_key(widget_key(widget.upcast_ref::<Widget>()));
}

/// Cancels all pending and active glints across the current GTK thread (e.g. on window hide
/// or page switch so deferred highlights never fire off-screen).
#[allow(dead_code)]
pub fn cancel_all() {
    let keys: Vec<usize> = ACTIVE_GLINTS.with(|map| map.borrow().keys().copied().collect());
    for key in keys {
        cancel_by_key(key);
    }
}

/// Returns `true` if `widget` currently has a pending or sweeping glint.
#[allow(dead_code)]
pub fn is_active<W: IsA<Widget>>(widget: &W) -> bool {
    let key = widget_key(widget.upcast_ref::<Widget>());
    ACTIVE_GLINTS.with(|map| map.borrow().contains_key(&key))
}

fn widget_key(widget: &Widget) -> usize {
    widget.as_ptr() as usize
}

fn animations_enabled() -> bool {
    gtk::Settings::default()
        .map(|s| s.is_gtk_enable_animations())
        .unwrap_or(true)
}

fn cancel_if_generation(key: usize, generation: u64) {
    let matches = ACTIVE_GLINTS.with(|map| {
        map.borrow()
            .get(&key)
            .is_some_and(|e| e.generation == generation)
    });
    if matches {
        cancel_by_key(key);
    }
}

fn cancel_by_key(key: usize) {
    let existing = ACTIVE_GLINTS.with(|map| map.borrow_mut().remove(&key));
    let Some(mut entry) = existing else {
        return;
    };
    if let Some(src) = entry.delay_source.take() {
        src.remove();
    }
    if let Some(tick) = entry.tick_id.take() {
        tick.remove();
    }
    if let Some(widget) = entry.widget.upgrade() {
        if let Some(handler) = entry.draw_handler.take() {
            widget.disconnect(handler);
        }
        if let Some(handler) = entry.destroy_handler.take() {
            widget.disconnect(handler);
        }
        widget.queue_draw();
    }
}

fn start_sweep(
    key: usize,
    generation: u64,
    weak: WeakRef<Widget>,
    destroy_handler: Option<SignalHandlerId>,
    opts: GlintOptions,
) {
    let Some(widget) = weak.upgrade() else {
        cancel_if_generation(key, generation);
        return;
    };

    if !widget.is_mapped() || !widget.is_visible() {
        if let Some(handler) = destroy_handler {
            widget.disconnect(handler);
        }
        cancel_if_generation(key, generation);
        return;
    }

    let duration_secs = (opts.duration_ms.max(120) as f64) / 1000.0;
    let intensity = opts.intensity.clamp(0.1, 2.0);
    let angle_rad = opts.angle_deg.clamp(-75.0, 75.0).to_radians();

    // Snapshot theme palette & corner radius once at sweep start to avoid per-frame CSS lookups.
    let palette = query_theme_palette(&widget);
    let corner_radius = query_corner_radius(&widget, opts.corner_radius);

    // Connect AFTER GTK's default draw handler so the glint renders cleanly over the widget
    // surface and children without wrapping the widget in an extra GtkOverlay container.
    let draw_handler = widget.connect_local("draw", true, move |values| {
        let Some(w) = values.first().and_then(|v| v.get::<Widget>().ok()) else {
            return Some(false.to_value());
        };
        let Some(cr) = values.get(1).and_then(|v| v.get::<Context>().ok()) else {
            return Some(false.to_value());
        };

        let progress = ACTIVE_GLINTS.with(|map| {
            map.borrow()
                .get(&key)
                .filter(|e| e.generation == generation)
                .map(|e| e.progress)
        });
        if let Some(t) = progress {
            paint_glint(&w, &cr, t, angle_rad, corner_radius, palette, intensity);
        }
        Some(false.to_value())
    });

    let started = Instant::now();
    let tick_id = widget.add_tick_callback(move |w, _clock| {
        let elapsed = started.elapsed().as_secs_f64();
        let t = (elapsed / duration_secs).clamp(0.0, 1.0);

        if t >= 1.0 || !w.is_mapped() {
            // Defer signal teardown so we don't mutate tick callbacks inside the callback itself;
            // generation-guarded so a rapid re-trigger on the same widget is never cancelled.
            ACTIVE_GLINTS.with(|map| {
                if let Some(entry) = map.borrow_mut().get_mut(&key) {
                    if entry.generation == generation {
                        entry.tick_id = None;
                    }
                }
            });
            glib::idle_add_local_once(move || {
                cancel_if_generation(key, generation);
            });
            w.queue_draw();
            return ControlFlow::Break;
        }

        let still_current = ACTIVE_GLINTS.with(|map| {
            if let Some(entry) = map.borrow_mut().get_mut(&key) {
                if entry.generation == generation {
                    entry.progress = t;
                    return true;
                }
            }
            false
        });
        if !still_current {
            return ControlFlow::Break;
        }
        w.queue_draw();
        ControlFlow::Continue
    });

    ACTIVE_GLINTS.with(|map| {
        map.borrow_mut().insert(
            key,
            ActiveGlint {
                generation,
                widget: weak,
                delay_source: None,
                draw_handler: Some(draw_handler),
                destroy_handler,
                tick_id: Some(tick_id),
                progress: 0.0,
            },
        );
    });

    widget.queue_draw();
}

/// Pure easing curve: cosine ease-in-out (`0.0` at `t=0`, `1.0` at `t=1`).
pub(crate) fn ease_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    0.5 - 0.5 * (PI * t).cos()
}

/// Smooth visibility envelope so the sheen never pops abruptly at entry/exit.
pub(crate) fn fade_envelope(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    let fade_in = (t / 0.14).clamp(0.0, 1.0);
    let fade_out = ((1.0 - t) / 0.22).clamp(0.0, 1.0);
    let smooth = |x: f64| x * x * (3.0 - 2.0 * x);
    smooth(fade_in) * smooth(fade_out)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GlintBand {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

/// Computes the gradient endpoints `(x0, y0) -> (x1, y1)` perpendicular to the diagonal sheen
/// at normalized progress `t in [0.0, 1.0]` for a widget of size `(width, height)`.
pub(crate) fn compute_glint_band(
    width: f64,
    height: f64,
    t: f64,
    angle_rad: f64,
    band_scale: f64,
) -> Option<GlintBand> {
    if width <= 1.0 || height <= 1.0 {
        return None;
    }

    let nx = angle_rad.cos();
    let ny = angle_rad.sin();

    // Project all four corners onto the sweep normal so any positive or negative angle spans cleanly.
    let corners = [0.0, nx * width, ny * height, nx * width + ny * height];
    let min_proj = corners.iter().copied().fold(f64::INFINITY, f64::min);
    let max_proj = corners.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = (max_proj - min_proj).max(1.0);
    let band_half = (span * 0.23).clamp(58.0, 155.0) * band_scale;

    let eased = ease_in_out(t);
    let center = (min_proj - band_half) + eased * (span + 2.0 * band_half);

    let c0 = center - band_half;
    let c1 = center + band_half;
    Some(GlintBand {
        x0: nx * c0,
        y0: ny * c0,
        x1: nx * c1,
        y1: ny * c1,
    })
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct GlintPalette {
    pub body_rgb: (f64, f64, f64),
    pub body_alpha: f64,
    pub rim_rgb: (f64, f64, f64),
    pub rim_alpha: f64,
}

/// Computes theme-aware sheen & rim colors from background luminance and active accent color.
pub(crate) fn compute_glint_palette(is_light: bool, accent_rgb: (f64, f64, f64)) -> GlintPalette {
    let blend_white = |rgb: (f64, f64, f64), white_weight: f64| -> (f64, f64, f64) {
        let w = white_weight.clamp(0.0, 1.0);
        let a = 1.0 - w;
        (w + a * rgb.0, w + a * rgb.1, w + a * rgb.2)
    };

    if is_light {
        // On light surfaces pure white washes out; blend accent strongly so the glint reads cleanly.
        GlintPalette {
            body_rgb: blend_white(accent_rgb, 0.25),
            body_alpha: 0.13,
            rim_rgb: blend_white(accent_rgb, 0.12),
            rim_alpha: 0.48,
        }
    } else {
        // On dark Acrylic cards a cool specular white softly kissed with accent feels like glass.
        GlintPalette {
            body_rgb: blend_white(accent_rgb, 0.84),
            body_alpha: 0.13,
            rim_rgb: blend_white(accent_rgb, 0.65),
            rim_alpha: 0.44,
        }
    }
}

fn query_theme_palette(widget: &Widget) -> GlintPalette {
    let sc = widget.style_context();
    let is_light = sc
        .lookup_color("kanso_bg")
        .map(|bg| 0.2126 * bg.red() + 0.7152 * bg.green() + 0.0722 * bg.blue() > 0.52)
        .unwrap_or(false);

    let accent_rgb = sc
        .lookup_color("kanso_accent")
        .map(|c| (c.red(), c.green(), c.blue()))
        .unwrap_or((0.894, 0.894, 0.906));

    compute_glint_palette(is_light, accent_rgb)
}

fn query_corner_radius(widget: &Widget, override_radius: Option<f64>) -> f64 {
    if let Some(r) = override_radius {
        return r.max(0.0);
    }

    let sc = widget.style_context();
    let prop = sc.style_property_for_state("border-radius", StateFlags::NORMAL);
    if let Ok(px) = prop.get::<i32>() {
        if px > 0 {
            return px as f64;
        }
    }
    if sc.has_class("kanso-card") {
        DEFAULT_CORNER_RADIUS
    } else {
        8.0
    }
}

fn paint_glint(
    widget: &Widget,
    cr: &Context,
    t: f64,
    angle_rad: f64,
    corner_radius: f64,
    palette: GlintPalette,
    intensity: f64,
) {
    let env = fade_envelope(t) * intensity;
    if env <= 0.001 {
        return;
    }

    let w = widget.allocated_width() as f64;
    let h = widget.allocated_height() as f64;
    let Some(body_band) = compute_glint_band(w, h, t, angle_rad, 1.0) else {
        return;
    };
    let Some(rim_band) = compute_glint_band(w, h, t, angle_rad, 0.85) else {
        return;
    };

    let radius = corner_radius.min(w.min(h) * 0.5);

    if cr.save().is_err() {
        return;
    }

    // Pass 1: Soft diagonal specular sweep clipped strictly to the widget's rounded box.
    rounded_rect_path(cr, 0.0, 0.0, w, h, radius);
    cr.clip();

    let (br, bg, bb) = palette.body_rgb;
    let peak_body = (palette.body_alpha * env).min(0.45);
    let body_grad = LinearGradient::new(body_band.x0, body_band.y0, body_band.x1, body_band.y1);
    body_grad.add_color_stop_rgba(0.0, br, bg, bb, 0.0);
    body_grad.add_color_stop_rgba(0.28, br, bg, bb, peak_body * 0.30);
    body_grad.add_color_stop_rgba(0.50, br, bg, bb, peak_body);
    body_grad.add_color_stop_rgba(0.72, br, bg, bb, peak_body * 0.30);
    body_grad.add_color_stop_rgba(1.0, br, bg, bb, 0.0);

    if cr.set_source(&body_grad).is_ok() {
        let _ = cr.paint();
    }

    // Pass 2: Subtle beveled glass rim highlight tracking the same moving light band.
    let (rr, rg, rb) = palette.rim_rgb;
    let peak_rim = (palette.rim_alpha * env).min(0.85);
    let rim_grad = LinearGradient::new(rim_band.x0, rim_band.y0, rim_band.x1, rim_band.y1);
    rim_grad.add_color_stop_rgba(0.0, rr, rg, rb, 0.0);
    rim_grad.add_color_stop_rgba(0.32, rr, rg, rb, peak_rim * 0.35);
    rim_grad.add_color_stop_rgba(0.50, rr, rg, rb, peak_rim);
    rim_grad.add_color_stop_rgba(0.68, rr, rg, rb, peak_rim * 0.35);
    rim_grad.add_color_stop_rgba(1.0, rr, rg, rb, 0.0);

    let inset = 0.75;
    rounded_rect_path(
        cr,
        inset,
        inset,
        (w - inset * 2.0).max(0.0),
        (h - inset * 2.0).max(0.0),
        (radius - inset).max(0.0),
    );
    cr.set_line_width(1.5);
    if cr.set_source(&rim_grad).is_ok() {
        let _ = cr.stroke();
    }

    let _ = cr.restore();
}

fn rounded_rect_path(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    if r <= 0.5 {
        cr.rectangle(x, y, w, h);
        return;
    }
    let r = r.min(w * 0.5).min(h * 0.5);
    let deg = PI / 180.0;
    cr.arc(x + w - r, y + r, r, -90.0 * deg, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, 90.0 * deg);
    cr.arc(x + r, y + h - r, r, 90.0 * deg, 180.0 * deg);
    cr.arc(x + r, y + r, r, 180.0 * deg, 270.0 * deg);
    cr.close_path();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_in_out_is_monotonic_and_bounded() {
        assert!((ease_in_out(0.0) - 0.0).abs() < 1e-12);
        assert!((ease_in_out(0.5) - 0.5).abs() < 1e-12);
        assert!((ease_in_out(1.0) - 1.0).abs() < 1e-12);
        assert!(ease_in_out(0.25) < 0.25);
        assert!(ease_in_out(0.75) > 0.75);
    }

    #[test]
    fn fade_envelope_starts_and_ends_at_zero_and_peaks_at_one() {
        assert!((fade_envelope(0.0) - 0.0).abs() < 1e-12);
        assert!((fade_envelope(0.5) - 1.0).abs() < 1e-12);
        assert!((fade_envelope(1.0) - 0.0).abs() < 1e-12);
        assert!(fade_envelope(0.05) > 0.0 && fade_envelope(0.05) < 1.0);
        assert!(fade_envelope(0.95) > 0.0 && fade_envelope(0.95) < 1.0);
    }

    #[test]
    fn glint_band_sweeps_across_widget_for_positive_and_negative_angles() {
        let pos_rad = DEFAULT_ANGLE_DEG.to_radians();
        assert!(compute_glint_band(0.0, 100.0, 0.5, pos_rad, 1.0).is_none());
        assert!(compute_glint_band(100.0, 0.0, 0.5, pos_rad, 1.0).is_none());

        let start = compute_glint_band(600.0, 240.0, 0.0, pos_rad, 1.0).unwrap();
        let mid = compute_glint_band(600.0, 240.0, 0.5, pos_rad, 1.0).unwrap();
        let end = compute_glint_band(600.0, 240.0, 1.0, pos_rad, 1.0).unwrap();

        assert!(start.x1 <= 1e-6);
        assert!(mid.x0 < mid.x1);
        assert!(mid.x0 > start.x0 && end.x0 > mid.x0);
        assert!(end.x0 > 500.0);

        // Negative angles (opposite tilt `\`) also sweep completely from outside min to max.
        let neg_rad = (-DEFAULT_ANGLE_DEG).to_radians();
        let n_start = compute_glint_band(600.0, 240.0, 0.0, neg_rad, 1.0).unwrap();
        let n_end = compute_glint_band(600.0, 240.0, 1.0, neg_rad, 1.0).unwrap();
        assert!(n_end.x0 > n_start.x1);
    }

    #[test]
    fn palette_adapts_between_dark_and_light_modes() {
        let accent = (0.2, 0.4, 0.9);
        let dark = compute_glint_palette(false, accent);
        let light = compute_glint_palette(true, accent);

        // Dark mode stays closer to pure white specular light.
        assert!(dark.body_rgb.0 > light.body_rgb.0);
        // Light mode leans harder on the accent hue so it stays visible on bright cards.
        assert!(light.rim_rgb.2 - light.rim_rgb.0 > dark.rim_rgb.2 - dark.rim_rgb.0);
    }

    #[test]
    fn options_builder_overrides_fields_cleanly() {
        let opts = GlintOptions::default()
            .with_delay_ms(50)
            .with_duration_ms(500)
            .with_corner_radius(8.0)
            .with_intensity(1.25)
            .with_angle_deg(-18.0);
        assert_eq!(opts.delay_ms, 50);
        assert_eq!(opts.duration_ms, 500);
        assert_eq!(opts.corner_radius, Some(8.0));
        assert!((opts.intensity - 1.25).abs() < 1e-12);
        assert!((opts.angle_deg - (-18.0)).abs() < 1e-12);
    }
}
