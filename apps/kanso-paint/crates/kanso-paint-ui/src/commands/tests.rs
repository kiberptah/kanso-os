use super::*;
use glib::translate::ToGlibPtr;

#[test]
fn shortcuts_without_a_latin_layout() {
    for (symbol, code, expected) in [
        (k::Cyrillic_ya, 52, k::z),
        (k::Cyrillic_YA, 52, k::z),
        (k::Cyrillic_ve, 40, k::d),
        (k::Cyrillic_en, 29, k::y),
        (k::Cyrillic_che, 53, k::x),
        (k::Cyrillic_es, 54, k::c),
        (k::Cyrillic_em, 55, k::v),
        (k::Cyrillic_ha, 34, k::bracketleft),
        (k::Cyrillic_hardsign, 35, k::bracketright),
        (k::Greek_alpha, 38, k::a),
        (k::Z, 29, k::z),
        (k::a, 24, k::a),
        (k::ampersand, 10, k::_1),
        (k::apostrophe, 25, k::w),
        (k::Left, 52, k::Left),
        (k::Cyrillic_ya, 0, k::Cyrillic_ya),
    ] {
        assert_eq!(shortcut_key(symbol, code, None), expected);
    }
}

fn press(a: &App, key: gdk::keys::Key, code: u16, mods: Mods) {
    let target = a.window.window().unwrap();
    let mut event = gdk::Event::new(gdk::EventType::KeyPress);
    event.set_device(target.display().default_seat().unwrap().keyboard().as_ref());
    let k = event.downcast_mut::<gdk::EventKey>().unwrap().as_mut();
    k.window = target.to_glib_full();
    k.keyval = *key;
    k.hardware_keycode = code;
    k.state = mods.bits();
    a.window.event(&event);
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn cyrillic_commands_tools_and_typing() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(64, 64, false), None);
    let ctrl = Mods::CONTROL_MASK;
    let shift = Mods::SHIFT_MASK;
    press(&a, k::Cyrillic_TE, 57, ctrl | shift);
    assert_eq!(a.state.borrow().doc.layers.len(), 2);
    press(&a, k::Cyrillic_ya, 52, ctrl | Mods::MOD1_MASK);
    press(&a, k::Cyrillic_ya, 52, ctrl | Mods::SUPER_MASK);
    assert_eq!(a.state.borrow().doc.layers.len(), 2);
    press(&a, k::Cyrillic_ya, 52, ctrl);
    assert_eq!(a.state.borrow().doc.layers.len(), 1);
    press(&a, k::Cyrillic_YA, 52, ctrl | shift);
    assert_eq!(a.state.borrow().doc.layers.len(), 2);
    press(&a, k::Cyrillic_ya, 52, ctrl);
    press(&a, k::Cyrillic_en, 29, ctrl);
    assert_eq!(a.state.borrow().doc.layers.len(), 2);
    press(&a, k::Cyrillic_u, 26, Mods::empty());
    assert_eq!(a.options.borrow().tool, Tool::Eraser);
    let entry = ku::entry();
    a.bar.add(&entry);
    entry.show();
    entry.grab_focus();
    press(&a, k::Cyrillic_i, 56, Mods::empty());
    press(&a, k::Cyrillic_ya, 52, ctrl);
    assert_eq!(a.options.borrow().tool, Tool::Eraser);
    assert_eq!(a.state.borrow().doc.layers.len(), 2);
    assert_eq!(entry.text(), "и");
    a.window.hide()
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn focused_controls_keep_canvas_keys() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(24, 24, false), None);
    a.state.borrow_mut().selected = vec![0];
    set_tool(&a, Tool::Move);
    let original = a.state.borrow().doc.clone();
    let button = a.rail.children()[0].clone();
    button.grab_focus();
    press(&a, k::Right, 114, Mods::empty());
    assert_eq!(original, a.state.borrow().doc);
    assert_eq!(a.tabs.borrow()[0].history.cursor, 0);
    let hex = crate::tests::find::<gtk::Entry>(a.colors.upcast_ref()).remove(0);
    hex.grab_focus();
    let color = hex.text();
    hex.set_text("#ff1122");
    press(&a, k::Escape, 9, Mods::empty());
    assert_eq!(hex.text(), color);
    hex.grab_focus();
    hex.set_text("not a hex color");
    press(&a, k::Return, 36, Mods::empty());
    assert!(hex.is_focus() && hex.style_context().has_class("error"));
    hex.set_text("#00ff00");
    press(&a, k::Return, 36, Mods::empty());
    assert_eq!(a.options.borrow().color, [0, 255, 0, 255]);
    assert!(a.canvas.is_focus());
    a.window.hide()
}
