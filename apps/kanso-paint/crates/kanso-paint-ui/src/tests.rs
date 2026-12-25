use super::*;
use gdk::{keys::constants as keys, ModifierType as Mods};
use glib::translate::ToGlibPtr;
pub(super) fn find<T: IsA<gtk::Widget>>(w: &gtk::Widget) -> Vec<T> {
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
fn command_menus_and_search() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(100, 100, false), None);
    sidebar::new_layer(&a);
    drain();

    let layers = find::<gtk::MenuButton>(a.layer_actions.upcast_ref()).remove(0);
    assert_eq!(layers.popup().as_ref(), Some(&a.layer_menu));
    assert!(a.layer_menu.style_context().has_class("ku-context-menu"));
    assert_eq!(a.layer_menu.children().len(), sidebar::LAYER_CMDS.len());
    let title = a.state.borrow().doc.layers[0].name.clone();
    let row = find::<gtk::Button>(a.side.upcast_ref())
        .into_iter()
        .find(|b| {
            find::<gtk::Label>(b.upcast_ref())
                .iter()
                .any(|l| l.text() == title)
        })
        .unwrap();
    assert_eq!(a.state.borrow().layer, 1);
    row.grab_focus();
    let win = a.window.window().unwrap();
    let press = |key: gdk::keys::Key, mods: Mods| {
        let keymap = gdk::Keymap::for_display(&win.display()).unwrap();
        for kind in [gdk::EventType::KeyPress, gdk::EventType::KeyRelease] {
            let mut event = gdk::Event::new(kind);
            event.set_device(win.display().default_seat().unwrap().keyboard().as_ref());
            let k = event.downcast_mut::<gdk::EventKey>().unwrap().as_mut();
            k.window = win.to_glib_full();
            k.keyval = *key;
            k.hardware_keycode = keymap.entries_for_keyval(*key)[0].keycode() as u16;
            k.state = mods.bits();
            gtk::main_do_event(&mut event);
        }
        drain();
    };
    press(keys::F10, Mods::SHIFT_MASK);
    assert_eq!(a.state.borrow().layer, 0);
    assert!(a.layer_menu.is_mapped());
    assert_eq!(
        a.layer_menu.selected_item(),
        a.layer_menu.children().first().cloned()
    );
    a.layer_menu.popdown();

    let colors = find::<gtk::MenuButton>(a.colors.upcast_ref()).remove(0);
    let palette = colors.popup().unwrap();
    assert!(palette.style_context().has_class("ku-context-menu"));
    let undo = find::<gtk::MenuItem>(palette.upcast_ref())
        .into_iter()
        .find(|item| item.label().as_deref() == Some("Undo palette edit"))
        .unwrap();
    palette.activate_item(&undo, true);
    assert_eq!(a.status.text(), "No palette edits to undo");

    // Dismissing the brush panel must release GTK's keyboard grab.
    let more = find::<gtk::Button>(a.controls.upcast_ref())
        .into_iter()
        .find(|b| b.label().as_deref() == Some("More…"))
        .unwrap();
    more.emit_clicked();
    drain();
    press(keys::Escape, Mods::empty());
    press(keys::k, Mods::CONTROL_MASK);
    let search = a
        .window
        .focused_widget()
        .unwrap()
        .downcast::<gtk::Entry>()
        .unwrap();
    assert!(search.ancestor(gtk::Popover::static_type()).is_some());
    let panel = search.ancestor(gtk::Popover::static_type()).unwrap();
    settle_layout();
    let mut end = None;
    for b in find::<gtk::Button>(&panel) {
        let labels = find::<gtk::Label>(b.upcast_ref());
        if let [label, shortcut] = labels.as_slice() {
            let left = label.allocation();
            let right = shortcut.allocation();
            assert!(left.x() + left.width() < right.x());
            assert_eq!(left.y(), right.y());
            assert_eq!(
                *end.get_or_insert(right.x() + right.width()),
                right.x() + right.width()
            );
        }
    }
    assert!(end.is_some());
    search.set_text("no such command");
    drain();
    assert!(find::<gtk::Label>(&panel)
        .iter()
        .any(|l| l.is_visible() && l.text().starts_with("No matching commands")));
    press(keys::Escape, Mods::empty());
    assert!(search.text().is_empty());
    assert!(panel.is_mapped());
    search.set_text("New layer");
    press(keys::Down, Mods::empty());
    assert!(a.window.focused_widget().unwrap().is::<gtk::Button>());
    search.grab_focus();
    search.emit_activate();
    assert_eq!(a.state.borrow().doc.layers.len(), 3);
    a.window.hide()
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
    let width = b.state.borrow().object().unwrap().w;
    answer("Apply", |top| {
        let wrap = find::<gtk::CheckButton>(top)
            .into_iter()
            .find(|b| b.label().as_deref() == Some("Wrap at box width"))
            .unwrap();
        assert!(!wrap.is_active());
        find::<gtk::TextView>(top)[0]
            .buffer()
            .unwrap()
            .set_text("After editing a longer label")
    });
    edit_text(&b, 0., 0., 0., true);
    assert_eq!(
        b.state.borrow().object().unwrap().name,
        "After editing a longer label"
    );
    assert!(b.state.borrow().object().unwrap().w > width);
    undo(&b, -1);
    assert_eq!(b.state.borrow().layer().objects[0].name, "Before");
    undo(&b, 1);
    assert!(save(&b, false));
    assert_eq!(
        files::load(&output).unwrap().layers[0].objects[0].name,
        "After editing a longer label"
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

#[test]
#[ignore = "requires an isolated GTK display"]
fn paste_keeps_selection_origin_and_mask_only_for_internal_paste() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let doc = blank(40, 36, false);
    let original = render(&doc);
    let (a, _style) = workspace(doc, None);
    drain();
    let ctrl = Mods::CONTROL_MASK;
    let mask = tools::Selection::area(40, 36, (12., 18.), (21., 25.), true);
    edit(&a, "Select", |s| s.selection = Some(mask));
    canvas::zoom(&a, 0.6);
    for mods in [ctrl, ctrl | Mods::SHIFT_MASK] {
        dispatch(&a, keys::c, mods);
        dispatch(&a, keys::d, ctrl);
        dispatch(&a, keys::v, ctrl);
        {
            let state = a.state.borrow();
            let obj = state.object().unwrap();
            assert_eq!((obj.x, obj.y, obj.w, obj.h), (12., 18., 10., 8.));
            let Content::Pixels(image) = &obj.kind else {
                panic!()
            };
            assert_eq!(image[(0, 0)][3], 0);
            assert_eq!(image[(5, 4)][3], 255);
        }
        undo(&a, -1);
        undo(&a, -1);
    }
    dispatch(&a, keys::x, ctrl);
    assert_eq!(render(&a.state.borrow().doc)[(17, 22)][3], 0);
    dispatch(&a, keys::v, ctrl);
    assert_eq!(render(&a.state.borrow().doc), original);
    undo(&a, -1);
    assert_eq!(render(&a.state.borrow().doc)[(17, 22)][3], 0);
    undo(&a, -1);
    assert_eq!(render(&a.state.borrow().doc), original);
    dispatch(&a, keys::v, ctrl | Mods::MOD1_MASK);
    assert_eq!(a.tabs.borrow().len(), 2);
    {
        let s = a.state.borrow();
        assert_eq!((s.doc.width, s.doc.height), (10, 8));
        assert_eq!(render(&s.doc)[(5, 4)][3], 255);
    }
    switch(&a, 0);
    let clipboard = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
    let external =
        gtk::gdk_pixbuf::Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, 3, 2).unwrap();
    external.fill(0xffaa00ff);
    clipboard.set_image(&external);
    dispatch(&a, keys::v, ctrl);
    let s = a.state.borrow();
    let pasted = s.object().unwrap();
    assert_eq!((pasted.x, pasted.y, pasted.w, pasted.h), (0., 0., 3., 2.));
    a.window.hide()
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn close_confirmation_roles_and_cancel() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(20, 20, false), None);
    drain();
    sidebar::new_layer(&a);
    answer("Cancel", |top| {
        let buttons = find::<gtk::Button>(top);
        let button = |name| {
            buttons
                .iter()
                .find(|b| b.label().as_deref() == Some(name))
                .unwrap()
        };
        assert!(button("Save").style_context().has_class("ku-primary"));
        assert!(button("Discard")
            .style_context()
            .has_class("ku-destructive"));
        assert!(button("Cancel").has_default());
        assert!(button("Cancel").is_focus());
        assert!(find::<gtk::Label>(top)
            .iter()
            .all(|l| !l.text().contains('•')));
    });
    assert!(!close_all(&a));
    assert!(a.tabs.borrow()[0].history.dirty());
    answer("Discard", |_| {});
    assert!(close_all(&a));
    a.window.hide();
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn tabs_keep_paint_target_zoom_and_compact_controls() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(72, 60, false), None);
    drain();
    assert!(a.bar.preferred_height().0 <= 36);
    assert!(a.controls.preferred_height().0 <= 50);
    let zoom_width = a.zoom.preferred_width();
    canvas::zoom(&a, 128.);
    assert_eq!(a.zoom.preferred_width(), zoom_width);
    canvas::zoom(&a, 0.);
    assert_eq!(a.zoom.preferred_width(), zoom_width);
    sidebar::new_layer(&a);
    a.state.borrow_mut().select_layer(0);
    a.state.borrow_mut().selected = vec![0];
    canvas::zoom(&a, 0.);
    let view = a.view.borrow().position();
    add(&a, blank(40, 50, false), None, false);
    switch(&a, 0);
    assert_eq!(a.state.borrow().layer, 0);
    assert_eq!(a.state.borrow().selected, vec![0]);
    assert_eq!(a.view.borrow().position(), view);
    assert_eq!(a.tabs.borrow()[0].history.cursor, 1);
    dispatch(&a, keys::a, Mods::CONTROL_MASK);
    dispatch(&a, keys::i, Mods::CONTROL_MASK);
    assert!(a.state.borrow().selection.is_none());
    a.window.hide();
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn reject_unsaveable_edit_without_losing_history() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(12, 8, false), None);
    drain();
    let original = a.state.borrow().doc.clone();
    answer("OK", |top| {
        assert!(find::<gtk::Label>(top)
            .iter()
            .any(|l| l.text().contains("512 layers")));
    });
    edit(&a, "Paste too many layers", |s| {
        s.doc.layers.resize(513, Layer::new("Extra"))
    });
    assert_eq!(a.state.borrow().doc, original);
    assert_eq!(a.tabs.borrow()[0].history.entries.len(), 1);
    assert!(!a.tabs.borrow()[0].history.dirty());
    a.window.hide()
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn filter_wheel_obeys_fractional_steps() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let mut doc = blank(12, 8, false);
    doc.filters
        .push(filters::Filter::new(filters::Kind::Exposure));
    let (a, _style) = workspace(doc, None);
    a.filter_scope.set_active_quiet(1);
    sidebar::show(&a, 1);
    drain();
    let exposure = find::<gtk::SpinButton>(a.side.upcast_ref())
        .into_iter()
        .find(|f| f.digits() == 2)
        .unwrap();
    spin(&exposure, true, false);
    assert!((a.state.borrow().doc.filters[0].amount - 0.6).abs() < 1e-6);
    undo(&a, -1);
    assert_eq!(a.state.borrow().doc.filters[0].amount, 0.5);
    a.window.hide()
}

