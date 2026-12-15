use gtk::cairo::{Context, Operator};
use gtk::glib;
use gtk::prelude::{
    BinExt, ContainerExt, GtkSettingsExt, StyleContextExt, WidgetExt, WidgetExtManual,
};
use gtk::{Container, Widget, Window};
use kanso_calendar_core::taskbar::{AnchorGeometry, TaskbarEdge};
use std::cell::RefCell;
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;
use std::time::Duration;

pub const EXTRUDE_OPEN_MS: u64 = 170;
pub const EXTRUDE_CLOSE_MS: u64 = 130;
const EXTRUDE_MIN_REVERSAL_MS: u64 = 45;
const EXTRUDE_WATCHDOG_SLACK_MS: u64 = 120;

const SEAM_CLASSES: [&str; 4] = ["seam-bottom", "seam-top", "seam-left", "seam-right"];
const FLUSH_CLASSES: [&str; 4] = ["flush-left", "flush-right", "flush-top", "flush-bottom"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtrudeSeam {
    Bottom,
    Top,
    Left,
    Right,
}

impl From<TaskbarEdge> for ExtrudeSeam {
    fn from(edge: TaskbarEdge) -> Self {
        match edge {
            TaskbarEdge::Bottom => Self::Bottom,
            TaskbarEdge::Top => Self::Top,
            TaskbarEdge::Left => Self::Left,
            TaskbarEdge::Right => Self::Right,
        }
    }
}

impl ExtrudeSeam {
    pub fn css_class(self) -> &'static str {
        match self {
            Self::Bottom => "seam-bottom",
            Self::Top => "seam-top",
            Self::Left => "seam-left",
            Self::Right => "seam-right",
        }
    }
}

fn set_class(widget: &Widget, name: &str, active: bool) {
    let ctx = widget.style_context();
    if active {
        ctx.add_class(name);
    } else {
        ctx.remove_class(name);
    }
}

pub fn apply_extruded_classes(
    frame: &Widget,
    bevel_overlay: &Widget,
    shell: &Window,
    anchor: &AnchorGeometry,
) {
    let seam = ExtrudeSeam::from(anchor.edge);
    let target_seam = seam.css_class();
    let extruded = anchor.is_extruded();
    let floating = !extruded;
    let [bt, br, bb, bl] = anchor.border_widths;

    // Adjacent screen-edge flush classes (excluding the seam edge itself).
    let flush_left = extruded && bl == 0 && seam != ExtrudeSeam::Left;
    let flush_right = extruded && br == 0 && seam != ExtrudeSeam::Right;
    let flush_top = extruded && bt == 0 && seam != ExtrudeSeam::Top;
    let flush_bottom = extruded && bb == 0 && seam != ExtrudeSeam::Bottom;
    let flush_flags = [flush_left, flush_right, flush_top, flush_bottom];

    set_class(frame, "kanso-extruded", true);
    set_class(frame, "bevel-overlay-host", true);
    set_class(frame, "floating", floating);
    set_class(bevel_overlay, "kanso-extruded-bevel", true);
    set_class(bevel_overlay, "floating", floating);

    for cls in SEAM_CLASSES {
        let on = cls == target_seam;
        set_class(frame, cls, on);
        set_class(bevel_overlay, cls, on);
    }
    for (cls, on) in FLUSH_CLASSES.into_iter().zip(flush_flags) {
        set_class(frame, cls, on);
        set_class(bevel_overlay, cls, on);
    }

    shell.style_context().add_class("kanso-extruded-shell");
}

