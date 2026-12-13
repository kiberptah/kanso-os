//! A project tree, file table and tag editor backed by the same sample library.
use gtk::{glib, prelude::*};
use kanso_studio_core::content::{Library, Sort, FILES, FOLDERS};
use kanso_ui::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

fn disclosure(title: &str, child: &impl IsA<gtk::Widget>) -> gtk::Expander {
    let section = styled(gtk::Expander::new(None), "library-section");
    let heading = label(title, "kanso-heading");
    heading.set_height_request(36);
    section.set_label_widget(Some(&heading));
    section.set_label_fill(true);
    section.add(child);
    section.set_expanded(true);
    crate::focus::side_mark(&section);
    section
}

fn separator(direction: gtk::Orientation) -> gtk::Separator {
    styled(gtk::Separator::new(direction), "library-rule")
}

fn symbol(id: usize) -> &'static str {
    match FILES[id].kind {
        "Audio" => "audio-x-generic-symbolic",
        "Image" => "image-x-generic-symbolic",
        "Video" => "video-x-generic-symbolic",
        "Document" => "x-office-document-symbolic",
        _ => "text-x-generic-symbolic",
    }
}

fn file_row(id: usize) -> gtk::ListBoxRow {
    let file = &FILES[id];
    let line = row();
    let glyph = icon(symbol(id));
    glyph.set_pixel_size(20);
    line.add(&glyph);
    line.pack_start(&body(file.name), true, true, 0);
    line.add(&label(file.kind, "kanso-body ku-muted library-kind"));
    let size = label(&file.size(), "kanso-body library-size");
    size.set_xalign(1.);
    line.add(&size);
    let item = gtk::ListBoxRow::new();
    if let Some(a) = item.accessible() {
        a.set_name(file.name);
        a.set_description(&format!("{}, {}", file.kind, file.size()));
    }
    item.add(&line);
    item
}

struct Tag {
    pill: gtk::Box,
    text: gtk::Label,
    remove: gtk::Button,
}

struct Browser {
    library: RefCell<Library>,
    heading: gtk::Label,
    table: gtk::ListBox,
    rows: Vec<gtk::ListBoxRow>,
    headers: Vec<(Sort, gtk::Button)>,
    states: gtk::Stack,
    reload: gtk::Button,
    loading: Cell<Option<glib::SourceId>>,
    selected: Cell<usize>,
    thumbnail: gtk::Image,
    count: gtk::Label,
    no_tags: gtk::Label,
    filename: gtk::Label,
    tags: Vec<Tag>,
    reset: gtk::Button,
}

impl Browser {
    fn show_folder(&self, preserve: bool) {
        if let Some(timer) = self.loading.take() {
            timer.remove();
        }
        self.reload.set_sensitive(true);
        let library = self.library.borrow();
        let ids = library.items();
        self.count.set_text(&format!("{} files", ids.len()));
        self.heading.set_text(FOLDERS[library.folder].0);
        for (sort, button) in &self.headers {
            let arrow = if library.descending {
                "pan-down-symbolic"
            } else {
                "pan-up-symbolic"
            };
            button.set_image((*sort == library.sort).then(|| icon(arrow)).as_ref());
            if let Some(a) = button.accessible() {
                a.set_description(if *sort != library.sort {
                    "Sort ascending"
                } else if library.descending {
                    "Sorted descending"
                } else {
                    "Sorted ascending"
                });
            }
        }
        // Reorder the original rows so their focus marks and gradient bindings survive.
        if let Some(selected) = self.table.selected_row() {
            self.table.unselect_row(&selected);
        }
        for row in self.table.children() {
            self.table.remove(&row);
        }
        for &id in &ids {
            self.table.add(&self.rows[id]);
        }
        if let Some(&first) = ids.first() {
            let selected = if preserve && ids.contains(&self.selected.get()) {
                self.selected.get()
            } else {
                first
            };
            self.table.select_row(Some(&self.rows[selected]));
            self.states.set_visible_child_name("files");
        } else {
            self.states.set_visible_child_name("empty");
        }
    }

