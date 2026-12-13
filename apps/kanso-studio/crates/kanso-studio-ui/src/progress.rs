//! Local loading previews share one clock so pausing freezes every sample.
use gtk::{cairo, glib, prelude::*};
use kanso_ui::*;
use std::{
    cell::{Cell, RefCell},
    f64::consts::TAU,
    rc::Rc,
};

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
        cr.set_source_rgb(rgb.0, rgb.1, rgb.2);
        segment_path(cr, w, h, seconds);
    }
    cr.stroke()
}

fn segment_path(cr: &cairo::Context, w: f64, h: f64, seconds: f64) {
    // Keep the original one-second crossing. Only ease while part of the
    // segment is beyond the rail, matching the crossing speed at contact.
    const TURN: f64 = 0.2;
    const PASS: f64 = 1. + 2. * TURN;
    let length = w * 0.28 + h; // Include both round caps.
    let travel = w - length;
    let t = PASS - (seconds.rem_euclid(2. * PASS) - PASS).abs();
    let overhang = |elapsed: f64| {
        let u = (elapsed / TURN).clamp(0., 1.);
        let remaining = 1. - u;
        remaining.powi(2) * (length * 0.75 * (1. + 2. * u) - travel * TURN * u)
    };
    let x = if t < TURN {
        -overhang(t)
    } else if t > PASS - TURN {
        travel + overhang(PASS - t)
    } else {
        travel * (t - TURN)
    };
    // Clip the centerline so the exposed caps follow the rounded track.
    cr.set_line_width(h);
    cr.move_to(x.max(0.) + h / 2., h / 2.);
    cr.line_to((x + length).min(w) - h / 2., h / 2.);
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
            let status = body("Connecting to headphones…");
            status.set_line_wrap(true);
            line.add(&status);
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
    let pause = styled(button("Pause", Action::Secondary), "progress-toggle");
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
    use super::*;

    #[test]
    fn solid_segment_clips_three_quarters_at_each_turn() {
        for (seconds, start, end) in [
            (0., 0, 30),
            (0.1, 0, 82),
            (0.2, 0, 120),
            (0.45, 70, 190),
            (0.7, 140, 260),
            (0.95, 210, 330),
            (1.2, 280, 400),
            (1.3, 318, 400),
            (1.4, 370, 400),
            (1.5, 318, 400),
            (1.6, 280, 400),
            (1.85, 210, 330),
            (2.1, 140, 260),
            (2.35, 70, 190),
            (2.6, 0, 120),
            (2.7, 0, 82),
            (2.8, 0, 30),
        ] {
            let mut surface = cairo::ImageSurface::create(cairo::Format::A8, 400, 8).unwrap();
            let cr = cairo::Context::new(&surface).unwrap();
            cr.set_line_cap(cairo::LineCap::Round);
            segment_path(&cr, 400., 8., seconds);
            cr.stroke().unwrap();
            drop(cr);
            let pixels = surface.data().unwrap();
            let row = &pixels[1600..2000];
            assert_eq!(pixels[0], 0);
            assert_eq!(pixels[399], 0);
            assert_eq!(row.iter().position(|&a| a > 0), Some(start));
            assert_eq!(row.iter().rposition(|&a| a > 0), Some(end - 1));
            assert!(row[start + 4..end - 4].iter().all(|&a| a == 255));
        }
    }
}
