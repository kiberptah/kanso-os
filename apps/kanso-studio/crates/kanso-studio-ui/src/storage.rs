//! Explore simulated drives without touching the user's filesystem.
use gtk::{glib, prelude::*, DrawingArea, TreeIter, TreePath, TreeStore, TreeView};
use kanso_studio_core::storage::*;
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

struct Explorer {
    data: RefCell<Vec<Entry>>,
    paths: RefCell<Vec<Option<TreePath>>>,
    root: Cell<usize>,
    selected: Cell<usize>,
    tree: glib::WeakRef<TreeView>,
    map: DrawingArea,
    path: gtk::Label,
    up: gtk::Button,
    bar: gtk::ProgressBar,
    stats: gtk::Label,
}

fn insert(
    store: &TreeStore,
    data: &[Entry],
    paths: &mut [Option<TreePath>],
    parent: Option<&TreeIter>,
    id: usize,
    used: u32,
) {
    let entry = &data[id];
    let percent = format!("{:.1}%", 100. * entry.mb as f64 / used as f64);
    let icon = if entry.kind.is_some() {
        "text-x-generic-symbolic"
    } else {
        "folder-symbolic"
    };
    let iter = store.insert_with_values(
        parent,
        None,
        &[
            (0, &entry.name()),
            (1, &entry.size()),
            (2, &percent),
            (3, &(id as u32)),
            (4, &entry.path),
            (5, &icon),
        ],
    );
    paths[id] = store.path(&iter);
    for &child in &entry.children {
        insert(store, data, paths, Some(&iter), child, used);
    }
}

impl Explorer {
    fn load(&self, drive: usize, mode: bool) {
        let data = sample(drive, mode);
        let capacity = DRIVES[drive].2;
        let used = data[0].mb as f64 / 1000.;
        self.stats.set_text(&format!(
            "{used:.0} GB of {capacity} GB used  ·  {:.0} GB free",
            capacity as f64 - used
        ));
        self.bar.set_fraction(used / capacity as f64);
        self.data.replace(data);
        self.open(0);
    }

    fn open(&self, id: usize) {
        let Some(tree) = self.tree.upgrade() else {
            return;
        };
        let data = self.data.borrow();
        if data[id].kind.is_some() {
            return;
        }
        self.root.set(id);
        self.up.set_sensitive(data[id].parent.is_some());
        let s = String::static_type();
        let store = TreeStore::new(&[s, s, s, u32::static_type(), s, s]);
        let mut paths = vec![None; data.len()];
        insert(&store, &data, &mut paths, None, id, data[id].mb);
        tree.set_model(Some(&store));
        // Show a real file immediately, leaving sibling branches collapsed.
        let mut first = id;
        while let Some(&child) = data[first].children.first() {
            tree.expand_row(paths[first].as_ref().unwrap(), false);
            first = child;
        }
        self.paths.replace(paths);
        self.select(id);
    }

    fn select(&self, id: usize) {
        let Some(tree) = self.tree.upgrade() else {
            return;
        };
        let paths = self.paths.borrow();
        let Some(path) = &paths[id] else { return };
        tree.expand_to_path(path);
        TreeViewExt::set_cursor(&tree, path, None::<&gtk::TreeViewColumn>, false);
        tree.scroll_to_cell(Some(path), None::<&gtk::TreeViewColumn>, true, 0.5, 0.);
    }

    fn tiles(&self) -> Vec<(usize, Rect)> {
        layout(
            &self.data.borrow(),
            self.root.get(),
            Rect {
                x: 0.,
                y: 0.,
                w: self.map.allocated_width().into(),
                h: self.map.allocated_height().into(),
            },
        )
    }

    fn hit(&self, x: f64, y: f64) -> Option<usize> {
        self.tiles()
            .into_iter()
            .find(|(_, r)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)
            .map(|(id, _)| id)
    }

