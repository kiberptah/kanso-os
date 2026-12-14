//! A fixed acrylic fade behind the scrolling navigation pane.
use crate::{column, label, styled, SECTION};
#[cfg(test)]
use gtk::cairo::Context;
use gtk::cairo::{Extend, Format, ImageSurface, SurfacePattern};
use gtk::prelude::*;
use gtk::{glib::Propagation, Box};

/// Spread the few available dark-theme brightness steps across pixels instead
/// of letting each step draw a line the entire width of the sidebar.
fn sidebar_mask(width: i32, scale: i32, dark: bool) -> Result<SurfacePattern, gtk::cairo::Error> {
    // Light has more intermediate shades, so it needs less dithering.
    let spread = if dark { 12. } else { 3. };
    let rows = 104 * scale;
    let stride = Format::A8.stride_for_width(width as u32)?;
    let mut pixels = vec![0; (rows * stride) as usize];
    let mut seed = 1u32;
    for y in 0..rows {
        for x in 0..width {
            // Fixed noise keeps the transition still during redraws.
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let jitter = f64::from(seed) / f64::from(u32::MAX) - 0.5;
            let position = (f64::from(y) + 0.5) / f64::from(scale);
            let t = ((position + jitter * spread - 26.) / 70.).clamp(0., 1.);
            pixels[(y * stride + x) as usize] = (255. * t * t * (3. - 2. * t)).round() as u8;
        }
    }
    let surface = ImageSurface::create_for_data(pixels, Format::A8, width, rows, stride)?;
    surface.set_device_scale(scale.into(), scale.into());
    let mask = SurfacePattern::create(surface);
    mask.set_extend(Extend::Pad);
    Ok(mask)
}

pub fn sidebar_fade(sidebar: &Box) {
    let cache = std::cell::RefCell::new(None);
    sidebar.connect_draw(move |widget, cr| {
        let scale = widget.scale_factor();
        let Some(color) = widget.style_context().lookup_color("kanso_bg_elevated") else {
            return Propagation::Proceed;
        };
        let dark = color.green() < 0.5;
        let key = (widget.allocated_width() * scale, scale, dark);
        let mut cached = cache.borrow_mut();
        if cached.as_ref().map(|(old, _)| *old) != Some(key) {
            *cached = sidebar_mask(key.0, scale, dark)
                .ok()
                .map(|mask| (key, mask));
        }
        if let Some((_, mask)) = cached.as_ref() {
            cr.set_source_rgba(color.red(), color.green(), color.blue(), color.alpha());
            let _ = cr.mask(mask);
        }
        Propagation::Proceed
    });
}

#[test]
fn sidebar_fade_has_clear_top_and_solid_tail() {
    for scale in [1, 2] {
        for dark in [true, false] {
            let mask = sidebar_mask(64, scale, dark).unwrap();
            let mut surface = ImageSurface::create(Format::A8, 64, 130 * scale).unwrap();
            let cr = Context::new(&surface).unwrap();
            cr.scale(scale.into(), scale.into());
            cr.mask(&mask).unwrap();
            drop(cr);
            let pixels = surface.data().unwrap();
            let row = |y: usize| y * scale as usize * 64;
            assert!(pixels[..row(20)].iter().all(|&a| a == 0));
            assert!(pixels[row(103)..].iter().all(|&a| a == 255));
            let mid = &pixels[row(61)..row(61) + 64];
            assert!(mid.iter().any(|a| *a != mid[0]));
        }
    }
}

pub fn sidebar(width: i32) -> Box {
    let panel = styled(column(SECTION), "ku-sidebar");
    panel.set_width_request(width);
    sidebar_fade(&panel);
    panel
}

/// Keep headings outside the selection model and keyboard traversal.
pub fn sidebar_headers(list: &gtk::ListBox, groups: Vec<(i32, &'static str)>) {
    list.set_header_func(Some(std::boxed::Box::new(move |row, previous| {
        if let Some((_, name)) = groups.iter().find(|(index, _)| *index == row.index()) {
            let heading = label(name, "kanso-body-medium ku-muted");
            heading.set_line_wrap(true);
            heading.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
            heading.set_margin_start(12);
            heading.set_margin_bottom(5);
            if previous.is_some() {
                heading.set_margin_top(16);
            }
            if let Some(a) = heading.accessible() {
                a.set_role(gtk::atk::Role::Heading);
            }
            row.set_header(Some(&heading));
        }
    })));
}