// Inspect the painted glyph, since GTK can resolve a symbolic name to a
// fixed-color fallback even when the style context has the right foreground.
fn tool_rgb(a: &App, tool: Tool) -> [u8; 3] {
    let i = TOOLS.iter().position(|t| t.0 == tool).unwrap();
    let image = find::<gtk::Image>(&a.rail.children()[i]).remove(0);
    let mut surface = gtk::cairo::ImageSurface::create(
        gtk::cairo::Format::ARgb32,
        image.allocated_width(),
        image.allocated_height(),
    )
    .unwrap();
    image.draw(&gtk::cairo::Context::new(&surface).unwrap());
    let data = surface.data().unwrap();
    let ink = data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| u32::from_ne_bytes(*p))
        .max()
        .unwrap();
    let [alpha, r, g, b] = ink.to_be_bytes();
    assert!(alpha > 128, "missing {tool:?} glyph");
    [r, g, b].map(|v| (u32::from(v) * 255 / u32::from(alpha)) as u8)
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn tool_colors_group_glyphs_and_can_be_disabled() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(64, 64, false), None);
    drain();
    for &(tool, ..) in TOOLS {
        let [r, g, b] = tool_rgb(&a, tool);
        match tool {
            Tool::Move | Tool::Select | Tool::Wand | Tool::Crop => assert!(b > g && g > r),
            Tool::Brush | Tool::Pencil | Tool::Eraser => assert!(r > g && g > b),
            Tool::Fill | Tool::Gradient | Tool::Picker | Tool::Clone => assert!(g > b && b > r),
            Tool::Text | Tool::Shape | Tool::Line => assert!(b > r && r > g),
            Tool::Pan | Tool::Zoom => assert_eq!([r, g, b], [r; 3]),
        }
    }
    set_tool(&a, Tool::Clone);
    answer("Apply", |top| {
        let colors = find::<gtk::CheckButton>(top)
            .into_iter()
            .find(|b| b.label().as_deref() == Some("Color-code tool icons"))
            .unwrap();
        assert!(colors.is_active());
        colors.set_active(false);
    });
    settings(&a);
    drain();
    assert!(a.prefs.borrow().monochrome_tools);
    assert_eq!(a.tabs.borrow()[0].history.cursor, 0);
    assert_eq!(a.options.borrow().tool, Tool::Clone);
    assert!(!a.window.style_context().has_class("paint-color-tools"));
    a.window.hide();
    let (b, _style2) = workspace(blank(64, 64, false), None);
    drain();
    for &(tool, ..) in TOOLS {
        let [r, g, b] = tool_rgb(&b, tool);
        assert_eq!([r, g, b], [r; 3]);
    }
    b.window.hide()
}

