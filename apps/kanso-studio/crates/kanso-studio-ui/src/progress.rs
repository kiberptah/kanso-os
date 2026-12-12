//! Local loading previews share one clock so pausing freezes every sample.
use gtk::{cairo, glib, prelude::*};
use kanso_ui::*;
use std::{
    cell::{Cell, RefCell},
    f64::consts::TAU,
    rc::Rc,
};

// Each end follows the same path, with the trailing end delayed. This
// gives the pulse time to fold against the boundary before it reverses.
const FULL: f64 = 0.46;
const FOLDED: f64 = 0.075;
const HALF_CYCLE: f64 = 1.5;

fn pulse(seconds: f64) -> (f64, f64, f64) {
    let phase = seconds.rem_euclid(2. * HALF_CYCLE);
    let t = phase.min(2. * HALF_CYCLE - phase);
    let ramp = 0.14;
    let travel = HALF_CYCLE - 0.10;
    // Both ends coast at the same speed when the segment is fully extended.
    let speed = (1. + FULL - 2. * FOLDED) / (travel - ramp);
    let lag = (FULL - FOLDED) / speed;
    let duration = travel - lag;
    let distance = |time: f64| {
        let u = (time - 0.05).clamp(0., duration);
        if u < ramp {
            speed * u * u / (2. * ramp)
        } else if u > duration - ramp {
            1. - FOLDED - speed * (duration - u).powi(2) / (2. * ramp)
        } else {
            speed * (u - ramp / 2.)
        }
    };
    let left = distance(t - lag);
    let right = FOLDED + distance(t);
    let width = right - left;
    let compression = ((FULL - width) / (FULL - FOLDED)).clamp(0., 1.);
    let side = if t < HALF_CYCLE / 2. { -1. } else { 1. };
    (left, width, side * compression)
}

// Ease into transparency so the fade has no visible cut at the ends.
// Bright strokes on dark glass need a softer tail than dark strokes on light.
fn fade(level: f64, bright: bool) -> f64 {
    let toe = (level / 0.24).min(1.);
    level.powf(if bright { 1.22 } else { 0.95 }) * toe * (2. - toe)
}

fn paint(
    area: &gtk::DrawingArea,
    cr: &cairo::Context,
    seconds: f64,
    spinner: bool,
    gradient: bool,
) -> Result<(), cairo::Error> {
    let w = f64::from(area.allocated_width());
    let h = f64::from(area.allocated_height());
    let color = area.style_context().color(area.state_flags());
    let rgb = (color.red(), color.green(), color.blue());
    cr.set_line_cap(cairo::LineCap::Round);
    if spinner {
        let start = seconds * TAU / 1.2;
        cr.set_line_width(3.);
        cr.arc(w / 2., h / 2., 12., 0., TAU);
        cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.14);
        cr.stroke()?;
        cr.arc(w / 2., h / 2., 12., start, start + TAU * 0.32);
        cr.set_source_rgb(rgb.0, rgb.1, rgb.2);
    } else {
        gtk::render_background(&area.style_context(), cr, 0., 0., w, h);
        let (start, width, squeeze) = pulse(seconds);
        let x = h / 2. + (w - h) * start;
        let length = (w - h) * width;
        if gradient {
            let shine = cairo::LinearGradient::new(x, 0., x + length, 0.);
            let peak = 0.5 + 0.5 * squeeze;
            let bright = color.green() > 0.5;
            for i in 0..=48 {
                let at = f64::from(i) / 48.;
                let level = 1. - (at - peak).abs() / peak.max(1. - peak);
                shine.add_color_stop_rgba(at, rgb.0, rgb.1, rgb.2, fade(level, bright));
            }
            cr.set_source(&shine)?;
        } else {
            cr.set_source_rgb(rgb.0, rgb.1, rgb.2);
        }
        cr.set_line_width(h);
        cr.move_to(x, h / 2.);
        cr.line_to(x + length, h / 2.);
    }
    cr.stroke()
}

