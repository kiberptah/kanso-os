//! One pointer capture corresponds to one history command. Work with a draft so
//! Escape, tool switches, and undo can drop it without touching saved content.
use crate::*;
use gdk::{keys::constants as keys, ModifierType as Mask};
use gtk::{cairo, glib::Propagation};
use tools::{Brush, BrushStroke, Combine, Handle, Point, Selection};

mod display;
mod input;

#[derive(Default)]
pub struct View {
    scale: Option<f64>,
    pan: Point,
    panning: Option<(Point, Point, u32)>,
    space: bool,
    pointer: Option<Point>,
    compare: Option<bool>,
    cursor: Option<&'static str>,
    clone_source: Option<(Point, std::sync::Arc<image::RgbaImage>)>,
    sample_layer: Option<cairo::ImageSurface>,
    clone_offset: Option<Point>,
    drag: Option<Draft>,
    cache: Option<cairo::ImageSurface>,
    outline: Option<(Selection, Vec<(Point, Point)>)>,
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Position {
    scale: Option<f64>,
    pan: Point,
}

impl View {
    pub fn position(&self) -> Position {
        Position {
            scale: self.scale,
            pan: self.panning.map_or(self.pan, |(_, start, _)| start),
        }
    }

    pub fn restore(&mut self, position: Position) {
        *self = Self {
            scale: position.scale,
            pan: position.pan,
            ..Self::default()
        }
    }
}

struct Draft {
    s: State,
    start: Point,
    at: Point,
    button: u32,
    opts: Options,
    op: Operation,
    label: &'static str,
    changed: bool,
    guides: [Option<f64>; 2],
}

enum Operation {
    Stroke(BrushStroke),
    Transform { base: State, handle: Option<Handle> },
    Shape,
    Gradient,
    Text,
    Marquee,
    Select { path: Vec<Point>, combine: Combine },
}

#[derive(Clone, Copy)]
struct Frame {
    scale: f64,
    x: f64,
    y: f64,
}
impl Frame {
    fn image(self, p: Point) -> Point {
        ((p.0 - self.x) / self.scale, (p.1 - self.y) / self.scale)
    }
    fn screen(self, p: Point) -> Point {
        (p.0 * self.scale + self.x, p.1 * self.scale + self.y)
    }
}

fn size(a: &App) -> Point {
    (
        a.canvas.allocated_width() as f64,
        a.canvas.allocated_height() as f64,
    )
}
fn frame(a: &App) -> Frame {
    let (w, h) = size(a);
    let view = a.view.borrow();
    let state = a.state.borrow();
    let (dw, dh) = (state.doc.width as f64, state.doc.height as f64);
    let scale = view
        .scale
        .unwrap_or_else(|| ((w - 48.) / dw).min((h - 48.) / dh).clamp(0.002, 32.));
    Frame {
        scale,
        x: ((w - dw * scale) * 0.5 + view.pan.0).round(),
        y: ((h - dh * scale) * 0.5 + view.pan.1).round(),
    }
}

pub fn percent(a: &Rc<App>) -> u32 {
    (frame(a).scale * 100.).round().max(1.) as u32
}

pub fn invalidate(a: &Rc<App>) {
    let mut view = a.view.borrow_mut();
    view.cache = None;
    view.compare = None;
    view.sample_layer = None;
    view.drag = None;
    view.panning = None;
    if a.state.borrow().selection.is_none() {
        view.outline = None
    }
    drop(view);
    a.canvas.queue_draw()
}

pub fn fit(a: &Rc<App>) {
    *a.view.borrow_mut() = View::default();
    update_zoom(a)
}
fn update_zoom(a: &Rc<App>) {
    a.zoom.set_label(&format!("{}%", percent(a)));
    a.canvas.queue_draw()
}
pub fn zoom(a: &Rc<App>, factor: f64) {
    let (w, h) = size(a);
    zoom_at(a, factor, (w / 2., h / 2.));
}
fn zoom_at(a: &Rc<App>, factor: f64, p: Point) {
    let frame = frame(a);
    let (w, h) = size(a);
    let mut v = a.view.borrow_mut();
    let scale = if factor == 0. {
        1.
    } else {
        (frame.scale * factor).clamp(0.002, 128.)
    };
    let k = scale / frame.scale;
    v.pan = (
        v.pan.0 * k + (p.0 - w / 2.) * (1. - k),
        v.pan.1 * k + (p.1 - h / 2.) * (1. - k),
    );
    v.scale = Some(scale);
    drop(v);
    update_zoom(a)
}

pub fn cancel(a: &Rc<App>) -> bool {
    let mut v = a.view.borrow_mut();
    if let Some((_, pan, _)) = v.panning.take() {
        v.pan = pan
    } else if v.drag.take().is_none() {
        return false;
    }
    v.cache = None;
    drop(v);
    a.canvas.queue_draw();
    true
}

/// If a pixel region cannot be lifted, moving a different item underneath
/// it (or the whole layer) would silently change the wrong part of the image.
fn lift_region(a: &Rc<App>, s: &mut State, copy: bool) -> bool {
    if tools::lift(s, copy) {
        true
    } else {
        a.status
            .set_text("Select pixels on a visible, unlocked pixel object");
        false
    }
}

pub fn nudge(a: &Rc<App>, dx: f64, dy: f64) {
    let mut s = a.state.borrow_mut();
    if s.selection.is_some() && !lift_region(a, &mut s, false) {
        return;
    }
    if tools::nudge(&mut s, dx, dy) {
        drop(s);
        commit(a, "Nudge")
    }
}

pub fn begin_transform(a: &Rc<App>) {
    let mut s = a.state.borrow_mut();
    if s.selection.is_some() {
        if !lift_region(a, &mut s, false) {
            return;
        }
        drop(s);
        commit(a, "Lift selection")
    } else {
        if s.selected.is_empty() {
            s.selected = s
                .layer()
                .objects
                .iter()
                .enumerate()
                .filter(|(_, o)| o.visible && !o.locked)
                .map(|(i, _)| i)
                .collect()
        }
        drop(s)
    }
    set_tool(a, Tool::Move)
}
pub fn apply_crop(a: &Rc<App>) {
    let mut s = a.state.borrow_mut();
    if let Some((x, y, w, h)) = s.selection.as_ref().and_then(Selection::bounds) {
        if tools::crop(&mut s, x, y, w, h) {
            drop(s);
            fit(a);
            commit(a, "Crop image")
        }
    } else {
        a.status.set_text("Drag to select a crop first")
    }
}

pub fn key(a: &Rc<App>, key: gdk::keys::Key, pressed: bool) -> bool {
    if key == keys::space {
        a.view.borrow_mut().space = pressed;
        input::cursor(a);
        return true;
    }
    if !pressed {
        return false;
    }
    let tool = a.options.borrow().tool;
    match key {
        keys::Escape => cancel(a),
        keys::Return | keys::KP_Enter if tool == Tool::Crop => {
            apply_crop(a);
            true
        }
        keys::Left | keys::Right | keys::Up | keys::Down if tool == Tool::Move => {
            let (x, y) = match key {
                keys::Left => (-1., 0.),
                keys::Right => (1., 0.),
                keys::Up => (0., -1.),
                _ => (0., 1.),
            };
            nudge(a, x, y);
            true
        }
        _ => false,
    }
}

pub fn connect(a: &Rc<App>) {
    use gdk::EventMask as Events;
    // Keep every motion sample on the canvas. GTK still batches repaints.
    a.canvas.connect_realize(|area| {
        if let Some(window) = area.window() {
            window.set_event_compression(false);
        }
    });
    a.canvas.add_events(
        Events::BUTTON_PRESS_MASK
            | Events::BUTTON_RELEASE_MASK
            | Events::POINTER_MOTION_MASK
            | Events::SCROLL_MASK
            | Events::SMOOTH_SCROLL_MASK
            | Events::LEAVE_NOTIFY_MASK,
    );
    let b = a.clone();
    a.canvas.connect_draw(move |_, cr| {
        if let Err(err) = display::draw(&b, cr) {
            b.status.set_text(&format!("Canvas: {err}"))
        }
        Propagation::Stop
    });
    let b = a.clone();
    a.canvas.connect_size_allocate(move |_, _| {
        if b.view.borrow().scale.is_none() {
            b.zoom.set_label(&format!("{}%", percent(&b)));
        }
    });
    let b = a.clone();
    a.canvas.connect_button_press_event(move |area, e| {
        area.grab_focus();
        input::press(&b, e);
        Propagation::Stop
    });
    let b = a.clone();
    a.canvas.connect_motion_notify_event(move |_, e| {
        input::motion(&b, e);
        Propagation::Stop
    });
    let b = a.clone();
    a.canvas.connect_button_release_event(move |_, e| {
        input::release(&b, e);
        Propagation::Stop
    });
    let b = a.clone();
    a.canvas.connect_leave_notify_event(move |w, _| {
        b.view.borrow_mut().pointer = None;
        w.queue_draw();
        Propagation::Proceed
    });
    let b = a.clone();
    a.window.connect_focus_out_event(move |_, _| {
        b.view.borrow_mut().space = false;
        cancel(&b);
        Propagation::Proceed
    });
    let b = a.clone();
    a.canvas.connect_grab_broken_event(move |_, e| {
        if !e.is_keyboard() {
            cancel(&b);
        }
        Propagation::Proceed
    });
    let b = a.clone();
    a.canvas.connect_scroll_event(move |_, e| {
        use gdk::ScrollDirection as Dir;
        let (dx, dy) = match e.direction() {
            Dir::Smooth => e.delta(),
            Dir::Up => (0., -1.),
            Dir::Down => (0., 1.),
            Dir::Left => (-1., 0.),
            Dir::Right => (1., 0.),
            _ => (0., 0.),
        };
        if b.view.borrow().drag.is_none() {
            if e.state().contains(Mask::CONTROL_MASK) {
                zoom_at(&b, 1.2_f64.powf(-dy), e.position())
            } else {
                let mut v = b.view.borrow_mut();
                if e.state().contains(Mask::SHIFT_MASK) {
                    v.pan.0 -= (dx + dy) * 48.
                } else {
                    v.pan.0 -= dx * 48.;
                    v.pan.1 -= dy * 48.
                }
                b.canvas.queue_draw()
            }
        }
        Propagation::Stop
    });
}

/// Temporarily skip just the chosen stack in the viewport. Saving, copying
/// and exporting still use the actual document.
pub fn compare(a: &Rc<App>, scope: Option<bool>) {
    let mut v = a.view.borrow_mut();
    v.compare = scope;
    v.cache = None;
    a.canvas.queue_draw()
}

#[cfg(test)]
mod tests;
