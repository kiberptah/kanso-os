use gtk::cairo::{Context, Operator};
use gtk::glib;
use gtk::prelude::{BinExt, Cast, ContainerExt, StyleContextExt, WidgetExt, WidgetExtManual};
use gtk::{Bin, Container, Widget, Window};
use kanso_volume_core::taskbar::TaskbarEdge;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const EXTRUDE_OPEN_MS: u64 = 170;
pub const EXTRUDE_CLOSE_MS: u64 = 130;
const EXTRUDE_MIN_REVERSAL_MS: u64 = 45;
const EXTRUDE_WATCHDOG_SLACK_MS: u64 = 120;

const SEAM_CLASSES: [&str; 4] = ["seam-bottom", "seam-top", "seam-left", "seam-right"];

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
    surface: &Widget,
    shell: &Window,
    seam: ExtrudeSeam,
    extruded: bool,
    floating: bool,
) {
    let target = seam.css_class();
    set_class(surface, "kanso-extruded", true);
    set_class(surface, "floating", floating || !extruded);
    for cls in SEAM_CLASSES {
        set_class(surface, cls, cls == target);
    }
    let shell_ctx = shell.style_context();
    shell_ctx.add_class("kanso-extruded-shell");
}

fn ease_out_cubic(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

pub fn content_alpha_for_progress(progress: f64) -> f64 {
    let p = progress.clamp(0.0, 1.0);
    p * p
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
    progress: f64,
    start_progress: f64,
    target_progress: f64,
    started_at: Option<Instant>,
    duration: Duration,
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
            progress: 1.0,
            start_progress: 1.0,
            target_progress: 1.0,
            started_at: None,
            duration: Duration::from_millis(EXTRUDE_OPEN_MS),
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
            let (progress, active) = {
                let st = inner_surface.borrow();
                (st.progress, st.phase != AnimPhase::IdleOpen)
            };
            if !active && progress >= 0.999 {
                return glib::Propagation::Proceed;
            }
            let alpha = content_alpha_for_progress(progress);
            if alpha >= 0.999 {
                return glib::Propagation::Proceed;
            }
            draw_surface_with_faded_content(surf, cr, alpha);
            glib::Propagation::Stop
        });

        Rc::new(Self { inner })
    }

    pub fn is_closing(&self) -> bool {
        self.inner.borrow().phase == AnimPhase::Closing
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

    pub fn cancel(&self) {
        let mut st = self.inner.borrow_mut();
        st.stop_timers();
        st.phase = AnimPhase::IdleOpen;
        st.progress = 1.0;
        st.started_at = None;
        st.on_done = None;
    }

    fn start(&self, seam: ExtrudeSeam, opening: bool, on_done: Option<Box<dyn FnOnce(bool)>>) {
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
            st.started_at = if st.window.is_mapped() {
                Some(Instant::now())
            } else {
                None
            };
            st.duration = Duration::from_millis(dur_ms);
            st.on_done = on_done;
            (st.window.clone(), dur_ms)
        };

        let inner_tick = Rc::clone(&self.inner);
        let tick_id = window.add_tick_callback(move |win, _| {
            let done_cb = {
                let mut st = inner_tick.borrow_mut();
                if st.phase == AnimPhase::IdleOpen {
                    st.tick_id = None;
                    return glib::ControlFlow::Break;
                }
                let started = *st.started_at.get_or_insert_with(Instant::now);
                let elapsed = started.elapsed().as_secs_f64();
                let dur = st.duration.as_secs_f64().max(0.001);
                let t = (elapsed / dur).clamp(0.0, 1.0);
                if t >= 1.0 {
                    let opened = st.phase == AnimPhase::Opening;
                    st.tick_id = None;
                    if let Some(wd) = st.watchdog_id.take() {
                        wd.remove();
                    }
                    st.progress = if opened { 1.0 } else { 0.0 };
                    st.phase = AnimPhase::IdleOpen;
                    st.started_at = None;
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
                        st.started_at = None;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SurfacePhase {
    IdleClosed,
    IdleOpen,
    Opening,
    Closing,
}

struct SurfaceAnimInner {
    host: Widget,
    repaint_target: Widget,
    phase: SurfacePhase,
    seam: ExtrudeSeam,
    progress: f64,
    start_progress: f64,
    target_progress: f64,
    started_at: Option<Instant>,
    duration: Duration,
    tick_id: Option<gtk::TickCallbackId>,
    watchdog_id: Option<glib::SourceId>,
    on_done: Option<Box<dyn FnOnce(bool)>>,
}

impl SurfaceAnimInner {
    fn stop_timers(&mut self) {
        if let Some(tick) = self.tick_id.take() {
            tick.remove();
        }
        if let Some(wd) = self.watchdog_id.take() {
            wd.remove();
        }
    }
}

/// In-window extruded surface animator (clips and translates a child surface out of an
/// internal seam without clearing the parent window or altering outer layout).
pub struct SurfaceExtrudeAnimator {
    inner: Rc<RefCell<SurfaceAnimInner>>,
}

impl SurfaceExtrudeAnimator {
    pub fn attach(
        host: &impl gtk::prelude::IsA<Bin>,
        surface: &impl gtk::prelude::IsA<Container>,
        repaint_target: &impl gtk::prelude::IsA<Widget>,
    ) -> Rc<Self> {
        let host_bin: &Bin = host.as_ref();
        let inner = Rc::new(RefCell::new(SurfaceAnimInner {
            host: host_bin.clone().upcast(),
            repaint_target: repaint_target.as_ref().clone(),
            phase: SurfacePhase::IdleClosed,
            seam: ExtrudeSeam::Bottom,
            progress: 0.0,
            start_progress: 0.0,
            target_progress: 0.0,
            started_at: None,
            duration: Duration::from_millis(EXTRUDE_OPEN_MS),
            tick_id: None,
            watchdog_id: None,
            on_done: None,
        }));

        let inner_draw = Rc::clone(&inner);
        host_bin.connect_draw(move |bin, cr| {
            let (progress, seam, active) = {
                let st = inner_draw.borrow();
                (
                    st.progress,
                    st.seam,
                    matches!(st.phase, SurfacePhase::Opening | SurfacePhase::Closing),
                )
            };

            if let Some(child) = bin.child() {
                if !active && progress >= 0.999 {
                    bin.propagate_draw(&child, cr);
                } else if progress > 0.001 {
                    let _ = cr.save();
                    if progress < 0.999 {
                        apply_clip_and_translate(
                            cr,
                            bin.allocated_width(),
                            bin.allocated_height(),
                            seam,
                            progress,
                        );
                    }
                    bin.propagate_draw(&child, cr);
                    let _ = cr.restore();
                }
            }
            glib::Propagation::Stop
        });

        let inner_surface = Rc::clone(&inner);
        let surface_container: &Container = surface.as_ref();
        surface_container.connect_draw(move |surf, cr| {
            let (progress, active) = {
                let st = inner_surface.borrow();
                (
                    st.progress,
                    matches!(st.phase, SurfacePhase::Opening | SurfacePhase::Closing),
                )
            };
            if !active && progress >= 0.999 {
                return glib::Propagation::Proceed;
            }
            let alpha = content_alpha_for_progress(progress);
            if alpha >= 0.999 {
                return glib::Propagation::Proceed;
            }
            draw_surface_with_faded_content(surf, cr, alpha);
            glib::Propagation::Stop
        });

        Rc::new(Self { inner })
    }

    pub fn progress(&self) -> f64 {
        self.inner.borrow().progress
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

    pub fn cancel_closed(&self) {
        let mut st = self.inner.borrow_mut();
        st.stop_timers();
        st.phase = SurfacePhase::IdleClosed;
        st.progress = 0.0;
        st.start_progress = 0.0;
        st.target_progress = 0.0;
        st.started_at = None;
        st.on_done = None;
        st.repaint_target.queue_draw();
    }

    fn start(&self, seam: ExtrudeSeam, opening: bool, on_done: Option<Box<dyn FnOnce(bool)>>) {
        let (host, repaint_target, dur_ms) = {
            let mut st = self.inner.borrow_mut();
            let start_p = match st.phase {
                SurfacePhase::Opening | SurfacePhase::Closing => st.progress.clamp(0.0, 1.0),
                SurfacePhase::IdleOpen => 1.0,
                SurfacePhase::IdleClosed => 0.0,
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
                SurfacePhase::Opening
            } else {
                SurfacePhase::Closing
            };
            st.start_progress = start_p;
            st.progress = start_p;
            st.target_progress = target_p;
            st.started_at = if st.host.is_mapped() {
                Some(Instant::now())
            } else {
                None
            };
            st.duration = Duration::from_millis(dur_ms);
            st.on_done = on_done;
            (st.host.clone(), st.repaint_target.clone(), dur_ms)
        };

        let inner_tick = Rc::clone(&self.inner);
        let tick_id = host.add_tick_callback(move |_, _| {
            let done_cb = {
                let mut st = inner_tick.borrow_mut();
                if matches!(st.phase, SurfacePhase::IdleOpen | SurfacePhase::IdleClosed) {
                    st.tick_id = None;
                    return glib::ControlFlow::Break;
                }
                let started = *st.started_at.get_or_insert_with(Instant::now);
                let elapsed = started.elapsed().as_secs_f64();
                let dur = st.duration.as_secs_f64().max(0.001);
                let t = (elapsed / dur).clamp(0.0, 1.0);
                if t >= 1.0 {
                    let opened = st.phase == SurfacePhase::Opening;
                    st.tick_id = None;
                    if let Some(wd) = st.watchdog_id.take() {
                        wd.remove();
                    }
                    st.progress = if opened { 1.0 } else { 0.0 };
                    st.phase = if opened {
                        SurfacePhase::IdleOpen
                    } else {
                        SurfacePhase::IdleClosed
                    };
                    st.started_at = None;
                    st.repaint_target.queue_draw();
                    Some((st.on_done.take(), opened))
                } else {
                    let eased = ease_out_cubic(t);
                    st.progress = (st.start_progress
                        + (st.target_progress - st.start_progress) * eased)
                        .clamp(0.0, 1.0);
                    st.repaint_target.queue_draw();
                    None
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
                    if matches!(st.phase, SurfacePhase::IdleOpen | SurfacePhase::IdleClosed) {
                        None
                    } else {
                        let opened = st.phase == SurfacePhase::Opening;
                        if let Some(tk) = st.tick_id.take() {
                            tk.remove();
                        }
                        st.progress = if opened { 1.0 } else { 0.0 };
                        st.phase = if opened {
                            SurfacePhase::IdleOpen
                        } else {
                            SurfacePhase::IdleClosed
                        };
                        st.started_at = None;
                        st.repaint_target.queue_draw();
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
        if repaint_target.is_visible() {
            repaint_target.queue_draw();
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

fn draw_surface_with_faded_content(surface: &Container, cr: &Context, content_alpha: f64) {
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
        cr.push_group();
        for child in surface.children() {
            if child.is_visible() {
                surface.propagate_draw(&child, cr);
            }
        }
        let _ = cr.pop_group_to_source();
        let _ = cr.paint_with_alpha(content_alpha);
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
}