    fn details(&self, id: usize) {
        self.selected.set(id);
        let file = &FILES[id];
        self.thumbnail
            .set_from_icon_name(Some(symbol(id)), gtk::IconSize::Dialog);
        self.filename.set_text(file.name);
        let removed = self.library.borrow().removed[id];
        for (i, chip) in self.tags.iter().enumerate() {
            chip.text.set_text(file.tags[i]);
            let description = format!("Remove {}", file.tags[i]);
            chip.remove.set_tooltip_text(Some(&description));
            if let Some(accessible) = chip.remove.accessible() {
                accessible.set_name(&description);
            }
            chip.pill.set_visible(!removed[i]);
        }
        self.no_tags
            .set_visible(removed.iter().all(|removed| *removed));
        self.reset.set_sensitive(removed.contains(&true));
    }
}

fn placeholders() -> gtk::Box {
    let loading = column(GAP);
    loading.add(&supporting("Loading files…"));
    for width in [174, 130, 208, 156, 185] {
        let line = row();
        line.set_height_request(34);
        let bar = styled(column(0), "library-skeleton");
        bar.set_size_request(width, 12);
        bar.set_valign(gtk::Align::Center);
        line.add(&bar);
        line.pack_start(&column(0), true, true, 0);
        for _ in 0..2 {
            let stub = styled(column(0), "library-skeleton");
            stub.set_size_request(74, 12);
            stub.set_valign(gtk::Align::Center);
            line.add(&stub);
        }
        loading.add(&line);
    }
    loading
}

