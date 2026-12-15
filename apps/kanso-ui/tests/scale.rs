use gtk::{gdk, glib::translate::ToGlibPtr, prelude::*};
use kanso_ui::{self as ui, foundation};

fn drain() {
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
}

fn send_motion(scale: &gtk::Scale, x: f64, y: f64) {
    let target = scale
        .window()
        .expect("realized scale must have a GdkWindow");
    let pointer = target.display().default_seat().and_then(|s| s.pointer());
    let mut ev = gdk::Event::new(gdk::EventType::MotionNotify);
    ev.set_device(pointer.as_ref());
    if let Some(m) = ev.downcast_mut::<gdk::EventMotion>() {
        let m = m.as_mut();
        m.window = target.to_glib_full();
        m.x = x;
        m.y = y;
    }
    scale.event(&ev);
    drain();
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn slider_geometry_states_and_keycap_pointer_hit_test() {
    foundation::assert_isolated_session();
    gtk::init().unwrap();

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_decorated(false);
    window.set_default_size(320, 120);
    let _style = foundation::initialize(&window, "");

    let host = ui::column(ui::GAP);
    let scale = ui::slider(50., "Volume");
    scale.add_mark(50., gtk::PositionType::Bottom, None);
    host.add(&scale);
    window.add(&host);
    window.show_all();
    drain();

    assert!(scale.style_context().has_class("ku-scale"));
    assert!(scale.style_context().has_class("ku-pointer"));
    assert_eq!(
        scale.accessible().and_then(|a| a.name()).as_deref(),
        Some("Volume")
    );

    // 6 px intruded well + 14 px vertical padding above/below (full focus-glow clearance).
    let (start, end) = scale.slider_range();
    let rail = scale.range_rect();
    assert_eq!(
        end - start,
        6,
        "10 px keycap with margin: -6px -2px should produce a 6 px slider margin box"
    );
    assert_eq!(rail.height(), 6, "intruded slider well should be 6 px tall");

    let cx = f64::from(start + end) / 2.;
    let cy = f64::from(rail.y()) + f64::from(rail.height()) / 2.;
    let win = scale
        .window()
        .expect("realized scale must have a GdkWindow");
    let grab = gdk::Cursor::from_name(&scale.display(), "grab");

    // Inside the painted 10 × 18 keycap: center and near edges show open hand.
    send_motion(&scale, cx, cy);
    assert_eq!(win.cursor(), grab, "cursor at keycap center should be grab");
    send_motion(&scale, cx + 4., cy - 8.);
    assert_eq!(
        win.cursor(),
        grab,
        "cursor near painted 10 × 18 keycap corner should be grab"
    );

    // Outside the 10 × 18 keycap on the empty track or vertical padding: default arrow.
    send_motion(&scale, cx + 7., cy);
    assert_eq!(
        win.cursor(),
        None,
        "cursor 7 px horizontally from keycap center should revert to default arrow"
    );
    send_motion(&scale, cx, cy + 11.);
    assert_eq!(
        win.cursor(),
        None,
        "cursor 11 px vertically from keycap center should revert to default arrow"
    );

    // Muted class preserves geometry and toggles cleanly.
    scale.style_context().add_class("ku-muted");
    drain();
    assert!(scale.style_context().has_class("ku-muted"));
    scale.style_context().remove_class("ku-muted");

    // Insensitive scale clears grab cursor even over the handle.
    send_motion(&scale, cx, cy);
    assert_eq!(win.cursor(), grab);
    scale.set_sensitive(false);
    send_motion(&scale, cx, cy);
    assert_eq!(
        win.cursor(),
        None,
        "insensitive slider must not advertise grab cursor"
    );

    window.hide();
}
