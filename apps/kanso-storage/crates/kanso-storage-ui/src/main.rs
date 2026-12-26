use gtk::{glib, prelude::*, DrawingArea, TreeIter, TreePath, TreeStore, TreeView};
use kanso_storage_core::*;
use kanso_ui::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

// Chart artwork only. Selection and text follow the current GTK palette.
const INKS: [(f64, f64, f64); 6] = [
    (0.24, 0.52, 0.88),
    (0.55, 0.41, 0.85),
    (0.12, 0.66, 0.60),
    (0.86, 0.53, 0.23),
    (0.84, 0.38, 0.51),
    (0.46, 0.56, 0.67),
];

fn tree_view() -> TreeView {
    let tree = styled(TreeView::new(), "storage-tree kanso-body");
    tree.set_headers_clickable(false);
    tree.set_enable_search(false);
    tree.set_tooltip_column(4);
    for (idx, title) in ["Name", "Size", "Share"].iter().enumerate() {
        let col = gtk::TreeViewColumn::new();
        col.set_title(title);
        col.set_expand(idx == 0);
        let text = gtk::CellRendererText::new();
        text.set_padding(6, 4);
        if idx == 0 {
            text.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            let icon = gtk::CellRendererPixbuf::new();
            gtk::prelude::TreeViewColumnExt::pack_start(&col, &icon, false);
            gtk::prelude::TreeViewColumnExt::add_attribute(&col, &icon, "icon-name", 5);
        } else {
            text.set_xalign(1.);
            col.set_alignment(1.);
        }
        gtk::prelude::TreeViewColumnExt::pack_start(&col, &text, true);
        gtk::prelude::TreeViewColumnExt::add_attribute(&col, &text, "text", idx as i32);
        tree.append_column(&col);
    }
    tree
}
fn horizontal_split(name: &str, position: i32) -> gtk::Paned {
    let pane = styled(
        gtk::Paned::new(gtk::Orientation::Horizontal),
        "storage-split",
    );
    pane.set_wide_handle(true);
    pane.set_position(position);
    if let Some(a) = pane.accessible() {
        a.set_name(name);
        a.set_description("Use Left and Right to resize the panes");
    }
    pane.connect_key_press_event(|pane, event| {
        use gtk::gdk::keys::constants as key;
        if !pane.is_focus() {
            return glib::Propagation::Proceed;
        }
        let delta = match event.keyval() {
            key::Left | key::KP_Left => -16,
            key::Right | key::KP_Right => 16,
            _ => return glib::Propagation::Proceed,
        };
        let dir = if pane.direction() == gtk::TextDirection::Rtl {
            -1
        } else {
            1
        };
        pane.set_position(
            (pane.position() + dir * delta).clamp(pane.min_position(), pane.max_position()),
        );
        glib::Propagation::Stop
    });
    pane
}

use clap::Parser;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

#[derive(Parser)]
#[command(about = "Explore disk usage by folder and file type")]
struct Args {
    /// Start in this folder or mounted volume
    folder: Option<PathBuf>,
    /// Check access and report capacity without opening GTK
    #[arg(long, alias = "dry-run")]
    check: bool,
    /// Scan without a display and print file totals
    #[arg(long)]
    summary: bool,
}

enum Update {
    Capacity(io::Result<kanso_drives::Volume>),
    Finished(io::Result<Index>),
}
// Keep the in-flight GTK model small. The completed index remains lazy.
const PREVIEW_LIMIT: usize = 4096;
struct Preview {
    store: TreeStore,
    rows: std::collections::HashMap<usize, TreeIter>,
}
impl Preview {
    fn new(tree: &TreeView, path: &Path) -> Self {
        let store = tree_store();
        let mut preview = Self {
            store,
            rows: Default::default(),
        };
        preview.append(0, 0, &path.to_string_lossy());
        tree.set_model(Some(&preview.store));
        preview
    }
    fn append(&mut self, id: usize, parent: usize, name: &str) {
        let tip = glib::markup_escape_text(name);
        let iter = self.store.insert_with_values(
            self.rows.get(&parent),
            None,
            &[
                (0, &name),
                (1, &"…"),
                (2, &"—"),
                (3, &(id as u32)),
                (4, &tip.as_str()),
                (5, &"folder-symbolic"),
            ],
        );
        self.rows.insert(id, iter);
    }
}
fn tree_store() -> TreeStore {
    let s = String::static_type();
    TreeStore::new(&[s, s, s, u32::static_type(), s, s])
}
struct Explorer {
    spinner: gtk::Spinner,
    data: RefCell<Index>,
    root: Cell<usize>,
    selected: Cell<usize>,
    types: Cell<bool>,
    tree: glib::WeakRef<TreeView>,
    map: DrawingArea,
    path: gtk::Label,
    up: gtk::Button,
    status: gtk::Label,
    stats: gtk::Label,
    bar: gtk::ProgressBar,
    remove: gtk::MenuButton,
    reveal: gtk::Button,
    protected: gtk::Button,
    stop: gtk::Button,
    location: RefCell<PathBuf>,
    cancel: RefCell<Arc<AtomicBool>>,
    tiles: RefCell<Vec<(usize, Rect)>>,
}

