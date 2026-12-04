//! Reusable one-shot diagonal light glint highlight effect for any GTK3 widget.
//!
//! Renders a subtle, theme-aware specular sheen and glass rim catch directly over a widget
//! via a temporary post-draw Cairo hook driven by GTK's vsync-locked frame clock
//! (`Widget::add_tick_callback`). When idle or once finished, all signal handlers and tick
//! callbacks are disconnected so steady-state CPU/draw overhead is zero.

use gtk::cairo::{Context, LinearGradient};
use gtk::glib::{self, ControlFlow, SignalHandlerId, SourceId, WeakRef};
use gtk::prelude::*;
use gtk::{StateFlags, TickCallbackId, Widget};
use std::cell::RefCell;
use std::collections::HashMap;
use std::f64::consts::PI;
use std::time::{Duration, Instant};

/// Diagonal sweep normal angle in radians (~24 degrees from horizontal),
/// producing a classic top-right-to-bottom-left (`/`) light band sweeping left-to-right.
const DEFAULT_ANGLE_RAD: f64 = 24.0 * PI / 180.0;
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
    /// Intensity multiplier (`1.0` = subtle default).
    pub intensity: f64,
}

impl Default for GlintOptions {
    fn default() -> Self {
        Self {
            delay_ms: DEFAULT_DELAY_MS,
            duration_ms: DEFAULT_DURATION_MS,
            corner_radius: None,
            intensity: 1.0,
        }
    }
}

struct ActiveGlint {
    widget: WeakRef<Widget>,
    delay_source: Option<SourceId>,
    draw_handler: Option<SignalHandlerId>,
    tick_id: Option<TickCallbackId>,
    progress: f64,
}

thread_local! {
    static ACTIVE_GLINTS: RefCell<HashMap<usize, ActiveGlint>> = RefCell::new(HashMap::new());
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

    let weak = widget.downgrade();
    if opts.delay_ms == 0 {
        start_sweep(key, weak, opts);
        return;
    }

    let weak_for_timer = weak.clone();
    let source_id = glib::timeout_add_local_once(Duration::from_millis(opts.delay_ms), move || {
        ACTIVE_GLINTS.with(|map| {
            if let Some(entry) = map.borrow_mut().get_mut(&key) {
                entry.delay_source = None;
            }
        });
        start_sweep(key, weak_for_timer, opts);
    });

    ACTIVE_GLINTS.with(|map| {
        map.borrow_mut().insert(
            key,
            ActiveGlint {
                widget: weak,
                delay_source: Some(source_id),
                draw_handler: None,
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

fn widget_key(widget: &Widget) -> usize {
    widget.as_ptr() as usize
}

fn animations_enabled() -> bool {
    gtk::Settings::default()
        .map(|s| s.is_gtk_enable_animations())
        .unwrap_or(true)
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
        widget.queue_draw();
    }
}

fn start_sweep(key: usize, weak: WeakRef<Widget>, opts: GlintOptions) {
    let Some(widget) = weak.upgrade() else {
        cancel_by_key(key);
        return;
    };

    if !widget.is_mapped() || !widget.is_visible() {
        cancel_by_key(key);
        return;
    }

    let duration_secs = (opts.duration_ms.max(120) as f64) / 1000.0;
    let intensity = opts.intensity.clamp(0.1, 2.0);
    let corner_override = opts.corner_radius;

    // Connect AFTER GTK's default draw handler so the glint renders cleanly over the widget
    // surface and children without wrapping the widget in an extra GtkOverlay container.
    let draw_handler = widget.connect_local("draw", true, move |values| {
        let Some(w) = values.first().and_then(|v| v.get::<Widget>().ok()) else {
            return Some(false.to_value());
        };
        let Some(cr) = values.get(1).and_then(|v| v.get::<Context>().ok()) else {
            return Some(false.to_value());
        };

        let progress = ACTIVE_GLINTS.with(|map| map.borrow().get(&key).map(|e| e.progress));
        if let Some(t) = progress {
            paint_glint(&w, &cr, t, corner_override, intensity);
        }
        Some(false.to_value())
    });

    let started = Instant::now();
    let tick_id = widget.add_tick_callback(move |w, _clock| {
        let elapsed = started.elapsed().as_secs_f64();
        let t = (elapsed / duration_secs).clamp(0.0, 1.0);

        if t >= 1.0 || !w.is_mapped() {
            // Defer removal so we don't mutate the tick callback list inside its own callback.
            ACTIVE_GLINTS.with(|map| {
                if let Some(entry) = map.borrow_mut().get_mut(&key) {
                    // Tick returns Break below, so avoid double-removing it in cleanup.
                    entry.tick_id = None;
                }
            });
            glib::idle_add_local_once(move || {
                cancel_by_key(key);
            });
            w.queue_draw();
            return ControlFlow::Break;
        }

        ACTIVE_GLINTS.with(|map| {
            if let Some(entry) = map.borrow_mut().get_mut(&key) {
                entry.progress = t;
            }
        });
        w.queue_draw();
        ControlFlow::Continue
    });

    ACTIVE_GLINTS.with(|map| {
        map.borrow_mut().insert(
            key,
            ActiveGlint {
                widget: weak,
                delay_source: None,
                draw_handler: Some(draw_handler),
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
    band_scale: f64,
) -> Option<GlintBand> {
    if width <= 1.0 || height <= 1.0 {
        return None;
    }

    let nx = DEFAULT_ANGLE_RAD.cos();
    let ny = DEFAULT_ANGLE_RAD.sin();
    let span = nx * width + ny * height;
    let band_half = (span * 0.23).clamp(58.0, 155.0) * band_scale;

    let eased = ease_in_out(t);
    let center = -band_half + eased * (span + 2.0 * band_half);

    // Anchor the perpendicular gradient line along the unit normal starting from the origin.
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
        .unwrap_or((0.43, 0.47, 0.78));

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
    corner_override: Option<f64>,
    intensity: f64,
) {
    let env = fade_envelope(t) * intensity;
    if env <= 0.001 {
        return;
    }

    let w = widget.allocated_width() as f64;
    let h = widget.allocated_height() as f64;
    let Some(body_band) = compute_glint_band(w, h, t, 1.0) else {
        return;
    };
    let Some(rim_band) = compute_glint_band(w, h, t, 0.85) else {
        return;
    };

    let radius = query_corner_radius(widget, corner_override).min(w.min(h) * 0.5);
    let palette = query_theme_palette(widget);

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
    fn glint_band_sweeps_across_widget_and_rejects_degenerate_sizes() {
        assert!(compute_glint_band(0.0, 100.0, 0.5, 1.0).is_none());
        assert!(compute_glint_band(100.0, 0.0, 0.5, 1.0).is_none());

        let start = compute_glint_band(600.0, 240.0, 0.0, 1.0).unwrap();
        let mid = compute_glint_band(600.0, 240.0, 0.5, 1.0).unwrap();
        let end = compute_glint_band(600.0, 240.0, 1.0, 1.0).unwrap();

        assert!(start.x1 <= 1e-6);
        assert!(mid.x0 < mid.x1);
        assert!(mid.x0 > start.x0 && end.x0 > mid.x0);
        assert!(end.x0 > 500.0);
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
}
