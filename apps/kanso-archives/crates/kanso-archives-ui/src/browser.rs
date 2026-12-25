use crate::{
    engine::{self, Item},
    forms,
    window::*,
};
use gtk::{gdk, glib, prelude::*};
use kanso_ui::{self as ui, file_picker, Action};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
};

fn choose(app: &App) {
    let picker = file_picker::open(&app.win, "Open Archive", "Open");
    let a = app.clone();
    file_picker::present(&picker, move |paths| {
        open(&a, Some(paths[0].clone()), String::new())
    });
}
fn inputs(app: &App, folder: bool, accept: impl Fn(Vec<PathBuf>) + 'static) {
    let picker = file_picker::open(&app.win, "Choose Items", "Select");
    if folder {
        picker.set_action(gtk::FileChooserAction::SelectFolder)
    }
    picker.set_select_multiple(true);
    file_picker::present(&picker, accept);
}
pub fn open(app: &App, path: Option<PathBuf>, pw: String) {
    app.reset("Kanso Archives", false);
    let title = path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Kanso Archives".into());
    let heading = ui::label(&title, "kanso-heading");
    heading.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    heading.set_width_chars(28);
    app.page.add(&heading);
    let row = ui::row();
    let a = app.clone();
    row.add(&action("Open…", Action::Secondary, move || choose(&a)));
    if let Some(path) = path {
        let path = engine::first_volume(&path);
        let pass = forms::password(&pw);
        pass.set_hexpand(true);
        pass.set_activates_default(true);
        row.add(&pass);
        let a = app.clone();
        let target = path.clone();
        let retry = action("Unlock", Action::Primary, move || {
            open(&a, Some(target.clone()), pass.text().into())
        });
        row.add(&retry);
        app.page.add(&row);
        retry.set_can_default(true);
        app.win.set_default(Some(&retry));
        app.info
            .set_text("Enter a password if the archive is encrypted.");
        app.show();
        app.run(
            "Reading archive…",
            move |j| {
                let (items, packed) = engine::inspect(&path, &pw, j)?;
                Ok((path, pw, items, packed))
            },
            |a, (path, pw, items, packed)| browse(a, path, pw, items, packed),
        );
    } else {
        app.page.add(&ui::supporting(
            "Drop an archive here to browse it, or create a new one.",
        ));
        for (label, folder) in [("From Files…", false), ("From Folders…", true)] {
            let a = app.clone();
            row.add(&action(label, Action::Primary, move || {
                let b = a.clone();
                inputs(&a, folder, move |paths| {
                    forms::create(
                        &b,
                        paths[0].parent().unwrap_or(Path::new("/")).into(),
                        paths,
                    )
                });
            }));
        }
        let a = app.clone();
        drop_files(&row, move |files| {
            open(&a, Some(files[0].clone()), String::new())
        });
        app.page.add(&row);
        app.show();
    }
}