pub fn page() -> gtk::Box {
    let page = row();
    page.set_spacing(SECTION);
    let tree = styled(column(GAP), "library-tree");
    let folders = |range: std::ops::Range<usize>| {
        let entries = FOLDERS[range]
            .iter()
            .map(|(name, _)| ("folder-symbolic", *name))
            .collect::<Vec<_>>();
        let list = styled(crate::focus::choices(&entries, 0), "library-folders");
        list.set_margin_start(18);
        list.set_selection_mode(gtk::SelectionMode::Single);
        list
    };
    let trips = folders(0..3);
    let saved = folders(3..5);
    saved.unselect_all();
    let branch = disclosure("Field trips", &trips);
    branch.set_margin_start(16);
    let projects = disclosure("Projects", &branch);
    tree.add(&projects);
    tree.add(&separator(gtk::Orientation::Horizontal));
    tree.add(&disclosure("Collections", &saved));
    page.add(&tree);
    page.add(&separator(gtk::Orientation::Vertical));
    let right = column(GAP);
    page.pack_start(&right, true, true, 0);
    let toolbar = row();
    let heading = label("", "kanso-subtitle");
    toolbar.add(&heading);
    let count = supporting("");
    toolbar.pack_start(&count, true, true, 0);
    let reload = button("Reload", Action::Secondary);
    reload.set_image(Some(&icon("view-refresh-symbolic")));
    reload.set_always_show_image(true);
    toolbar.add(&reload);
    right.add(&toolbar);
    let states = gtk::Stack::new();
    right.add(&states);
    let files = column(GAP);
    let table = styled(gtk::ListBox::new(), "ku-choices");
    table.set_selection_mode(gtk::SelectionMode::Browse);
    let rows = (0..FILES.len()).map(file_row).collect::<Vec<_>>();
    for item in &rows {
        table.add(item);
        item.show_all();
    }
    crate::focus::mark_rows(&table);
    let head = styled(row(), "library-head");
    let mut headers = Vec::new();
    for (key, name, class) in [
        (Sort::Name, "Name", ""),
        (Sort::Kind, "Kind", "library-kind"),
        (Sort::Size, "Size", "library-size"),
    ] {
        let b = button(name, Action::Quiet);
        b.set_always_show_image(true);
        b.set_image_position(gtk::PositionType::Right);
        let cell = styled(column(0), class);
        b.set_halign(if key == Sort::Size {
            gtk::Align::End
        } else {
            gtk::Align::Start
        });
        if key == Sort::Size {
            b.set_image_position(gtk::PositionType::Left);
        }
        cell.add(&b);
        head.pack_start(&cell, key == Sort::Name, true, 0);
        headers.push((key, b));
    }
    let grid = column(4);
    grid.add(&head);
    grid.add(&table);
    files.add(&grid);
    files.add(&separator(gtk::Orientation::Horizontal));
    let panel = row();
    panel.set_margin_top(6);
    panel.set_spacing(16);
    let thumbnail = styled(icon(symbol(0)), "library-thumb");
    thumbnail.set_pixel_size(32);
    panel.add(&thumbnail);
    let details = column(6);
    panel.pack_start(&details, true, true, 0);
    let filename = label("", "kanso-body-medium");
    let summary = row();
    summary.pack_start(&filename, true, true, 0);
    let reset = button("Restore tags", Action::Secondary);
    summary.add(&reset);
    details.add(&summary);
    let chips = row();
    let mut tags = vec![];
    for _ in 0..3 {
        let pill = styled(row(), "library-tag");
        pill.set_spacing(4);
        let text = label("", "kanso-body-medium");
        let remove = icon_button("window-close-symbolic", "Remove tag");
        remove.set_valign(gtk::Align::Center);
        pill.add(&text);
        pill.add(&remove);
        chips.add(&pill);
        tags.push(Tag { pill, text, remove });
    }
    let no_tags = supporting("No tags");
    no_tags.set_no_show_all(true);
    chips.add(&no_tags);
    details.add(&chips);
    files.add(&disclosure("File details", &panel));
    states.add_named(&files, "files");
    states.add_named(&placeholders(), "loading");
    let empty = column(GAP);
    empty.set_halign(gtk::Align::Center);
    empty.set_valign(gtk::Align::Center);
    let glyph = styled(icon("folder-symbolic"), "ku-muted");
    glyph.set_pixel_size(48);
    empty.add(&glyph);
    empty.add(&label("Inbox is empty", "kanso-subtitle"));
    let back = button("Browse Coast", Action::Primary);
    empty.add(&back);
    states.add_named(&empty, "empty");

    let browser = Rc::new(Browser {
        library: RefCell::default(),
        heading,
        table,
        rows,
        headers,
        states,
        reload,
        loading: Cell::new(None),
        selected: Cell::new(0),
        thumbnail,
        count,
        no_tags,
        filename,
        tags,
        reset,
    });
    let weak = Rc::downgrade(&browser);
    browser.table.connect_row_selected(move |_, row| {
        if let (Some(b), Some(row)) = (weak.upgrade(), row) {
            b.details(b.rows.iter().position(|r| r == row).unwrap());
        }
    });
    for (key, button) in &browser.headers {
        let weak = Rc::downgrade(&browser);
        let key = *key;
        button.connect_clicked(move |_| {
            if let Some(b) = weak.upgrade() {
                b.library.borrow_mut().sort_by(key);
                b.show_folder(true);
            }
        });
    }
    for (i, chip) in browser.tags.iter().enumerate() {
        let weak = Rc::downgrade(&browser);
        chip.remove.connect_clicked(move |_| {
            if let Some(b) = weak.upgrade() {
                let id = b.selected.get();
                b.library.borrow_mut().removed[id][i] = true;
                b.details(id);
                b.tags
                    .iter()
                    .find(|t| t.pill.is_visible())
                    .map(|t| &t.remove)
                    .unwrap_or(&b.reset)
                    .grab_focus();
            }
        });
    }
    let weak = Rc::downgrade(&browser);
    browser.reset.connect_clicked(move |_| {
        if let Some(b) = weak.upgrade() {
            let id = b.selected.get();
            b.library.borrow_mut().removed[id] = [false; 3];
            b.details(id);
            b.tags[0].remove.grab_focus();
        }
    });
    for (list, other, offset) in [(&trips, &saved, 0), (&saved, &trips, 3)] {
        let other = other.downgrade();
        let b = browser.clone();
        list.connect_row_selected(move |list, row| {
            if let Some(row) = row {
                b.library.borrow_mut().folder = offset + row.index() as usize;
                if let Some(other) = other.upgrade() {
                    other.unselect_all();
                }
                b.show_folder(false);
            } else {
                // Both branches share a single selection.
                let current = b.library.borrow().folder;
                if let Some(index) = current.checked_sub(offset) {
                    if let Some(item) = list.row_at_index(index as i32) {
                        list.select_row(Some(&item));
                    }
                }
            }
        });
    }
    let target = trips.downgrade();
    let parents = [projects.downgrade(), branch.downgrade()];
    back.connect_clicked(move |_| {
        if let Some(list) = target.upgrade() {
            for section in parents.iter().filter_map(|s| s.upgrade()) {
                section.set_expanded(true);
            }
            let coast = list.row_at_index(0).unwrap();
            list.select_row(Some(&coast));
            coast.grab_focus();
        }
    });
    browser.show_folder(false);
    let weak = Rc::downgrade(&browser);
    let branches = [trips.downgrade(), saved.downgrade()];
    let tree = tree.downgrade();
    browser.reload.connect_clicked(move |button| {
        let Some(browser) = weak.upgrade() else {
            return;
        };
        if button.is_focus() {
            if let Some(row) = branches
                .iter()
                .find_map(|branch| branch.upgrade()?.selected_row())
                .filter(|row| row.is_mapped())
            {
                row.grab_focus();
            } else if let Some(tree) = tree.upgrade() {
                tree.child_focus(gtk::DirectionType::TabForward);
            }
        }
        browser.states.set_visible_child_name("loading");
        button.set_sensitive(false);
        let weak = weak.clone();
        let timer = glib::timeout_add_local_once(Duration::from_millis(1500), move || {
            if let Some(b) = weak.upgrade() {
                b.loading.take();
                b.show_folder(true);
            }
        });
        browser.loading.set(Some(timer));
    });
    page
}