fn insert(store: &TreeStore, data: &Index, parent: Option<&TreeIter>, id: usize, used: u64) {
    let entry = &data.nodes[id];
    let percent = format!("{:.1}%", 100. * entry.bytes as f64 / used.max(1) as f64);
    let icon = if entry.kind.is_some() {
        "text-x-generic-symbolic"
    } else {
        "folder-symbolic"
    };
    let name = entry.name.to_string_lossy();
    let tip = glib::markup_escape_text(&data.path(id).to_string_lossy());
    let iter = store.insert_with_values(
        parent,
        None,
        &[
            (0, &name.as_ref()),
            (1, &size(entry.bytes)),
            (2, &percent),
            (3, &(id as u32)),
            (4, &tip.as_str()),
            (5, &icon),
        ],
    );
    if !entry.children.is_empty() {
        store.insert_with_values(Some(&iter), None, &[(3, &u32::MAX)]);
    }
}

fn authorized(
    path: &Path,
    progress: impl FnMut(Progress<'_>) -> io::Result<()>,
) -> io::Result<Index> {
    let mut child = std::process::Command::new("/usr/bin/pkexec")
        .arg("--disable-internal-agent")
        .arg("/usr/lib/kanso/kanso-storage-scan")
        .arg(path)
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let result = read_scan(
        path,
        io::BufReader::new(child.stdout.take().unwrap()),
        progress,
    );
    if !child.wait()?.success() {
        return Err(io::Error::other("Protected scan canceled or unavailable"));
    }
    result
}

impl Explorer {
    fn start(self: &Rc<Self>, path: PathBuf, admin: bool) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel
            .replace(cancel.clone())
            .store(true, Ordering::Relaxed);
        self.location.replace(path.clone());
        self.protected.hide();
        self.stop.show();
        self.spinner.show();
        self.spinner.start();
        self.remove.set_sensitive(false);
        let tree = self.tree.upgrade().unwrap();
        self.status.set_tooltip_text(None);
        self.status.set_text("Scanning…");
        if !admin {
            self.tree.upgrade().unwrap().set_model(gtk::TreeModel::NONE);
            self.tiles.borrow_mut().clear();
            self.map.queue_draw();
            let old = self.data.take();
            if !old.nodes.is_empty() {
                std::thread::spawn(move || drop(old));
            }
            self.up.set_sensitive(false);
            self.reveal.set_sensitive(false);
            self.path.set_text(&path.to_string_lossy());
            self.stats.set_text("Checking drive space…");
            self.bar.set_fraction(0.);
        }
        let mut preview = self
            .data
            .borrow()
            .nodes
            .is_empty()
            .then(|| Preview::new(&tree, &path));
        let mut remaining = if preview.is_some() { PREVIEW_LIMIT } else { 0 };
        let (folders, preview_rx) = std::sync::mpsc::channel();
        let (tx, rx) = std::sync::mpsc::channel();
        let count = Arc::new(AtomicUsize::new(0));
        let counter = count.clone();
        let interrupted = cancel.clone();
        std::thread::spawn(move || {
            let progress = |event: Progress<'_>| {
                counter.store(event.entries, Ordering::Relaxed);
                if remaining > 0 {
                    if let Some((parent, name)) = event.folder {
                        remaining -= 1;
                        let _ = folders.send((
                            event.entries - 1,
                            parent,
                            name.to_string_lossy().into_owned(),
                        ));
                    }
                }
                if interrupted.load(Ordering::Relaxed) {
                    Err(io::Error::other("Canceled"))
                } else {
                    Ok(())
                }
            };
            let usage = kanso_drives::usage(&path);
            let _ = tx.send(Update::Capacity(usage));
            let result = if admin {
                authorized(&path, progress)
            } else {
                scan(&path, progress)
            };
            let _ = tx.send(Update::Finished(result));
        });
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(60), move || {
            let Some(s) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !Arc::ptr_eq(&cancel, &s.cancel.borrow()) {
                return glib::ControlFlow::Break;
            }
            if let Some(preview) = preview.as_mut() {
                let first = preview.rows.len() == 1;
                for (id, parent, name) in preview_rx.try_iter().take(128) {
                    preview.append(id, parent, &name);
                }
                if first && preview.rows.len() > 1 {
                    tree.expand_row(&TreePath::from_string("0"), false);
                }
            }
            if cancel.load(Ordering::Relaxed) {
                s.status.set_text("Scan stopped");
                if s.data.borrow().nodes.is_empty() {
                    s.stats.set_text("Rescan to check drive space");
                }
            } else {
                match rx.try_recv() {
                    Ok(Update::Capacity(usage)) => {
                        if let Ok(v) = usage {
                            s.stats.set_text(&format!(
                                "{} used of {}  ·  {} available",
                                size(v.used),
                                size(v.capacity),
                                size(v.available)
                            ));
                            s.bar.set_fraction(v.used as f64 / v.capacity.max(1) as f64);
                        }
                        return glib::ControlFlow::Continue;
                    }
                    Ok(Update::Finished(result)) => match result {
                        Ok(data) => {
                            let summary = format!(
                                "{} files  ·  {} allocated  ·  {} skipped",
                                data.files,
                                size(data.nodes[0].bytes),
                                data.skipped
                            );
                            s.status.set_text(&summary);
                            let chosen = preview
                                .as_ref()
                                .and_then(|_| tree.selection().selected())
                                .and_then(|(m, it)| m.value(&it, 3).get::<u32>().ok());
                            let old = s.data.replace(data);
                            if !old.nodes.is_empty() {
                                std::thread::spawn(move || drop(old));
                            }
                            s.open(s.base());
                            if !s.types.get() {
                                if let Some(id) = chosen {
                                    s.select(id as usize);
                                }
                            }
                        }
                        Err(e) => s.status.set_text(&format!("Scan failed: {e}")),
                    },
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        s.status.set_text(&format!(
                            "Scanning…  {} entries",
                            count.load(Ordering::Relaxed)
                        ));
                        return glib::ControlFlow::Continue;
                    }
                    Err(_) => s.status.set_text("Scan interrupted"),
                }
            }
            if s.data.borrow().nodes.is_empty() {
                tree.set_model(gtk::TreeModel::NONE);
            }
            s.spinner.stop();
            s.update_removal();
            s.spinner.hide();
            s.stop.hide();
            if s.protected.is_sensitive()
                && (s.data.borrow().nodes.is_empty() || s.data.borrow().skipped != 0)
            {
                s.protected.show();
            }
            glib::ControlFlow::Break
        });
    }
    fn update_removal(&self) {
        self.remove.set_sensitive(
            !self.spinner.is_active()
                && self
                    .data
                    .borrow()
                    .nodes
                    .get(self.selected.get())
                    .is_some_and(|n| n.kind.is_some()),
        );
    }

    fn select_context_row(&self, tree: &TreeView, x: i32, y: i32) -> bool {
        let Some((Some(path), ..)) = tree.path_at_pos(x, y) else {
            return false;
        };
        tree.grab_focus();
        TreeViewExt::set_cursor(tree, &path, None::<&gtk::TreeViewColumn>, false);
        self.remove.is_sensitive() && tree.selection().path_is_selected(&path)
    }

    fn remove_selected(self: &Rc<Self>, action: Removal) {
        if !self.remove.is_sensitive() {
            return;
        }
        let id = self.selected.get();
        if matches!(action, Removal::Trash) {
            self.apply_removal(id, action);
            return;
        }
        let title = "Permanently delete this file?";
        let card = dialog::card(true);
        card.add(&label(title, "kanso-heading"));
        let path = self.data.borrow().path(id);
        let name = body(&path.to_string_lossy());
        name.set_max_width_chars(54);
        name.set_line_wrap(true);
        name.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
        card.add(&name);
        card.add(&body("This bypasses Trash and cannot be undone."));
        let buttons = row();
        buttons.set_halign(gtk::Align::End);
        let cancel = button("Cancel", Action::Secondary);
        let confirm = button("Delete Permanently", Action::Destructive);
        buttons.add(&cancel);
        buttons.add(&confirm);
        card.add(&buttons);
        let state = self.clone();
        let scan = self.cancel.borrow().clone();
        confirm.connect_clicked(move |_| {
            if Arc::ptr_eq(&scan, &state.cancel.borrow()) {
                state.apply_removal(id, action);
            }
        });
        dialog::present(
            self.remove.upcast_ref(),
            title,
            &card,
            &cancel,
            &confirm,
            true,
            cancel.upcast_ref(),
        );
    }

    fn apply_removal(self: &Rc<Self>, id: usize, action: Removal) {
        let result = self.data.borrow().remove_file(id, action);
        match result {
            Ok(()) => {
                let location = self.location.borrow().clone();
                self.start(location, false);
            }
            Err(error) => {
                self.status.set_text(&error);
                self.status.set_tooltip_text(Some(&error));
            }
        }
    }

    fn base(&self) -> usize {
        if self.types.get() {
            self.data.borrow().types
        } else {
            0
        }
    }
    fn open(&self, id: usize) {
        let data = self.data.borrow();
        if data.nodes.is_empty() || data.nodes[id].kind.is_some() {
            return;
        }
        let tree = self.tree.upgrade().unwrap();
        self.root.set(id);
        self.up.set_sensitive(id != self.base());
        let store = tree_store();
        insert(&store, &data, None, id, data.nodes[id].bytes);
        tree.set_model(Some(&store));
        let mut path = TreePath::from_string("0");
        let mut first = id;
        for _ in 0..5 {
            if data.nodes[first].children.is_empty() {
                break;
            }
            tree.expand_row(&path, false);
            first = data.nodes[first].children[0];
            path.append_index(0);
        }
        self.select(id);
        self.relayout();
    }
    fn select(&self, mut id: usize) {
        let data = self.data.borrow();
        let tree = self.tree.upgrade().unwrap();
        let mut chain = Vec::new();
        while id != self.root.get() {
            let p = data.parent(id, self.types.get());
            let Some(index) = data.nodes[p].children.iter().position(|&child| child == id) else {
                return;
            };
            chain.push(index as i32);
            id = p;
        }
        let mut path = TreePath::from_string("0");
        for i in chain.into_iter().rev() {
            tree.expand_row(&path, false);
            path.append_index(i);
        }
        TreeViewExt::set_cursor(&tree, &path, None::<&gtk::TreeViewColumn>, false);
        tree.scroll_to_cell(Some(&path), None::<&gtk::TreeViewColumn>, true, 0.5, 0.);
    }
    fn relayout(&self) {
        let data = self.data.borrow();
        if !data.nodes.is_empty() {
            self.tiles.replace(data.layout(
                self.root.get(),
                self.map.allocated_width().into(),
                self.map.allocated_height().into(),
            ));
            self.map.queue_draw();
        }
    }
    fn hit(&self, x: f64, y: f64) -> Option<usize> {
        self.tiles
            .borrow()
            .iter()
            .find(|(_, r)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)
            .map(|(i, _)| *i)
    }
    fn draw(&self, cr: &gtk::cairo::Context) {
        let data = self.data.borrow();
        let fg = self.map.style_context().color(self.map.state_flags());
        let selected = self.selected.get();
        let mut border = None;
        for &(id, r) in self.tiles.borrow().iter() {
            let mut ancestor = Some(id);
            while let Some(p) = ancestor {
                if p == selected {
                    break;
                }
                ancestor = (p != self.root.get()).then(|| data.parent(p, self.types.get()));
            }
            let (red, green, blue) = data.nodes[id]
                .kind
                .map(|k| INKS[k])
                .unwrap_or((0.42, 0.44, 0.48));
            // Dim unrelated blocks by changing brightness, keeping every fill opaque.
            let brightness = if ancestor.is_some() { 1.0 } else { 0.46 };
            let fill = gtk::cairo::LinearGradient::new(r.x, r.y, r.x + r.w, r.y + r.h);
            for (offset, shade) in [(0., brightness), (1., brightness * 0.76)] {
                fill.add_color_stop_rgb(offset, red * shade, green * shade, blue * shade);
            }
            let _ = cr.set_source(&fill);
            cr.rectangle(
                r.x + 0.5,
                r.y + 0.5,
                (r.w - 1.).max(0.25),
                (r.h - 1.).max(0.25),
            );
            let _ = cr.fill();
            if id == selected {
                border = Some(r);
            }
        }
        if let Some(r) = border {
            cr.set_source_rgba(fg.red(), fg.green(), fg.blue(), 1.);
            cr.set_line_width(2.);
            cr.rectangle(r.x, r.y, r.w.max(3.), r.h.max(3.));
            let _ = cr.stroke();
        }
    }
}

