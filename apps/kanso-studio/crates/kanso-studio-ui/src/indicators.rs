//! Extruded checkboxes and radios, with alternative faces in Compare.
use gtk::cairo::{Context, RadialGradient};
use gtk::prelude::*;
use kanso_ui::*;
use std::cell::Cell;
use std::f64::consts::TAU;
use std::rc::Rc;

const DEFAULT_FACE: &str = "extruded";

pub fn controls() -> gtk::Box {
    let samples = styled(row(), DEFAULT_FACE);
    samples.set_homogeneous(true);
    samples.set_spacing(28);
    samples.add(&crate::settings::group("Alerts", &alerts(DEFAULT_FACE)));
    let playback = column(2);
    add_playback(&playback, DEFAULT_FACE);
    samples.add(&crate::settings::group("Playback", &playback));
    samples
}

fn add_playback(playback: &gtk::Box, class: &str) {
    if class == DEFAULT_FACE {
        let play = radio("Play immediately", None);
        let wait = radio("Ask before playing", Some(&play));
        let disabled = radio("Unavailable", Some(&play));
        disabled.set_sensitive(false);
        for button in [play, wait, disabled] {
            playback.add(&button);
        }
        return;
    }
    let play = gtk::RadioButton::with_label("Play immediately");
    let wait = gtk::RadioButton::with_label_from_widget(&play, "Ask before playing");
    let disabled = gtk::RadioButton::with_label_from_widget(&play, "Unavailable");
    disabled.set_sensitive(false);
    for option in [play, wait, disabled] {
        // Draw the selection mark over GTK's socket.
        let intruded = class == "intruded";
        option.connect_local("draw", true, move |args| {
            let button = args[0].get::<gtk::RadioButton>().unwrap();
            if button.is_active() {
                let cr = args[1].get::<Context>().unwrap();
                let _ = draw_mark(&button, &cr, intruded);
            }
            Some(false.to_value())
        });
        playback.add(&styled(option, "ku-indicator kanso-body"));
    }
}

pub fn comparison() -> gtk::Box {
    let samples = row();
    samples.set_homogeneous(true);
    samples.set_spacing(28);
    for (name, class) in [
        ("A   Illuminated", "illuminated"),
        ("B   Extruded", "extruded"),
        ("C   Intruded", "intruded"),
    ] {
        let panel = styled(column(12), class);
        panel.add(&label(name, "kanso-subtitle"));
        panel.add(&alerts(class));
        let playback = column(2);
        playback.add(&label("Playback", "kanso-body-medium"));
        add_playback(&playback, class);
        panel.add(&playback);
        samples.add(&panel);
    }
    samples
}

fn draw_mark(
    button: &gtk::RadioButton,
    cr: &Context,
    intruded: bool,
) -> Result<(), gtk::cairo::Error> {
    let style = button.style_context();
    let color = style
        .lookup_color("kanso_accent")
        .unwrap_or_else(|| style.color(style.state()));
    // The 20px indicator starts at the leading edge, including in RTL.
    let x = if button.direction() == gtk::TextDirection::Rtl {
        f64::from(button.allocated_width()) - 10.
    } else {
        10.
    };
    let pressed = style.state().contains(gtk::StateFlags::ACTIVE);
    let y = f64::from(button.allocated_height()) / 2.;
    if intruded {
        return draw_ball(cr, &color, x, y, pressed);
    }
    let radius = if pressed { 5. } else { 6. };
    cr.set_source_rgb(color.red(), color.green(), color.blue());
    cr.arc(x, y, radius, 0., TAU);
    cr.fill()
}

