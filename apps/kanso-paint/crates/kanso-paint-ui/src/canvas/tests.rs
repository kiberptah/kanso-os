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
fn freehand_preserves_samples_and_cancels_broken_capture() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(Document::new(60, 60), None);
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
    let win = a.canvas.window().unwrap();
    assert!(!win.does_event_compression());
    a.options.borrow_mut().size = 3.;
    send(&a, ButtonPress, (5.5, 10.5));
    send(&a, MotionNotify, (45.5, 10.5));
    send(&a, MotionNotify, (45.5, 50.5));
    send(&a, ButtonRelease, (45.5, 50.5));
    let image = render(&a.state.borrow().doc);
    assert!(image[(41, 14)][3] > 0);
    assert_eq!(image[(45, 10)][3], 0);
    assert!(image[(45, 50)][3] > 0);
    assert_eq!(a.tabs.borrow()[0].history.cursor, 1);
    undo(&a, -1);
    assert!(a.state.borrow().layer().objects.is_empty());
    send(&a, ButtonPress, (7., 7.));
    send(&a, MotionNotify, (15., 15.));
    let mut ev = gdk::Event::new(EventType::GrabBroken);
    ev.downcast_mut::<gdk::EventGrabBroken>()
        .unwrap()
        .as_mut()
        .window = win.to_glib_full();
    a.canvas.event(&ev);
    send(&a, ButtonRelease, (45., 35.));
    assert!(a.state.borrow().layer().objects.is_empty());
    a.window.hide()
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn move_and_nudge_target_only_selected_pixels() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let mut doc = Document::from_image(image::RgbaImage::from_pixel(60, 60, image::Rgba([255; 4])));
    let mut top = image::RgbaImage::new(60, 60);
    top[(44, 45)] = image::Rgba([0, 0, 0, 255]);
    doc.layers[0].objects.push(Object::pixels(top));
    let (a, _style) = workspace(doc, None);
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
    edit(&a, "Select empty region", |s| {
        s.selection = Some(Selection::area(60, 60, (5., 5.), (25., 25.), false));
    });
    let initial = a.state.borrow().clone();
    begin_transform(&a);
    assert_eq!(*a.state.borrow(), initial);
    gesture(&a, Tool::Move, (15., 15.), (30., 30.));
    assert!(key(&a, keys::Right, true));
    assert_eq!(*a.state.borrow(), initial);
    edit(&a, "Select ink", |s| {
        s.selection = Some(Selection::area(60, 60, (40., 40.), (50., 50.), false));
    });
    let before = a.state.borrow().clone();
    assert!(key(&a, keys::Right, true));
    let after = render(&a.state.borrow().doc);
    assert_eq!(after[(44, 45)].0, [255; 4]);
    assert_eq!(after[(45, 45)].0, [0, 0, 0, 255]);
    undo(&a, -1);
    assert_eq!(*a.state.borrow(), before);
    a.window.hide()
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

#[test]
#[ignore = "requires an isolated GTK display"]
fn resize_area_from_edge() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(100, 100, false), None);
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
    edit(&a, "Select", |s| {
        s.selection = Some(Selection::area(100, 100, (10., 10.), (49., 49.), false))
    });
    gesture(&a, Tool::Select, (50., 30.), (70., 36.));
    let obj = a.state.borrow().object().unwrap().clone();
    assert!(tools::distance((obj.w, obj.h), (60., 40.)) < 1e-6);
    assert_eq!(a.state.borrow().doc.layers.len(), 1);
    undo(&a, -1);
    assert!(a.state.borrow().selection.is_some());
    a.window.hide()
}
