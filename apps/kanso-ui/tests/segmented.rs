//! Isolated GTK checks for the shared raised sliding segmented control.
use gtk::{
    cairo::{Context, Format, ImageSurface},
    gdk::{self, keys::constants as key, EventType, ModifierType},
    glib::{self, translate::ToGlibPtr},
    prelude::*,
};
use kanso_ui::{self as ui, foundation, Segmented};
use std::{cell::RefCell, rc::Rc};

fn flush() {
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
}

fn send_key(window: &gtk::OffscreenWindow, keyval: gdk::keys::Key) {
    let target = window.window().unwrap();
    let keyboard = target.display().default_seat().unwrap().keyboard();
    let keymap = gdk::Keymap::for_display(&target.display()).unwrap();
    for kind in [EventType::KeyPress, EventType::KeyRelease] {
        let mut event = gdk::Event::new(kind);
        event.set_device(keyboard.as_ref());
        let k = event.downcast_mut::<gdk::EventKey>().unwrap().as_mut();
        k.window = target.to_glib_full();
        k.keyval = *keyval;
        k.hardware_keycode = keymap.entries_for_keyval(*keyval)[0].keycode() as u16;
        k.state = ModifierType::empty().bits();
        gtk::main_do_event(&mut event);
    }
    flush();
}

fn set_active(window: &gtk::OffscreenWindow, active: bool) {
    let target = window.window().unwrap();
    let keyboard = target.display().default_seat().unwrap().keyboard();
    let mut event = gdk::Event::new(EventType::FocusChange);
    event.set_device(keyboard.as_ref());
    let f = event.downcast_mut::<gdk::EventFocus>().unwrap().as_mut();
    f.window = target.to_glib_full();
    f.in_ = active.into();
    gtk::main_do_event(&mut event);
    flush();
}

fn render_strip(strip: &gtk::Box) -> Vec<u8> {
    let w = strip.allocated_width().max(1);
    let h = strip.allocated_height().max(1);
    let mut surface = ImageSurface::create(Format::ARgb32, w, h).unwrap();
    {
        let cr = Context::new(&surface).unwrap();
        strip.draw(&cr);
    }
    let data = surface.data().unwrap().to_vec();
    data
}

