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
    let material = ku::column(3);
    material.add(&opaque);
    let help = ku::supporting("Disable acrylic around the canvas.");
    help.set_margin_start(30);
    material.add(&help);
    body.add(&material);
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
pub fn show_panel(anchor: &impl IsA<gtk::Widget>, panel: &gtk::Box) -> gtk::Popover {
    let pop = gtk::Popover::new(Some(anchor));
    pop.add(panel);
    // The closed signal can precede the end of the dismissal animation.
    // Let GTK release the keyboard grab before detaching the panel.
    pop.connect_hide(|p| p.set_relative_to(gtk::Widget::NONE));
    pop.show_all();
    pop.popup();
    pop
}
#[derive(Clone, Copy)]
pub struct Command {
    name: &'static str,
    shortcut: &'static str,
    run: fn(&Rc<App>),
    pub enabled: fn(&App) -> bool,
}
pub const fn command(name: &'static str, shortcut: &'static str, run: fn(&Rc<App>)) -> Command {
    Command {
        name,
        shortcut,
        run,
        enabled: |_| true,
    }
}
impl Command {
    pub const fn when(mut self, enabled: fn(&App) -> bool) -> Self {
        self.enabled = enabled;
        self
    }
    fn row(self) -> gtk::Box {
        let line = row(24);
        line.pack_start(&ku::body(self.name), true, true, 0);
        if !self.shortcut.is_empty() {
            line.add(&ku::label(self.shortcut, "kanso-body ku-muted"));
        }
        line
    }
}

fn search_result(a: &Rc<App>, command: Command) -> gtk::Button {
    let b = ku::action_button(gtk::Button::new(), Action::Quiet);
    b.add(&command.row());
    if let Some(access) = b.accessible() {
        access.set_name(command.name);
    }
    b.set_sensitive((command.enabled)(a));
    let weak = Rc::downgrade(a);
    b.connect_clicked(move |b| {
        if let Some(pop) = b
            .ancestor(gtk::Popover::static_type())
            .and_then(|w| w.downcast::<gtk::Popover>().ok())
        {
            pop.popdown()
        }
        if let Some(a) = weak.upgrade() {
            (command.run)(&a)
        }
    });
    b
}

pub fn append_commands(a: &Rc<App>, menu: &gtk::Menu, actions: &[Command]) {
    for &cmd in actions {
        let app = Rc::downgrade(a);
        let run = move || {
            if let Some(a) = app.upgrade() {
                (cmd.run)(&a);
            }
        };
        if !cmd.shortcut.is_empty() {
            let item = gtk::MenuItem::new();
            if let Some(access) = item.accessible() {
                access.set_name(cmd.name);
            }
            item.add(&cmd.row());
            item.connect_activate(move |_| run());
            menu.append(&item);
            item.show_all();
        } else {
            ku::append_command(menu, cmd.name, run);
        }
    }
}