pub fn page() -> gtk::Box {
    let page = column(SECTION);
    let elapsed = Rc::new(Cell::new(5.4_f64));
    let hero = styled(column(18), "ku-panel studio-hero");
    let heading = row();
    let badge = styled(icon("folder-symbolic"), "studio-badge");
    badge.set_pixel_size(24);
    heading.add(&badge);
    let info = column(3);
    info.add(&supporting("Determinate"));
    info.add(&label("Copying files", "kanso-subtitle"));
    heading.pack_start(&info, true, true, 0);
    let percent = label("", "kanso-subtitle");
    heading.add(&percent);
    hero.add(&heading);
    let bar = styled(gtk::ProgressBar::new(), "studio-progress");
    if let Some(a) = bar.accessible() {
        a.set_name("Copying files");
    }
    hero.add(&bar);
    page.add(&hero);

    let samples = row();
    samples.set_homogeneous(true);
    samples.set_spacing(SECTION);
    let segment = styled(gtk::DrawingArea::new(), "studio-pulse");
    segment.set_height_request(8);
    segment.set_valign(gtk::Align::Center);
    let gradient = styled(crate::settings::toggle(true), "studio-switch");
    gradient.set_valign(gtk::Align::Center);
    let caption = label("Segment gradient", "kanso-body");
    caption.set_mnemonic_widget(Some(&gradient));
    if let Some(a) = gradient.accessible() {
        a.set_name("Segment gradient");
    }
    let faded = Rc::new(Cell::new(true));
    let enabled = faded.clone();
    let preview = segment.downgrade();
    gradient.connect_active_notify(move |switch| {
        enabled.set(switch.is_active());
        if let Some(area) = preview.upgrade() {
            area.queue_draw();
        }
    });
    let arc = styled(gtk::DrawingArea::new(), "studio-arc");
    arc.set_size_request(32, 32);
    for (name, area, spinner) in [("Indeterminate", &segment, false), ("Spinner", &arc, true)] {
        let panel = styled(column(14), "ku-panel studio-sample");
        panel.add(&label(name, "kanso-subtitle"));
        let line = row();
        line.set_height_request(32);
        if spinner {
            line.add(area);
            line.add(&body("Connecting to headphones…"));
        } else {
            panel.add(&supporting("Searching for devices…"));
            line.pack_start(area, true, true, 0);
        }
        panel.add(&line);
        samples.add(&panel);
        let time = elapsed.clone();
        let faded = faded.clone();
        area.connect_draw(move |area, cr| {
            let _ = paint(area, cr, time.get(), spinner, faded.get());
            glib::Propagation::Stop
        });
    }
    page.add(&samples);
    let controls = row();
    let pause = button("Pause", Action::Secondary);
    pause.set_width_request(95);
    let restart = button("Restart", Action::Quiet);
    controls.add(&pause);
    controls.add(&restart);
    caption.set_margin_start(GAP);
    controls.add(&caption);
    controls.add(&gradient);
    page.add(&controls);
    page.add(&supporting(
        "These examples loop together. Pause to compare their shapes.",
    ));

    let time = elapsed;
    let update = Rc::new(move |time: f64| {
        let fraction = ((time % 10.) / 9.).min(1.);
        bar.set_fraction(fraction);
        let value = format!("{:.0}%", fraction * 100.);
        if percent.text() != value {
            percent.set_text(&value);
        }
        segment.queue_draw();
        arc.queue_draw();
    });
    let tick = Rc::new(RefCell::new(None::<gtk::TickCallbackId>));
    let host = page.downgrade();
    let start = Rc::new({
        let update = update.clone();
        let time = time.clone();
        let tick = tick.clone();
        move || {
            let Some(page) = host.upgrade() else { return };
            if tick.borrow().is_some() {
                return;
            }
            let last = Cell::new(None);
            let time = time.clone();
            let update = update.clone();
            tick.replace(Some(page.add_tick_callback(move |_, clock| {
                let now = clock.frame_time();
                let delta = now - last.replace(Some(now)).unwrap_or(now);
                time.set(time.get() + delta.min(100_000) as f64 / 1_000_000.);
                update(time.get());
                glib::ControlFlow::Continue
            })));
        }
    });
    update(time.get());
    if page
        .settings()
        .is_some_and(|s| s.is_gtk_enable_animations())
    {
        start();
    } else {
        pause.set_label("Resume");
    }
    let resume = start.clone();
    let play = pause.clone();
    pause.connect_clicked(move |button| {
        let running = tick.borrow_mut().take();
        if let Some(id) = running {
            id.remove();
            button.set_label("Resume");
        } else {
            resume();
            button.set_label("Pause");
        }
    });
    restart.connect_clicked(move |_| {
        time.set(0.);
        update(0.);
        start();
        play.set_label("Pause");
    });
    page
}

#[cfg(test)]
mod tests {
    use super::{fade, pulse};

    #[test]
    fn pulse_compresses_against_both_ends() {
        let (left, narrow, start) = pulse(0.);
        let (center, wide, middle) = pulse(0.75);
        let (right, end_width, end) = pulse(1.5);
        assert_eq!(left, 0.);
        assert!((start + 1.).abs() < 1e-9 && (end - 1.).abs() < 1e-9);
        assert!((narrow - end_width).abs() < 1e-9);
        assert!((right + end_width - 1.).abs() < 1e-9);
        assert!((center + wide / 2. - 0.5).abs() < 1e-9);
        assert!(middle.abs() < 1e-9);
        assert!((wide - 0.46).abs() < 1e-9);
        assert!((narrow - 0.075).abs() < 1e-9);
        for time in [0.1, 0.2, 0.3, 0.4] {
            let (x, width, _) = pulse(time);
            assert_eq!(x, 0.);
            assert!(width > pulse(time - 0.05).1);
            for t in [1.5 - time, 1.5 + time] {
                let (x, w, _) = pulse(t);
                assert!((x + w - 1.).abs() < 1e-9);
                assert!((width - w).abs() < 1e-9);
            }
        }
        let mut previous = narrow;
        for frame in 0..=1800 {
            let (x, width, _) = pulse(f64::from(frame) / 600.);
            assert!(x >= 0. && x + width <= 1.);
            assert!((width - previous).abs() < 0.002, "abrupt compression");
            previous = width;
        }
    }

    #[test]
    fn fade_is_continuous_from_clear_to_solid() {
        for bright in [true, false] {
            assert_eq!(fade(0., bright), 0.);
            assert_eq!(fade(1., bright), 1.);
            for i in 1..=100 {
                let x = f64::from(i) / 100.;
                let step = fade(x, bright) - fade(x - 0.01, bright);
                assert!(step > 0. && step < 0.02);
            }
        }
    }
}
