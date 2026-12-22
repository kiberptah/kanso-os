use gtk::{gdk, glib::translate::ToGlibPtr, prelude::*};
use kanso_ui::{self as ui, foundation};

#[test]
#[ignore = "requires an isolated GTK display"]
fn full_target_keeps_drag_offset_and_releases_grabs() {
    use gdk::EventType::*;
    foundation::assert_isolated_session();
    gtk::init().unwrap();
    let host = gtk::OffscreenWindow::new();
    let _style = foundation::initialize(&host, "");
    host.set_default_size(320, 240);
    let view = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    view.set_overlay_scrolling(true);
    ui::attach_scrollbars(&view);
    assert!(!view.is_overlay_scrolling());
    let content = ui::column(0);
    content.set_size_request(1200, 1000);
    view.add(&content);
    host.add(&view);
    host.show_all();
    host.check_resize();

    for widget in [view.vscrollbar().unwrap(), view.hscrollbar().unwrap()] {
        let bar = widget.downcast::<gtk::Range>().unwrap();
        let vertical = bar.orientation() == gtk::Orientation::Vertical;
        let window = bar.window().unwrap();
        let extent = if vertical {
            bar.allocated_height()
        } else {
            bar.allocated_width()
        };
        assert_eq!(bar.allocated_width().min(bar.allocated_height()), 14);
        let send = |kind, cross: f64, pos: f64, held: bool| {
            let (x, y) = if vertical { (cross, pos) } else { (pos, cross) };
            let mut event = gdk::Event::new(kind);
            if let Some(e) = event.downcast_mut::<gdk::EventButton>() {
                let b = e.as_mut();
                b.window = window.to_glib_full();
                b.button = 1;
                b.x = x;
                b.y = y;
            } else if let Some(e) = event.downcast_mut::<gdk::EventMotion>() {
                let m = e.as_mut();
                m.window = window.to_glib_full();
                m.state = if held { gdk::ffi::GDK_BUTTON1_MASK } else { 0 };
                m.x = x;
                m.y = y;
            } else {
                let crossing = event.downcast_mut::<gdk::EventCrossing>().unwrap().as_mut();
                crossing.window = window.to_glib_full();
                crossing.x = x;
                crossing.y = y;
                crossing.mode = gdk::ffi::GDK_CROSSING_NORMAL;
            }
            bar.emit_by_name::<bool>("event", &[&event]);
            bar.emit_by_name::<()>("event-after", &[&event]);
            host.check_resize();
            window.cursor()
        };
        let open = gdk::Cursor::from_name(&bar.display(), "grab").unwrap();
        let closed = gdk::Cursor::from_name(&bar.display(), "grabbing").unwrap();
        for cross in [1., 7., 13.] {
            bar.set_value(0.);
            host.check_resize();
            assert_eq!(send(MotionNotify, cross, 8., false).as_ref(), Some(&open));
            assert_eq!(send(ButtonPress, cross, 8., false).as_ref(), Some(&closed));
            assert_eq!(bar.value(), 0.);
            send(LeaveNotify, -4., 28., true);
            assert_eq!(bar.slider_range().0, 20);
            send(MotionNotify, -20., 48., true);
            assert_eq!(bar.slider_range().0, 40);
            send(ButtonRelease, -20., 48., false);
            assert!(!bar.has_grab());
            send(MotionNotify, cross, 8., false);
            assert_eq!(bar.slider_range().0, 40);
        }

        // An empty track press centers the thumb. A missed release must
        // never turn the next hover into another drag.
        bar.set_value(0.);
        host.check_resize();
        send(ButtonPress, 7., f64::from(extent) / 2., false);
        let (start, end) = bar.slider_range();
        assert!((start + end - extent).abs() <= 1);
        send(MotionNotify, 7., 8., false);
        assert_eq!(bar.slider_range(), (start, end));
        assert!(!bar.has_grab());

        send(ButtonPress, 7., f64::from(start + 3), false);
        assert!(bar.has_grab());
        host.hide();
        assert!(!bar.has_grab());
        host.show_all();
        host.check_resize();
    }
}