fn page(window: &gtk::Window, initial: PathBuf) -> (gtk::Box, Rc<Explorer>) {
    let page = column(12);
    page.set_margin_start(22);
    page.set_margin_end(22);
    page.set_margin_top(18);
    page.set_margin_bottom(16);
    let top = row();
    let drives = Dropdown::new(&[], "");
    for cell in drives.button.cells() {
        if let Ok(text) = cell.downcast::<gtk::CellRendererText>() {
            text.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        }
    }
    drives.set_width(190);
    let choose = icon_button("folder-open-symbolic", "Choose folder");
    let refresh = icon_button("view-refresh-symbolic", "Rescan and refresh drives");
    let stop = icon_button("process-stop-symbolic", "Stop scanning");
    stop.set_no_show_all(true);
    top.add(&icon("drive-harddisk-symbolic"));
    top.add(&drives.button);
    top.add(&choose);
    top.add(&refresh);
    top.add(&stop);
    let mode = segmented(&["Folders", "File types"], 0);
    // Keep the recessed track at its natural height beside the taller drive picker.
    mode.widget().set_valign(gtk::Align::Center);
    top.pack_end(mode.widget(), false, false, 0);
    page.add(&top);
    let usage = row();
    let stats = body("");
    let bar = styled(gtk::ProgressBar::new(), "ku-progress");
    bar.set_valign(gtk::Align::Center);
    usage.add(&stats);
    usage.pack_start(&bar, true, true, 0);
    page.add(&usage);
    let toolbar = row();
    let up = icon_button("go-up-symbolic", "Parent folder");
    let path = label("", "kanso-body-medium");
    path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    toolbar.add(&up);
    toolbar.pack_start(&path, true, true, 0);
    let reveal = icon_button("system-file-manager-symbolic", "Show in file manager");
    toolbar.add(&reveal);
    let menu = context_menu();
    let remove = icon_menu_button("user-trash-symbolic", "Remove selected file", &menu);
    toolbar.add(&remove);
    page.add(&toolbar);
    let pane = horizontal_split("Resize folder tree", 390);
    let tree = tree_view();
    // Keep names and sizes readable when the divider approaches the left edge.
    tree.connect_size_allocate(|tree, allocation| {
        tree.column(2)
            .unwrap()
            .set_visible(allocation.width() >= 350);
    });
    let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    style_scroll(&scroll);
    scroll.add(&tree);
    scroll.set_width_request(260);
    pane.pack1(&scroll, false, false);
    let map = DrawingArea::new();
    map.set_width_request(170);
    map.set_has_tooltip(true);
    map.add_events(gtk::gdk::EventMask::BUTTON_PRESS_MASK);
    let overlay = gtk::Overlay::new();
    overlay.add(&map);
    let spinner = gtk::Spinner::new();
    spinner.set_size_request(40, 40);
    spinner.set_halign(gtk::Align::Center);
    spinner.set_valign(gtk::Align::Center);
    spinner.set_no_show_all(true);
    overlay.add_overlay(&spinner);
    pane.pack2(&overlay, true, false);
    pane.set_height_request(354);
    page.pack_start(&pane, true, true, 0);
    let legend = row();
    legend.set_halign(gtk::Align::Center);
    for (ext, (r, g, b)) in TYPES.into_iter().zip(INKS) {
        let item = row();
        item.set_spacing(4);
        let dot = DrawingArea::new();
        dot.set_width_request(10);
        dot.connect_draw(move |area, cr| {
            cr.set_source_rgb(r, g, b);
            cr.arc(
                5.,
                area.allocated_height() as f64 / 2.,
                4.,
                0.,
                std::f64::consts::TAU,
            );
            let _ = cr.fill();
            glib::Propagation::Proceed
        });
        item.add(&dot);
        item.add(&label(ext, "kanso-caption ku-muted"));
        legend.add(&item);
    }
    page.add(&legend);
    let footer = row();
    let status = label("", "kanso-body ku-muted");
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let protected = button("Include protected files", Action::Secondary);
    protected.set_tooltip_text(Some("Authorize a read-only scan of this drive"));
    protected.set_no_show_all(true);
    footer.set_height_request(42);
    footer.pack_start(&status, true, true, 0);
    footer.add(&protected);
    page.add(&footer);
    let state = Rc::new(Explorer {
        spinner,
        data: Default::default(),
        root: Cell::new(0),
        selected: Cell::new(0),
        types: Cell::new(false),
        tree: tree.downgrade(),
        map: map.clone(),
        path,
        up: up.clone(),
        status,
        stats,
        bar,
        remove,
        reveal: reveal.clone(),
        protected: protected.clone(),
        stop: stop.clone(),
        location: RefCell::new(initial.clone()),
        cancel: Default::default(),
        tiles: Default::default(),
    });
    let s = state.clone();
    tree.connect_test_expand_row(move |t, iter, _| {
        let store = t.model().unwrap().downcast::<TreeStore>().unwrap();
        if let Some(placeholder) = store.iter_children(Some(iter)) {
            if store.value(&placeholder, 3).get::<u32>().unwrap() == u32::MAX {
                let id = store.value(iter, 3).get::<u32>().unwrap() as usize;
                let data = s.data.borrow();
                for &i in &data.nodes[id].children {
                    insert(&store, &data, Some(iter), i, data.nodes[s.root.get()].bytes);
                }
                store.remove(&placeholder);
            }
        }
        glib::Propagation::Proceed
    });
    let s = state.clone();
    for (title, action) in [
        ("Move to Trash", Removal::Trash),
        ("Delete Permanently…", Removal::Permanent),
    ] {
        let weak = Rc::downgrade(&state);
        append_command(&menu, title, move || {
            if let Some(state) = weak.upgrade() {
                state.remove_selected(action);
            }
        });
    }
    let row_menu = menu.clone();
    let weak = Rc::downgrade(&state);
    tree.connect_button_press_event(move |tree, event| {
        if event.button() != 3 || event.window() != tree.bin_window() {
            return glib::Propagation::Proceed;
        }
        let (x, y) = event.position();
        if weak
            .upgrade()
            .is_some_and(|s| s.select_context_row(tree, x as i32, y as i32))
        {
            row_menu.popup_at_pointer(Some(event));
        }
        glib::Propagation::Stop
    });
    let keyboard_menu = menu.clone();
    let weak = Rc::downgrade(&state);
    tree.connect_popup_menu(move |tree| {
        use gtk::gdk::Gravity;
        if !weak.upgrade().is_some_and(|s| s.remove.is_sensitive()) {
            return false;
        }
        let (Some(window), (Some(path), _)) = (tree.bin_window(), TreeViewExt::cursor(tree)) else {
            return false;
        };
        let rect = tree.cell_area(Some(&path), tree.column(0).as_ref());
        keyboard_menu.popup_at_rect(
            &window,
            &rect,
            Gravity::SouthWest,
            Gravity::NorthWest,
            gtk::current_event().as_ref(),
        );
        true
    });
    let weak = Rc::downgrade(&state);
    tree.connect_key_press_event(move |_, event| {
        use gtk::gdk::{keys::constants::Delete, ModifierType};
        let mods = event.state() & gtk::accelerator_get_default_mod_mask();
        if event.keyval() == Delete && (mods.is_empty() || mods == ModifierType::SHIFT_MASK) {
            if let Some(state) = weak.upgrade() {
                state.remove_selected(if mods.is_empty() {
                    Removal::Trash
                } else {
                    Removal::Permanent
                });
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    tree.selection().connect_changed(move |sel| {
        s.remove.set_sensitive(false);
        if let Some((model, iter)) = sel.selected() {
            let id = model.value(&iter, 3).get::<u32>().unwrap() as usize;
            let data = s.data.borrow();
            let Some(item) = data.nodes.get(id) else {
                return;
            };
            s.selected.set(id);
            s.update_removal();
            s.reveal.set_sensitive(data.physical(id));
            let text = format!("{}  ·  {}", data.path(id).display(), size(item.bytes));
            s.path.set_text(&text);
            s.path.set_tooltip_text(Some(&text));
            s.map.queue_draw();
        }
    });
    let weak = Rc::downgrade(&state);
    reveal.connect_clicked(move |_| {
        if let Some(s) = weak.upgrade() {
            let data = s.data.borrow();
            let id = s.selected.get();
            let mut folder = data.path(id);
            if data.nodes[id].kind.is_some() {
                folder.pop();
            }
            let uri = gtk::gio::File::for_path(folder).uri();
            if let Err(e) =
                gtk::gio::AppInfo::launch_default_for_uri(&uri, None::<&gtk::gio::AppLaunchContext>)
            {
                s.status.set_text(&e.to_string());
            }
        }
    });
    let weak = Rc::downgrade(&state);
    map.connect_size_allocate(move |_, _| {
        if let Some(s) = weak.upgrade() {
            s.relayout();
        }
    });
    let s = state.clone();
    tree.connect_row_activated(move |tree, path, _| {
        let model = tree.model().unwrap();
        let iter = model.iter(path).unwrap();
        s.open(model.value(&iter, 3).get::<u32>().unwrap() as usize);
    });
    let weak = Rc::downgrade(&state);
    up.connect_clicked(move |_| {
        if let Some(s) = weak.upgrade() {
            let parent = s.data.borrow().parent(s.root.get(), s.types.get());
            s.open(parent);
        }
    });
    let weak = Rc::downgrade(&state);
    map.connect_draw(move |_, cr| {
        if let Some(s) = weak.upgrade() {
            s.draw(cr);
        }
        glib::Propagation::Proceed
    });
    let weak = Rc::downgrade(&state);
    map.connect_query_tooltip(move |_, x, y, _, tip| {
        let Some(s) = weak.upgrade() else {
            return false;
        };
        let Some(id) = s.hit(x.into(), y.into()) else {
            return false;
        };
        let data = s.data.borrow();
        let hint = if data.nodes[id].kind.is_none() {
            "\nDouble-click to zoom"
        } else {
            ""
        };
        tip.set_text(Some(&format!(
            "{} · {}{hint}",
            data.path(id).display(),
            size(data.nodes[id].bytes)
        )));
        true
    });
    let weak = Rc::downgrade(&state);
    map.connect_button_press_event(move |_, event| {
        if matches!(event.button(), 1 | 3) {
            if let Some(s) = weak.upgrade() {
                let (x, y) = event.position();
                if let Some(id) = s.hit(x, y) {
                    if event.button() == 1
                        && event.event_type() == gtk::gdk::EventType::DoubleButtonPress
                    {
                        s.open(id);
                    } else {
                        s.select(id);
                        if let Some(tree) = s.tree.upgrade() {
                            tree.grab_focus();
                        }
                        if event.button() == 3 && s.selected.get() == id && s.remove.is_sensitive()
                        {
                            menu.popup_at_pointer(Some(event));
                            return glib::Propagation::Stop;
                        }
                    }
                }
            }
        }
        glib::Propagation::Proceed
    });
    let s = state.clone();
    mode.connect_changed(move |i| {
        s.types.set(i == 1);
        s.open(s.base());
    });
    let weak = Rc::downgrade(&state);
    stop.connect_clicked(move |_| {
        if let Some(s) = weak.upgrade() {
            s.cancel.borrow().store(true, Ordering::Relaxed);
        }
    });
    let weak = Rc::downgrade(&state);
    protected.connect_clicked(move |_| {
        if let Some(s) = weak.upgrade() {
            let path = s.location.borrow().clone();
            s.start(path, true);
        }
    });
    let volumes = Rc::new(RefCell::new(Vec::<PathBuf>::new()));
    let list = volumes.clone();
    let s = state.clone();
    drives.connect_selected(move |i, _| {
        if let Some(p) = list.borrow().get(i) {
            s.protected.set_sensitive(true);
            s.start(p.clone(), false);
        }
    });
    let s = state.clone();
    let reload = Rc::new(move |path: PathBuf| {
        let disks = kanso_drives::volumes().unwrap_or_default();
        let names: Vec<_> = disks.iter().map(|v| v.name()).collect();
        let selected = disks.iter().position(|v| v.path == path);
        s.protected.set_sensitive(selected.is_some());
        drives.set_options(
            &names,
            &selected
                .map(|i| names[i].clone())
                .unwrap_or_else(|| path.display().to_string()),
        );
        volumes.replace(disks.into_iter().map(|v| v.path).collect());
        s.start(path, false);
    });
    let update = reload.clone();
    let s = state.clone();
    refresh.connect_clicked(move |_| {
        let path = s.location.borrow().clone();
        update(path);
    });
    let parent = window.downgrade();
    let update = reload.clone();
    choose.connect_clicked(move |_| {
        if let Some(w) = parent.upgrade() {
            let picker = file_picker::open(&w, "Analyze folder", "Analyze");
            picker.set_action(gtk::FileChooserAction::SelectFolder);
            let update = update.clone();
            file_picker::present(&picker, move |paths| update(paths[0].clone()));
        }
    });
    reload(initial);
    (page, state)
}

fn main() -> Result<(), std::boxed::Box<dyn std::error::Error>> {
    let args = Args::parse();
    let path = args
        .folder
        .unwrap_or_else(|| PathBuf::from("/"))
        .canonicalize()?;
    if !path.is_dir() {
        return Err("Choose a directory".into());
    }
    if args.check {
        let v = kanso_drives::usage(&path)?;
        println!("{} · {} available", v.name(), size(v.available));
        return Ok(());
    }
    if args.summary {
        let idx = scan(&path, |_| Ok(()))?;
        println!(
            "{} files · {} allocated · {} skipped",
            idx.files,
            size(idx.nodes[0].bytes),
            idx.skipped
        );
        return Ok(());
    }
    file_picker::enable_portal();
    gtk::init()?;
    glib::set_application_name("Kanso Storage");
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title("Kanso Storage");
    window.set_icon_name(Some("drive-harddisk"));
    window.set_default_size(1000, 680);
    let _style = foundation::initialize(&window, include_str!("storage.css"));
    let (content, explorer) = page(&window, path);
    let overlay = gtk::Overlay::new();
    overlay.add(&content);
    window.add(&overlay);
    window.connect_destroy(move |_| {
        explorer.cancel.borrow().store(true, Ordering::Relaxed);
        gtk::main_quit();
    });
    window.show_all();
    gtk::main();
    Ok(())
}

#[test]
#[ignore = "requires isolated GTK"]
fn linked_tree_and_map() {
    foundation::assert_isolated_session();
    gtk::init().unwrap();
    let root = glib::home_dir().join("Storage test");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("sub/photo.jpg"), vec![1; 16384]).unwrap();
    std::fs::write(root.join("clip.mkv"), vec![1; 65536]).unwrap();
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    let _style = foundation::initialize(&window, include_str!("storage.css"));
    let (content, s) = page(&window, root.clone());
    let overlay = gtk::Overlay::new();
    overlay.add(&content);
    window.add(&overlay);
    window.set_default_size(850, 650);
    window.show_all();
    assert!(s.spinner.is_active() && s.spinner.is_visible());
    let initial = s.tree.upgrade().unwrap().model().unwrap();
    assert_eq!(
        initial
            .value(&initial.iter_first().unwrap(), 0)
            .get::<String>()
            .unwrap(),
        root.to_string_lossy()
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    let tree = s.tree.upgrade().unwrap();
    while initial.iter_n_children(initial.iter_first().as_ref()) == 0 {
        assert!(std::time::Instant::now() < deadline);
        gtk::main_iteration_do(false);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(s.spinner.is_active());
    tree.selection().select_path(&TreePath::from_string("0:0"));
    while s.data.borrow().files != 2 {
        assert!(std::time::Instant::now() < deadline);
        gtk::main_iteration_do(false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!s.spinner.is_active() && !s.spinner.is_visible());
    let toolbar = content.children()[0]
        .clone()
        .downcast::<gtk::Box>()
        .unwrap();
    let well = toolbar
        .children()
        .into_iter()
        .find(|w| w.style_context().has_class("ku-segmented"))
        .unwrap()
        .downcast::<gtk::Box>()
        .unwrap();
    let strip = well.children()[0].clone();
    let (_, top) = strip.translate_coordinates(&well, 0, 0).unwrap();
    let bottom = well.allocated_height() - strip.allocated_height() - top;
    assert_eq!(top, bottom, "uneven Storage switch insets");
    assert_eq!(initial.iter_n_children(initial.iter_first().as_ref()), 1);
    assert_eq!(s.data.borrow().path(s.selected.get()), root.join("sub"));
    for mode in [false, true] {
        s.types.set(mode);
        s.open(s.base());
        tree.collapse_all();
        let tiles = s.tiles.borrow().clone();
        assert_eq!(tiles.len(), 2);
        s.select(tiles[0].0);
        let mut surface = gtk::cairo::ImageSurface::create(
            gtk::cairo::Format::ARgb32,
            s.map.allocated_width(),
            s.map.allocated_height(),
        )
        .unwrap();
        s.draw(&gtk::cairo::Context::new(&surface).unwrap());
        let stride = surface.stride() as usize;
        let pixels = surface.data().unwrap();
        for (id, r) in tiles {
            let pixel = (r.y + r.h / 2.) as usize * stride + (r.x + r.w / 2.) as usize * 4;
            assert_eq!(pixels[pixel + 3], 255, "transparent treemap block");
            assert_eq!(s.hit(r.x + r.w * 0.5, r.y + r.h * 0.5), Some(id));
            s.select(id);
            assert_eq!(s.selected.get(), id);
            assert!(s
                .path
                .text()
                .contains(&*s.data.borrow().path(id).to_string_lossy()));
        }
    }
    s.types.set(false);
    s.open(0);
    let dir = s
        .data
        .borrow()
        .nodes
        .iter()
        .position(|n| n.name == "sub")
        .unwrap();
    s.open(dir);
    assert_eq!(s.tiles.borrow().len(), 1);
    s.up.emit_clicked();
    assert_eq!(s.root.get(), 0);
    assert!(!s.remove.is_sensitive());
    let select_clip = || {
        let row = |path: &str| {
            tree.cell_area(Some(&TreePath::from_string(path)), tree.column(0).as_ref())
        };
        let folder = row("0:1");
        assert!(!s.select_context_row(&tree, folder.x() + 2, folder.y() + 2));
        let clip = row("0:0");
        assert!(s.select_context_row(&tree, clip.x() + 2, clip.y() + 2));
        assert_eq!(
            s.data.borrow().path(s.selected.get()),
            root.join("clip.mkv")
        );
        assert!(!s.select_context_row(&tree, 5, tree.allocated_height() + 10));
    };
    let wait = || {
        while s.spinner.is_active() || !content.is_sensitive() {
            assert!(std::time::Instant::now() < deadline);
            gtk::main_iteration_do(false);
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
    select_clip();
    let activate = |title: &str| {
        let menu = s.remove.popup().unwrap();
        let item = menu
            .children()
            .into_iter()
            .filter_map(|child| child.downcast::<gtk::MenuItem>().ok())
            .find(|item| item.label().as_deref() == Some(title))
            .unwrap();
        item.emit_by_name::<()>("activate", &[]);
    };
    for accept in [false, true] {
        activate("Delete Permanently…");
        let modal = gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Window>().ok())
            .find(|w| w.is_modal())
            .unwrap();
        let cancel = modal
            .default_widget()
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        assert_eq!(cancel.label().as_deref(), Some("Cancel"));
        let buttons = cancel.parent().unwrap().downcast::<gtk::Box>().unwrap();
        if accept {
            buttons.children()[1]
                .clone()
                .downcast::<gtk::Button>()
                .unwrap()
                .emit_clicked();
        } else {
            cancel.emit_clicked();
        }
        wait();
        assert_eq!(root.join("clip.mkv").exists(), !accept);
    }
    assert_eq!(s.data.borrow().files, 1);
    s.types.set(true);
    s.open(s.base());
    let photo = s
        .data
        .borrow()
        .nodes
        .iter()
        .position(|n| n.name == "photo.jpg")
        .unwrap();
    s.select(photo);
    let trash = glib::user_data_dir().join("Trash");
    std::fs::create_dir_all(trash.parent().unwrap()).unwrap();
    std::fs::write(&trash, "blocked").unwrap();
    activate("Move to Trash");
    assert!(root.join("sub/photo.jpg").is_file());
    assert!(s.status.text().contains("Trash"));
    std::fs::remove_file(&trash).unwrap();
    activate("Move to Trash");
    wait();
    assert_eq!(s.data.borrow().files, 0);
    assert!(trash.join("info/photo.jpg.trashinfo").is_file());
    std::fs::rename(trash.join("files/photo.jpg"), root.join("sub/photo.jpg")).unwrap();
    assert_eq!(
        std::fs::read(root.join("sub/photo.jpg")).unwrap(),
        vec![1; 16384]
    );
    s.start(root, false);
    s.stop.emit_clicked();
    while s.spinner.is_active() {
        assert!(std::time::Instant::now() < deadline);
        gtk::main_iteration_do(false);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(tree.model().is_none());
    window.hide();
}
