use super::*;
use gtk::cairo::{Context, LinearGradient};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

#[derive(Clone, Copy)]
pub(super) enum Channel {
    SaturationValue,
    Hue,
    Alpha,
}

fn rounded(c: &Context, w: f64, h: f64, r: f64) {
    c.new_sub_path();
    c.arc(w - r, r, r, -FRAC_PI_2, 0.);
    c.arc(w - r, h - r, r, 0., FRAC_PI_2);
    c.arc(r, h - r, r, FRAC_PI_2, PI);
    c.arc(r, r, r, PI, PI + FRAC_PI_2);
    c.close_path()
}

fn checker(c: &Context, w: f64, h: f64) {
    c.set_source_rgb(0.93, 0.93, 0.93);
    let _ = c.paint();
    c.set_source_rgb(0.68, 0.68, 0.68);
    for y in 0..(h / 5.).ceil() as i32 {
        for x in 0..(w / 5.).ceil() as i32 {
            if (x + y) % 2 == 0 {
                c.rectangle(f64::from(x) * 5., f64::from(y) * 5., 5., 5.)
            }
        }
    }
    let _ = c.fill();
}

pub(super) fn chip(c: &Context, x: f64, y: f64, w: f64, h: f64, color: Color, marked: bool) {
    let _ = c.save();
    c.translate(x, y);
    rounded(c, w, h, w.min(h) * 0.25);
    c.clip();
    let [r, g, b, a] = color.map(|v| f64::from(v) / 255.);
    if a < 1. {
        checker(c, w, h)
    }
    c.set_source_rgba(r, g, b, a);
    let _ = c.paint();
    if marked {
        let ink = if (r * 0.3 + g * 0.6 + b * 0.1) * a + 0.8 * (1. - a) > 0.56 {
            0.08
        } else {
            1.
        };
        c.set_source_rgb(ink, ink, ink);
        c.set_line_width(2.3);
        c.set_line_cap(gtk::cairo::LineCap::Round);
        c.set_line_join(gtk::cairo::LineJoin::Round);
        c.move_to(w * 0.29, h * 0.49);
        c.line_to(w * 0.45, h * 0.66);
        c.line_to(w * 0.73, h * 0.35);
        let _ = c.stroke();
    }
    let _ = c.restore();
}

fn paint(c: &Context, channel: Channel, w: f64, h: f64, hsv: [f64; 3], color: Color) {
    let [hue, sat, val] = hsv;
    let gradient = LinearGradient::new(0., 0., w, 0.);
    let _ = c.save();
    rounded(c, w, h, 7.);
    c.clip();
    let pos = match channel {
        Channel::SaturationValue => {
            let [r, g, b, _] = rgb([hue, 1., 1.], 255).map(|v| f64::from(v) / 255.);
            gradient.add_color_stop_rgb(0., 1., 1., 1.);
            gradient.add_color_stop_rgb(1., r, g, b);
            let _ = c.set_source(&gradient);
            let _ = c.paint();
            let shade = LinearGradient::new(0., 0., 0., h);
            shade.add_color_stop_rgba(0., 0., 0., 0., 0.);
            shade.add_color_stop_rgb(1., 0., 0., 0.);
            let _ = c.set_source(&shade);
            let _ = c.paint();
            (sat, 1. - val)
        }
        Channel::Hue => {
            for i in 0..=6 {
                let stop = f64::from(i) / 6.;
                let [r, g, b, _] = rgb([stop, 1., 1.], 255).map(|v| f64::from(v) / 255.);
                gradient.add_color_stop_rgb(stop, r, g, b)
            }
            let _ = c.set_source(&gradient);
            let _ = c.paint();
            (hue, 0.5)
        }
        Channel::Alpha => {
            checker(c, w, h);
            let [r, g, b, a] = color.map(|v| f64::from(v) / 255.);
            gradient.add_color_stop_rgba(0., r, g, b, 0.);
            gradient.add_color_stop_rgba(1., r, g, b, 1.);
            let _ = c.set_source(&gradient);
            let _ = c.paint();
            (a, 0.5)
        }
    };
    let _ = c.restore();
    let x = (pos.0 * w).clamp(6., w.max(12.) - 6.);
    let y = (pos.1 * h).clamp(6., h.max(12.) - 6.);
    c.arc(x, y, 4.8, 0., TAU);
    c.set_line_width(3.5);
    c.set_source_rgba(0., 0., 0., 0.55);
    let _ = c.stroke_preserve();
    c.set_line_width(2.);
    c.set_source_rgb(1., 1., 1.);
    let _ = c.stroke();
}