#[test]
#[ignore = "scripts/test-ui-visuals.sh provides a private headless Wayland session"]
fn segmented_keyboard_rtl_rapid_switching_and_reduced_motion() {
    foundation::assert_isolated_session();
    gtk::init().unwrap();
    let settings = gtk::Settings::default().unwrap();
    settings.set_gtk_enable_animations(false);

    let window = gtk::OffscreenWindow::new();
    let _style = foundation::initialize(&window, "");
    let host = ui::column(12);
    let seg = Segmented::new(&["List", "Tiles", "Grid"], 1);
    let log = Rc::new(RefCell::new(Vec::new()));
    let log_cb = log.clone();
    seg.connect_changed(move |idx| log_cb.borrow_mut().push(idx));

    // Initial non-zero selection starts at exact target face position without firing callback.
    assert_eq!(seg.active(), 1);
    assert_eq!(seg.face_position(), 1.0);
    assert!(log.borrow().is_empty());

    let icon_seg = Segmented::with_icons(
        &[
            ("video-display-symbolic", "Screens"),
            ("preferences-desktop-multitasking-symbolic", "Windows"),
        ],
        0,
    )
    .compact();
    assert!(icon_seg.widget().style_context().has_class("ku-compact"));
    assert_eq!(icon_seg.active(), 0);
    assert_eq!(
        icon_seg.buttons()[0]
            .accessible()
            .and_then(|a| a.accessible_name())
            .as_deref(),
        Some("Screens")
    );

    let icon_only_seg = Segmented::icon_only(
        &[
            ("view-list-symbolic", "A–Z"),
            ("folder-symbolic", "Categories"),
        ],
        0,
    )
    .compact()
    .accented();
    assert!(icon_only_seg
        .widget()
        .style_context()
        .has_class("ku-compact"));
    assert!(icon_only_seg
        .widget()
        .style_context()
        .has_class("ku-icon-only"));
    assert_eq!(icon_only_seg.active(), 0);
    assert_eq!(
        icon_only_seg.buttons()[1]
            .accessible()
            .and_then(|a| a.accessible_name())
            .as_deref(),
        Some("Categories")
    );
    assert_eq!(
        icon_only_seg.buttons()[1].tooltip_text().as_deref(),
        Some("Categories")
    );

    host.add(seg.widget());
    host.add(icon_seg.widget());
    host.add(icon_only_seg.widget());
    window.add(&host);
    window.set_default_size(420, 220);
    window.show_all();
    flush();
    set_active(&window, true);

    let pixels_initial = render_strip(seg.strip());

    // The accent follows selection without changing the default satin controls.
    assert!(!seg.widget().style_context().has_class("ku-accented"));
    let check_accent = |index: usize| {
        let strip = icon_only_seg.strip();
        let style = strip.style_context();
        let fill = style.lookup_color("kanso_accent").unwrap();
        let fg = style.lookup_color("kanso_accent_fg").unwrap();
        let button = &icon_only_seg.buttons()[index];
        let icon = button.child().unwrap();
        assert_eq!(button.style_context().color(button.state_flags()), fg);
        assert_eq!(icon.style_context().color(icon.state_flags()), fg);
        // Sample the face clear of the central icon, top bevel and rounded corners,
        // and verify it extends cleanly to the bottom row with no 1 px gap underneath.
        let pixels = render_strip(strip);
        let w = strip.allocated_width() as usize;
        let h = strip.allocated_height() as usize;
        let x = index * w / 2 + 4;
        let y = h / 2;
        let start = (y * w + x) * 4;
        let expected =
            [fill.blue(), fill.green(), fill.red()].map(|channel| (channel * 255.).round() as u8);
        for (actual, want) in pixels[start..start + 3].iter().zip(expected) {
            assert!(
                actual.abs_diff(want) <= 4,
                "midline pixel {:?} drifted from face fill {:?}",
                &pixels[start..start + 3],
                expected
            );
        }
        let bottom_x = index * w / 2 + w / 4;
        let bottom = ((h - 1) * w + bottom_x) * 4;
        assert_eq!(
            pixels[bottom + 3],
            255,
            "sliding face must fill the bottom row of the strip without a 1 px gap"
        );
        for (actual, want) in pixels[bottom..bottom + 3].iter().zip(expected) {
            assert!(
                actual.abs_diff(want) <= 24,
                "bottom row pixel {:?} drifted from face fill {:?}",
                &pixels[bottom..bottom + 3],
                expected
            );
        }
    };
    check_accent(0);

    // Compact icon-only segmented fits a narrow header and supports keyboard switching.
    assert!(
        icon_only_seg.widget().preferred_width().1 <= 80,
        "compact icon-only segmented should stay compact: {}",
        icon_only_seg.widget().preferred_width().1
    );
    assert_eq!(
        seg.widget().preferred_height().0,
        36,
        "standard segmented control should match 36 px action buttons"
    );
    assert_eq!(
        icon_only_seg.widget().preferred_height().0,
        30,
        "compact icon-only segmented control should match 30 px toolbar buttons"
    );
    icon_only_seg.buttons()[0].grab_focus();
    flush();
    send_key(&window, key::Right);
    assert_eq!(icon_only_seg.active(), 1);
    assert_eq!(icon_only_seg.face_position(), 1.0);
    check_accent(1);
    send_key(&window, key::Left);
    assert_eq!(icon_only_seg.active(), 0);
    assert_eq!(icon_only_seg.face_position(), 0.0);

    // Keyboard navigation in LTR: Left -> 0, End -> 2, Home -> 0, Right -> 1.
    seg.buttons()[1].grab_focus();
    flush();
    send_key(&window, key::Left);
    assert_eq!(seg.active(), 0);
    assert_eq!(seg.face_position(), 0.0);
    assert!(seg.buttons()[0].is_focus());
    assert!(window.gets_focus_visible());
    assert_ne!(
        render_strip(seg.strip()),
        pixels_initial,
        "sliding face pixels must follow selection with animations disabled"
    );

    send_key(&window, key::End);
    assert_eq!(seg.active(), 2);
    assert_eq!(seg.face_position(), 2.0);
    assert!(seg.buttons()[2].is_focus());

    send_key(&window, key::Home);
    assert_eq!(seg.active(), 0);
    assert_eq!(seg.face_position(), 0.0);
    assert!(seg.buttons()[0].is_focus());

    // Skip disabled middle segment on arrow navigation.
    seg.set_sensitive_at(1, false);
    send_key(&window, key::Right);
    assert_eq!(seg.active(), 2);
    assert!(seg.buttons()[2].is_focus());
    seg.set_sensitive_at(1, true);

    // RTL reverses Left and Right arrow direction.
    for w in [
        seg.widget().upcast_ref::<gtk::Widget>(),
        seg.strip().upcast_ref(),
    ] {
        w.set_direction(gtk::TextDirection::Rtl);
    }
    for b in seg.buttons() {
        b.set_direction(gtk::TextDirection::Rtl);
    }
    seg.select(0);
    seg.buttons()[0].grab_focus();
    flush();
    send_key(&window, key::Left);
    assert_eq!(seg.active(), 1, "Left advances index in RTL");
    send_key(&window, key::Right);
    assert_eq!(seg.active(), 0, "Right retreats index in RTL");

    // Quiet updates move the face without notifying listeners.
    let before_quiet = log.borrow().len();
    seg.set_active_quiet(2);
    flush();
    assert_eq!(seg.active(), 2);
    assert_eq!(seg.face_position(), 2.0);
    assert_eq!(log.borrow().len(), before_quiet);

    // Rapid switching with animations enabled retargets cleanly and snaps when motion is disabled.
    settings.set_gtk_enable_animations(true);
    seg.select(0);
    seg.select(2);
    seg.select(1);
    seg.select(0);
    assert_eq!(seg.active(), 0);
    settings.set_gtk_enable_animations(false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
    while (seg.face_position() - 0.0).abs() > 1e-4 && std::time::Instant::now() < deadline {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        (seg.face_position() - 0.0).abs() < 1e-4,
        "face_position did not settle after rapid switching: {}",
        seg.face_position()
    );

    // Rapid switching with animations disabled always jumps immediately on every switch.
    for target in [2, 0, 1, 2, 1, 0] {
        seg.select(target);
        assert_eq!(seg.active(), target);
        assert_eq!(seg.face_position(), target as f64);
    }

    // Standard 14px scrollbar check (verify compact_scroll is gone and shared 14px target holds).
    let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    ui::style_scroll(&scroll);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Always);
    scroll.set_min_content_height(60);
    let tall = ui::column(4);
    for n in 0..12 {
        tall.add(&ui::body(&format!("Item {n}")));
    }
    scroll.add(&tall);
    host.add(&scroll);
    window.show_all();
    window.check_resize();
    flush();
    let vbar = scroll.vscrollbar().unwrap();
    assert!(!scroll.is_overlay_scrolling());
    assert_eq!(vbar.allocated_width(), 14);

    window.hide();
}