#[cfg(test)]
pub fn verify(view: &gtk::ScrolledWindow) {
    use crate::find;
    let lists = find::<gtk::ListBox>(view.upcast_ref());
    let [trips, saved, files] = lists.as_slice() else {
        panic!("expected two branches and a table")
    };
    let states = find::<gtk::Stack>(view.upcast_ref()).pop().unwrap();
    let button = |name: &str| {
        find::<gtk::Button>(view.upcast_ref())
            .into_iter()
            .find(|b| b.label().as_deref() == Some(name))
            .unwrap_or_else(|| panic!("missing {name}"))
    };
    let choose = |list: &gtk::ListBox, index| list.select_row(list.row_at_index(index).as_ref());
    let coast = files.selected_row().unwrap();
    let remove = |name: &str| {
        let description = format!("Remove {name}");
        find::<gtk::Button>(view.upcast_ref())
            .into_iter()
            .find(|b| b.tooltip_text().as_deref() == Some(description.as_str()))
            .unwrap_or_else(|| panic!("missing {description}"))
    };
    let close = remove("Dusk");
    let pill = close.parent().unwrap();
    assert!(pill.is::<gtk::Box>());
    let text = find::<gtk::Label>(&pill)
        .into_iter()
        .find(|l| l.text() == "Dusk")
        .unwrap();
    assert_eq!(text.parent(), Some(pill.clone()));
    assert!(text.allocation().intersect(&close.allocation()).is_none());
    assert!(!text.activate());
    assert!(pill.is_visible());
    close.emit_clicked();
    assert!(!remove("Dusk").parent().unwrap().is_visible());
    button("Size").emit_clicked();
    assert_eq!(files.selected_row(), Some(coast.clone()));
    assert_eq!(coast.index(), 2);
    button("Size").emit_clicked();
    choose(files, 0);
    assert!(remove("Motion").parent().unwrap().is_visible());
    choose(saved, 0);
    assert!(trips.selected_row().is_none());
    files.select_row(Some(&coast));
    assert!(!remove("Dusk").parent().unwrap().is_visible());
    remove("Coast").emit_clicked();
    remove("Cover").emit_clicked();
    assert!(find::<gtk::Label>(view.upcast_ref())
        .iter()
        .any(|label| label.text() == "No tags" && label.is_visible()));
    button("Restore tags").emit_clicked();
    assert!(remove("Dusk").parent().unwrap().is_visible());
    let reload = button("Reload");
    reload.grab_focus();
    reload.emit_clicked();
    assert!(saved.selected_row().unwrap().is_focus());
    assert_eq!(states.visible_child_name().as_deref(), Some("loading"));
    let wait = glib::MainLoop::new(None, false);
    let finish = wait.clone();
    glib::timeout_add_local_once(Duration::from_millis(1550), move || finish.quit());
    wait.run();
    assert!(reload.is_sensitive());
    assert_eq!(files.selected_row(), Some(coast));
    assert_eq!(states.visible_child_name().as_deref(), Some("files"));
    reload.emit_clicked();
    assert_eq!(states.visible_child_name().as_deref(), Some("loading"));
    choose(saved, 1);
    assert!(reload.is_sensitive());
    assert_eq!(states.visible_child_name().as_deref(), Some("empty"));
    let sections = find::<gtk::Expander>(view.upcast_ref());
    sections[0].set_expanded(false);
    button("Browse Coast").emit_clicked();
    assert!(sections[0].is_expanded());
    assert_eq!(states.visible_child_name().as_deref(), Some("files"));
    assert_eq!(files.children().len(), 5);
}