const COMMANDS: &[Command] = &[
    command("New image", "Ctrl+N", new_image),
    command("Open…", "Ctrl+O", open),
    command("Save", "Ctrl+S", |a| {
        save(a, false);
    }),
    command("Save as…", "Ctrl+Shift+S", |a| {
        save(a, true);
    }),
    command("Export…", "Ctrl+Shift+E", export),
    command("Import as layer…", "", import),
    command("Close image", "Ctrl+W", close),
    command("Undo", "Ctrl+Z", |a| undo(a, -1)).when(|a| a.undo.is_sensitive()),
    command("Redo", "Ctrl+Shift+Z  /  Ctrl+Y", |a| undo(a, 1)).when(|a| a.redo.is_sensitive()),
    command("History", "F6", |a| sidebar::show(a, 2)),
    command("Cut", "Ctrl+X", |a| copy(a, false, true)),
    command("Copy", "Ctrl+C", |a| copy(a, false, false)),
    command("Copy flattened", "Ctrl+Shift+C", |a| copy(a, true, false)),
    command("Paste", "Ctrl+V", |a| paste(a, false)),
    command("Paste into new image", "Ctrl+Alt+V", |a| paste(a, true)),
    command("Select all", "Ctrl+A", select_all),
    command("Deselect", "Ctrl+D", deselect),
    command("Invert selection", "Ctrl+I", invert),
    command("Delete selection", "Delete", delete),
    command("Transform", "Ctrl+T", canvas::begin_transform),
    command("Crop to selection", "Ctrl+Shift+X", canvas::apply_crop)
        .when(|a| a.state.borrow().selection.is_some()),
    command("Resize image…", "Ctrl+R", |a| dimensions(a, false, true)),
    command("Canvas size…", "Ctrl+Shift+R", |a| {
        dimensions(a, false, false)
    }),
    command("Rotate image clockwise", "", |a| rotate_image(a, true)),
    command("Rotate image counterclockwise", "", |a| {
        rotate_image(a, false)
    }),
    command("New layer", "Ctrl+Shift+N", sidebar::new_layer),
    command("Duplicate", "Ctrl+J", sidebar::duplicate),
    command("Layers", "F7", |a| sidebar::show(a, 0)),
    command("Filters", "F8", |a| sidebar::show(a, 1)),
    command("Flatten image", "", flatten),
    command("Fit image", "Ctrl+0", canvas::fit),
    command("Actual size", "Ctrl+1", |a| canvas::zoom(a, 0.)),
    command("Toggle sidebar", "F9", toggle_side),
    command("Paint Settings", "", settings),
];
pub fn menu(a: &Rc<App>) {
    let panel = ku::column(6);
    panel.set_border_width(8);
    let entry = ku::entry();
    entry.set_placeholder_text(Some("Find a command…"));
    panel.add(&entry);
    let list = ku::column(2);
    let mut results = Vec::new();
    for &cmd in COMMANDS.iter().chain(sidebar::LAYER_CMDS) {
        let button = search_result(a, cmd);
        list.add(&button);
        results.push((
            format!("{} {}", cmd.name, cmd.shortcut).to_lowercase(),
            button,
        ));
    }
    let empty = ku::supporting("No matching commands. Try another search.");
    empty.set_margin_start(12);
    empty.set_margin_top(8);
    empty.set_no_show_all(true);
    list.add(&empty);
    list.show_all();
    let scroll = scroll(&list, false);
    scroll.set_min_content_height(370);
    // Keep the entry, result labels and shortcut column still while filtering.
    scroll.set_width_request((list.preferred_width().1 + 14).max(360));
    panel.add(&scroll);
    let adjustment = scroll.vadjustment();
    entry.connect_changed(move |w| {
        let query = w.text().trim().to_lowercase();
        let mut found = false;
        for (name, button) in &results {
            let matches = query.split_whitespace().all(|term| name.contains(term));
            button.set_visible(matches);
            found |= matches;
        }
        empty.set_visible(!found);
        adjustment.set_value(0.);
    });
    let first = move || {
        list.children()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .find(|b| b.is_visible() && b.is_sensitive())
    };
    let select = first.clone();
    entry.connect_key_press_event(move |_, e| {
        if e.keyval() == k::Down {
            if let Some(b) = select() {
                b.grab_focus()
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    entry.connect_activate(move |_| {
        if let Some(b) = first() {
            b.emit_clicked()
        }
    });
    let pop = show_panel(&a.bar.children()[0], &panel);
    entry.grab_focus();
    pop.connect_key_press_event(move |_, e| {
        if e.keyval() == k::Escape && !entry.text().is_empty() {
            entry.set_text("");
            entry.grab_focus();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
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
    CutLayer(Layer),
    Objects(Vec<Object>),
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
    } else if draft.selected.is_empty() && cut {
        ClipboardContent::CutLayer(draft.layer().clone())
    } else if draft.selected.is_empty() {
        ClipboardContent::Objects(draft.layer().objects.clone())
    } else {
        ClipboardContent::Objects(draft.selection_objects())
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
    if let Some(ClipboardContent::CutLayer(layer)) = content {
        a.options.borrow_mut().tool = Tool::Move;
        edit(a, "Paste", |s| {
            s.push_layer(layer);
            s.selected = (0..s.layer().objects.len()).collect();
            s.selection = None;
        });
        return;
    }
    if !new && !a.state.borrow().editable() {
        a.status
            .set_text("Select a visible, unlocked layer to paste.");
        return;
    }
    let mut objects = if let Some(ClipboardContent::Objects(objects)) = content {
        objects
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
        vec![obj]
    };
    if objects.is_empty() {
        return;
    }
    let (cw, ch) = {
        let s = a.state.borrow();
        (s.doc.width, s.doc.height)
    };
    let (left, top, right, bottom) = tools::object_bounds(&objects);
    let (w, h) = (right - left, bottom - top);
    let mut expand = None;
    let mut scale = 1.;
    if w > cw as f64 || h > ch as f64 {
        let (ew, eh) = (cw.max(w.ceil() as u32), ch.max(h.ceil() as u32));
        let allowed = ew <= MAX_DIM && eh <= MAX_DIM && u64::from(ew) * u64::from(eh) <= MAX_PIXELS;
        let detail = if allowed {
            format!("Expand to {ew} × {eh} without scaling existing content, or fit the paste proportionally.")
        } else {
            "Expansion exceeds the canvas size limit. Fit the paste proportionally?".into()
        };
        match question(
            a,
            "Paste larger than canvas",
            &format!(
                "The paste is {:.0} × {:.0} px. The canvas is {cw} × {ch} px. {detail}",
                w.ceil(),
                h.ceil()
            ),
            ("Fit to Canvas", Action::Primary),
            allowed.then_some(("Expand Canvas", Action::Secondary)),
        ) {
            1 => scale = (cw as f64 / w).min(ch as f64 / h),
            2 => expand = Some((ew, eh)),
            _ => return,
        }
    }
    // Keep in-place copies at their origin whenever they still fit.
    let (width, height) = expand.unwrap_or((cw, ch));
    let x = left.clamp(0., (width as f64 - w * scale).max(0.));
    let y = top.clamp(0., (height as f64 - h * scale).max(0.));
    for obj in &mut objects {
        if scale != 1. {
            obj.scale(scale, scale);
        }
        obj.x += x - left * scale;
        obj.y += y - top * scale;
    }
    a.options.borrow_mut().tool = Tool::Move;
    edit(a, "Paste", |s| {
        if let Some((w, h)) = expand {
            s.resize(w, h, false);
        }
        s.insert_objects(objects);
        s.selection = None;
    });
    if expand.is_some() {
        canvas::fit(a);
    }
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
        let focus = w.focused_widget();
        if focus
            .as_ref()
            .is_some_and(|f| f.ancestor(gtk::Popover::static_type()).is_some())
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
        if let Some(f) = focus.filter(|f| f != &app.canvas) {
            if let Some(spin) = f.downcast_ref::<gtk::SpinButton>() {
                match key {
                    k::Escape => {
                        spin.set_text(&format!("{:.*}", spin.digits() as usize, spin.value()))
                    }
                    k::Return | k::KP_Enter => spin.update(),
                    _ => return glib::Propagation::Proceed,
                }
                app.canvas.grab_focus();
                return glib::Propagation::Stop;
            }
            if f.is::<gtk::Entry>() || f.is::<gtk::TextView>() {
                return glib::Propagation::Proceed;
            }
            // Keep native activation, navigation and editing with the focused
            // control. Space and the arrow keys also have canvas bindings.
            if matches!(
                key,
                k::space
                    | k::Return
                    | k::KP_Enter
                    | k::Left
                    | k::Right
                    | k::Up
                    | k::Down
                    | k::Delete
                    | k::BackSpace
                    | k::Escape
            ) {
                return glib::Propagation::Proceed;
            }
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