pub(super) fn adjust(a: &Rc<App>, channel: Channel, point: (f64, f64), release: bool) {
    let mut alpha = active(a)[3];
    let mut p = a.palette.borrow_mut();
    match channel {
        Channel::SaturationValue => {
            p.hsv[1] = point.0;
            p.hsv[2] = 1. - point.1
        }
        Channel::Hue => p.hsv[0] = point.0,
        Channel::Alpha => alpha = (point.0 * 255.).round() as u8,
    }
    let color = rgb(p.hsv, alpha);
    p.picker_drag = !release;
    let secondary = p.secondary;
    drop(p);
    if release {
        select(a, color);
    } else {
        preview_color(a, color, secondary);
        sync(a)
    }
}
fn point(w: &gtk::DrawingArea, (x, y): (f64, f64)) -> (f64, f64) {
    (
        (x / f64::from(w.allocated_width().max(1))).clamp(0., 1.),
        (y / f64::from(w.allocated_height().max(1))).clamp(0., 1.),
    )
}

pub(super) fn build(a: &Rc<App>, panel: &gtk::Box) {
    for (channel, name, height) in [
        (Channel::SaturationValue, "Saturation and value", 80),
        (Channel::Hue, "Hue", 14),
        (Channel::Alpha, "Opacity", 14),
    ] {
        let field = gtk::DrawingArea::new();
        field.set_size_request(100, height);
        field.set_tooltip_text(Some(name));
        if let Some(access) = field.accessible() {
            access.set_name(name)
        }
        field.add_events(
            gdk::EventMask::BUTTON_PRESS_MASK
                | gdk::EventMask::BUTTON_RELEASE_MASK
                | gdk::EventMask::BUTTON1_MOTION_MASK,
        );
        let app = Rc::downgrade(a);
        field.connect_draw(move |w, c| {
            if let Some(a) = app.upgrade() {
                paint(
                    c,
                    channel,
                    f64::from(w.allocated_width()),
                    f64::from(w.allocated_height()),
                    a.palette.borrow().hsv,
                    active(&a),
                )
            }
            glib::Propagation::Stop
        });
        let app = Rc::downgrade(a);
        field.connect_button_press_event(move |w, e| {
            if let Some(a) = app.upgrade().filter(|_| e.button() == 1) {
                a.canvas.grab_focus();
                adjust(&a, channel, point(w, e.position()), false)
            }
            glib::Propagation::Stop
        });
        let app = Rc::downgrade(a);
        field.connect_motion_notify_event(move |w, e| {
            if let Some(a) = app.upgrade().filter(|a| a.palette.borrow().picker_drag) {
                adjust(&a, channel, point(w, e.position()), false)
            }
            glib::Propagation::Stop
        });
        let app = Rc::downgrade(a);
        field.connect_button_release_event(move |w, e| {
            if let Some(a) = app
                .upgrade()
                .filter(|a| e.button() == 1 && a.palette.borrow().picker_drag)
            {
                adjust(&a, channel, point(w, e.position()), true)
            }
            glib::Propagation::Stop
        });
        panel.add(&field);
    }
}

pub(super) fn precise(a: &Rc<App>, use_hsv: bool) {
    let c = active(a);
    let [h, s, v] = a.palette.borrow().hsv;
    let values = if use_hsv {
        [h * 360., s * 100., v * 100., c[3] as f64]
    } else {
        c.map(f64::from)
    };
    let channels = if use_hsv {
        [
            ("Hue (°)", 360.),
            ("Saturation (%)", 100.),
            ("Value (%)", 100.),
            ("Alpha", 255.),
        ]
    } else {
        [
            ("Red", 255.),
            ("Green", 255.),
            ("Blue", 255.),
            ("Alpha", 255.),
        ]
    };
    let body = ku::column(8);
    let fields = std::array::from_fn::<_, 4, _>(|i| {
        let (name, max) = channels[i];
        let field = number(name, values[i].round(), 0., max);
        body.add(&ku::setting(name, &field));
        field
    });
    if modal(
        a,
        if use_hsv { "HSV color" } else { "RGB color" },
        &body,
        ("Apply", Action::Primary),
        None,
    ) != 1
    {
        return;
    }
    let n = fields.map(|f| f.value());
    if use_hsv {
        let hsv = [n[0] / 360., n[1] / 100., n[2] / 100.];
        a.palette.borrow_mut().hsv = hsv;
        select(a, rgb(hsv, n[3] as u8))
    } else {
        select(a, n.map(|v| v as u8))
    }
}
