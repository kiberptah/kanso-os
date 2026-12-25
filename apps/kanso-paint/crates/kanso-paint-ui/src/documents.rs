use crate::*;
use files::{stamp, Stamp, WriteMode};
use std::{fs, path::Path};
pub struct Tab {
    stamp: Option<Stamp>,
    position: canvas::Position,
    pub history: History,
    path: Option<PathBuf>,
    backup: PathBuf,
    last_backup: Option<u64>,
}
fn recovery_dir() -> PathBuf {
    glib::user_cache_dir().join("kanso-paint/recovery")
}
impl Tab {
    pub fn new(s: State, path: Option<PathBuf>) -> Self {
        let name = if path.is_some() {
            "Opened image"
        } else {
            "New image"
        };
        let backup = recovery_dir().join(format!(
            "{}-{}.kpaint",
            std::process::id(),
            glib::monotonic_time()
        ));
        Self {
            history: History::new(s, name),
            position: canvas::Position::default(),
            stamp: path.as_deref().and_then(stamp),
            path,
            backup,
            last_backup: None,
        }
    }
    fn name(&self) -> String {
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .unwrap_or_else(|| "Untitled".as_ref())
            .to_string_lossy();
        name.into_owned()
    }
    fn title(&self) -> String {
        let name = self.name();
        if self.history.dirty() {
            format!("{name} •")
        } else {
            name
        }
    }
    fn discard_backup(&mut self) {
        if self.last_backup.take().is_some() {
            let _ = fs::remove_file(&self.backup);
        }
    }
}
pub fn titles(a: &Rc<App>) {
    clear(&a.heading);
    let tabs = a.tabs.borrow();
    let index = a.current.get();
    let tab = &tabs[index];
    a.window
        .set_title(&format!("{} — Kanso Paint", tab.title()));
    a.undo.set_sensitive(tab.history.cursor > 0);
    a.redo
        .set_sensitive(tab.history.cursor + 1 < tab.history.entries.len());
    for (i, t) in tabs.iter().enumerate() {
        let group = row(0);
        let btn = button(a, "", Action::Quiet, move |a| switch(a, i));
        let name = short(&t.title(), 20);
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        btn.add(&name);
        group.add(&btn);
        group.add(&icon(
            a,
            "window-close-symbolic",
            "Close image (Ctrl+W)",
            move |a| {
                switch(a, i);
                close(a)
            },
        ));
        for w in group.children() {
            w.style_context().add_class("ku-compact");
        }
        if index == i && tabs.len() > 1 {
            select_class(&group, true);
            // Switching between equal-width tabs need not change the adjustment.
            group.connect_size_allocate(|group, bounds| {
                if let Some(view) = group
                    .ancestor(gtk::ScrolledWindow::static_type())
                    .and_then(|w| w.downcast::<gtk::ScrolledWindow>().ok())
                {
                    view.hadjustment()
                        .clamp_page(bounds.x().into(), (bounds.x() + bounds.width()).into());
                }
            });
        }
        a.heading.add(&group)
    }
    a.heading.set_halign(if tabs.len() == 1 {
        gtk::Align::Center
    } else {
        gtk::Align::Start
    });
    a.heading.show_all()
}
pub fn switch(a: &Rc<App>, index: usize) {
    canvas::cancel(a);
    let current = a.current.get();
    if current == index {
        return;
    }
    {
        let mut tabs = a.tabs.borrow_mut();
        let tab = &mut tabs[current];
        tab.position = a.view.borrow().position();
        // Changing the paint target is navigation, not a document revision.
        let current = &mut tab.history.entries[tab.history.cursor].state;
        let s = a.state.borrow();
        current.layer = s.layer;
        current.selected.clone_from(&s.selected);
    }
    a.current.set(index);
    activate(a)
}
fn activate(a: &Rc<App>) {
    let s = a.tabs.borrow()[a.current.get()]
        .history
        .current()
        .state
        .clone();
    a.state.replace(s);
    a.collapsed.borrow_mut().clear();
    a.view
        .borrow_mut()
        .restore(a.tabs.borrow()[a.current.get()].position);
    refresh(a);
    a.canvas.grab_focus();
}
pub fn add(a: &Rc<App>, doc: Document, path: Option<PathBuf>, dirty: bool) {
    let mut tab = Tab::new(State::new(doc), path);
    if dirty {
        tab.history.mark_unsaved()
    }
    let i = a.tabs.borrow().len();
    a.tabs.borrow_mut().push(tab);
    switch(a, i);
}
pub fn choose(a: &Rc<App>, title: &str, name: Option<&str>) -> Option<PathBuf> {
    let picker = match name {
        Some(name) => ku::file_picker::save(&a.window, title, name),
        None => ku::file_picker::open(&a.window, title, "_Open"),
    };
    let path = a.tabs.borrow()[a.current.get()].path.clone();
    if let Some(dir) = path.as_deref().and_then(Path::parent) {
        picker.set_current_folder(dir);
    }
    ku::file_picker::run_one(picker)
}
pub fn destination(a: &Rc<App>, path: &Path) -> Option<WriteMode> {
    if path.symlink_metadata().is_err() {
        return Some(WriteMode::New);
    }
    let alt = match files::numbered(path) {
        Ok(p) => p,
        Err(e) => {
            error(a, &e);
            return None;
        }
    };
    match question(
        a,
        "File already exists",
        &format!(
            "Keep both by saving as “{}”. Replace moves the existing file to Trash.",
            alt.display()
        ),
        ("Save as New", Action::Primary),
        Some(("Replace", Action::Secondary)),
    ) {
        1 => Some(WriteMode::New),
        2 => Some(WriteMode::Replace),
        _ => None,
    }
}
pub fn open(a: &Rc<App>) {
    if let Some(p) = choose(a, "Open project or image", None) {
        let canonical = p.canonicalize().ok();
        let existing = a.tabs.borrow().iter().position(|tab| {
            canonical.is_some()
                && canonical == tab.path.as_ref().and_then(|p| p.canonicalize().ok())
        });
        if let Some(i) = existing {
            switch(a, i);
            return;
        }
        match files::load(&p) {
            Ok(doc) => add(a, doc, Some(p), false),
            Err(e) => error(a, &e),
        }
    }
}
fn suffix(p: &Path) -> String {
    p.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}
