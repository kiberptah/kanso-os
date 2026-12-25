use crate::{
    engine::{self, Change, Item},
    forms,
    window::*,
};
use gtk::{gdk, glib, prelude::*};
use kanso_ui::{self as ui, file_picker, Action};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

fn choose(app: &App) {
    let picker = file_picker::open(&app.win, "Open Archive", "Open");
    let a = app.clone();
    file_picker::present(&picker, move |paths| {
        open(&a, Some(paths[0].clone()), String::new())
    });
}
fn inputs(parent: &gtk::Window, folder: bool, accept: impl Fn(Vec<PathBuf>) + 'static) {
    let picker = file_picker::open(parent, "Choose Items", "Select");
    if folder {
        picker.set_action(gtk::FileChooserAction::SelectFolder)
    }
    picker.set_select_multiple(true);
    file_picker::present(&picker, accept);
}
pub fn open(app: &App, path: Option<PathBuf>, pw: String) {
    open_at(app, path, pw, PathBuf::new())
}
pub(super) fn open_at(app: &App, path: Option<PathBuf>, pw: String, folder: PathBuf) {
    inspect(app, path, pw, folder, false);
}
fn open_saved(app: &App, path: PathBuf, pw: String, folder: PathBuf) {
    inspect(app, Some(path), pw, folder, true);
}
pub(super) fn show_if_slow(app: &App, widget: &impl IsA<gtk::Widget>) {
    let weak = Rc::downgrade(app);
    let pending = widget.as_ref().downgrade();
    glib::timeout_add_local_once(Duration::from_millis(300), move || {
        if let (Some(a), Some(widget)) = (weak.upgrade(), pending.upgrade()) {
            if widget.parent().is_some() && a.busy.get() {
                a.show();
            }
        }
    });
}

