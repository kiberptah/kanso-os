//! Local loading previews share one clock so pausing freezes every sample.
use gtk::{cairo, glib, prelude::*};
use kanso_ui::*;
use std::{
    cell::{Cell, RefCell},
    f64::consts::TAU,
    rc::Rc,
};

// Normalized start, width and signed compression. The eighth power keeps
// the squeeze near each turnaround and eases it out as the pulse accelerates.
fn pulse(seconds: f64) -> (f64, f64, f64) {
    let position = -(seconds * TAU / 3.).cos();
    let squeeze = position.signum() * position.powi(8);
    let width = 0.32 - 0.15 * squeeze.abs();
    ((position + 1.) * 0.5 * (1. - width), width, squeeze)
}

fn paint(
    area: &gtk::DrawingArea,
    cr: &cairo::Context,
    seconds: f64,
    spinner: bool,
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
        let shine = cairo::LinearGradient::new(x, 0., x + length, 0.);
        // Gather the brightest part against the rounded end of the track.
        let peak = 0.5 + 0.38 * squeeze;
        let left = (-squeeze).max(0.);
        let right = squeeze.max(0.);
        for (at, alpha) in [
            (0., 0.82 * left),
            (peak * 0.35, 0.14 + 0.76 * left),
            (peak * 0.78, 0.78 + 0.2 * left),
            (peak, 1.),
            (peak + (1. - peak) * 0.22, 0.78 + 0.2 * right),
            (peak + (1. - peak) * 0.65, 0.14 + 0.76 * right),
            (1., 0.82 * right),
        ] {
            shine.add_color_stop_rgba(at, rgb.0, rgb.1, rgb.2, alpha);
        }
        cr.set_source(&shine)?;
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
        area.connect_draw(move |area, cr| {
            let _ = paint(area, cr, time.get(), spinner);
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
    use super::pulse;

    #[test]
    fn pulse_compresses_against_both_ends() {
        let (left, narrow, start) = pulse(0.);
        let (center, wide, middle) = pulse(0.75);
        let (right, end_width, end) = pulse(1.5);
        assert_eq!((left, start, end), (0., -1., 1.));
        assert_eq!(narrow, end_width);
        assert!((right + end_width - 1.).abs() < 1e-9);
        assert!((center + wide / 2. - 0.5).abs() < 1e-9);
        assert!(middle.abs() < 1e-9 && narrow < wide * 0.6);
        for frame in 0..=180 {
            let (x, width, _) = pulse(f64::from(frame) / 60.);
            assert!(x >= 0. && x + width <= 1.);
        }
    }
}
