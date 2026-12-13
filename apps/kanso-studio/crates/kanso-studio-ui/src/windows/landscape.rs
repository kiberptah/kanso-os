//! Draw the same miniature landscape for the row, the drag image and the cover.
use gtk::cairo::{Context, LinearGradient};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

fn rgb(color: u32) -> (f64, f64, f64) {
    let c = |shift: u32| f64::from((color >> shift) & 255) / 255.;
    (c(16), c(8), c(0))
}

fn gradient(cr: &Context, y: f64, h: f64, colors: &[u32]) {
    let paint = LinearGradient::new(0., y, 0., y + h);
    for (i, &color) in colors.iter().enumerate() {
        let (r, g, b) = rgb(color);
        paint.add_color_stop_rgb(i as f64 / (colors.len() - 1) as f64, r, g, b);
    }
    let _ = cr.set_source(&paint);
    cr.rectangle(0., y, 600., h);
    let _ = cr.fill();
}

fn rounded(cr: &Context, w: f64, h: f64, radius: f64) {
    cr.arc(w - radius, radius, radius, -FRAC_PI_2, 0.);
    cr.arc(w - radius, h - radius, radius, 0., FRAC_PI_2);
    cr.arc(radius, h - radius, radius, FRAC_PI_2, PI);
    cr.arc(radius, radius, radius, PI, PI + FRAC_PI_2);
    cr.close_path();
}

pub fn drag_image(cr: &Context, id: usize) {
    let _ = cr.save();
    cr.translate(0., 3.);
    rounded(cr, 100., 60., 9.);
    cr.set_source_rgba(0., 0., 0., 0.07);
    for width in [16., 12., 8., 4.] {
        cr.set_line_width(width);
        let _ = cr.stroke_preserve();
    }
    let _ = cr.fill();
    let _ = cr.restore();
    paint(cr, id, 100., 60., 9.);
    rounded(cr, 100., 60., 9.);
    cr.set_source_rgba(1., 1., 1., 0.55);
    cr.set_line_width(1.);
    let _ = cr.stroke();
}