struct Table {
    items: Vec<Item>,
    model: gtk::ListStore,
    view: gtk::TreeView,
    crumbs: gtk::Box,
    dir: RefCell<PathBuf>,
    search: gtk::Entry,
}
impl Table {
    fn selected(&self) -> Vec<PathBuf> {
        let (rows, model) = self.view.selection().selected_rows();
        rows.iter()
            .filter_map(|p| model.iter(p))
            .map(|i| PathBuf::from(model.value(&i, 5).get::<String>().unwrap()))
            .collect()
    }
    fn navigate(self: &Rc<Self>, path: PathBuf) {
        self.dir.replace(path);
        self.search.set_text("");
        self.refresh()
    }
    fn refresh(self: &Rc<Self>) {
        self.model.clear();
        for child in self.crumbs.children() {
            self.crumbs.remove(&child)
        }
        let dir = self.dir.borrow();
        let mut base = PathBuf::new();
        let crumb = |label: &str, target: PathBuf| {
            let t = Rc::downgrade(self);
            let button = action(label, Action::Quiet, move || {
                if let Some(t) = t.upgrade() {
                    t.navigate(target.clone())
                }
            });
            button.set_tooltip_text(Some(label));
            self.crumbs.add(&button);
        };
        crumb("Archive", base.clone());
        for component in dir.components() {
            base.push(component);
            if base.components().count() + 2 > dir.components().count() {
                let name = component.as_os_str().to_string_lossy();
                let mut text = name.chars().take(16).collect::<String>();
                if text != name {
                    text.push('…')
                }
                crumb(&text, base.clone());
            }
        }
        self.crumbs.show_all();
        let query = self.search.text().to_lowercase();
        let mut rows = BTreeMap::new();
        for item in &self.items {
            let Ok(relative) = item.path.strip_prefix(&*dir) else {
                continue;
            };
            let Some(first) = relative.iter().next() else {
                continue;
            };
            let (path, folder) = if query.is_empty() {
                (
                    PathBuf::from(first),
                    item.dir || relative.components().count() > 1,
                )
            } else {
                if !relative.to_string_lossy().to_lowercase().contains(&query) {
                    continue;
                }
                (relative.to_owned(), item.dir)
            };
            rows.entry((!folder, path)).or_insert(item);
        }
        for ((file, path), item) in rows {
            let name = path.to_str().unwrap();
            let full = dir.join(&path);
            let guessed;
            let icon = if !file {
                "folder"
            } else if item.blocked {
                "dialog-warning-symbolic"
            } else if item.encrypted {
                "changes-prevent-symbolic"
            } else {
                let (kind, _) = gtk::gio::content_type_guess(Some(&path), &[]);
                guessed = gtk::gio::content_type_get_generic_icon_name(&kind);
                guessed.as_deref().unwrap_or("text-x-generic")
            };
            let display = |n: Option<u64>| {
                if file {
                    n.map(size).unwrap_or_else(|| "—".into())
                } else {
                    String::new()
                }
            };
            let date = if full == item.path && item.modified > 0 {
                glib::DateTime::from_unix_local(item.modified)
                    .and_then(|dt| dt.format("%x %H:%M"))
                    .map(|s| s.to_string())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            self.model.insert_with_values(
                None,
                &[
                    (0, &icon),
                    (1, &name),
                    (2, &display(item.size)),
                    (3, &display(item.packed)),
                    (4, &date),
                    (5, &full.to_str().unwrap()),
                    (6, &file),
                ],
            );
        }
    }
}
fn table(items: Vec<Item>, search: gtk::Entry) -> Rc<Table> {
    let model = gtk::ListStore::new(&[
        glib::Type::STRING,
        glib::Type::STRING,
        glib::Type::STRING,
        glib::Type::STRING,
        glib::Type::STRING,
        glib::Type::STRING,
        glib::Type::BOOL,
    ]);
    let view = gtk::TreeView::with_model(&model);
    view.set_enable_search(false);
    view.selection().set_mode(gtk::SelectionMode::Multiple);
    for (i, title) in ["Name", "Size", "Packed", "Modified"].iter().enumerate() {
        let column = gtk::TreeViewColumn::new();
        column.set_title(title);
        column.set_expand(i == 0);
        column.set_min_width([160, 90, 90, 145][i]);
        column.set_resizable(true);
        column.set_spacing(8);
        if i == 0 {
            let icon = gtk::CellRendererPixbuf::new();
            gtk::prelude::TreeViewColumnExt::pack_start(&column, &icon, false);
            gtk::prelude::TreeViewColumnExt::add_attribute(&column, &icon, "icon-name", 0);
        }
        let text = gtk::CellRendererText::new();
        text.set_padding(6, 7);
        if i == 0 {
            text.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        }
        gtk::prelude::TreeViewColumnExt::pack_start(&column, &text, true);
        gtk::prelude::TreeViewColumnExt::add_attribute(&column, &text, "text", i as i32 + 1);
        view.append_column(&column);
    }
    let table = Rc::new(Table {
        items,
        model,
        view,
        crumbs: ui::row(),
        dir: RefCell::default(),
        search,
    });
    let weak = Rc::downgrade(&table);
    table.search.connect_changed(move |_| {
        if let Some(t) = weak.upgrade() {
            t.refresh()
        }
    });
    table.refresh();
    table
}
fn revision(app: &App, path: PathBuf, pw: String, add: Vec<PathBuf>, omit: Vec<PathBuf>) {
    app.run(
        "Creating revised copy…",
        move |j| {
            let result = engine::revise(&path, &add, &omit, &pw, j)?;
            Ok((result, pw))
        },
        |a, (result, pw)| open(a, Some(result), pw),
    );
}
fn save_changes(
    app: &App,
    opener: &gtk::Button,
    path: PathBuf,
    password: String,
    add: Vec<PathBuf>,
    omit: Vec<PathBuf>,
) {
    let Ok(proposed) = engine::suggested_path(&path) else {
        app.message("No available numbered filename.");
        return;
    };
    let Ok(original) = engine::Replacement::capture(&path) else {
        app.message("Archive unavailable. Reopen it and try again.");
        return;
    };
    let card = ui::dialog::card(true);
    let heading = if add.is_empty() {
        format!("Remove {} selected items?", omit.len())
    } else {
        format!("Add {} items?", add.len())
    };
    card.add(&ui::label(&heading, "kanso-heading"));
    let name = short(&format!(
        "Save as New creates {}",
        proposed.file_name().unwrap().to_string_lossy()
    ));
    name.set_width_chars(44);
    name.set_tooltip_text(Some(&proposed.display().to_string()));
    card.add(&name);
    card.add(&ui::supporting(
        "Replace moves the original to Trash after verification.",
    ));
    let limit = forms::limit_entry();
    card.add(&ui::setting("Decode limit (GiB)", &limit));
    let line = ui::row();
    let cancel = ui::button("Cancel", Action::Secondary);
    let replace = ui::button("Replace", Action::Destructive);
    let keep = ui::button("Save as New", Action::Primary);
    line.add(&cancel);
    line.add(&replace);
    line.pack_end(&keep, false, false, 0);
    card.add(&line);
    let a = app.clone();
    let save = move |consent: Option<engine::Replacement>| {
        let Some(max) = forms::quantity(&limit, 1 << 30) else {
            a.message("Enter a positive whole number of GiB.");
            return;
        };
        let (p, pw, add, omit) = (path.clone(), password.clone(), add.clone(), omit.clone());
        a.run(
            "Saving changes…",
            move |job| {
                job.limit = max;
                let saved = engine::edit(&p, &add, &omit, &pw, consent, job)?;
                Ok((saved, pw))
            },
            |a, (p, pw)| open(a, Some(p), pw),
        );
    };
    let copy = save.clone();
    keep.connect_clicked(move |_| copy(None));
    replace.connect_clicked(move |button| {
        button
            .toplevel()
            .unwrap()
            .downcast::<gtk::Window>()
            .unwrap()
            .close();
        save(Some(original.clone()));
    });
    ui::dialog::present(
        opener,
        "Save Changes",
        &card,
        &cancel,
        &keep,
        false,
        keep.upcast_ref(),
    );
}
fn browse(app: &App, path: PathBuf, pw: String, items: Vec<Item>, packed: u64) {
    app.reset("Kanso Archives", true);
    app.win.set_title(&format!(
        "{} — Kanso Archives",
        path.file_name().unwrap().to_string_lossy()
    ));
    let total = items
        .iter()
        .filter_map(|i| i.size)
        .fold(0u64, u64::saturating_add);
    let folders = items.iter().filter(|i| i.dir).count();
    let encrypted = items.iter().filter(|i| i.encrypted).count();
    let files = items.len() - folders;
    let summary = format!(
        "{} entries   •   {} unpacked   •   {} on disk",
        items.len(),
        size(total),
        size(packed)
    );
    app.info.set_text(&summary);
    let toolbar = ui::row();
    let a = app.clone();
    let opener = action("Open…", Action::Secondary, move || choose(&a));
    toolbar.add(&opener);
    let search = ui::entry();
    search.set_placeholder_text(Some("Search archive"));
    search.set_hexpand(true);
    toolbar.add(&search);
    let t = table(items, search);
    let pass = forms::password(&pw);
    let menu = ui::context_menu();
    let (a, p, key) = (app.clone(), path.clone(), pass.clone());
    let test_opener = opener.clone();
    ui::append_command(&menu, "Test integrity", move || {
        let (p, pw) = (p.clone(), key.text().to_string());
        let run = {
            let a = a.clone();
            move |limit| {
                let (p, pw) = (p.clone(), pw.clone());
                a.run(
                    "Testing archive…",
                    move |j| {
                        j.limit = limit;
                        engine::test(&p, &pw, j)
                    },
                    |a, _| a.message("Integrity test passed."),
                );
            }
        };
        if total <= engine::DEFAULT_LIMIT {
            run(engine::DEFAULT_LIMIT);
            return;
        }
        let card = ui::dialog::card(true);
        card.add(&ui::label("Test large archive?", "kanso-heading"));
        let max = total.div_ceil(1 << 30);
        card.add(&ui::body(&format!(
            "Allow up to {max} GiB of decoded data for this test."
        )));
        let buttons = ui::row();
        let cancel = ui::button("Cancel", Action::Secondary);
        let confirm = action("Test", Action::Primary, move || {
            run(max.saturating_mul(1 << 30))
        });
        buttons.add(&cancel);
        buttons.pack_end(&confirm, false, false, 0);
        card.add(&buttons);
        ui::dialog::present(
            &test_opener,
            "Test integrity",
            &card,
            &cancel,
            &confirm,
            false,
            cancel.upcast_ref(),
        );
    });
    let (a, p, key) = (app.clone(), path.clone(), pass.clone());
    ui::append_command(&menu, "Properties", move || {
        a.reset("Archive Properties", false);
        a.page
            .add(&ui::label("Archive properties", "kanso-heading"));
        let location = short(&p.display().to_string());
        location.set_tooltip_text(Some(&p.display().to_string()));
        a.page.add(&location);
        for (label, value) in [
            ("Files", files.to_string()),
            ("Folders", folders.to_string()),
            ("Encrypted entries", encrypted.to_string()),
            ("Size on disk", size(packed)),
            ("Unpacked size", size(total)),
        ] {
            a.page.add(&ui::setting(label, &ui::body(&value)));
        }
        let (b, archive, password) = (a.clone(), p.clone(), key.text().to_string());
        a.page
            .add(&action("Back to Archive", Action::Primary, move || {
                open(&b, Some(archive.clone()), password.clone())
            }));
        a.show();
    });
    if engine::editable(&path) {
        for (label, dir) in [("Add files…", false), ("Add folders…", true)] {
            let (a, p, key) = (app.clone(), path.clone(), pass.clone());
            let menu_opener = opener.clone();
            ui::append_command(&menu, label, move || {
                let nav = menu_opener.clone();
                let (b, p, pw) = (a.clone(), p.clone(), key.text().to_string());
                inputs(&a, dir, move |files| {
                    save_changes(&b, &nav, p.clone(), pw.clone(), files, vec![])
                });
            });
        }
        let (a, p, key, table) = (app.clone(), path.clone(), pass.clone(), t.clone());
        ui::append_command(&menu, "Remove selected items…", move || {
            let omit = table.selected();
            if omit.is_empty() {
                a.message("Select items to remove.");
                return;
            }
            save_changes(&a, &opener, p.clone(), key.text().into(), vec![], omit)
        });
    }
    toolbar.add(&ui::icon_menu_button(
        "open-menu-symbolic",
        "Archive actions",
        &menu,
    ));
    let (a, p, key, table) = (app.clone(), path.clone(), pass.clone(), t.clone());
    let extract = action("Extract All…", Action::Primary, move || {
        forms::extract_from_browser(&a, p.clone(), table.selected(), key.text().into())
    });
    let change = extract.downgrade();
    t.view.selection().connect_changed(move |selection| {
        if let Some(b) = change.upgrade() {
            b.set_label(if selection.count_selected_rows() == 0 {
                "Extract All…"
            } else {
                "Extract Selected…"
            })
        }
    });
    extract.set_width_request(176);
    toolbar.add(&extract);
    app.page.add(&toolbar);
    let nav = ui::row();
    nav.pack_start(&t.crumbs, true, true, 0);
    if encrypted > 0 {
        nav.add(&pass);
    }
    app.page.add(&nav);
    let scroller = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroller.set_min_content_height(190);
    ui::style_scroll(&scroller);
    scroller.add(&t.view);
    app.page.pack_start(&scroller, true, true, 0);
    let weak = Rc::downgrade(&t);
    let trigger = extract.downgrade();
    t.view.connect_row_activated(move |_, path, _| {
        let Some(t) = weak.upgrade() else { return };
        let i = t.model.iter(path).unwrap();
        if t.model.value(&i, 6).get::<bool>().unwrap() {
            if let Some(b) = trigger.upgrade() {
                b.emit_clicked()
            }
        } else {
            t.navigate(t.model.value(&i, 5).get::<String>().unwrap().into())
        }
    });
    let weak = Rc::downgrade(&t);
    t.view.connect_key_press_event(move |_, e| {
        if e.keyval() == gdk::keys::constants::f
            && e.state().contains(gdk::ModifierType::CONTROL_MASK)
        {
            if let Some(t) = weak.upgrade() {
                t.search.grab_focus();
            }
            return glib::Propagation::Stop;
        }
        if e.keyval() == gdk::keys::constants::BackSpace {
            if let Some(t) = weak.upgrade() {
                let mut path = t.dir.borrow().clone();
                path.pop();
                t.navigate(path)
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    let a = app.clone();
    drag_out(app, &t, path.clone(), pass.clone());
    if engine::editable(&path) {
        drop_files(&t.view, move |files| {
            revision(&a, path.clone(), pass.text().into(), files, vec![])
        });
        app.message("Drop files to add them to a new copy. Backspace goes up a folder.");
    } else {
        app.message("Read-only archive. Select files to extract them.");
    }
    app.show();
}

fn drag_out(app: &App, table: &Rc<Table>, path: PathBuf, password: gtk::Entry) {
    table.view.drag_source_set(
        gdk::ModifierType::BUTTON1_MASK,
        &[gtk::TargetEntry::new(
            "text/uri-list",
            gtk::TargetFlags::OTHER_APP,
            1,
        )],
        gdk::DragAction::COPY,
    );
    let weak = Rc::downgrade(table);
    let owner = Rc::downgrade(app);
    table.view.connect_drag_data_get(move |_, _, data, _, _| {
        let (Some(table), Some(app)) = (weak.upgrade(), owner.upgrade()) else {
            return;
        };
        let selected = table.selected();
        if app.busy.get() || selected.is_empty() {
            return;
        }
        let path = path.clone();
        let pw = password.text().to_string();
        let before = app.exports.borrow().len();
        app.run(
            "Preparing files…",
            move |job| engine::export(&path, selected, pw, job),
            |a, result| a.exports.borrow_mut().push(result),
        );
        // GTK3 requires the selection data before this callback returns.
        // Continue to dispatch progress, cancellation and window events.
        while app.busy.get() {
            glib::MainContext::default().iteration(true);
        }
        if let Some(export) = app.exports.borrow().get(before) {
            let uris = export
                .paths
                .iter()
                .map(|p| gtk::gio::File::for_path(p).uri())
                .collect::<Vec<_>>();
            data.set_uris(&uris.iter().map(|s| s.as_str()).collect::<Vec<_>>());
        };
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{Duration, Instant},
    };
    fn wait(app: &App) {
        let start = Instant::now();
        loop {
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
            if !app.busy.get() {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn widgets<T: IsA<gtk::Widget> + glib::types::StaticType>(parent: &gtk::Container) -> Vec<T> {
        let mut found = vec![];
        for child in parent.children() {
            if let Ok(w) = child.clone().downcast::<T>() {
                found.push(w);
            }
            if let Ok(c) = child.downcast::<gtk::Container>() {
                found.extend(widgets(&c));
            }
        }
        found
    }
    fn press(app: &App, label: &str) {
        let button = widgets::<gtk::Button>(app.page.upcast_ref())
            .into_iter()
            .find(|b| b.label().as_deref() == Some(label))
            .unwrap_or_else(|| panic!("Missing {label}, {}", app.status.text()));
        button.emit_clicked();
        wait(app);
    }
    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn create_browse_search_and_extract() {
        ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let app = Window::new();
        let _style = ui::foundation::initialize(&app.win, "");
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let source = home.join("Photos");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("東京.txt"), "contents").unwrap();
        forms::create(&app, home.clone(), vec![source.clone()]);
        wait(&app);
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(10));
            wait(&app);
        }
        let width = app.win.size().0;
        let combo = widgets::<gtk::ComboBoxText>(app.page.upcast_ref()).remove(0);
        combo.set_active(Some(3));
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(10));
            wait(&app);
        }
        wait(&app);
        assert_eq!(app.win.size().0, width);
        combo.set_active(Some(0));
        press(&app, "Create");
        let path = home.join("Photos.zip");
        assert!(path.is_file(), "{}", app.status.text());
        open(&app, Some(path.clone()), String::new());
        wait(&app);
        let original = fs::read(&path).unwrap();
        let extra = home.join("Extra");
        fs::write(&extra, "extra contents").unwrap();
        for choice in ["Cancel", "Save as New", "Replace"] {
            let opener = widgets::<gtk::Button>(app.page.upcast_ref())
                .into_iter()
                .find(|b| b.label().as_deref() == Some("Open…"))
                .unwrap();
            save_changes(
                &app,
                &opener,
                path.clone(),
                String::new(),
                vec![extra.clone()],
                vec![],
            );
            let modal = gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Window>().ok())
                .find(|w| w.title().as_deref() == Some("Save Changes"))
                .unwrap();
            let buttons = widgets::<gtk::Button>(modal.upcast_ref());
            assert!(buttons
                .iter()
                .any(|b| b.has_default() && b.label().as_deref() == Some("Save as New")));
            buttons
                .iter()
                .find(|b| b.label().as_deref() == Some(choice))
                .unwrap()
                .emit_clicked();
            wait(&app);
            assert_eq!(
                fs::read(&path).unwrap() == original,
                choice != "Replace",
                "{}",
                app.status.text()
            );
            assert_eq!(home.join("Photos 2.zip").exists(), choice != "Cancel");
            open(&app, Some(path.clone()), String::new());
            wait(&app);
        }
        let tree = widgets::<gtk::TreeView>(app.page.upcast_ref())
            .pop()
            .expect("Archive browser");
        tree.row_activated(
            &gtk::TreePath::from_indicesv(&[0]),
            &tree.column(0).unwrap(),
        );
        let search = widgets::<gtk::Entry>(app.page.upcast_ref())
            .into_iter()
            .find(|e| e.placeholder_text().as_deref() == Some("Search archive"))
            .unwrap();
        search.set_text("absent");
        assert_eq!(tree.model().unwrap().iter_n_children(None), 0);
        search.set_text("東京");
        assert_eq!(tree.model().unwrap().iter_n_children(None), 1);
        tree.selection().select_all();
        press(&app, "Extract Selected…");
        press(&app, "Extract");
        assert_eq!(
            fs::read(home.join("Photos 2/東京.txt")).unwrap(),
            b"contents"
        );
        assert_eq!(fs::read(source.join("東京.txt")).unwrap(), b"contents");
        app.win.close();
    }
}