    fn draw(&self, cr: &gtk::cairo::Context) {
        let data = self.data.borrow();
        let fg = self.map.style_context().color(self.map.state_flags());
        let selected = self.selected.get();
        let mut border = None;
        for (id, r) in self.tiles() {
            let mut ancestor = Some(id);
            while let Some(p) = ancestor {
                if p == selected {
                    break;
                }
                ancestor = data[p].parent;
            }
            let (red, green, blue) = INKS[data[id].kind.unwrap()];
            let alpha = if ancestor.is_some() { 0.94 } else { 0.36 };
            let fill = gtk::cairo::LinearGradient::new(r.x, r.y, r.x + r.w, r.y + r.h);
            fill.add_color_stop_rgba(0., red, green, blue, alpha);
            fill.add_color_stop_rgba(1., red, green, blue, alpha * 0.58);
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

pub fn page() -> gtk::Box {
    let page = column(10);
    let top = row();
    let drives = menu(&DRIVES.map(|d| d.0));
    top.add(&icon("drive-harddisk-symbolic"));
    top.add(&drives);
    top.pack_start(&supporting("Sample data"), true, true, 0);
    let mode = segmented(&["Folders", "File types"], 0);
    top.add(mode.widget());
    page.add(&top);
    let usage = row();
    let bar = styled(gtk::ProgressBar::new(), "ku-progress");
    let stats = body("");
    usage.add(&stats);
    usage.pack_start(&bar, true, true, 0);
    page.add(&usage);
    let toolbar = row();
    let up = icon_button("go-up-symbolic", "Parent folder");
    let path = label("", "kanso-body-medium");
    path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    toolbar.add(&up);
    toolbar.pack_start(&path, true, true, 0);
    page.add(&toolbar);
    let pane = crate::windows::horizontal_split("Resize folder tree", 390);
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
    pane.pack2(&map, true, false);
    pane.set_height_request(354);
    page.pack_start(&pane, true, true, 0);
    let legend = row();
    legend.set_halign(gtk::Align::Center);
    for ((_, ext), (r, g, b)) in TYPES.into_iter().zip(INKS) {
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
        item.add(&label(&format!(".{ext}"), "kanso-caption ku-muted"));
        legend.add(&item);
    }
    page.add(&legend);
    let state = Rc::new(Explorer {
        data: Default::default(),
        paths: Default::default(),
        root: Cell::new(0),
        selected: Cell::new(0),
        tree: tree.downgrade(),
        map: map.clone(),
        path,
        up: up.clone(),
        bar,
        stats,
    });
    let s = state.clone();
    tree.selection().connect_changed(move |sel| {
        if let Some((model, iter)) = sel.selected() {
            let id = model.value(&iter, 3).get::<u32>().unwrap() as usize;
            s.selected.set(id);
            let data = s.data.borrow();
            let item = &data[id];
            let text = format!("{}  ·  {}", item.path, item.size());
            s.path.set_text(&text);
            s.path.set_tooltip_text(Some(&text));
            s.map.queue_draw();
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
            let parent = s.data.borrow()[s.root.get()].parent;
            if let Some(id) = parent {
                s.open(id);
            }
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
        tip.set_text(Some(&format!("{} · {}", data[id].path, data[id].size())));
        true
    });
    let weak = Rc::downgrade(&state);
    map.connect_button_press_event(move |_, event| {
        if event.button() == 1 {
            if let Some(s) = weak.upgrade() {
                let (x, y) = event.position();
                if let Some(id) = s.hit(x, y) {
                    s.select(id);
                }
            }
        }
        glib::Propagation::Proceed
    });
    state.load(0, false);
    let types = Rc::new(Cell::new(false));
    let current = types.clone();
    let s = state.clone();
    drives.connect_changed(move |combo| {
        if let Some(i) = combo.active() {
            s.load(i as usize, current.get());
        }
    });
    mode.connect_changed(move |i| {
        types.set(i == 1);
        state.load(drives.active().unwrap_or_default() as usize, types.get());
    });
    page
}

#[cfg(test)]
pub fn verify(view: &gtk::ScrolledWindow) {
    use crate::find;
    let tree = find::<TreeView>(view.upcast_ref()).pop().unwrap();
    let pane = find::<gtk::Paned>(view.upcast_ref()).pop().unwrap();
    assert_eq!(pane.orientation(), gtk::Orientation::Horizontal);
    assert!(tree.is_ancestor(&pane.child1().unwrap()));
    assert!(pane.child2().unwrap().is::<DrawingArea>());
    assert_eq!(
        pane.child1().unwrap().allocated_height(),
        pane.child2().unwrap().allocated_height()
    );
    let drives = find::<gtk::ComboBoxText>(view.upcast_ref()).pop().unwrap();
    let selected = || {
        let (model, iter) = tree.selection().selected().unwrap();
        model.value(&iter, 4).get::<String>().unwrap()
    };
    assert_eq!(selected(), "/");
    let child = TreePath::from_string("0:0");
    tree.row_activated(&child, &tree.column(0).unwrap());
    assert_eq!(selected(), "/home");
    let up = find::<gtk::Button>(view.upcast_ref())
        .into_iter()
        .find(|b| b.tooltip_text().as_deref() == Some("Parent folder"))
        .unwrap();
    up.emit_clicked();
    assert_eq!(selected(), "/");
    for (i, drive) in DRIVES.iter().enumerate() {
        drives.set_active(Some(i as u32));
        assert_eq!(selected(), drive.1);
    }
    find::<gtk::RadioButton>(view.upcast_ref())[1].set_active(true);
    assert_eq!(
        tree.model()
            .unwrap()
            .iter_n_children(tree.model().unwrap().iter_first().as_ref()),
        5
    );
}