pub fn paint(cr: &Context, id: usize, w: f64, h: f64, radius: f64) {
    let _ = cr.save();
    rounded(cr, w, h, radius);
    cr.clip();
    cr.scale(w / 600., h / 340.);
    let (sky, water, land, sun, height) = [
        (
            [0x28417c, 0x908edc, 0xffc7ba],
            0x203967,
            0x111f42,
            171.,
            115.,
        ),
        (
            [0x177ca6, 0x68d4db, 0xfff1cf],
            0x08788e,
            0x0d3344,
            430.,
            80.,
        ),
        (
            [0x613173, 0xe56a7f, 0xffbf77],
            0x553064,
            0x26193f,
            376.,
            143.,
        ),
        (
            [0x091839, 0x304884, 0x98b4da],
            0x12204a,
            0x0c142e,
            215.,
            87.,
        ),
        (
            [0x4666a7, 0x92b5e9, 0xebf4ff],
            0x244365,
            0x122745,
            402.,
            74.,
        ),
        (
            [0x855c99, 0xff8876, 0xffdea3],
            0x67304d,
            0x311f3e,
            156.,
            105.,
        ),
        (
            [0x277780, 0x92c9ad, 0xffefa8],
            0x185c56,
            0x0d383c,
            348.,
            104.,
        ),
        (
            [0x162153, 0x385e88, 0x76efcf],
            0x163754,
            0x121e3a,
            433.,
            74.,
        ),
    ][id];
    gradient(cr, 0., 202., &sky);
    if id % 4 == 3 {
        for i in 0..80 {
            cr.arc(
                f64::from(i * 83 % 600),
                f64::from(i * i * 7 % 143),
                0.6 + f64::from(i % 4) * 0.24,
                0.,
                TAU,
            );
            cr.set_source_rgba(1., 1., 1., 0.72);
            let _ = cr.fill();
        }
    }
    // Use uniform scale for the sun and boat as the split changes aspect.
    let aspect = (h / 340.) / (w / 600.);
    let _ = cr.save();
    cr.translate(sun, height);
    cr.scale(aspect, 1.);
    for (r, a) in [(88., 0.045), (69., 0.075), (46., 0.97)] {
        cr.arc(0., 0., r, 0., TAU);
        cr.set_source_rgba(1., 0.94, 0.78, a);
        let _ = cr.fill();
    }
    let _ = cr.restore();
    let (r, g, b) = rgb(land);
    gradient(cr, 201., 139., &[sky[2], sky[1], water]);
    if id < 4 {
        for i in 0..60 {
            let t = f64::from(i);
            let len = (1. + (t * 3.1).cos().abs()) * (25. - t * 0.35);
            cr.rectangle(sun - len + t.sin() * 14., 202. + t * 2.35, len * 2., 1.4);
            cr.set_source_rgba(1., 0.91, 0.62, 0.92 - t * 0.015);
            let _ = cr.fill();
        }
        if sun < 300. {
            cr.translate(600., 0.);
            cr.scale(-1., 1.);
        }
        for (x, y, span, a) in [
            (600., 145., -215., 0.32),
            (0., 90., 323., 0.42),
            (0., 140., 264., 0.63),
            (600., 212., -115., 0.78),
            (0., 213., 183., 1.),
        ] {
            let base = 205. + (y - 90.) * 0.66;
            cr.move_to(x, y);
            cr.curve_to(
                x + span * 0.48,
                y - 9.,
                x + span * 0.57,
                base - 22.,
                x + span,
                base,
            );
            cr.line_to(x, base);
            cr.set_source_rgba(r, g, b, a);
            let _ = cr.fill();
        }
        // A small sailboat and its shadow.
        cr.translate(295., 239.);
        cr.scale(aspect, 1.);
        cr.move_to(-18., 0.);
        cr.line_to(18., 0.);
        cr.line_to(12., 5.);
        cr.line_to(-12., 5.);
        cr.set_source_rgb(r, g, b);
        let _ = cr.fill();
        cr.move_to(-13., -3.);
        cr.line_to(-1., -36.);
        cr.line_to(-1., -3.);
        cr.move_to(2., -3.);
        cr.line_to(2., -28.);
        cr.line_to(14., -3.);
        cr.set_source_rgb(1., 0.94, 0.81);
        let _ = cr.fill();
        cr.rectangle(-11., 8., 22., 1.3);
        cr.set_source_rgba(r, g, b, 0.5);
        let _ = cr.fill();
    } else {
        for (x, y, span, a) in [
            (70., 100., 200., 0.48),
            (454., 128., 265., 0.55),
            (267., 62., 240., 0.85),
        ] {
            cr.move_to(x - span, 260.);
            cr.line_to(x, y);
            cr.line_to(x + span, 260.);
            cr.set_source_rgba(r, g, b, a);
            let _ = cr.fill();
            cr.move_to(x, y);
            cr.line_to(x - 0.24 * span, y + (260. - y) * 0.24);
            cr.line_to(x - 9., y + 23.);
            cr.line_to(x + 12., y + 43.);
            cr.line_to(x + 16., y + 25.);
            cr.line_to(x + span * 0.3, y + (260. - y) * 0.3);
            cr.set_source_rgba(1., 0.96, 0.92, 0.83);
            let _ = cr.fill();
        }
        // A continuous silhouette avoids hairline gaps at fractional scales.
        for (base, phase, shade) in [(220., 0., 1.35), (271., 2.8, 0.76)] {
            cr.move_to(0., 340.);
            for i in 0..=75 {
                let x = f64::from(i) * 8.;
                let y = base + (x / 102. + phase).sin() * 29.;
                let h = 16. + 24. * (x * 0.93 + phase).cos().abs();
                cr.line_to(x - 4., y);
                cr.line_to(x, y - h);
                cr.line_to(x + 4., y);
            }
            cr.line_to(600., 340.);
            cr.set_source_rgb(r * shade, g * shade, b * shade);
            let _ = cr.fill();
        }
    }
    let _ = cr.restore();
}