fn output_path(a: &Rc<App>, title: &str, ext: &str) -> Option<PathBuf> {
    let name = a.tabs.borrow()[a.current.get()]
        .path
        .clone()
        .unwrap_or_else(|| "Untitled".into())
        .with_extension(ext);
    let mut p = choose(a, title, Some(&name.file_name()?.to_string_lossy()))?;
    if p.extension().is_none() {
        p.set_extension(ext);
    }
    Some(p)
}
pub fn export(a: &Rc<App>) {
    let Some(path) = output_path(a, "Export a flattened copy · PNG, JPEG or WebP", "png") else {
        return;
    };
    if !matches!(suffix(&path).as_str(), "png" | "jpeg" | "jpg" | "webp") {
        error(a, "Choose a .png, .jpg, .jpeg or .webp filename.");
        return;
    }
    let Some(mode) = destination(a, &path) else {
        return;
    };
    let result = files::save(&a.state.borrow().doc, &path, mode);
    match result {
        Ok(p) => a.notify.set_text(&format!("Exported {}", p.display())),
        Err(e) => error(a, &e),
    }
}
pub fn save(a: &Rc<App>, as_new: bool) -> bool {
    let index = a.current.get();
    let old = a.tabs.borrow()[index].path.clone();
    let flat = files::flat(&a.state.borrow().doc);
    let can_update = old.as_ref().is_some_and(|p| {
        (suffix(p) == "kpaint" && !p.is_symlink()) || (flat && files::direct_png(p))
    });
    let (path, mode) = if !as_new && can_update {
        let old = old.unwrap();
        let current = stamp(&old);
        let mode = if current.is_some() && current == a.tabs.borrow()[index].stamp {
            WriteMode::InPlace
        } else if let Some(choice) = destination(a, &old) {
            choice
        } else {
            return false;
        };
        (old, mode)
    } else {
        let native = !flat || old.as_ref().is_some_and(|p| suffix(p) == "kpaint");
        let Some(p) = output_path(
            a,
            if native {
                "Save editable project · .kpaint"
            } else {
                "Save image · .png or .kpaint"
            },
            if native { "kpaint" } else { "png" },
        ) else {
            return false;
        };
        if suffix(&p) != "kpaint" && (suffix(&p) != "png" || !flat) {
            error(a,"Save with a .kpaint extension to preserve all edits. Use Export for a flattened image.");
            return false;
        }
        let Some(m) = destination(a, &p) else {
            return false;
        };
        (p, m)
    };
    let result = files::save(&a.state.borrow().doc, &path, mode);
    match result {
        Ok(actual) => {
            {
                let mut tabs = a.tabs.borrow_mut();
                let tab = &mut tabs[index];
                tab.stamp = stamp(&actual);
                tab.path = Some(actual);
                tab.history.mark_saved();
                tab.discard_backup();
            }
            titles(a);
            a.notify.set_text("Saved");
            true
        }
        Err(e) => {
            error(a, &e);
            false
        }
    }
}
fn confirm_close(a: &Rc<App>) -> bool {
    let tab = a.current.get();
    if !a.tabs.borrow()[tab].history.dirty() {
        return true;
    }
    let name = a.tabs.borrow()[tab].name();
    match question(
        a,
        "Save changes?",
        &format!("Save your edits to “{name}” before closing?"),
        ("Save", Action::Primary),
        Some(("Discard", Action::Destructive)),
    ) {
        1 => save(a, false),
        2 => true,
        _ => false,
    }
}
pub fn close(a: &Rc<App>) {
    if a.tabs.borrow().len() == 1 {
        a.window.close();
        return;
    }
    if !confirm_close(a) {
        return;
    }
    let i = a.current.get();
    a.tabs.borrow_mut().remove(i).discard_backup();
    a.current.set(i.min(a.tabs.borrow().len() - 1));
    activate(a)
}
pub fn close_all(a: &Rc<App>) -> bool {
    let count = a.tabs.borrow().len();
    for i in 0..count {
        if a.tabs.borrow()[i].history.dirty() {
            switch(a, i);
            if !confirm_close(a) {
                return false;
            }
        }
    }
    for t in &mut *a.tabs.borrow_mut() {
        t.discard_backup()
    }
    true
}
pub fn blank(w: u32, h: u32, transparent: bool) -> Document {
    if transparent {
        Document::new(w, h)
    } else {
        Document::from_image(image::RgbaImage::from_pixel(w, h, image::Rgba([255; 4])))
    }
}
pub fn new_image(a: &Rc<App>) {
    dimensions(a, true, false)
}
pub fn dimensions(a: &Rc<App>, new: bool, scale: bool) {
    let body = ku::column(8);
    let (w, h) = if new {
        gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD)
            .wait_for_image()
            .map(|image| (image.width() as u32, image.height() as u32))
            .filter(|&(w, h)| {
                w <= MAX_DIM && h <= MAX_DIM && u64::from(w) * u64::from(h) <= MAX_PIXELS
            })
            .unwrap_or((1024, 768))
    } else {
        let s = a.state.borrow();
        (s.doc.width, s.doc.height)
    };
    let width = number("Width", w as f64, 1., MAX_DIM as f64);
    let height = number("Height", h as f64, 1., MAX_DIM as f64);
    body.add(&ku::setting("Width (px)", &width));
    body.add(&ku::setting("Height (px)", &height));
    let transparent = ku::checkbox("Transparent background");
    let link = ku::checkbox("Keep proportions");
    if new {
        width.set_activates_default(true);
        height.set_activates_default(true);
        body.add(&transparent)
    } else if scale {
        body.add(&link);
        link.set_active(true);
        let linked = Rc::new(Cell::new(false));
        for (from, to, ratio) in [
            (&width, &height, h as f64 / w as f64),
            (&height, &width, w as f64 / h as f64),
        ] {
            let peer = to.downgrade();
            let toggle = link.clone();
            let updating = linked.clone();
            from.connect_value_changed(move |f| {
                if toggle.is_active() && !updating.replace(true) {
                    if let Some(w) = peer.upgrade() {
                        w.set_value((f.value() * ratio).round())
                    }
                    updating.set(false);
                }
            });
        }
    }
    let title = if new {
        "New image"
    } else if scale {
        "Resize image"
    } else {
        "Canvas size"
    };
    if modal(a, title, &body, ("Apply", Action::Primary), None) != 1 {
        return;
    }
    let (w, h) = (width.value_as_int() as u32, height.value_as_int() as u32);
    if w as u64 * h as u64 > MAX_PIXELS {
        error(a, "Choose dimensions up to 40 megapixels.");
        return;
    }
    if new {
        add(a, blank(w, h, transparent.is_active()), None, false)
    } else {
        edit(a, title, |s| s.resize(w, h, scale));
        canvas::fit(a)
    }
}
pub fn recovery(a: &Rc<App>) {
    let dir = recovery_dir();
    if let Ok(items) = fs::read_dir(&dir) {
        for e in items.flatten() {
            let path = e.path();
            let Some(pid) = path
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.split('-').next())
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            if suffix(&path) != "kpaint" || PathBuf::from(format!("/proc/{pid}")).exists() {
                continue;
            }
            match question(
                a,
                "Recover unsaved image?",
                "An earlier session left a recovery copy. Cancel keeps it for the next launch.",
                ("Recover", Action::Primary),
                Some(("Discard", Action::Destructive)),
            ) {
                1 => match files::load(&path) {
                    Ok(d) => {
                        add(a, d, None, true);
                        let mut tabs = a.tabs.borrow_mut();
                        let t = &mut tabs[a.current.get()];
                        if fs::rename(&path, &t.backup).is_ok() {
                            t.last_backup = Some(0)
                        }
                    }
                    Err(e) => error(a, &e),
                },
                2 => {
                    let _ = fs::remove_file(path);
                }
                _ => {}
            }
        }
    }
    let weak = Rc::downgrade(a);
    glib::timeout_add_seconds_local(60, move || {
        let Some(a) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if !a.prefs.borrow().no_recovery {
            for t in &mut *a.tabs.borrow_mut() {
                if !t.history.dirty() {
                    t.discard_backup();
                    continue;
                }
                let step = t.history.current();
                if t.last_backup != Some(step.revision) {
                    let result = fs::create_dir_all(&dir)
                        .map_err(|e| e.to_string())
                        .and_then(|_| files::save(&step.state.doc, &t.backup, WriteMode::InPlace));
                    match result {
                        Ok(_) => t.last_backup = Some(step.revision),
                        Err(e) => a.notify.set_text(&e),
                    }
                }
            }
        }
        glib::ControlFlow::Continue
    });
}
