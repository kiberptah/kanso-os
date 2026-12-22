use crate::*;
use gdk::{keys::constants as k, ModifierType as Mods};
use gtk::gdk_pixbuf::{Colorspace, Pixbuf};

pub fn pref_path() -> PathBuf {
    glib::user_config_dir().join("kanso-paint/settings.json")
}
pub fn settings(a: &Rc<App>) {
    let body = ku::column(12);
    let opaque = ku::checkbox("Opaque panels");
    opaque.set_active(a.prefs.borrow().opaque);
    body.add(&opaque);
    body.add(&ku::supporting(
        "Turn off the acrylic background in Paint. The canvas always uses a solid backing.",
    ));
    let colors = ku::checkbox("Color-code tool icons");
    colors.set_active(!a.prefs.borrow().monochrome_tools);
    body.add(&colors);
    let snap = ku::checkbox("Snap to nearby edges and centers");
    snap.set_active(a.options.borrow().snap);
    body.add(&snap);
    let recover = ku::checkbox("Keep crash recovery copies every minute");
    recover.set_active(!a.prefs.borrow().no_recovery);
    body.add(&recover);
    if modal(a, "Paint Settings", &body, ("Apply", Action::Primary), None) != 1 {
        return;
    }
    let next = Prefs {
        opaque: opaque.is_active(),
        monochrome_tools: !colors.is_active(),
        no_snap: !snap.is_active(),
        no_recovery: !recover.is_active(),
    };
    let write = serde_json::to_vec(&next)
        .map_err(|e| e.to_string())
        .and_then(|data| files::write_settings(&pref_path(), &data));
    if let Err(e) = write {
        error(a, &e);
        return;
    }
    next.apply_appearance(&a.window);
    a.options.borrow_mut().snap = !next.no_snap;
    a.prefs.replace(next);
    refresh(a);
}
/// In-window panels with interactive fields (command search and brush settings).
pub fn show_panel(anchor: &impl IsA<gtk::Widget>, panel: &gtk::Box) {
    let pop = gtk::Popover::new(Some(anchor));
    pop.add(panel);
    // The closed signal can precede the end of the dismissal animation.
    // Let GTK release the keyboard grab before detaching the panel.
    pop.connect_hide(|p| p.set_relative_to(gtk::Widget::NONE));
    pop.show_all();
    pop.popup()
}
fn search_result(a: &Rc<App>, title: &str, f: fn(&Rc<App>)) -> gtk::Button {
    let b = ku::button(title, Action::Quiet);
    b.set_halign(gtk::Align::Fill);
    if let Some(l) = b.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
        l.set_xalign(0.)
    }
    let weak = Rc::downgrade(a);
    b.connect_clicked(move |b| {
        if let Some(pop) = b
            .ancestor(gtk::Popover::static_type())
            .and_then(|w| w.downcast::<gtk::Popover>().ok())
        {
            pop.popdown()
        }
        if let Some(a) = weak.upgrade() {
            f(&a)
        }
    });
    b
}
pub type Command = (&'static str, fn(&Rc<App>));

pub fn append_commands(a: &Rc<App>, menu: &gtk::Menu, actions: &[Command]) {
    for &(label, action) in actions {
        let app = Rc::downgrade(a);
        ku::append_command(menu, label, move || {
            if let Some(a) = app.upgrade() {
                action(&a);
            }
        });
    }
}

const COMMANDS: &[Command] = &[
    ("New image    Ctrl+N", new_image),
    ("Open…    Ctrl+O", open),
    ("Save    Ctrl+S", |a| {
        save(a, false);
    }),
    ("Save as…    Ctrl+Shift+S", |a| {
        save(a, true);
    }),
    ("Export…    Ctrl+Shift+E", export),
    ("Import as layer…", import),
    ("Close image    Ctrl+W", close),
    ("Undo    Ctrl+Z", |a| undo(a, -1)),
    ("Redo    Ctrl+Shift+Z  /  Ctrl+Y", |a| undo(a, 1)),
    ("History    F6", |a| sidebar::show(a, 2)),
    ("Cut    Ctrl+X", |a| copy(a, false, true)),
    ("Copy    Ctrl+C", |a| copy(a, false, false)),
    ("Copy flattened    Ctrl+Shift+C", |a| copy(a, true, false)),
    ("Paste    Ctrl+V", |a| paste(a, false)),
    ("Paste into new image    Ctrl+Alt+V", |a| paste(a, true)),
    ("Select all    Ctrl+A", select_all),
    ("Deselect    Ctrl+D", deselect),
    ("Invert selection    Ctrl+I", invert),
    ("Delete selection    Delete", delete),
    ("Transform    Ctrl+T", canvas::begin_transform),
    ("Crop to selection    Ctrl+Shift+X", canvas::apply_crop),
    ("Resize image…    Ctrl+R", |a| dimensions(a, false, true)),
    ("Canvas size…    Ctrl+Shift+R", |a| {
        dimensions(a, false, false)
    }),
    ("Rotate image clockwise", |a| rotate_image(a, true)),
    ("Rotate image counterclockwise", |a| rotate_image(a, false)),
    ("New layer    Ctrl+Shift+N", sidebar::new_layer),
    ("Duplicate    Ctrl+J", sidebar::duplicate),
    ("Filters    F8", |a| sidebar::show(a, 1)),
    ("Flatten image", flatten),
    ("Fit image    Ctrl+0", canvas::fit),
    ("Actual size    Ctrl+1", |a| canvas::zoom(a, 0.)),
    ("Toggle sidebar    F9", toggle_side),
    ("Paint Settings", settings),
];
pub fn menu(a: &Rc<App>) {
    let panel = ku::column(6);
    panel.set_border_width(8);
    let entry = ku::entry();
    entry.set_placeholder_text(Some("Find a command…"));
    panel.add(&entry);
    let list = ku::column(2);
    for &(name, f) in COMMANDS.iter().chain(sidebar::LAYER_CMDS) {
        list.add(&search_result(a, name, f))
    }
    let scroll = scroll(&list, false);
    scroll.set_min_content_height(370);
    scroll.set_min_content_width(360);
    panel.add(&scroll);
    let items = list.clone();
    entry.connect_changed(move |w| {
        let query = w.text().to_lowercase();
        for child in items.children() {
            if let Some(button) = child.downcast_ref::<gtk::Button>() {
                button.set_visible(
                    button
                        .label()
                        .is_some_and(|s| s.to_lowercase().contains(&query)),
                )
            }
        }
    });
    entry.connect_activate(move |_| {
        if let Some(b) = list
            .children()
            .iter()
            .find(|c| c.is_visible())
            .and_then(|c| c.downcast_ref::<gtk::Button>())
        {
            b.emit_clicked()
        }
    });
    show_panel(&a.bar.children()[0], &panel);
    entry.grab_focus();
}
fn import(a: &Rc<App>) {
    let Some(path) = choose(a, "Import as layer", None) else {
        return;
    };
    match files::load(&path) {
        Ok(doc) => {
            let mut l = Layer::new(&path.file_name().unwrap_or_default().to_string_lossy());
            let pixels = match try_render(&doc) {
                Ok(image) => image,
                Err(e) => return error(a, &e.to_string()),
            };
            l.objects.push(Object::pixels(pixels));
            edit(a, "Import layer", |s| s.push_layer(l))
        }
        Err(e) => error(a, &e),
    }
}
fn rotate_image(a: &Rc<App>, clockwise: bool) {
    edit(a, "Rotate image", |s| {
        let d = &mut s.doc;
        for o in d.layers.iter_mut().flat_map(|l| &mut l.objects) {
            let (x, y) = tools::center(o);
            let (x, y) = if clockwise {
                (d.height as f64 - y, x)
            } else {
                (y, d.width as f64 - x)
            };
            o.x = x - o.w * 0.5;
            o.y = y - o.h * 0.5;
            o.angle = (o.angle + if clockwise { 90. } else { -90. }).rem_euclid(360.);
        }
        std::mem::swap(&mut d.width, &mut d.height);
        s.selection = None;
    });
    canvas::fit(a)
}
fn flatten(a: &Rc<App>) {
    if question(
        a,
        "Flatten image?",
        "Replace all layers, hidden content, objects and filters with the visible pixels. Export preserves the project.",
        ("Flatten", Action::Destructive),
        None,
    ) != 1 {
        return;
    }
    let result = try_render(&a.state.borrow().doc);
    match result {
        Ok(image) => edit(a, "Flatten", |s| {
            *s = State::new(Document::from_image(image))
        }),
        Err(e) => error(a, &e.to_string()),
    }
}
pub fn deselect(a: &Rc<App>) {
    canvas::cancel(a);
    edit(a, "Deselect", |s| {
        s.selection = None;
        s.selected.clear()
    })
}
fn select_all(a: &Rc<App>) {
    edit(a, "Select all", |s| {
        s.selection = Some(tools::Selection::all(s.doc.width, s.doc.height))
    })
}
fn invert(a: &Rc<App>) {
    edit(a, "Invert selection", |s| {
        let mask = s.selection.as_ref().map_or_else(
            || tools::Selection::all(s.doc.width, s.doc.height),
            tools::Selection::inverted,
        );
        s.selection = mask.bounds().map(|_| mask);
    })
}
fn delete(a: &Rc<App>) {
    edit(a, "Delete selection", |s| {
        if s.selection.is_some() {
            tools::clear_pixels(s);
        } else {
            s.remove_selected()
        }
    })
}
#[derive(Clone)]
pub enum ClipboardContent {
    Editable(Layer),
    Raster(u32, u32),
}

fn clipboard_marker() -> String {
    format!("application/x-kanso-paint-{}", std::process::id())
}

fn copy(a: &Rc<App>, merged: bool, cut: bool) {
    // Prepare a cut on a draft. A failed render or clipboard claim must
    // leave both the document and the user's previous selection intact.
    let mut draft = a.state.borrow().clone();
    let pixels = if cut && draft.selection.is_some() {
        tools::extract_selection(&mut draft, true)
    } else {
        if cut
            && (!draft.target_unlocked()
                || (draft.selected.is_empty() && draft.layer().objects.iter().any(|o| o.locked)))
        {
            a.status.set_text("Unlock the target before cutting.");
            return;
        }
        tools::copy_pixels(&draft, merged)
    };
    let pixels = match pixels {
        Ok(p) => p,
        Err(e) => {
            a.status.set_text(&e);
            return;
        }
    };
    let content = if merged || draft.selection.is_some() {
        ClipboardContent::Raster(pixels.origin.0, pixels.origin.1)
    } else if draft.selected.is_empty() {
        ClipboardContent::Editable(draft.layer().clone())
    } else {
        let mut layer = Layer::new("Pasted");
        layer.objects = draft.selection_objects();
        ClipboardContent::Editable(layer)
    };
    let img = pixels.image;
    let (w, h) = (img.width() as i32, img.height() as i32);
    let pixels = Pixbuf::from_bytes(
        &glib::Bytes::from_owned(img.into_raw()),
        Colorspace::Rgb,
        true,
        8,
        w,
        h,
        w * 4,
    );
    let clipboard = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
    let targets = [
        gtk::TargetEntry::new("image/png", gtk::TargetFlags::empty(), 0),
        gtk::TargetEntry::new(&clipboard_marker(), gtk::TargetFlags::SAME_APP, 1),
    ];
    if clipboard.set_with_data(&targets, move |_, d, i| {
        if i == 0 {
            d.set_pixbuf(&pixels);
        } else {
            d.set(&d.target(), 8, b"paint");
        }
    }) {
        a.clipboard.replace(Some(content));
        if cut {
            if draft.selection.is_none() {
                sidebar::remove_target(&mut draft)
            }
            a.state.replace(draft);
            commit(a, "Cut");
        }
    } else {
        a.status.set_text("Could not copy to the clipboard.");
    }
}

fn paste(a: &Rc<App>, new: bool) {
    let clipboard = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
    let marker = gdk::Atom::intern(&clipboard_marker());
    let content = if !new && clipboard.wait_is_target_available(&marker) {
        a.clipboard.borrow().clone()
    } else {
        None
    };
    let layer = if let Some(ClipboardContent::Editable(layer)) = content {
        layer
    } else {
        let Some(p) = clipboard.wait_for_image() else {
            a.status.set_text("No image on the clipboard");
            return;
        };
        let (w, h) = (p.width() as u32, p.height() as u32);
        if w > MAX_DIM || h > MAX_DIM || u64::from(w) * u64::from(h) > MAX_PIXELS {
            error(a, "Clipboard image exceeds size limits.");
            return;
        }
        let bytes = p.read_pixel_bytes();
        let data = image::RgbaImage::from_fn(w, h, |x, y| {
            let k = y as usize * p.rowstride() as usize + x as usize * p.n_channels() as usize;
            image::Rgba([
                bytes[k],
                bytes[k + 1],
                bytes[k + 2],
                if p.has_alpha() { bytes[k + 3] } else { 255 },
            ])
        });
        if new {
            add(a, Document::from_image(data), None, true);
            return;
        }
        let mut obj = Object::pixels(data);
        if let Some(ClipboardContent::Raster(x, y)) = content {
            let s = a.state.borrow();
            // Keep a selection visible when pasting into a smaller document.
            if x < s.doc.width && y < s.doc.height {
                obj.x = f64::from(x);
                obj.y = f64::from(y);
            }
        }
        let mut layer = Layer::new("Pasted");
        layer.objects.push(obj);
        layer
    };
    a.options.borrow_mut().tool = Tool::Move;
    edit(a, "Paste", |s| {
        s.push_layer(layer);
        s.selected = (0..s.layer().objects.len()).collect();
        s.selection = None
    })
}
// Keep the active layout's Latin shortcuts (including AZERTY and QWERTZ).
// For another script, use the same key in a configured Latin layout. When
// there is none, Wayfire supplies XKB keycodes in evdev order plus eight.
fn shortcut_key(key: gdk::keys::Key, code: u16, map: Option<&gdk::Keymap>) -> gdk::keys::Key {
    let shortcut = |c: char| c.is_ascii_alphanumeric() || "[]+-=".contains(c);
    let key = key.to_lower();
    if key
        .to_unicode()
        .is_none_or(|c| shortcut(c) || c.is_whitespace() || c.is_control())
    {
        return key;
    }
    if let Some(map) = map {
        for (entry, value) in map.entries_for_keycode(code.into()) {
            let candidate = gdk::keys::Key::from(value);
            if entry.level() == 0 && candidate.to_unicode().is_some_and(shortcut) {
                return candidate.to_lower();
            }
        }
    }
    let symbol = match code {
        10..=21 => b"1234567890-="[usize::from(code - 10)],
        24..=35 => b"qwertyuiop[]"[usize::from(code - 24)],
        38..=46 => b"asdfghjkl"[usize::from(code - 38)],
        52..=58 => b"zxcvbnm"[usize::from(code - 52)],
        _ => return key,
    };
    gdk::keys::Key::from_unicode(char::from(symbol))
}

pub fn connect_keys(a: &Rc<App>) {
    let app = a.clone();
    a.window.connect_key_release_event(move |_, e| {
        if e.keyval() == k::space {
            canvas::key(&app, k::space, false);
        }
        glib::Propagation::Proceed
    });
    let app = a.clone();
    a.window.connect_key_press_event(move |w, e| {
        let mods = e.state();
        let key = shortcut_key(
            e.keyval(),
            e.hardware_keycode(),
            gdk::Keymap::for_display(&w.display()).as_ref(),
        );
        // Leave desktop shortcuts and layout-switching combinations alone.
        if mods.intersects(Mods::SUPER_MASK | Mods::MOD4_MASK | Mods::META_MASK)
            || (mods.contains(Mods::MOD1_MASK) && key != k::v)
        {
            return glib::Propagation::Proceed;
        }
        if mods.contains(Mods::CONTROL_MASK) && matches!(key, k::s | k::o | k::n | k::w) {
            if let Some(spin) = w
                .focused_widget()
                .and_then(|w| w.downcast::<gtk::SpinButton>().ok())
            {
                spin.update()
            }
            return dispatch(&app, key, mods).into();
        }
        if w.focused_widget()
            .is_some_and(|f| f.is::<gtk::Entry>() || f.is::<gtk::TextView>())
        {
            if matches!(key, k::Escape | k::Return | k::KP_Enter) {
                app.canvas.grab_focus()
            }
            return glib::Propagation::Proceed;
        }
        dispatch(&app, key, mods).into()
    });
}
pub fn dispatch(a: &Rc<App>, key: gdk::keys::Key, m: Mods) -> bool {
    let (ctrl, shift, alt) = (
        m.contains(Mods::CONTROL_MASK),
        m.contains(Mods::SHIFT_MASK),
        m.contains(Mods::MOD1_MASK),
    );
    if ctrl {
        match key {
            k::z => undo(a, if shift { 1 } else { -1 }),
            k::y => undo(a, 1),
            k::s => {
                save(a, shift);
            }
            k::e if shift => export(a),
            k::o => open(a),
            k::w => close(a),
            k::n if shift => sidebar::new_layer(a),
            k::n => new_image(a),
            k::j => sidebar::duplicate(a),
            k::g => edit(a, if shift { "Ungroup" } else { "Group" }, |s| {
                s.group(shift)
            }),
            k::t => canvas::begin_transform(a),
            k::r => dimensions(a, false, !shift),
            k::a => select_all(a),
            k::d => deselect(a),
            k::i => invert(a),
            k::x if shift => canvas::apply_crop(a),
            k::x => copy(a, false, true),
            k::c => copy(a, shift, false),
            k::v => paste(a, alt),
            k::plus | k::equal | k::KP_Add => canvas::zoom(a, 1.25),
            k::minus | k::KP_Subtract => canvas::zoom(a, 0.8),
            k::_0 => canvas::fit(a),
            k::_1 => canvas::zoom(a, 0.),
            k::k => menu(a),
            k::Tab | k::ISO_Left_Tab | k::Page_Down | k::Page_Up => {
                let count = a.tabs.borrow().len();
                let i = (a.current.get()
                    + if shift || key == k::Page_Up {
                        count - 1
                    } else {
                        1
                    })
                    % count;
                switch(a, i)
            }
            k::Up | k::Down | k::Left | k::Right => {
                let (dx, dy) = match key {
                    k::Up => (0., -10.),
                    k::Down => (0., 10.),
                    k::Left => (-10., 0.),
                    _ => (10., 0.),
                };
                canvas::nudge(a, dx, dy);
            }
            k::bracketleft | k::bracketright => adjust_size(a, key, 5.),
            _ => return false,
        }
    } else if !alt {
        if canvas::key(a, key, true) {
            return true;
        }
        match key {
            k::Escape => deselect(a),
            k::Delete => delete(a),
            k::bracketleft | k::bracketright => adjust_size(a, key, 1.),
            k::F6 => sidebar::show(a, 2),
            k::F7 => sidebar::show(a, 0),
            k::F8 => sidebar::show(a, 1),
            k::F9 => toggle_side(a),
            k::x | k::d => {
                let mut opts = a.options.borrow_mut();
                let pair = if key == k::x {
                    (opts.secondary, opts.color)
                } else {
                    ([0, 0, 0, 255], [255; 4])
                };
                (opts.color, opts.secondary) = pair;
                drop(opts);
                colors::sync(a)
            }
            k::BackSpace => edit(a, "Fill selection", |s| {
                let o = a.options.borrow();
                let c = if shift { o.secondary } else { o.color };
                if let Some(sel) = s.selection.clone() {
                    if tools::begin_paint(s, false) {
                        tools::fill(s, &sel, c);
                    }
                }
            }),
            _ => {
                if let Some(t) = TOOLS.iter().find(|t| Some(t.1) == key.to_unicode()) {
                    set_tool(a, t.0)
                } else {
                    return false;
                }
            }
        }
    } else {
        return false;
    }
    true
}
fn adjust_size(a: &Rc<App>, key: gdk::keys::Key, step: f64) {
    let mut o = a.options.borrow_mut();
    o.size = (o.size + if key == k::bracketleft { -step } else { step }).clamp(1., 2048.);
    drop(o);
    controls::rebuild(a);
    a.canvas.queue_draw();
}

#[cfg(test)]
mod tests;
