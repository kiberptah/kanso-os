use super::*;
use gdk::EventType::{self, ButtonPress, ButtonRelease, MotionNotify};
use glib::translate::ToGlibPtr;

fn send(a: &Rc<App>, kind: EventType, p: Point) {
    let xy = frame(a).screen(p);
    let win = a.canvas.window().unwrap();
    let mut ev = gdk::Event::new(kind);
    ev.set_device(win.display().default_seat().unwrap().pointer().as_ref());
    if let Some(m) = ev.downcast_mut::<gdk::EventMotion>() {
        let m = m.as_mut();
        m.window = win.to_glib_full();
        m.x = xy.0;
        m.y = xy.1;
        m.state = Mask::BUTTON1_MASK.bits();
    } else {
        let b = ev.downcast_mut::<gdk::EventButton>().unwrap().as_mut();
        b.window = win.to_glib_full();
        b.x = xy.0;
        b.y = xy.1;
        b.button = 1;
    }
    a.canvas.event(&ev);
}

fn gesture(a: &Rc<App>, tool: Tool, from: Point, to: Point) {
    set_tool(a, tool);
    send(a, ButtonPress, from);
    send(a, MotionNotify, to);
    send(a, ButtonRelease, to)
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn pointer_transactions() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(Document::new(100, 80), None);
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
    let steps = || a.tabs.borrow()[0].history.cursor;
    send(&a, ButtonPress, (4., 4.));
    send(&a, MotionNotify, (15., 15.));
    assert!(cancel(&a));
    send(&a, ButtonRelease, (15., 15.));
    assert_eq!(steps(), 0);
    assert!(a.state.borrow().layer().objects.is_empty());
    gesture(&a, Tool::Brush, (4., 4.), (10., 10.));
    assert_eq!(steps(), 1);
    assert!(render(&a.state.borrow().doc)[(8, 8)][3] > 0);
    gesture(&a, Tool::Shape, (12., 12.), (54., 49.));
    assert_eq!(steps(), 2);
    assert_eq!(a.state.borrow().layer().objects.len(), 2);
    a.options.borrow_mut().snap = false;
    gesture(&a, Tool::Move, (32., 28.), (40., 29.));
    assert_eq!(steps(), 3);
    assert!((a.state.borrow().object().unwrap().x - 20.).abs() < 1e-6);
    undo(&a, -1);
    assert!((a.state.borrow().object().unwrap().x - 12.).abs() < 1e-6);
    undo(&a, 1);
    assert_eq!(steps(), 3);
    let before = a.state.borrow().doc.clone();
    assert!(key(&a, keys::space, true));
    send(&a, ButtonPress, (50., 50.));
    send(&a, MotionNotify, (60., 50.));
    send(&a, ButtonRelease, (60., 50.));
    assert!(key(&a, keys::space, false));
    assert_eq!(steps(), 3);
    assert_eq!(a.state.borrow().doc, before);
    assert!(a.view.borrow().pan.0 > 0.);
    fit(&a);
    gesture(&a, Tool::Crop, (0.5, 0.5), (59.5, 40.5));
    assert_eq!(a.state.borrow().doc.width, 100);
    assert!(key(&a, keys::Return, true));
    assert_eq!(a.state.borrow().doc.width, 60);
    undo(&a, -1);
    assert_eq!(a.state.borrow().doc, before);
    a.window.hide()
}