fn draw_ball(
    cr: &Context,
    color: &gtk::gdk::RGBA,
    x: f64,
    y: f64,
    pressed: bool,
) -> Result<(), gtk::cairo::Error> {
    const VOLUME: f64 = 0.55;
    let radius = if pressed { 4. } else { 5. };
    let shadow = RadialGradient::new(x, y + 1., radius * 0.5, x, y + 1., radius + 1.5);
    shadow.add_color_stop_rgba(0., 0., 0., 0., 0.4 * VOLUME);
    shadow.add_color_stop_rgba(1., 0., 0., 0., 0.);
    cr.set_source(&shadow)?;
    cr.arc(x, y + 1., radius + 1.5, 0., TAU);
    cr.fill()?;

    // Soft upper-left light and a restrained lower reflection.
    let sphere = RadialGradient::new(x - radius * 0.28, y - radius * 0.36, 0., x, y, radius);
    for (stop, shade, light) in [
        (0., 0.48, 0.52),
        (0.20, 0.72, 0.28),
        (0.42, 1., 0.),
        (0.86, 0.68, 0.),
        (1., 0.72, 0.08),
    ] {
        let channel = |v: f64| v + VOLUME * (v * shade + light - v);
        sphere.add_color_stop_rgb(
            stop,
            channel(color.red()),
            channel(color.green()),
            channel(color.blue()),
        );
    }
    // Keep the 1.5-device-pixel fade concentric despite the offset highlight.
    let feather = 0.75 / cr.target().device_scale().0;
    let edge = RadialGradient::new(x, y, radius - feather, x, y, radius + feather);
    edge.add_color_stop_rgba(0., 0., 0., 0., 1.);
    edge.add_color_stop_rgba(1., 0., 0., 0., 0.);
    cr.set_source(&sphere)?;
    cr.mask(&edge)
}

#[test]
fn intruded_ball_has_a_soft_edge_at_both_scales() {
    use gtk::cairo::{Format, ImageSurface};
    for scale in [1, 2] {
        let side = 20 * scale;
        for (pressed, radius) in [(false, 5), (true, 4)] {
            let mut surface = ImageSurface::create(Format::ARgb32, side, side).unwrap();
            surface.set_device_scale(scale.into(), scale.into());
            let cr = Context::new(&surface).unwrap();
            draw_ball(&cr, &gtk::gdk::RGBA::WHITE, 10., 10., pressed).unwrap();
            drop(cr);
            let pixels = surface.data().unwrap();
            let mid = side / 2;
            let alpha = |x: i32| pixels[((mid * side + x) * 4 + 3) as usize];
            // Both sides of the diameter blend into the socket. A hard arc
            // would jump from nearly opaque to just the faint contact shadow.
            let left = mid - radius * scale;
            let right = mid + radius * scale - 1;
            for (inside, direction) in [(left, -1), (right, 1)] {
                assert_eq!(alpha(inside - direction), 255);
                assert!((180..=240).contains(&alpha(inside)));
                assert!((20..=95).contains(&alpha(inside + direction)));
            }
        }
    }
}

fn alerts(class: &str) -> gtk::Box {
    let group = column(2);
    let make = |name| {
        if class == DEFAULT_FACE {
            checkbox(name)
        } else {
            styled(
                gtk::CheckButton::with_label(name),
                "ku-indicator kanso-body",
            )
        }
    };
    let all = make("All alerts");
    all.style_context().remove_class("kanso-body");
    all.style_context().add_class("kanso-body-medium");
    group.add(&all);
    let children = ["Messages", "Reminders", "System events"].map(|name| {
        let check = make(name);
        check.set_margin_start(20);
        check.set_active(name != "Reminders");
        group.add(&check);
        check
    });
    all.set_inconsistent(true);
    // GTK emits toggled for programmatic updates too. Only the initiating
    // change should propagate to the other controls.
    let updating = Rc::new(Cell::new(false));
    for child in &children {
        let parent = all.downgrade();
        let peers = children.each_ref().map(|w| w.downgrade());
        let updating = updating.clone();
        child.connect_toggled(move |_| {
            let Some(parent) = parent.upgrade() else {
                return;
            };
            if updating.replace(true) {
                return;
            }
            let count = peers
                .iter()
                .filter_map(|w| w.upgrade())
                .filter(|w| w.is_active())
                .count();
            parent.set_inconsistent(count > 0 && count < peers.len());
            parent.set_active(count == peers.len());
            updating.set(false);
        });
    }
    all.connect_toggled(move |parent| {
        if updating.replace(true) {
            return;
        }
        parent.set_inconsistent(false);
        for child in &children {
            child.set_active(parent.is_active());
        }
        updating.set(false);
    });
    group
}

