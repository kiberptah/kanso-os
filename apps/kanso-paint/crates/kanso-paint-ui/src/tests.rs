use super::*;
use gdk::{keys::constants as keys, ModifierType as Mods};
use glib::translate::ToGlibPtr;
fn find<T: IsA<gtk::Widget>>(w: &gtk::Widget) -> Vec<T> {
    let mut out = Vec::new();
    if let Ok(child) = w.clone().downcast::<T>() {
        out.push(child)
    }
    if let Some(c) = w.downcast_ref::<gtk::Container>() {
        for child in c.children() {
            out.extend(find::<T>(&child))
        }
    }
    out
}
fn answer(label: &'static str, fill: impl Fn(&gtk::Widget) + 'static) {
    glib::idle_add_local_once(move || {
        let top = gtk::Window::list_toplevels()
            .into_iter()
            .find(|w| w.is_visible() && w.style_context().has_class("ku-dialog-window"))
            .unwrap();
        fill(&top);
        find::<gtk::Button>(&top)
            .into_iter()
            .find(|b| b.label().as_deref() == Some(label))
            .unwrap()
            .emit_clicked();
    });
}
fn spin(w: &gtk::SpinButton, up: bool, ctrl: bool) {
    let win = w.window().unwrap();
    let mut event = gdk::Event::new(gdk::EventType::Scroll);
    event.set_device(win.display().default_seat().unwrap().pointer().as_ref());
    let e = event.downcast_mut::<gdk::EventScroll>().unwrap().as_mut();
    e.window = win.to_glib_full();
    e.direction = if up {
        gdk::ffi::GDK_SCROLL_UP
    } else {
        gdk::ffi::GDK_SCROLL_DOWN
    };
    if ctrl {
        e.state = Mods::CONTROL_MASK.bits()
    }
    w.event(&event);
}
fn drain() {
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
}
#[test]
#[ignore = "requires an isolated GTK display"]
fn wheel_history_and_tabs() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(100, 100, false), None);
    drain();
    let size = find::<gtk::SpinButton>(a.controls.upcast_ref()).remove(0);
    assert!(!size.has_focus());
    let zoom = canvas::percent(&a);
    spin(&size, true, true);
    assert_eq!(a.options.borrow().size, 13.);
    spin(&size, false, false);
    assert_eq!(a.options.borrow().size, 12.);
    assert_eq!(canvas::percent(&a), zoom);
    sidebar::new_layer(&a);
    sidebar::duplicate(&a);
    assert_eq!(a.state.borrow().doc.layers.len(), 3);
    let ctrl = Mods::CONTROL_MASK;
    dispatch(&a, keys::z, ctrl);
    assert_eq!(a.state.borrow().doc.layers.len(), 2);
    dispatch(&a, keys::y, ctrl);
    assert_eq!(a.state.borrow().doc.layers.len(), 3);
    dispatch(&a, keys::z, ctrl);
    dispatch(&a, keys::z, ctrl | Mods::SHIFT_MASK);
    assert_eq!(a.state.borrow().doc.layers.len(), 3);
    dispatch(&a, keys::F6, Mods::empty());
    assert_eq!(a.pane.active(), 2);
    assert!(!a.layer_actions.is_visible());
    let steps = find::<gtk::Button>(a.side.upcast_ref());
    steps.last().unwrap().emit_clicked();
    assert_eq!(a.state.borrow().doc.layers.len(), 1);
    assert!(!a.tabs.borrow()[0].history.dirty());
    add(&a, blank(64, 64, true), None, false);
    sidebar::new_layer(&a);
    assert!(a.layer_actions.is_visible());
    switch(&a, 0);
    assert_eq!(a.state.borrow().doc.width, 100);
    undo(&a, 1);
    assert_eq!(a.state.borrow().doc.layers.len(), 2);
    switch(&a, 1);
    assert_eq!(a.state.borrow().doc.width, 64);
    assert_eq!(a.state.borrow().doc.layers.len(), 2);
    a.window.hide()
}
#[test]
#[ignore = "requires an isolated GTK display"]
fn cut_and_paste_layer() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let mut doc = blank(30, 20, false);
    let mut top = doc.layers[0].clone();
    top.name = "Annotations".into();
    top.opacity = 0.6;
    doc.layers.push(top.clone());
    let (a, _style) = workspace(doc, None);
    drain();
    a.state.borrow_mut().select_layer(1);
    dispatch(&a, keys::x, Mods::CONTROL_MASK);
    assert_eq!(a.state.borrow().doc.layers.len(), 1);
    undo(&a, -1);
    assert_eq!(a.state.borrow().doc.layers[1], top);
    undo(&a, 1);
    dispatch(&a, keys::v, Mods::CONTROL_MASK);
    assert_eq!(*a.state.borrow().layer(), top);
    undo(&a, -1);
    assert_eq!(a.state.borrow().doc.layers.len(), 1);
    a.window.hide()
}
#[test]
#[ignore = "requires an isolated GTK display"]
fn settings_and_text_round_trip() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(200, 144, true), None);
    drain();
    let before = render(&a.state.borrow().doc);
    answer("Apply", |top| {
        find::<gtk::CheckButton>(top)[0].set_active(true)
    });
    settings(&a);
    assert!(a.prefs.borrow().opaque);
    assert!(a.window.style_context().has_class("solid"));
    assert_eq!(before, render(&a.state.borrow().doc));
    answer("Apply", |top| {
        find::<gtk::TextView>(top)[0]
            .buffer()
            .unwrap()
            .set_text("Before")
    });
    edit_text(&a, 10., 5., 0., false);
    assert_eq!(a.state.borrow().object().unwrap().name, "Before");
    let tmp = tempfile::tempdir().unwrap();
    let output = tmp.path().join("editable.kpaint");
    files::save(&a.state.borrow().doc, &output, files::WriteMode::New).unwrap();
    a.window.hide();
    let (b, _style2) = workspace(files::load(&output).unwrap(), Some(output.clone()));
    drain();
    assert!(b.prefs.borrow().opaque);
    b.state.borrow_mut().selected = vec![0];
    answer("Apply", |top| {
        find::<gtk::TextView>(top)[0]
            .buffer()
            .unwrap()
            .set_text("After")
    });
    edit_text(&b, 0., 0., 0., true);
    assert_eq!(b.state.borrow().object().unwrap().name, "After");
    undo(&b, -1);
    assert_eq!(b.state.borrow().layer().objects[0].name, "Before");
    undo(&b, 1);
    assert!(save(&b, false));
    assert_eq!(
        files::load(&output).unwrap().layers[0].objects[0].name,
        "After"
    );
    b.window.hide()
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn safe_save_conflict_and_object_properties() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("photo.png");
    let initial = blank(40, 30, false);
    files::save(&initial, &output, files::WriteMode::New).unwrap();
    let (a, _style) = workspace(initial, Some(output.clone()));
    drain();
    edit(&a, "Paint", |s| {
        tools::fill(s, &tools::Selection::all(40, 30), [36, 67, 80, 255]);
    });
    assert!(save(&a, false));
    assert_eq!(files::load(&output).unwrap(), a.state.borrow().doc);
    edit(&a, "Paint again", |s| {
        tools::fill(s, &tools::Selection::all(40, 30), [20, 30, 50, 255]);
    });
    let theirs = blank(16, 16, false);
    files::save(&theirs, &output, files::WriteMode::InPlace).unwrap();
    answer("Cancel", |_| {});
    assert!(!save(&a, false));
    assert!(a.tabs.borrow()[0].history.dirty());
    answer("Save as New", |_| {});
    assert!(save(&a, false));
    assert_eq!(files::load(&output).unwrap(), theirs);
    assert_eq!(
        files::load(&dir.path().join("photo 2.png")).unwrap(),
        a.state.borrow().doc
    );
    set_tool(&a, Tool::Move);
    edit(&a, "Add rectangle", |s| {
        s.push_object(Object::new(
            "Badge",
            Content::Shape {
                shape: Shape::Rectangle,
                fill: Some([123, 44, 66, 255]),
                stroke: None,
                width: 2.,
                radius: 1.,
                points: vec![],
            },
            1.,
            1.,
            10.,
            10.,
        ))
    });
    let original = a.state.borrow().doc.clone();
    let menus = find::<gtk::ComboBoxText>(a.controls.upcast_ref());
    menus[1].set_active(Some(2));
    assert_ne!(a.state.borrow().doc, original);
    undo(&a, -1);
    assert_eq!(a.state.borrow().doc, original);
    let i = a.state.borrow().doc.layers[0].objects.len();
    sidebar::duplicate(&a);
    assert_eq!(a.state.borrow().doc.layers[0].objects.len(), i + 1);
    a.state.borrow_mut().selected = vec![1, 2];
    dispatch(&a, keys::g, Mods::CONTROL_MASK);
    assert!(a.state.borrow().object().unwrap().group.is_some());
    dispatch(&a, keys::g, Mods::CONTROL_MASK | Mods::SHIFT_MASK);
    assert!(a.state.borrow().object().unwrap().group.is_none());
    a.window.hide()
}