fn settle_layout() {
    // Allow GTK to finish the resize queued by changing the tool or pane.
    for _ in 0..5 {
        drain();
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    drain();
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn tool_and_dialog_layout() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(24, 24, false), None);
    settle_layout();
    let overlay = a.window.child().unwrap();
    let wide = overlay.allocated_width();
    for width in [800, wide] {
        overlay.set_margin_end((wide - width).max(0));
        for &(tool, ..) in TOOLS {
            set_tool(&a, tool);
            settle_layout();
            let bar = &a.controls;
            assert!(
                bar.allocated_width() + bar.margin_start() + bar.margin_end()
                    <= a.canvas.allocated_width(),
                "{tool:?} at {width}"
            );
            let boxes: Vec<_> = bar.children().iter().map(|w| w.allocation()).collect();
            for (i, item) in boxes.iter().enumerate() {
                assert!(item.y() + item.height() <= bar.allocated_height());
                for other in &boxes[..i] {
                    assert!(item.intersect(other).is_none(), "{tool:?} at {width}");
                }
            }
            for label in find::<gtk::Label>(bar.upcast_ref()) {
                assert!(
                    !label.layout().unwrap().is_ellipsized(),
                    "{tool:?} {:?}",
                    label.text()
                );
                assert!(
                    label.layout().unwrap().pixel_size().0 <= label.allocated_width() + 1,
                    "{tool:?} {:?}",
                    label.text()
                );
            }
        }
    }
    let width = a.sidebar.allocated_width();
    for &kind in filters::Kind::ALL {
        a.state.borrow_mut().layer_mut().filters = vec![filters::Filter::new(kind)];
        sidebar::show(&a, 1);
        settle_layout();
        assert_eq!(width, a.sidebar.allocated_width(), "{kind:?}");
    }
    for i in [1, 2, 0] {
        sidebar::show(&a, i);
        settle_layout();
        assert_eq!(width, a.sidebar.allocated_width());
    }
    answer("Cancel", |top| {
        settle_layout();
        let view = &find::<gtk::TextView>(top)[0];
        assert!(view.left_margin() >= 12 && view.top_margin() >= 8);
        assert_eq!(view.left_margin(), view.right_margin());
        assert_eq!(view.wrap_mode(), gtk::WrapMode::WordChar);
        assert!(top.allocated_width() <= 800 && top.allocated_height() <= 560);
    });
    edit_text(&a, 0., 0., 200., false);
    answer("OK", |top| {
        settle_layout();
        assert!(top.allocated_width() <= 800 && top.allocated_height() <= 560);
        let label = find::<gtk::Label>(top)
            .into_iter()
            .find(|l| l.text().contains("long_filename"))
            .unwrap();
        assert!(label.layout().unwrap().line_count() > 1);
        assert!(!label.layout().unwrap().is_ellipsized());
    });
    error(&a, &"long_filename".repeat(140));
    a.window.hide();
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn long_tabs_reveal_active_document_and_keep_the_dirty_marker() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(24, 24, false), None);
    for n in 0..9 {
        add(
            &a,
            blank(24, 24, false),
            Some(format!("{}-{n}.kpaint", "very_long_name".repeat(8)).into()),
            true,
        );
    }
    for index in [9, 0, 8, 1] {
        switch(&a, index);
        settle_layout();
        let tab = &a.heading.children()[index];
        let bounds = tab.allocation();
        let view = tab
            .ancestor(gtk::ScrolledWindow::static_type())
            .unwrap()
            .downcast::<gtk::ScrolledWindow>()
            .unwrap();
        let adj = view.hadjustment();
        assert!(
            bounds.x() as f64 >= adj.value()
                && (bounds.x() + bounds.width()) as f64 <= adj.value() + adj.page_size(),
            "tab {index} {bounds:?}, scroll {} page {}",
            adj.value(),
            adj.page_size()
        );
        if index != 0 {
            let label = find::<gtk::Label>(tab).remove(0);
            assert!(label.text().ends_with('•'));
            assert_eq!(label.ellipsize(), gtk::pango::EllipsizeMode::Middle);
        }
    }
    a.window.hide()
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn oversized_paste_choices_and_undo() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(40, 36, false), None);
    drain();
    let before = a.state.borrow().clone();
    let clipboard = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
    for (w, h, fit) in [(80, 20, (40., 10.)), (20, 72, (10., 36.))] {
        let image =
            gtk::gdk_pixbuf::Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, w, h).unwrap();
        image.fill(0xffaa00ff);
        clipboard.set_image(&image);
        for choice in ["Cancel", "Fit to Canvas", "Expand Canvas"] {
            answer(choice, |_| {});
            dispatch(&a, keys::v, Mods::CONTROL_MASK);
            if choice != "Cancel" {
                {
                    let state = a.state.borrow();
                    assert_eq!(state.doc.layers.len(), 1);
                    assert_eq!(state.layer().objects[0], before.layer().objects[0]);
                    let obj = state.object().unwrap();
                    if choice == "Fit to Canvas" {
                        assert_eq!((obj.w, obj.h), fit);
                        assert_eq!((state.doc.width, state.doc.height), (40, 36));
                    } else {
                        assert_eq!((obj.w, obj.h), (w as f64, h as f64));
                        assert_eq!(
                            (state.doc.width, state.doc.height),
                            (40.max(w as u32), 36.max(h as u32))
                        );
                    }
                }
                undo(&a, -1);
            }
            assert_eq!(*a.state.borrow(), before);
        }
    }
    a.window.hide()
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn new_image_suggests_current_clipboard_size() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(40, 36, false), None);
    drain();
    let clipboard = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
    for (w, h) in [(320, 180), (75, 124)] {
        let image =
            gtk::gdk_pixbuf::Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, w, h).unwrap();
        image.fill(0xffaa00ff);
        clipboard.set_image(&image);
        answer("Apply", |_| {});
        dispatch(&a, keys::n, Mods::CONTROL_MASK);
        let s = a.state.borrow();
        assert_eq!((s.doc.width, s.doc.height), (w as u32, h as u32));
        assert_eq!(render(&s.doc)[(0, 0)].0, [255; 4]);
        assert_eq!(clipboard.wait_for_image().unwrap().width(), w);
    }
    clipboard.set_text("no image");
    answer("Apply", |_| {});
    new_image(&a);
    let s = a.state.borrow();
    assert_eq!((s.doc.width, s.doc.height), (1024, 768));
    a.window.hide()
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn new_image_enter_applies_pending_dimensions() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let (a, _style) = workspace(blank(40, 36, false), None);
    drain();
    gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).set_text("no image");
    for (field, key, code, expected) in [
        ("Width", keys::Return, 36, (321, 768)),
        ("Height", keys::KP_Enter, 104, (1024, 321)),
    ] {
        glib::idle_add_local_once(move || {
            let dialog = gtk::Window::list_toplevels()
                .into_iter()
                .find(|w| w.is_visible() && w.style_context().has_class("ku-dialog-window"))
                .unwrap();
            let spin = find::<gtk::SpinButton>(&dialog)
                .into_iter()
                .find(|s| s.tooltip_text().as_deref() == Some(field))
                .unwrap();
            spin.grab_focus();
            spin.set_text("321");
            let win = dialog.window().unwrap();
            let mut event = gdk::Event::new(gdk::EventType::KeyPress);
            event.set_device(win.display().default_seat().unwrap().keyboard().as_ref());
            let k = event.downcast_mut::<gdk::EventKey>().unwrap().as_mut();
            k.window = win.to_glib_full();
            k.keyval = *key;
            k.hardware_keycode = code;
            dialog.event(&event);
            // Cancel an unresponsive dialog so a regression fails without hanging.
            glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
                if dialog.is_visible() {
                    dialog.downcast::<gtk::Window>().unwrap().close();
                }
            });
        });
        new_image(&a);
        let s = a.state.borrow();
        assert_eq!((s.doc.width, s.doc.height), expected);
    }
    a.window.hide()
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn filter_scope_stays_mapped_and_slides_across_stack_refreshes() {
    ku::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let mut doc = blank(24, 24, false);
    doc.layers[0]
        .filters
        .push(filters::Filter::new(filters::Kind::Saturation));
    let (a, _style) = workspace(doc, None);
    sidebar::show(&a, 1);
    settle_layout();
    let scope = &a.filter_scope;
    let unmaps = Rc::new(Cell::new(0));
    let counter = unmaps.clone();
    scope
        .widget()
        .connect_unmap(move |_| counter.set(counter.get() + 1));
    let drawer = a.side.upcast_ref();
    let add = find::<gtk::MenuButton>(drawer).remove(0);
    assert!(add.style_context().has_class("ku-secondary"));
    assert!(a
        .side
        .children()
        .iter()
        .any(|w| w.style_context().has_class("paint-filter")));
    let expand = find::<gtk::Expander>(drawer).remove(0);
    let reveal = find::<gtk::Revealer>(drawer).remove(0);
    assert!(reveal.reveals_child());
    expand.emit_by_name::<()>("activate", &[]);
    assert!(!reveal.reveals_child());
    scope.select(1);
    assert!(find::<gtk::Expander>(drawer).is_empty());
    assert!(scope.widget().is_mapped());
    let animated = scope.strip().settings().unwrap().is_gtk_enable_animations();
    if animated {
        assert!(scope.face_position() < 1.);
    }
    let start = std::time::Instant::now();
    while scope.face_position() < 1. && start.elapsed().as_secs() < 2 {
        settle_layout();
    }
    assert_eq!(scope.face_position(), 1.);
    scope.select(0);
    assert_eq!(find::<gtk::Expander>(drawer).len(), 1);
    assert_eq!(unmaps.get(), 0);
    assert_eq!(a.tabs.borrow()[0].history.cursor, 0);
    sidebar::show(&a, 2);
    assert!(!scope.widget().is_visible());
    a.window.hide()
}