#[cfg(test)]
fn verify_press(window: &gtk::OffscreenWindow, group: &gtk::Widget) {
    use gtk::cairo::{Context, Format, ImageSurface};
    use gtk::StateFlags as State;
    let controls = group.downcast_ref::<gtk::Box>().unwrap().children();
    let sample = |item: &gtk::Widget| {
        window.check_resize();
        let h = item.allocated_height();
        let mut surface = ImageSurface::create(Format::ARgb32, 20, h).unwrap();
        item.draw(&Context::new(&surface).unwrap());
        let pixels = surface.data().unwrap();
        if item.state_flags().contains(State::ACTIVE)
            && item == &controls[2]
            && !item.is::<gtk::RadioButton>()
        {
            // The rounded shoulders should stay in shade relative to the empty face.
            let green = |x: i32, dy: i32| pixels[(((h / 2 + dy) * 20 + x) * 4 + 1) as usize];
            for x in [3, 16] {
                assert!(green(x, -8) + 6 < green(10, 0), "bright pressed corner");
            }
        }
        let pixel = |dy: i32| {
            let start = (((h / 2 + dy) * 20 + 10) * 4) as usize;
            pixels[start..start + 4].to_vec()
        };
        if !item.state_flags().contains(State::ACTIVE) {
            let border = pixel(9);
            let lip = pixel(10);
            assert!(border[1].abs_diff(lip[1]) <= 16, "detached lower lip");
        }
        (pixel(-9), pixel(12), h, pixel(-10), pixel(-8))
    };
    let rest = sample(&controls[2]);
    for control in &controls[1..=2] {
        assert_eq!(sample(control), rest, "selection recolored the face");
        for state in [State::PRELIGHT, State::FOCUSED] {
            control.set_state_flags(state, false);
            let raised = sample(control);
            control.set_state_flags(State::ACTIVE, false);
            let pressed = sample(control);
            assert!(pressed.3[3] < raised.3[3], "top edge did not descend");
            assert_eq!(pressed.0[3], raised.3[3], "expected one pixel of travel");
            assert_eq!(pressed.4[3], raised.0[3], "face must stay solid");
            assert!(pressed.1[3] < raised.1[3], "shadow held through press");
            assert_eq!(pressed.1[3], 0, "pressed face still casts a shadow");
            assert!(pressed.4[1] < raised.0[1], "missing inner shade on press");
            assert_eq!(pressed.2, rest.2);
            control.unset_state_flags(State::ACTIVE | state);
            assert_eq!(sample(control), rest);
        }
    }
}