fn inspect(app: &App, path: Option<PathBuf>, pw: String, folder: PathBuf, saved: bool) {
    let title = path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Kanso Archives".into());
    app.reset(&title, path.is_some());
    let heading = ui::label(&title, "kanso-heading");
    heading.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    heading.set_width_chars(28);
    app.page.add(&heading);
    let row = ui::row();
    let a = app.clone();
    row.add(&action("Open…", Action::Secondary, move || choose(&a)));
    if let Some(path) = path {
        let path = engine::first_volume(&path);
        app.page.add(&row);
        show_if_slow(app, &row);
        app.run(
            "Reading archive…",
            move |job| {
                let listing = if pw.is_empty() {
                    engine::probe(&path, job)?
                } else {
                    Some(engine::inspect(&path, &pw, job)?)
                };
                Ok((path, pw, listing))
            },
            move |a, (path, pw, listing)| {
                let target = path.clone();
                let ready = move |a: &App, pw, items, packed| {
                    browse(a, target, pw, items, packed, folder);
                    if saved {
                        a.message("✓  Changes saved.");
                    }
                };
                if let Some((items, packed)) = listing {
                    ready(a, pw, items, packed);
                } else {
                    forms::prompt_password(a, path, ready);
                }
            },
        );
    } else {
        app.page.add(&ui::supporting(
            "Drop an archive here to browse it, or create a new one.",
        ));
        for (label, folder) in [("From Files…", false), ("From Folders…", true)] {
            let a = app.clone();
            row.add(&action(label, Action::Primary, move || {
                let b = a.clone();
                inputs(&a.win, folder, move |paths| {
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

const PAGE: usize = 512;
struct Table {
    items: Arc<Vec<Item>>,
    generation: Cell<u64>,
    history: RefCell<(Vec<PathBuf>, Vec<PathBuf>)>,
    sort: Cell<(usize, bool)>,
    rows: RefCell<Vec<engine::listing::Row>>,
    pager: gtk::Box,
    offset: Cell<usize>,
    model: gtk::ListStore,
    view: gtk::TreeView,
    reveal: Rc<Cell<bool>>,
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
        if *self.dir.borrow() != path {
            let mut history = self.history.borrow_mut();
            history.0.push(self.dir.borrow().clone());
            history.1.clear();
        }
        self.go(path)
    }
    fn history(self: &Rc<Self>, back: bool) {
        let mut history = self.history.borrow_mut();
        let (prev, next) = &mut *history;
        let (from, to) = if back { (prev, next) } else { (next, prev) };
        if let Some(path) = from.pop() {
            to.push(self.dir.borrow().clone());
            drop(history);
            self.go(path);
        }
    }
    fn go(self: &Rc<Self>, path: PathBuf) {
        self.dir.replace(path);
        self.update_path();
        if self.search.text().is_empty() {
            self.refresh()
        } else {
            self.search.set_text("");
        }
    }
    fn update_path(self: &Rc<Self>) {
        let dir = self.dir.borrow();
        for child in self.crumbs.children() {
            self.crumbs.remove(&child)
        }
        for target in dir.ancestors().collect::<Vec<_>>().into_iter().rev() {
            let name = target
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Archive");
            let button = ui::button(name, Action::Quiet);
            // Let Thunar's location-button rules own the surface and spacing.
            let style = button.style_context();
            style.remove_class("ku-button");
            style.remove_class("ku-quiet");
            style.add_class("location-button");
            let label = button.child().unwrap().downcast::<gtk::Label>().unwrap();
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            label.set_width_chars(name.chars().count().min(26) as i32);
            label.set_max_width_chars(26);
            label.set_margin_start(6);
            label.set_margin_end(6);
            button.set_tooltip_text(Some(name));
            if target == dir.as_path() {
                button.set_state_flags(gtk::StateFlags::CHECKED, false);
            }
            let weak = Rc::downgrade(self);
            let target = target.to_owned();
            button.connect_clicked(move |_| {
                if let Some(t) = weak.upgrade() {
                    t.navigate(target.clone())
                }
            });
            self.crumbs.add(&button);
        }
        self.reveal.set(true);
        self.crumbs.show_all();
    }
    fn refresh(self: &Rc<Self>) {
        self.model.clear();
        let dir = self.dir.borrow();
        let query = self.search.text().to_lowercase();
        let dir = dir.clone();
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let items = self.items.clone();
        let sort = self.sort.get();
        self.rows.borrow_mut().clear();
        self.pager.hide();
        if items.len() <= PAGE {
            self.rows
                .replace(engine::listing::rows(&items, &dir, &query, sort));
            self.render(0);
            return;
        }
        let weak = Rc::downgrade(self);
        let delay = if query.is_empty() { 0 } else { 120 };
        glib::timeout_add_local_once(Duration::from_millis(delay), move || {
            if weak
                .upgrade()
                .is_none_or(|t| t.generation.get() != generation)
            {
                return;
            }
            let mut task = Some(std::thread::spawn(move || {
                engine::listing::rows(&items, &dir, &query, sort)
            }));
            glib::timeout_add_local(Duration::from_millis(16), move || {
                let Some(t) = weak.upgrade().filter(|t| t.generation.get() == generation) else {
                    return glib::ControlFlow::Break;
                };
                if !task.as_ref().unwrap().is_finished() {
                    return glib::ControlFlow::Continue;
                }
                if let Ok(rows) = task.take().unwrap().join() {
                    t.rows.replace(rows);
                    t.render(0);
                }
                glib::ControlFlow::Break
            });
        });
    }
    fn render(self: &Rc<Self>, offset: usize) {
        self.offset.set(offset);
        self.model.clear();
        let dir = self.dir.borrow();
        let rows = self.rows.borrow();
        for child in self.pager.children() {
            self.pager.remove(&child)
        }
        if rows.len() > PAGE {
            let n = rows.len();
            for (label, target) in [
                ("Previous", offset.saturating_sub(PAGE)),
                ("Next", offset + PAGE),
            ] {
                let weak = Rc::downgrade(self);
                let b = action(label, Action::Quiet, move || {
                    if let Some(t) = weak.upgrade() {
                        t.render(target)
                    }
                });
                b.set_sensitive(target != offset && target < n);
                self.pager.add(&b)
            }
            self.pager.add(&ui::supporting(&format!(
                "{}–{} of {n}",
                offset + 1,
                (offset + PAGE).min(n)
            )));
            for child in self.pager.children() {
                child.show_all();
            }
            self.pager.show();
        }
        for row in rows.iter().skip(offset).take(PAGE) {
            let (file, path, item) = (row.file, &row.path, &self.items[row.index]);
            let name = path.to_str().unwrap();
            let full = dir.join(path);
            let guessed;
            let icon = if !file {
                "folder"
            } else if item.blocked {
                "dialog-warning-symbolic"
            } else if item.encrypted {
                "changes-prevent-symbolic"
            } else {
                let (kind, _) = gtk::gio::content_type_guess(Some(path), &[]);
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
    let widths = geometry();
    for (i, title) in ["Name", "Size", "Packed", "Modified"].iter().enumerate() {
        let column = gtk::TreeViewColumn::new();
        column.set_title(title);
        column.set_expand(i == 0);
        column.set_min_width([160, 90, 90, 145][i]);
        column.set_resizable(true);
        column.set_sizing(gtk::TreeViewColumnSizing::Fixed);
        column.set_fixed_width(widths[2 + i]);
        column.set_clickable(true);
        column.set_spacing(8);
        if i == 0 {
            let icon = gtk::CellRendererPixbuf::new();
            icon.set_padding(6, 0);
            column.set_spacing(2);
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
        items: Arc::new(items),
        generation: Cell::new(0),
        sort: Cell::new((0, false)),
        rows: RefCell::default(),
        history: RefCell::default(),
        pager: ui::row(),
        offset: Cell::new(0),
        model,
        view,
        reveal: Default::default(),
        crumbs: ui::styled(ui::row(), "path-bar linked"),
        dir: RefCell::default(),
        search,
    });
    table.pager.set_no_show_all(true);
    table.crumbs.set_spacing(0);
    for (i, column) in table.view.columns().iter().enumerate() {
        column.set_sort_indicator(i == 0);
        let weak = Rc::downgrade(&table);
        column.connect_clicked(move |col| {
            if let Some(t) = weak.upgrade() {
                let (previous, desc) = t.sort.get();
                let reverse = i == previous && !desc;
                t.sort.set((i, reverse));
                for c in t.view.columns() {
                    c.set_sort_indicator(&c == col)
                }
                col.set_sort_order(if reverse {
                    gtk::SortType::Descending
                } else {
                    gtk::SortType::Ascending
                });
                t.refresh()
            }
        });
    }
    let weak = Rc::downgrade(&table);
    table.search.connect_changed(move |_| {
        if let Some(t) = weak.upgrade() {
            t.refresh()
        }
    });
    table.update_path();
    table.refresh();
    table
}
fn confirm_drop(app: &App, opener: &gtk::Button, path: PathBuf, pw: String, change: Change) {
    let Ok(original) = engine::Replacement::capture(&path) else {
        app.message("Archive unavailable. Reopen it and try again.");
        return;
    };
    let card = ui::dialog::card(true);
    let count = change.add.len();
    let title = if count == 1 {
        "Add this item to the archive?".into()
    } else {
        format!("Add {count} items to the archive?")
    };
    card.add(&ui::label(&title, "kanso-heading"));
    let target = path.file_name().unwrap().to_string_lossy();
    let destination = Path::new(target.as_ref()).join(&change.folder);
    let name = short(&destination.display().to_string());
    name.set_width_chars(44);
    name.set_tooltip_text(Some(&destination.display().to_string()));
    card.add(&name);
    card.add(&ui::body("This updates the archive in place."));
    card.add(&ui::supporting(
        "The previous version goes to Trash after verification.",
    ));
    let limit = forms::limit_entry(&card);
    let line = ui::row();
    let cancel = ui::button("Cancel", Action::Secondary);
    let a = app.clone();
    let add = action("Add to Archive", Action::Primary, move || {
        let Some(max) = forms::decode_bytes(&limit) else {
            a.message("Enter a positive decode limit in GB.");
            return;
        };
        let (path, change, pw, original) =
            (path.clone(), change.clone(), pw.clone(), original.clone());
        a.run(
            "Updating archive…",
            move |job| {
                job.limit = max;
                let saved = engine::change(&path, &change, &pw, Some(original), job)?;
                Ok((saved, pw, change.folder))
            },
            |a, (path, pw, folder)| open_saved(a, path, pw, folder),
        );
    });
    line.add(&cancel);
    line.pack_end(&add, false, false, 0);
    card.add(&line);
    ui::dialog::present(
        opener,
        "Add to Archive",
        &card,
        &cancel,
        &add,
        true,
        cancel.upcast_ref(),
    );
}

fn context_menus(view: &gtk::TreeView, items: &gtk::Menu, background: &gtk::Menu) {
    for menu in [items, background] {
        menu.set_attach_widget(Some(view));
    }
    let items = items.clone();
    let background = background.clone();
    let popup = move |view: &gtk::TreeView, event: Option<&gdk::Event>| {
        let count = view.selection().count_selected_rows();
        let menu = if count == 0 { &background } else { &items };
        if menu.children().is_empty() {
            return glib::Propagation::Proceed;
        }
        for child in menu.children() {
            if let Ok(item) = child.downcast::<gtk::MenuItem>() {
                if matches!(item.label().as_deref(), Some("Rename…" | "Item properties")) {
                    item.set_sensitive(count == 1);
                }
            }
        }
        if event.is_some() {
            menu.popup_at_pointer(event);
        } else {
            menu.popup_at_widget(
                view,
                gdk::Gravity::Center,
                gdk::Gravity::NorthWest,
                gtk::current_event().as_ref(),
            );
        }
        glib::Propagation::Stop
    };
    let keyboard = popup.clone();
    view.connect_popup_menu(move |view| keyboard(view, None).into());
    view.connect_button_press_event(move |view, e| {
        if e.button() != 3 || e.window() != view.bin_window() {
            return glib::Propagation::Proceed;
        }
        view.grab_focus();
        let (x, y) = e.position();
        let selection = view.selection();
        if let Some((Some(path), ..)) = view.path_at_pos(x as i32, y as i32) {
            if !selection.path_is_selected(&path) {
                selection.unselect_all();
                selection.select_path(&path);
            }
        } else {
            selection.unselect_all();
        }
        popup(view, Some(e))
    });
}

// The portal has separate file and directory modes. Accumulate both in one revision.
fn add_items(
    card: &gtk::Box,
    keep: &gtk::Button,
    replace: &gtk::Button,
) -> Rc<RefCell<Vec<PathBuf>>> {
    let paths = Rc::new(RefCell::new(Vec::new()));
    let summary = short("Drop files and folders here");
    let buttons = ui::row();
    let update = {
        let (paths, keep, replace, summary) = (
            paths.clone(),
            keep.clone(),
            replace.clone(),
            summary.clone(),
        );
        move |more: Vec<PathBuf>| {
            let mut paths = paths.borrow_mut();
            paths.extend(more);
            paths.sort();
            paths.dedup();
            keep.set_sensitive(!paths.is_empty());
            replace.set_sensitive(!paths.is_empty());
            let names = paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>();
            summary.set_text(if names.is_empty() {
                "Drop files and folders here"
            } else {
                &names[0]
            });
            if names.len() > 1 {
                summary.set_text(&format!("{} items selected", names.len()));
            }
            summary.set_tooltip_text(Some(&names.join(
                "
",
            )));
        }
    };
    update(vec![]);
    drop_files(card, update.clone());
    for (name, folder) in [("Files…", false), ("Folders…", true)] {
        let button = ui::button(name, Action::Secondary);
        let accept = update.clone();
        button.connect_clicked(move |button| {
            let parent = button
                .toplevel()
                .unwrap()
                .downcast::<gtk::Window>()
                .unwrap();
            inputs(&parent, folder, accept.clone());
        });
        buttons.add(&button);
    }
    let selected = paths.clone();
    buttons.add(&action("Clear", Action::Quiet, move || {
        selected.borrow_mut().clear();
        update(vec![]);
    }));
    card.add(&buttons);
    card.add(&summary);
    paths
}

fn save_changes(app: &App, opener: &gtk::Button, path: PathBuf, password: String, change: Change) {
    let Ok(proposed) = engine::suggested_path(&path) else {
        app.message("No available numbered filename.");
        return;
    };
    let Ok(original) = engine::Replacement::capture(&path) else {
        app.message("Archive unavailable. Reopen it and try again.");
        return;
    };
    let card = ui::dialog::card(true);
    let field = ui::entry();
    let heading = if let Some(value) = &change.name {
        field.set_text(value);
        field.set_placeholder_text(Some("Name"));
        field.set_activates_default(true);
        if change.rename.is_some() {
            "Rename item".into()
        } else {
            "New folder".into()
        }
    } else if !change.omit.is_empty() {
        format!("Remove {} selected items?", change.omit.len())
    } else if change.add.is_empty() {
        "Add items".into()
    } else {
        format!("Add {} items?", change.add.len())
    };
    card.add(&ui::label(&heading, "kanso-heading"));
    if change.name.is_some() {
        card.add(&field)
    }
    let replace = ui::button("Replace", Action::Destructive);
    let keep = ui::button("Save as New", Action::Primary);
    let additions = (change.name.is_none() && change.omit.is_empty() && change.add.is_empty())
        .then(|| add_items(&card, &keep, &replace));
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
    let limit = forms::limit_entry(&card);
    let line = ui::row();
    let cancel = ui::button("Cancel", Action::Secondary);
    line.add(&cancel);
    line.add(&replace);
    line.pack_end(&keep, false, false, 0);
    card.add(&line);
    let a = app.clone();
    let focus: gtk::Widget = if change.name.is_some() {
        field.clone().upcast()
    } else {
        keep.clone().upcast()
    };
    let save = move |consent: Option<engine::Replacement>| {
        let Some(max) = forms::decode_bytes(&limit) else {
            a.message("Enter a positive decode limit in GB.");
            return;
        };
        let (p, pw, mut change) = (path.clone(), password.clone(), change.clone());
        if let Some(paths) = &additions {
            change.add = paths.borrow().clone();
        }
        if change.name.is_some() {
            change.name = Some(field.text().to_string())
        }
        a.run(
            "Saving changes…",
            move |job| {
                job.limit = max;
                let saved = engine::change(&p, &change, &pw, consent, job)?;
                Ok((saved, pw, change.folder))
            },
            |a, (p, pw, folder)| open_saved(a, p, pw, folder),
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
    ui::dialog::present(opener, "Save Changes", &card, &cancel, &keep, false, &focus);
}
// Draw the track normally and mask only the buttons. The box coordinates
// span the entire path, including the part outside the viewport.
fn fade_overflow(crumbs: &gtk::Box, scroll: &gtk::Adjustment) {
    let weak = crumbs.downgrade();
    scroll.connect_value_changed(move |_| {
        if let Some(crumbs) = weak.upgrade() {
            crumbs.queue_draw();
        }
    });
    let scroll = scroll.clone();
    crumbs.connect_draw(move |bar, cr| {
        let start = scroll.value();
        let end = start + scroll.page_size();
        let left = start > scroll.lower();
        let right = end < scroll.upper();
        if (!left && !right) || end <= start {
            return glib::Propagation::Proceed;
        }
        gtk::render_background(
            &bar.style_context(),
            cr,
            0.,
            0.,
            bar.allocated_width().into(),
            bar.allocated_height().into(),
        );
        cr.push_group();
        for child in bar.children() {
            bar.propagate_draw(&child, cr);
        }
        let _ = cr.pop_group_to_source();
        let mask = gtk::cairo::LinearGradient::new(start, 0., end, 0.);
        let fade = (24. / (end - start)).min(0.5);
        mask.add_color_stop_rgba(0., 0., 0., 0., if left { 0.05 } else { 1. });
        mask.add_color_stop_rgba(fade, 0., 0., 0., 1.);
        mask.add_color_stop_rgba(1. - fade, 0., 0., 0., 1.);
        mask.add_color_stop_rgba(1., 0., 0., 0., if right { 0.05 } else { 1. });
        let _ = cr.mask(&mask);
        glib::Propagation::Stop
    });
}

fn browse(app: &App, path: PathBuf, pw: String, items: Vec<Item>, packed: u64, folder: PathBuf) {
    app.reset(&path.file_name().unwrap().to_string_lossy(), true);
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

    let toolbar = ui::row();
    let a = app.clone();
    let opener = ui::icon_button("document-open-symbolic", "Open archive");
    opener.connect_clicked(move |_| choose(&a));
    let drop_opener = opener.clone();
    let nav = ui::styled(ui::row(), "thunar");
    nav.set_spacing(0);
    nav.add(&opener);
    let search = ui::entry();
    search.set_placeholder_text(Some("Search archive"));
    search.set_hexpand(true);
    search.set_width_chars(6);
    search.set_valign(gtk::Align::Center);
    search.style_context().remove_class("ku-entry");
    let t = table(items, search);
    if !folder.as_os_str().is_empty() {
        t.navigate(folder)
    }
    let pass = Rc::<str>::from(pw);
    let info = ui::icon_button("dialog-information-symbolic", "Archive information");
    toolbar.add(&info);
    let stats = short(&summary);
    stats.set_tooltip_text(Some(&summary));
    toolbar.pack_start(&stats, true, true, 0);
    let popover = gtk::Popover::new(Some(&info));
    popover.style_context().add_class("archive-info");
    let details = ui::column(ui::GAP);
    details.set_border_width(ui::GAP as u32);
    details.add(&ui::label("Archive information", "kanso-heading"));
    let location = short(&path.display().to_string());
    location.set_width_chars(24);
    location.set_max_width_chars(24);
    location.set_tooltip_text(Some(&path.display().to_string()));
    details.add(&location);
    for (label, value) in [
        ("Files", files.to_string()),
        ("Folders", folders.to_string()),
        ("Encrypted entries", encrypted.to_string()),
        ("Size on disk", size(packed)),
        ("Unpacked size", size(total)),
    ] {
        details.add(&ui::setting(label, &ui::body(&value)));
    }
    let explanation = ui::supporting("Check for damaged data without extracting files.");
    explanation.set_line_wrap(true);
    explanation.set_max_width_chars(27);
    details.add(&explanation);
    let test = ui::button("Test integrity", Action::Secondary);
    details.add(&test);
    popover.add(&details);
    details.show_all();
    let show = popover.clone();
    info.connect_clicked(move |_| show.popup());
    let popover = popover.downgrade();
    let items_menu = ui::context_menu();
    let background = ui::context_menu();
    let (a, p, key) = (app.clone(), path.clone(), pass.clone());
    let test_opener = opener.clone();
    test.connect_clicked(move |_| {
        if let Some(p) = popover.upgrade() {
            p.popdown();
        }
        let (p, pw) = (p.clone(), key.to_string());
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
                    |a, _| a.message("✓  Integrity test passed."),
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
    let (owner, weak, p, key) = (
        Rc::downgrade(app),
        Rc::downgrade(&t),
        path.clone(),
        pass.clone(),
    );
    let copy = move || {
        if let (Some(a), Some(t)) = (owner.upgrade(), weak.upgrade()) {
            crate::transfer::copy(&a, p.clone(), t.selected(), key.to_string())
        }
    };
    ui::append_command(&items_menu, "Copy", copy.clone());
    let (a, table, button) = (app.clone(), Rc::downgrade(&t), opener.clone());
    ui::append_command(&items_menu, "Item properties", move || {
        let Some(table) = table.upgrade() else { return };
        let (paths, _) = table.view.selection().selected_rows();
        if paths.len() != 1 {
            a.message("Select one item to view its properties.");
            return;
        }
        let rows = table.rows.borrow();
        let row = &rows[table.offset.get() + paths[0].indices()[0] as usize];
        let item = &table.items[row.index];
        let card = ui::dialog::card(true);
        card.add(&ui::label("Item properties", "kanso-heading"));
        let path = table.dir.borrow().join(&row.path).display().to_string();
        let name = short(&path);
        name.set_width_chars(42);
        name.set_tooltip_text(Some(&path));
        card.add(&name);
        if row.file {
            for (key, value) in [
                ("Size", item.size.map(size)),
                ("Packed", item.packed.map(size)),
                (
                    "Encrypted",
                    Some(if item.encrypted { "Yes" } else { "No" }.into()),
                ),
                (
                    "Modified",
                    table
                        .model
                        .iter(&paths[0])
                        .and_then(|i| table.model.value(&i, 4).get::<String>().ok()),
                ),
            ] {
                card.add(&ui::setting(
                    key,
                    &ui::body(
                        &value
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "—".into()),
                    ),
                ));
            }
        } else {
            card.add(&ui::body("Folder"))
        }
        let done = ui::button("Done", Action::Primary);
        let cancel = ui::button("Close", Action::Secondary);
        cancel.set_no_show_all(true);
        card.add(&cancel);
        card.add(&done);
        ui::dialog::present(
            &button,
            "Item properties",
            &card,
            &cancel,
            &done,
            false,
            done.upcast_ref(),
        );
    });
    let (owner, weak, p, key, paste_opener) = (
        Rc::downgrade(app),
        Rc::downgrade(&t),
        path.clone(),
        pass.clone(),
        opener.downgrade(),
    );
    let paste = move || {
        let (Some(a), Some(t), Some(paste_opener)) =
            (owner.upgrade(), weak.upgrade(), paste_opener.upgrade())
        else {
            return;
        };
        if !engine::editable(&p) {
            a.message("This archive is read-only.");
            return;
        }
        let (folder, p, pw) = (t.dir.borrow().clone(), p.clone(), key.to_string());
        gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).request_uris(move |_, uris| {
            if paste_opener.toplevel().is_none() || a.busy.get() {
                return;
            }
            let add: Option<Vec<_>> = uris
                .iter()
                .map(|uri| gtk::gio::File::for_uri(uri).path())
                .collect();
            if let Some(add) = add.filter(|v| !v.is_empty()) {
                save_changes(
                    &a,
                    &paste_opener,
                    p,
                    pw,
                    Change {
                        folder,
                        add,
                        ..Default::default()
                    },
                );
            } else {
                a.message("Copy local files or folders in Files first.")
            }
        });
    };
    if engine::editable(&path) {
        ui::append_command(&background, "Paste…", paste.clone());
        for (label, rename) in [("Rename…", true), ("New folder…", false)] {
            let (a, p, key, table, nav) = (
                app.clone(),
                path.clone(),
                pass.clone(),
                Rc::downgrade(&t),
                opener.clone(),
            );
            ui::append_command(
                if rename { &items_menu } else { &background },
                label,
                move || {
                    let Some(table) = table.upgrade() else { return };
                    let mut change = Change {
                        folder: table.dir.borrow().clone(),
                        name: Some(String::new()),
                        ..Default::default()
                    };
                    if rename {
                        let selected = table.selected();
                        if selected.len() != 1 {
                            a.message("Select one file or folder to rename.");
                            return;
                        }
                        let source = &selected[0];
                        change.folder = source.parent().unwrap().to_owned();
                        change.name =
                            Some(source.file_name().unwrap().to_string_lossy().into_owned());
                        change.rename = Some(source.clone());
                    }
                    save_changes(&a, &nav, p.clone(), key.to_string(), change)
                },
            )
        }
        let (a, p, key, table, button) = (
            app.clone(),
            path.clone(),
            pass.clone(),
            Rc::downgrade(&t),
            opener.clone(),
        );
        ui::append_command(&background, "Add items…", move || {
            let Some(table) = table.upgrade() else { return };
            save_changes(
                &a,
                &button,
                p.clone(),
                key.to_string(),
                Change {
                    folder: table.dir.borrow().clone(),
                    ..Default::default()
                },
            );
        });
        let (a, p, key, table) = (app.clone(), path.clone(), pass.clone(), Rc::downgrade(&t));
        ui::append_command(&items_menu, "Remove selected items…", move || {
            let Some(table) = table.upgrade() else { return };
            let omit = table.selected();
            if omit.is_empty() {
                a.message("Select items to remove.");
                return;
            }
            save_changes(
                &a,
                &opener,
                p.clone(),
                key.to_string(),
                Change {
                    folder: table.dir.borrow().clone(),
                    omit,
                    ..Default::default()
                },
            );
        });
    }
    let (a, p, key, table) = (app.clone(), path.clone(), pass.clone(), t.clone());
    let extract = action("Extract All…", Action::Primary, move || {
        forms::extract_from_browser(
            &a,
            p.clone(),
            table.selected(),
            key.to_string(),
            table.dir.borrow().clone(),
        )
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
    toolbar.pack_end(&extract, false, false, 0);
    context_menus(&t.view, &items_menu, &background);
    for (icon, label, back) in [
        ("go-previous-symbolic", "Back", true),
        ("go-next-symbolic", "Forward", false),
    ] {
        let button = ui::icon_button(icon, label);
        let weak = Rc::downgrade(&t);
        button.connect_clicked(move |_| {
            if let Some(t) = weak.upgrade() {
                t.history(back)
            }
        });
        nav.add(&button)
    }
    let track = ui::styled(
        gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE),
        "thunar",
    );
    track.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
    track.set_hexpand(true);
    track.set_valign(gtk::Align::Center);
    track.add(&t.crumbs);
    let scroll = track.hadjustment();
    // Reveal the current folder once per navigation, never on hover/relayout.
    let reveal = t.reveal.clone();
    t.crumbs.connect_size_allocate(move |_, _| {
        if reveal.replace(false) {
            let a = scroll.clone();
            glib::idle_add_local_once(move || a.set_value(a.upper() - a.page_size()));
        }
    });
    let scroll = track.hadjustment();
    fade_overflow(&t.crumbs, &scroll);
    track.add_events(gdk::EventMask::SCROLL_MASK | gdk::EventMask::SMOOTH_SCROLL_MASK);
    let adjust = scroll.clone();
    track.connect_scroll_event(move |_, e| {
        use gdk::ScrollDirection::*;
        let delta = match e.direction() {
            Up | Left => -1.,
            Down | Right => 1.,
            _ => {
                let (x, y) = e.delta();
                if x.abs() > y.abs() {
                    x
                } else {
                    y
                }
            }
        };
        adjust.set_value(adjust.value() + delta * 64.);
        glib::Propagation::Stop
    });
    let path_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    path_bar.set_hexpand(true);
    let location = ui::styled(gtk::Stack::new(), "location-bar archive-path");
    location.set_hexpand(true);
    location.set_homogeneous(true);
    location.add_named(&path_bar, "path");
    location.add_named(&t.search, "search");
    nav.add(&location);
    for (icon, title, step) in [
        ("pan-start-symbolic", "Earlier folders", -1.),
        ("pan-end-symbolic", "Later folders", 1.),
    ] {
        let arrow = ui::icon_button(icon, title);
        arrow.set_no_show_all(true);
        let adjust = scroll.clone();
        arrow.connect_clicked(move |_| {
            adjust.set_value(adjust.value() + step * adjust.page_size() * 0.8)
        });
        let weak = arrow.downgrade();
        scroll.connect_changed(move |a| {
            if let Some(b) = weak.upgrade() {
                b.set_visible(a.upper() > a.page_size())
            }
        });
        if step > 0. {
            path_bar.add(&track);
        }
        path_bar.add(&arrow);
    }
    let toggle = ui::styled(gtk::ToggleButton::new(), "ku-button ku-quiet ku-icon");
    toggle.set_image(Some(&ui::icon("system-search-symbolic")));
    toggle.set_always_show_image(true);
    toggle.set_tooltip_text(Some("Search archive (Ctrl+F)"));
    if let Some(accessible) = toggle.accessible() {
        accessible.set_name("Search archive");
    }
    nav.add(&toggle);
    app.search.set(Some(&toggle));
    let weak = Rc::downgrade(&t);
    toggle.connect_toggled(move |button| {
        if let Some(t) = weak.upgrade() {
            if button.is_active() {
                location.set_visible_child_name("search");
                t.search.grab_focus();
            } else {
                location.set_visible_child_name("path");
                t.search.set_text("");
                t.view.grab_focus();
            }
        }
    });
    let trigger = toggle.downgrade();
    track.add_events(gdk::EventMask::BUTTON_PRESS_MASK);
    track.connect_button_press_event(move |_, e| {
        if e.button() == 1 && e.event_type() == gdk::EventType::DoubleButtonPress {
            if let Some(button) = trigger.upgrade() {
                button.set_active(true);
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    let trigger = toggle.downgrade();
    let weak_view = Rc::downgrade(&t);
    t.view.connect_button_press_event(move |view, e| {
        let (x, y) = e.position();
        // A populated result must stay in the model long enough to open or copy it.
        if let Some(button) = trigger.upgrade().filter(|b| b.is_active()) {
            if let Some(t) = weak_view.upgrade() {
                if t.search.text().is_empty() || view.path_at_pos(x as i32, y as i32).is_none() {
                    button.set_active(false);
                }
            }
        }
        glib::Propagation::Proceed
    });
    app.page.add(&nav);
    let scroller = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroller.set_min_content_height(190);
    ui::style_scroll(&scroller);
    scroller.add(&t.view);
    app.page.pack_start(&scroller, true, true, 0);
    app.page.add(&t.pager);
    app.page.add(&toolbar);
    let w = app.win.downgrade();
    t.view.connect_unmap(move |view| {
        if let Some(w) = w.upgrade() {
            remember(&w, view)
        }
    });
    let weak = Rc::downgrade(&t);
    let (owner, archive, key) = (Rc::downgrade(app), path.clone(), pass.clone());
    t.view.connect_row_activated(move |_, path, _| {
        let Some(t) = weak.upgrade() else { return };
        let i = t.model.iter(path).unwrap();
        if t.model.value(&i, 6).get::<bool>().unwrap() {
            if let Some(a) = owner.upgrade() {
                let member = t.model.value(&i, 5).get::<String>().unwrap().into();
                crate::transfer::open(&a, archive.clone(), member, key.to_string());
            }
        } else {
            t.navigate(t.model.value(&i, 5).get::<String>().unwrap().into())
        }
    });
    let weak = Rc::downgrade(&t);
    t.view.connect_key_press_event(move |_, e| {
        if e.state().contains(gdk::ModifierType::CONTROL_MASK) {
            match e.keyval() {
                gdk::keys::constants::c => {
                    copy();
                    return glib::Propagation::Stop;
                }
                gdk::keys::constants::v => {
                    paste();
                    return glib::Propagation::Stop;
                }
                _ => (),
            }
        }
        if e.keyval() == gdk::keys::constants::f
            && e.state().contains(gdk::ModifierType::CONTROL_MASK)
        {
            if let Some(t) = weak.upgrade() {
                toggle.set_active(true);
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
        let weak = Rc::downgrade(&t);
        drop_files(&t.view, move |files| {
            if let Some(t) = weak.upgrade() {
                confirm_drop(
                    &a,
                    &drop_opener,
                    path.clone(),
                    pass.to_string(),
                    Change {
                        folder: t.dir.borrow().clone(),
                        add: files,
                        ..Default::default()
                    },
                )
            }
        });
    } else {
        app.message("Read-only archive.");
    }
    app.show();

    t.view.grab_focus();
}

fn drag_out(app: &App, table: &Rc<Table>, path: PathBuf, password: Rc<str>) {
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
        let pw = password.to_string();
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
        let button = widgets::<gtk::Button>(app.win.upcast_ref())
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
        let _style = ui::foundation::initialize(&app.win, STYLE);
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let source = home.join("Photos");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("東京.txt"), "contents").unwrap();
        let locked = engine::create(
            std::slice::from_ref(&source),
            &home.join("private.zip"),
            &engine::Options {
                password: "secret".into(),
                ..Default::default()
            },
            &mut engine::Job::default(),
        )
        .unwrap();
        let dest = home.join("unlocked");
        fs::create_dir(&dest).unwrap();
        for browse in [true, false] {
            if browse {
                open(&app, Some(locked.clone()), String::new());
            } else {
                forms::extract(&app, dest.clone(), vec![locked.clone()], false, false);
            }
            wait(&app);
            assert_eq!(app.win.title().as_deref(), Some("Unlock Archive"));
            let field = widgets::<gtk::Entry>(app.page.upcast_ref()).pop().unwrap();
            assert!(!gtk::prelude::EntryExt::is_visible(&field));
            field.set_text("wrong");
            press(&app, "Unlock");
            assert_eq!(app.win.title().as_deref(), Some("Unlock Archive"));
            assert!(fs::read_dir(&dest).unwrap().next().is_none());
            field.set_text("secret");
            press(&app, "Unlock");
            if browse {
                assert_eq!(app.win.title().as_deref(), Some("private.zip"));
                press(&app, "Extract All…");
            }
            assert_eq!(app.win.title().as_deref(), Some("Extract Archives"));
            assert!(widgets::<gtk::CheckButton>(app.page.upcast_ref())
                .iter()
                .any(|b| b.label().as_deref() == Some("Ensure new folder") && b.is_active()));
        }
        press(&app, "Extract");
        assert_eq!(fs::read(dest.join("Photos/東京.txt")).unwrap(), b"contents");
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
        let entries = widgets::<gtk::Entry>(app.page.upcast_ref());
        let pass = entries
            .iter()
            .find(|e| e.placeholder_text().as_deref() == Some("Password (optional)"))
            .unwrap();
        assert!(!gtk::prelude::EntryExt::is_visible(pass));
        assert!(!widgets::<gtk::Expander>(app.page.upcast_ref())[0].is_expanded());
        pass.set_text("different");
        press(&app, "Create");
        assert!(app.status.text().contains("do not match"));
        assert!(!home.join("Photos.zip").exists());
        pass.set_text("");
        press(&app, "Create");
        let path = home.join("Photos.zip");
        assert!(path.is_file(), "{}", app.status.text());
        app.win.hide();
        open(&app, Some(path.clone()), String::new());
        assert!(
            !app.win.is_visible(),
            "mapped the unlock form before inspection"
        );
        wait(&app);
        assert!(app.win.is_visible());
        assert_eq!(app.win.title().as_deref(), Some("Photos.zip"));
        assert!(app.status.text().is_empty());
        assert!(!app.bar.is_visible());
        assert!(!app.status.parent().unwrap().parent().unwrap().is_visible());
        app.message("Status");
        assert!(app.status.parent().unwrap().parent().unwrap().is_visible());
        app.message("");
        let original = fs::read(&path).unwrap();
        let deep = PathBuf::from("LongFolderName/".repeat(16));
        open_at(&app, Some(path.clone()), String::new(), deep);
        wait(&app);
        let settle = || {
            for _ in 0..12 {
                std::thread::sleep(Duration::from_millis(10));
                wait(&app);
            }
        };
        settle();
        let track = widgets::<gtk::ScrolledWindow>(app.page.upcast_ref())
            .into_iter()
            .find(|w| w.style_context().has_class("thunar"))
            .unwrap();
        let adjust = track.hadjustment();
        let end = adjust.value();
        assert!(end > 64.);
        let wheel = gdk::Event::new(gdk::EventType::Scroll);
        assert!(track.emit_by_name::<bool>("scroll-event", &[&wheel]));
        settle();
        assert!(adjust.value() < end);
        let before = adjust.value();
        track.queue_resize();
        settle();
        assert_eq!(adjust.value(), before);
        open(&app, Some(path.clone()), String::new());
        wait(&app);
        let extra = home.join("Extra");
        fs::write(&extra, "extra contents").unwrap();
        for choice in ["Cancel", "Save as New", "Replace"] {
            let opener = widgets::<gtk::Button>(app.page.upcast_ref())
                .into_iter()
                .find(|b| b.tooltip_text().as_deref() == Some("Open archive"))
                .unwrap();
            save_changes(
                &app,
                &opener,
                path.clone(),
                String::new(),
                Change {
                    add: vec![extra.clone()],
                    ..Default::default()
                },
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
        press(&app, "Extract All…");
        assert!(widgets::<gtk::Button>(app.page.upcast_ref())
            .iter()
            .all(|b| !matches!(
                b.label().as_deref(),
                Some("Back to Archive" | "Cancel" | "Preserve folder structure")
            )));
        assert!(widgets::<gtk::Expander>(app.page.upcast_ref()).is_empty());
        assert!(app.info.text().is_empty());
        let limit = widgets::<gtk::Entry>(app.page.upcast_ref())
            .into_iter()
            .find(|e| e.input_purpose() == gtk::InputPurpose::Number)
            .unwrap();
        assert!(gtk::prelude::WidgetExt::is_visible(&limit));
        assert_eq!(limit.text(), "64");
        assert_eq!(engine::DEFAULT_LIMIT, 64_000_000_000);
        assert_eq!(forms::decode_bytes(&limit), Some(engine::DEFAULT_LIMIT));
        limit.set_text("1.5");
        assert_eq!(forms::decode_bytes(&limit), Some(1_500_000_000));
        assert!(limit.tooltip_text().is_none());
        let row = limit.parent().unwrap().downcast::<gtk::Box>().unwrap();
        assert_eq!(row.children()[0], limit.upcast::<gtk::Widget>());
        assert_eq!(
            row.children()[1]
                .clone()
                .downcast::<gtk::Label>()
                .unwrap()
                .text(),
            "Decode limit (GB)"
        );
        assert!(row.children()[1].tooltip_text().is_none());
        assert!(row.children()[2].is::<gtk::Image>());
        assert!(row.children()[2]
            .tooltip_text()
            .unwrap()
            .contains("uncompressed"));
        press(&app, "Return");
        wait(&app);
        let tree = widgets::<gtk::TreeView>(app.page.upcast_ref())
            .pop()
            .unwrap();
        let crumbs = widgets::<gtk::Button>(app.page.upcast_ref())
            .into_iter()
            .filter(|b| b.style_context().has_class("location-button"))
            .collect::<Vec<_>>();
        assert_eq!(crumbs.len(), 2);
        assert_eq!(crumbs[0].label().as_deref(), Some("Archive"));
        assert_eq!(crumbs[1].label().as_deref(), Some("Photos"));
        assert!(crumbs[1].state_flags().contains(gtk::StateFlags::CHECKED));
        crumbs[0].emit_clicked();
        assert_eq!(tree.model().unwrap().iter_n_children(None), 2);
        tree.row_activated(
            &gtk::TreePath::from_indicesv(&[0]),
            &tree.column(0).unwrap(),
        );
        let search = widgets::<gtk::Entry>(app.page.upcast_ref())
            .into_iter()
            .find(|e| e.placeholder_text().as_deref() == Some("Search archive"))
            .unwrap();
        let toggle = app.search.upgrade().unwrap();
        assert!(!search.is_child_visible());
        toggle.set_active(true);
        assert!(search.is_child_visible());
        search.set_text("absent");
        assert_eq!(tree.model().unwrap().iter_n_children(None), 0);
        toggle.set_active(false);
        assert!(search.text().is_empty());
        assert!(!search.is_child_visible());
        toggle.set_active(true);
        search.set_text("東京");
        assert_eq!(tree.model().unwrap().iter_n_children(None), 1);
        tree.selection().select_all();
        press(&app, "Extract Selected…");
        settle();
        // Wait for Wayland to apply the change from the large browser to
        // the compact form before measuring job-related size changes.
        let start = Instant::now();
        while app.page.allocated_height() > app.page.preferred_height().1 {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "Extraction form retained excess height"
            );
            settle();
        }
        let geometry = app.win.size();
        let allocation = (app.win.allocated_width(), app.win.allocated_height());
        let changes = Rc::new(RefCell::new(Vec::new()));
        let observed = changes.clone();
        let watch = app.win.connect_size_allocate(move |_, rect| {
            observed.borrow_mut().push((rect.width(), rect.height()));
        });
        for cancel in [true, false] {
            glib::timeout_add_local(Duration::from_millis(20), move || {
                let modal = gtk::Window::list_toplevels()
                    .into_iter()
                    .filter_map(|w| w.downcast::<gtk::Window>().ok())
                    .find(|w| w.title().as_deref() == Some("Extraction conflict"));
                let Some(modal) = modal else {
                    return glib::ControlFlow::Continue;
                };
                let buttons = widgets::<gtk::Button>(modal.upcast_ref());
                assert!(buttons
                    .iter()
                    .all(|b| b.label().as_deref() != Some("Replace")));
                let keep = buttons
                    .iter()
                    .find(|b| b.label().as_deref() == Some("Save as New"))
                    .unwrap();
                assert!(keep.has_default());
                if cancel {
                    buttons
                        .iter()
                        .find(|b| b.label().as_deref() == Some("Cancel"))
                        .unwrap()
                        .emit_clicked();
                } else {
                    keep.emit_clicked();
                }
                glib::ControlFlow::Break
            });
            press(&app, "Extract");
            settle();
            assert_eq!(app.win.size(), geometry);
            if cancel {
                assert!(!home.join("Photos 2").exists());
                assert!(app.status.text().contains("Cancelled"));
            }
        }
        app.win.disconnect(watch);
        assert!(
            changes.borrow().iter().all(|size| *size == allocation),
            "{changes:?}"
        );
        assert_eq!(app.info.text(), "✓  Extraction complete");
        assert_eq!(
            fs::read(home.join("Photos 2/東京.txt")).unwrap(),
            b"contents"
        );
        assert_eq!(fs::read(source.join("東京.txt")).unwrap(), b"contents");
        // Exercise the browser commands themselves and reopen each revision.
        let command = |name: &str| {
            let view = widgets::<gtk::TreeView>(app.page.upcast_ref()).remove(0);
            let item = gtk::Menu::for_attach_widget(&view)
                .into_iter()
                .flat_map(|menu| {
                    widgets::<gtk::MenuItem>(&menu.downcast::<gtk::Container>().unwrap())
                })
                .find(|item| item.label().as_deref() == Some(name))
                .unwrap();
            item.emit_by_name::<()>("activate", &[]);
        };
        let dialog = |name: &str| {
            gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Window>().ok())
                .find(|w| w.title().as_deref() == Some(name))
                .unwrap()
        };
        let named_change = |name: &str| {
            let modal = dialog("Save Changes");
            let field = widgets::<gtk::Entry>(modal.upcast_ref())
                .into_iter()
                .find(|e| e.placeholder_text().as_deref() == Some("Name"))
                .unwrap();
            field.set_text(name);
            widgets::<gtk::Button>(modal.upcast_ref())
                .into_iter()
                .find(|b| b.label().as_deref() == Some("Save as New"))
                .unwrap()
                .emit_clicked();
            wait(&app);
        };
        open_at(&app, Some(path.clone()), String::new(), "Photos".into());
        wait(&app);
        command("Add items…");
        let add = dialog("Save Changes");
        assert!(widgets::<gtk::Button>(add.upcast_ref())
            .iter()
            .any(|b| b.label().as_deref() == Some("Save as New") && !b.is_sensitive()));
        add.close();
        wait(&app);
        command("New folder…");
        named_change("Trips");
        let view = widgets::<gtk::TreeView>(app.page.upcast_ref()).remove(0);
        view.selection()
            .select_path(&gtk::TreePath::from_indicesv(&[0]));
        command("Item properties");
        let properties = dialog("Item properties");
        assert!(widgets::<gtk::Label>(properties.upcast_ref())
            .iter()
            .any(|l| l.text() == "Photos/Trips"));
        properties.close();
        wait(&app);
        command("Rename…");
        named_change("Journeys");
        let renamed = home.join("Photos 4.zip");
        assert!(engine::contents(&renamed, "", &crate::Job::default())
            .unwrap()
            .iter()
            .any(|i| i.path == Path::new("Photos/Journeys")));
        assert!(glib::user_config_dir()
            .join("kanso-archives/browser")
            .is_file());
        let sample = engine::contents(&path, "", &crate::Job::default())
            .unwrap()
            .into_iter()
            .find(|x| !x.dir)
            .unwrap();
        let rows = (0..20_000)
            .map(|i| {
                let mut entry = sample.clone();
                entry.path = format!("doc-{i}.txt").into();
                entry.size = Some(i);
                entry
            })
            .collect();
        let t = table(rows, ui::entry());
        let wait_rows = |expected| {
            let start = Instant::now();
            while t.model.iter_n_children(None) != expected {
                wait(&app);
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait_rows(PAGE as i32);
        t.view.column(1).unwrap().clicked();
        wait_rows(PAGE as i32);
        let first = |t: &Table| {
            t.model
                .value(&t.model.iter_first().unwrap(), 1)
                .get::<String>()
                .unwrap()
        };
        assert_eq!(first(&t), "doc-0.txt");
        t.render(PAGE);
        assert_eq!(first(&t), "doc-512.txt");
        t.view.column(1).unwrap().clicked();
        wait_rows(PAGE as i32);
        assert_eq!(first(&t), "doc-19999.txt");
        t.search.set_text("stale");
        t.search.set_text("doc-10101.");
        wait_rows(1);
        assert_eq!(first(&t), "doc-10101.txt");
        t.navigate("sub".into());
        t.history(true);
        assert!(t.dir.borrow().as_os_str().is_empty());
        t.history(false);
        assert_eq!(*t.dir.borrow(), PathBuf::from("sub"));
        app.win.close();
    }
}