fn ease_out_cubic(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

pub fn content_alpha_for_progress(progress: f64) -> f64 {
    let p = progress.clamp(0.0, 1.0);
    p * p
}

fn frame_interval_us(clock: &gtk::gdk::FrameClock, now_us: i64) -> i64 {
    let (interval, _) = clock.refresh_info(now_us);
    if interval > 0 {
        interval.clamp(4_000, 16_667)
    } else {
        16_667
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnimPhase {
    IdleOpen,
    Opening,
    Closing,
}

struct AnimInner {
    window: Window,
    phase: AnimPhase,
    seam: ExtrudeSeam,
    corner_radii: [i32; 4],
    border_widths: [i32; 4],
    progress: f64,
    start_progress: f64,
    target_progress: f64,
    awaiting_first_vsync: bool,
    start_frame_us: Option<i64>,
    initial_offset_us: i64,
    duration_us: i64,
    tick_id: Option<gtk::TickCallbackId>,
    watchdog_id: Option<glib::SourceId>,
    on_done: Option<Box<dyn FnOnce(bool)>>,
}

impl AnimInner {
    fn stop_timers(&mut self) {
        if let Some(tick) = self.tick_id.take() {
            tick.remove();
        }
        if let Some(wd) = self.watchdog_id.take() {
            wd.remove();
        }
    }
}

pub struct ExtrudeAnimator {
    inner: Rc<RefCell<AnimInner>>,
}

impl ExtrudeAnimator {
    pub fn attach(window: &Window, surface: &impl gtk::prelude::IsA<Container>) -> Rc<Self> {
        let inner = Rc::new(RefCell::new(AnimInner {
            window: window.clone(),
            phase: AnimPhase::IdleOpen,
            seam: ExtrudeSeam::Bottom,
            corner_radii: [0, 0, 0, 0],
            border_widths: [0, 0, 0, 0],
            progress: 1.0,
            start_progress: 1.0,
            target_progress: 1.0,
            awaiting_first_vsync: false,
            start_frame_us: None,
            initial_offset_us: 0,
            duration_us: (EXTRUDE_OPEN_MS as i64) * 1_000,
            tick_id: None,
            watchdog_id: None,
            on_done: None,
        }));

        let inner_draw = Rc::clone(&inner);
        window.connect_draw(move |win, cr| {
            let _ = cr.save();
            cr.set_operator(Operator::Source);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            let _ = cr.paint();
            let _ = cr.restore();

            let (progress, seam, active) = {
                let st = inner_draw.borrow();
                (st.progress, st.seam, st.phase != AnimPhase::IdleOpen)
            };

            if let Some(child) = win.child() {
                if !active && progress >= 0.999 {
                    win.propagate_draw(&child, cr);
                } else if progress > 0.001 {
                    let _ = cr.save();
                    if progress < 0.999 {
                        apply_clip_and_translate(
                            cr,
                            win.allocated_width(),
                            win.allocated_height(),
                            seam,
                            progress,
                        );
                    }
                    win.propagate_draw(&child, cr);
                    let _ = cr.restore();
                }
            }
            glib::Propagation::Stop
        });

        let inner_surface = Rc::clone(&inner);
        let surface: &Container = surface.as_ref();
        surface.connect_draw(move |surf, cr| {
            let (progress, active, corner_radii, border_widths) = {
                let st = inner_surface.borrow();
                (
                    st.progress,
                    st.phase != AnimPhase::IdleOpen,
                    st.corner_radii,
                    st.border_widths,
                )
            };
            let alpha = if !active && progress >= 0.999 {
                1.0
            } else {
                content_alpha_for_progress(progress)
            };
            draw_surface_clipped(surf, cr, alpha, corner_radii, border_widths);
            glib::Propagation::Stop
        });

        Rc::new(Self { inner })
    }

    pub fn is_closing(&self) -> bool {
        self.inner.borrow().phase == AnimPhase::Closing
    }

    pub fn set_anchor_geometry(&self, anchor: &AnchorGeometry) {
        let mut st = self.inner.borrow_mut();
        st.corner_radii = anchor.corner_radii;
        st.border_widths = anchor.border_widths;
        if st.window.is_visible() {
            st.window.queue_draw();
        }
    }

    pub fn open(&self, seam: ExtrudeSeam) {
        self.start(seam, true, None);
    }

    pub fn close<F>(&self, seam: ExtrudeSeam, on_done: F)
    where
        F: FnOnce(bool) + 'static,
    {
        self.start(seam, false, Some(Box::new(on_done)));
    }

    #[allow(dead_code)]
    pub fn cancel(&self) {
        let mut st = self.inner.borrow_mut();
        st.stop_timers();
        st.phase = AnimPhase::IdleOpen;
        st.progress = 1.0;
        st.awaiting_first_vsync = false;
        st.start_frame_us = None;
        st.initial_offset_us = 0;
        st.on_done = None;
    }

    #[cfg(test)]
    pub fn progress(&self) -> f64 {
        self.inner.borrow().progress
    }

    #[cfg(test)]
    pub fn is_idle(&self) -> bool {
        self.inner.borrow().phase == AnimPhase::IdleOpen
    }

    fn start(&self, seam: ExtrudeSeam, opening: bool, on_done: Option<Box<dyn FnOnce(bool)>>) {
        let animations_enabled = {
            let st = self.inner.borrow();
            st.window
                .settings()
                .is_none_or(|s| s.is_gtk_enable_animations())
        };
        if !animations_enabled {
            let window = {
                let mut st = self.inner.borrow_mut();
                st.stop_timers();
                st.seam = seam;
                st.phase = AnimPhase::IdleOpen;
                let final_p = if opening { 1.0 } else { 0.0 };
                st.start_progress = final_p;
                st.progress = final_p;
                st.target_progress = final_p;
                st.awaiting_first_vsync = false;
                st.start_frame_us = None;
                st.initial_offset_us = 0;
                st.on_done = None;
                st.window.clone()
            };
            if window.is_visible() {
                window.queue_draw();
            }
            if let Some(f) = on_done {
                f(opening);
            }
            return;
        }

        let (window, dur_ms) = {
            let mut st = self.inner.borrow_mut();
            let start_p = match st.phase {
                AnimPhase::Opening | AnimPhase::Closing => st.progress.clamp(0.0, 1.0),
                AnimPhase::IdleOpen => {
                    if opening {
                        0.0
                    } else {
                        1.0
                    }
                }
            };
            let target_p = if opening { 1.0 } else { 0.0 };
            let frac = (target_p - start_p).abs().clamp(0.25, 1.0);
            let base_ms = if opening {
                EXTRUDE_OPEN_MS
            } else {
                EXTRUDE_CLOSE_MS
            };
            let dur_ms = ((base_ms as f64) * frac)
                .round()
                .max(EXTRUDE_MIN_REVERSAL_MS as f64) as u64;

            st.stop_timers();
            st.seam = seam;
            st.phase = if opening {
                AnimPhase::Opening
            } else {
                AnimPhase::Closing
            };
            st.start_progress = start_p;
            st.progress = start_p;
            st.target_progress = target_p;
            st.awaiting_first_vsync = opening && !st.window.is_mapped() && start_p <= 0.001;
            st.start_frame_us = None;
            st.initial_offset_us = 0;
            st.duration_us = (dur_ms as i64).saturating_mul(1_000).max(1_000);
            st.on_done = on_done;
            (st.window.clone(), dur_ms)
        };

        let inner_tick = Rc::clone(&self.inner);
        let tick_id = window.add_tick_callback(move |win, clock| {
            let now_us = clock.frame_time();
            let refresh_us = frame_interval_us(clock, now_us);
            let done_cb = {
                let mut st = inner_tick.borrow_mut();
                if st.phase == AnimPhase::IdleOpen {
                    st.tick_id = None;
                    return glib::ControlFlow::Break;
                }
                if st.awaiting_first_vsync {
                    // Initial map frame before the compositor delivers the first frame callback:
                    // paint a subtle leading edge immediately instead of a blank frame, and defer
                    // anchoring the animation clock until the first post-present VSync tick so
                    // surface-map latency never eats the first 25-35% of the extrusion.
                    st.awaiting_first_vsync = false;
                    let seed_us = (refresh_us / 3).min(st.duration_us / 4).max(1_000);
                    st.initial_offset_us = seed_us;
                    let t = (seed_us as f64 / st.duration_us as f64).clamp(0.0, 1.0);
                    let eased = ease_out_cubic(t);
                    st.progress = (st.start_progress
                        + (st.target_progress - st.start_progress) * eased)
                        .clamp(0.0, 1.0);
                    win.queue_draw();
                    None
                } else {
                    let initial_offset_us = st.initial_offset_us;
                    let start_us = *st.start_frame_us.get_or_insert_with(|| {
                        if initial_offset_us > 0 {
                            now_us.saturating_sub(initial_offset_us + refresh_us)
                        } else {
                            now_us.saturating_sub(refresh_us / 2)
                        }
                    });
                    let elapsed_us = now_us.saturating_sub(start_us).max(0);
                    let t = (elapsed_us as f64 / st.duration_us as f64).clamp(0.0, 1.0);
                    if t >= 1.0 {
                        let opened = st.phase == AnimPhase::Opening;
                        st.tick_id = None;
                        if let Some(wd) = st.watchdog_id.take() {
                            wd.remove();
                        }
                        st.progress = if opened { 1.0 } else { 0.0 };
                        st.phase = AnimPhase::IdleOpen;
                        st.awaiting_first_vsync = false;
                        st.start_frame_us = None;
                        st.initial_offset_us = 0;
                        win.queue_draw();
                        Some((st.on_done.take(), opened))
                    } else {
                        let eased = ease_out_cubic(t);
                        st.progress = (st.start_progress
                            + (st.target_progress - st.start_progress) * eased)
                            .clamp(0.0, 1.0);
                        win.queue_draw();
                        None
                    }
                }
            };
            if let Some((cb, opened)) = done_cb {
                if let Some(f) = cb {
                    f(opened);
                }
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });

        let inner_wd = Rc::clone(&self.inner);
        let wd_id = glib::timeout_add_local_once(
            Duration::from_millis(dur_ms + EXTRUDE_WATCHDOG_SLACK_MS),
            move || {
                let done_cb = {
                    let mut st = inner_wd.borrow_mut();
                    st.watchdog_id = None;
                    if st.phase == AnimPhase::IdleOpen {
                        None
                    } else {
                        let opened = st.phase == AnimPhase::Opening;
                        if let Some(tk) = st.tick_id.take() {
                            tk.remove();
                        }
                        st.progress = if opened { 1.0 } else { 0.0 };
                        st.phase = AnimPhase::IdleOpen;
                        st.awaiting_first_vsync = false;
                        st.start_frame_us = None;
                        st.initial_offset_us = 0;
                        st.window.queue_draw();
                        Some((st.on_done.take(), opened))
                    }
                };
                if let Some((Some(f), opened)) = done_cb {
                    f(opened);
                }
            },
        );

        let mut st = self.inner.borrow_mut();
        st.tick_id = Some(tick_id);
        st.watchdog_id = Some(wd_id);
        if window.is_visible() {
            window.queue_draw();
        }
    }
}

fn apply_clip_and_translate(cr: &Context, w: i32, h: i32, seam: ExtrudeSeam, progress: f64) {
    if w <= 0 || h <= 0 {
        return;
    }
    let wf = f64::from(w);
    let hf = f64::from(h);
    match seam {
        ExtrudeSeam::Bottom => {
            let vis = (hf * progress).round().max(1.0);
            cr.rectangle(0.0, hf - vis, wf, vis);
            cr.clip();
            cr.translate(0.0, hf - vis);
        }
        ExtrudeSeam::Top => {
            let vis = (hf * progress).round().max(1.0);
            cr.rectangle(0.0, 0.0, wf, vis);
            cr.clip();
            cr.translate(0.0, -(hf - vis));
        }
        ExtrudeSeam::Left => {
            let vis = (wf * progress).round().max(1.0);
            cr.rectangle(0.0, 0.0, vis, hf);
            cr.clip();
            cr.translate(-(wf - vis), 0.0);
        }
        ExtrudeSeam::Right => {
            let vis = (wf * progress).round().max(1.0);
            cr.rectangle(wf - vis, 0.0, vis, hf);
            cr.clip();
            cr.translate(wf - vis, 0.0);
        }
    }
}

fn rounded_rect_path(cr: &Context, x: f64, y: f64, w: f64, h: f64, radii: [f64; 4]) {
    let max_r = (w * 0.5).min(h * 0.5).max(0.0);
    let tl = radii[0].clamp(0.0, max_r);
    let tr = radii[1].clamp(0.0, max_r);
    let br = radii[2].clamp(0.0, max_r);
    let bl = radii[3].clamp(0.0, max_r);

    cr.new_sub_path();
    cr.move_to(x + tl, y);
    if tr > 0.0 {
        cr.arc(x + w - tr, y + tr, tr, -FRAC_PI_2, 0.0);
    } else {
        cr.line_to(x + w, y);
    }
    if br > 0.0 {
        cr.arc(x + w - br, y + h - br, br, 0.0, FRAC_PI_2);
    } else {
        cr.line_to(x + w, y + h);
    }
    if bl > 0.0 {
        cr.arc(x + bl, y + h - bl, bl, FRAC_PI_2, PI);
    } else {
        cr.line_to(x, y + h);
    }
    if tl > 0.0 {
        cr.arc(x + tl, y + tl, tl, PI, 3.0 * FRAC_PI_2);
    } else {
        cr.line_to(x, y);
    }
    cr.close_path();
}

fn draw_surface_clipped(
    surface: &Container,
    cr: &Context,
    content_alpha: f64,
    corner_radii: [i32; 4],
    border_widths: [i32; 4],
) {
    let ctx = surface.style_context();
    let margin = ctx.margin(ctx.state());
    let x = f64::from(margin.left);
    let y = f64::from(margin.top);
    let w = f64::from(surface.allocated_width() - i32::from(margin.left) - i32::from(margin.right));
    let h =
        f64::from(surface.allocated_height() - i32::from(margin.top) - i32::from(margin.bottom));
    if w > 0.0 && h > 0.0 {
        gtk::render_background(&ctx, cr, x, y, w, h);
        gtk::render_frame(&ctx, cr, x, y, w, h);
    }

    if content_alpha > 0.001 {
        let [b_t, b_r, b_b, b_l] = border_widths;
        let [r_tl, r_tr, r_br, r_bl] = corner_radii;
        let cx = x + f64::from(b_l);
        let cy = y + f64::from(b_t);
        let cw = (w - f64::from(b_l + b_r)).max(0.0);
        let ch = (h - f64::from(b_t + b_b)).max(0.0);
        let inner_radii = [
            f64::from((r_tl - b_t.max(b_l)).max(0)),
            f64::from((r_tr - b_t.max(b_r)).max(0)),
            f64::from((r_br - b_b.max(b_r)).max(0)),
            f64::from((r_bl - b_b.max(b_l)).max(0)),
        ];

        let _ = cr.save();
        if cw > 0.0 && ch > 0.0 {
            rounded_rect_path(cr, cx, cy, cw, ch, inner_radii);
            cr.clip();
        }
        if content_alpha >= 0.999 {
            for child in surface.children() {
                if child.is_visible() {
                    surface.propagate_draw(&child, cr);
                }
            }
        } else {
            cr.push_group();
            for child in surface.children() {
                if child.is_visible() {
                    surface.propagate_draw(&child, cr);
                }
            }
            let _ = cr.pop_group_to_source();
            let _ = cr.paint_with_alpha(content_alpha);
        }
        let _ = cr.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_alpha_is_monotonic_and_bounded() {
        assert_eq!(content_alpha_for_progress(-0.2), 0.0);
        assert_eq!(content_alpha_for_progress(0.0), 0.0);
        assert_eq!(content_alpha_for_progress(1.0), 1.0);
        assert_eq!(content_alpha_for_progress(1.5), 1.0);
        let a25 = content_alpha_for_progress(0.25);
        let a50 = content_alpha_for_progress(0.5);
        let a75 = content_alpha_for_progress(0.75);
        assert!(0.0 < a25 && a25 < a50 && a50 < a75 && a75 < 1.0);
    }

    #[test]
    fn ease_out_cubic_is_monotonic_and_clamped() {
        assert_eq!(ease_out_cubic(-0.5), 0.0);
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert_eq!(ease_out_cubic(1.5), 1.0);
        let mut prev = 0.0;
        for step in 1..=20 {
            let t = f64::from(step) / 20.0;
            let v = ease_out_cubic(t);
            assert!(v > prev && v <= 1.0);
            prev = v;
        }
        assert!(ease_out_cubic(0.1) > 0.25);
    }
}