#[cfg(test)]
pub fn verify_depth(mode: kanso_studio_core::Mode) {
    use gtk::cairo::{Context, Format, ImageSurface};
    let settings = gtk::Settings::default().unwrap();
    let animations = settings.property::<bool>("gtk-enable-animations");
    settings.set_property("gtk-enable-animations", false);
    let samples = comparison();
    let window = gtk::OffscreenWindow::new();
    window.style_context().add_class("keyboard-focus");
    window.add(&samples);
    window.show_all();
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
    for (panel, class) in samples
        .children()
        .iter()
        .zip(["illuminated", "extruded", "intruded"])
    {
        assert!(panel.style_context().has_class(class));
        let groups = panel.downcast_ref::<gtk::Box>().unwrap().children();
        if class == "extruded" {
            for group in &groups[1..] {
                verify_press(&window, group);
            }
        }
        // Focus adds light beyond the rim without recoloring the rim itself.
        for group in &groups[1..] {
            let item = &group.downcast_ref::<gtk::Box>().unwrap().children()[2];
            let h = item.allocated_height();
            let coverage = || {
                let mut surface = ImageSurface::create(Format::ARgb32, 26, h).unwrap();
                item.draw(&Context::new(&surface).unwrap());
                let pixels = surface.data().unwrap();
                [19, 22].map(|x| pixels[((h / 2 * 26 + x) * 4 + 3) as usize])
            };
            let rest = coverage();
            item.set_state_flags(gtk::StateFlags::FOCUSED, false);
            window.check_resize();
            let focused = coverage();
            item.unset_state_flags(gtk::StateFlags::FOCUSED);
            window.check_resize();
            assert!(
                focused[0].abs_diff(rest[0]) <= 8,
                "focus changed the {class} rim"
            );
            assert!(focused[1] > rest[1], "missing {class} halo");
            if class == "extruded" {
                assert!(focused[1] - rest[1] < 24, "excessive key glow");
            }
            item.set_state_flags(gtk::StateFlags::PRELIGHT, false);
            window.check_resize();
            assert_eq!(coverage(), rest, "pointer lit the {class} rim");
            item.unset_state_flags(gtk::StateFlags::PRELIGHT);
            window.check_resize();
        }
        // Check the ball itself, inside the socket, in both palettes.
        let selected = &groups[2].downcast_ref::<gtk::Box>().unwrap().children()[1];
        let h = selected.allocated_height();
        let mut surface = ImageSurface::create(Format::ARgb32, 20, h).unwrap();
        selected.draw(&Context::new(&surface).unwrap());
        let pixels = surface.data().unwrap();
        let light = |x: i32, y: i32| {
            let offset = ((y * 20 + x) * 4) as usize;
            pixels[offset..offset + 3]
                .iter()
                .map(|&v| i32::from(v))
                .sum::<i32>()
        };
        if class == "intruded" {
            assert!(
                light(8, h / 2 - 3) > light(12, h / 2 + 3) + 90,
                "missing upper-left reflection on {class} ball"
            );
            assert!(
                light(8, h / 2 - 3) - light(12, h / 2 + 3) < 145,
                "excessive contrast on {class} ball"
            );
        } else {
            let accent = selected
                .style_context()
                .lookup_color("kanso_accent")
                .unwrap();
            let expected =
                [accent.blue(), accent.green(), accent.red()].map(|v| (v * 255.).round() as u8);
            for (x, y) in [(8, -3), (10, 0), (12, 3)] {
                let offset = (((h / 2 + y) * 20 + x) * 4) as usize;
                assert_eq!(&pixels[offset..offset + 3], &expected, "uneven {class} dot");
            }
        }
        // Sample Reminders and Ask before playing away from text and glyphs.
        for group in &groups[1..] {
            let item = &group.downcast_ref::<gtk::Box>().unwrap().children()[2];
            let h = item.allocated_height();
            let mut surface = ImageSurface::create(Format::ARgb32, 20, h).unwrap();
            item.draw(&Context::new(&surface).unwrap());
            let pixels = surface.data().unwrap();
            let intensity = |x: i32, y: i32| {
                let offset = ((y * 20 + x) * 4) as usize;
                pixels[offset..offset + 3]
                    .iter()
                    .map(|&v| i32::from(v))
                    .sum::<i32>()
            };
            let mid = h / 2;
            let alpha = |x: i32, y: i32| pixels[((y * 20 + x) * 4 + 3) as usize];
            let bg = item
                .style_context()
                .lookup_color("window_bg_color")
                .unwrap();
            let backdrop = (bg.red() + bg.green() + bg.blue()) * 255. / 3.;
            // Cairo stores premultiplied RGB. Check the empty face against
            // both the window color and dark glass over a lighter wallpaper.
            let brightness = |x, y, surface| {
                f64::from(intensity(x, y)) / 3. + surface * f64::from(255 - alpha(x, y)) / 255.
            };
            if mode == kanso_studio_core::Mode::Dark {
                for surface in [backdrop, 64.] {
                    assert!(
                        brightness(10, mid, surface) >= surface + 32.,
                        "{class} {} blends into the dark surface at {surface}",
                        item.type_()
                    );
                }
            }
            if class == "extruded" {
                let upper = intensity(10, mid - 7);
                let lower = intensity(10, mid + 6);
                assert!(upper > lower, "missing raised face on {}", item.type_());
            } else if class == "intruded" {
                let center = alpha(10, mid);
                let top = alpha(10, mid - 7);
                // Premultiplied RGB on clear glass distinguishes a light tint
                // from the same amount of black shadow across the center.
                assert!(
                    center < 64 && intensity(10, mid) >= 3 * 24,
                    "expected a light, translucent center on {}",
                    item.type_()
                );
                assert!(
                    alpha(10, mid - 9).saturating_sub(top) >= 55,
                    "missing tight inner edge on {}",
                    item.type_()
                );
                // Compare average brightness over the theme background. The
                // upper and left walls need visible contrast near the edge.
                let light = |x, y| brightness(x, y, backdrop);
                for distance in 1..=10 {
                    let gap = if distance >= 7 { 8. } else { 0. };
                    assert!(
                        light(10, mid - distance) + gap <= light(10, mid + distance - 1)
                            && light(10 - distance, mid) + gap <= light(9 + distance, mid),
                        "missing upper-left shadow on {} at {distance}",
                        item.type_()
                    );
                }
                for (x, y) in [(0, mid), (19, mid), (10, mid - 10), (10, mid + 9)] {
                    assert!(
                        alpha(x, y).saturating_sub(center) >= 55 && light(x, y) < light(10, mid),
                        "bright or missing edge on {} at {x},{y}",
                        item.type_()
                    );
                }
            }
        }
    }
    window.hide();
    window.remove(&samples);
    settings.set_property("gtk-enable-animations", animations);
}
