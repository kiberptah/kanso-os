//! Two independent navigation controls over a local file sample.
use gtk::{glib, prelude::*};
use kanso_ui::*;
use std::{cell::Cell, rc::Rc};

const FILES: [(&str, &str, &str); 9] = [
    ("image-x-generic-symbolic", "Coast.jpg", "4.2 MB"),
    ("x-office-document-symbolic", "Project brief.pdf", "860 KB"),
    ("audio-x-generic-symbolic", "Field notes.wav", "12 MB"),
    ("x-office-spreadsheet-symbolic", "Budget.ods", "46 KB"),
    ("video-x-generic-symbolic", "Sunrise.mp4", "28 MB"),
    ("text-x-generic-symbolic", "Reading list.txt", "8 KB"),
    ("font-x-generic-symbolic", "Studio.otf", "240 KB"),
    ("package-x-generic-symbolic", "Archive.zip", "16 MB"),
    ("image-x-generic-symbolic", "Garden.png", "3.6 MB"),
];
const GROUPS: [&[usize]; 3] = [&[0, 1, 2, 3, 4, 5], &[1, 3, 5], &[6, 7, 0, 8]];

fn populate(grid: &gtk::Grid, group: usize, view: usize) {
    for child in grid.children() {
        grid.remove(&child);
    }
    let columns = [1, 2, 3][view];
    for (i, &index) in GROUPS[group].iter().enumerate() {
        let (symbol, name, size) = FILES[index];
        let item = if view == 2 { column(4) } else { row() };
        item.set_hexpand(true);
        let glyph = icon(symbol);
        glyph.set_pixel_size([20, 28, 34][view]);
        let title = label(name, "kanso-body");
        title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let detail = supporting(size);
        if view == 0 {
            item.set_height_request(40);
            item.add(&glyph);
            item.pack_start(&title, true, true, 0);
            item.add(&detail);
        } else {
            item.style_context().add_class("file-tile");
            item.add(&glyph);
            let text = column(3);
            if view == 2 {
                title.set_xalign(0.5);
                detail.set_xalign(0.5);
            }
            text.add(&title);
            text.add(&detail);
            item.add(&text);
        }
        grid.attach(&item, i as i32 % columns, i as i32 / columns, 1, 1);
    }
    grid.show_all();
}

// Paint below the native radio labels so movement never changes hit targets.
pub(super) fn sliding_face(strip: &gtk::Box) {
    let count = strip.children().len() as f64;
    let pos = Rc::new(Cell::new(0.0_f64));
    let current = pos.clone();
    strip.connect_draw(move |strip, cr| {
        let style = strip.style_context();
        let width = f64::from(strip.allocated_width()) / count;
        let index = if strip.direction() == gtk::TextDirection::Rtl {
            count - 1. - current.get()
        } else {
            current.get()
        };
        style.save();
        style.add_class("segment-face");
        gtk::render_background(
            &style,
            cr,
            (width * index).round(),
            0.,
            width.round(),
            f64::from(strip.allocated_height()) - 1.,
        );
        style.restore();
        glib::Propagation::Proceed
    });
    let generation = Rc::new(Cell::new(0));
    for (i, child) in strip.children().into_iter().enumerate() {
        let b = child.downcast::<gtk::RadioButton>().unwrap();
        let pos = pos.clone();
        let generation = generation.clone();
        b.connect_toggled(move |button| {
            if !button.is_active() {
                return;
            }
            let Some(strip) = button.parent() else { return };
            let id = generation.get() + 1;
            generation.set(id);
            let end = i as f64;
            if !strip.is_mapped()
                || !strip
                    .settings()
                    .is_some_and(|s| s.is_gtk_enable_animations())
            {
                pos.set(end);
                strip.queue_draw();
                return;
            }
            let start = pos.get();
            let pos = pos.clone();
            let generation = generation.clone();
            let first = Cell::new(None);
            strip.add_tick_callback(move |strip, clock| {
                if generation.get() != id {
                    return glib::ControlFlow::Break;
                }
                let now = clock.frame_time();
                let origin = first.get().unwrap_or(now);
                first.set(Some(origin));
                let t = ((now - origin) as f64 / 170_000.).min(1.);
                pos.set(end + (start - end) * (1. - t).powi(3));
                strip.queue_draw();
                if t < 1. {
                    glib::ControlFlow::Continue
                } else {
                    glib::ControlFlow::Break
                }
            });
        });
    }
}

pub fn page() -> gtk::Box {
    let page = column(SECTION);
    let tabs = styled(row(), "file-tabs");
    tabs.set_spacing(4);
    let views = styled(row(), "file-views");
    views.set_homogeneous(true);
    views.set_spacing(0);
    let grid = gtk::Grid::new();
    grid.set_column_homogeneous(true);
    grid.set_column_spacing(12);
    grid.set_row_spacing(8);
    let title = label("", "kanso-subtitle");
    let group = Rc::new(Cell::new(0));
    let view = Rc::new(Cell::new(0));
    let names = ["Recent", "Starred", "Downloads"];
    for (strip, labels, selected) in [
        (&tabs, names, &group),
        (&views, ["List", "Tiles", "Grid"], &view),
    ] {
        let first = gtk::RadioButton::with_label(labels[0]);
        for (i, text) in labels.into_iter().enumerate() {
            let b = if i == 0 {
                first.clone()
            } else {
                gtk::RadioButton::with_label_from_widget(&first, text)
            };
            b.set_mode(false);
            let selected = selected.clone();
            let (group, view) = (group.clone(), view.clone());
            let (grid, title) = (grid.clone(), title.clone());
            b.connect_toggled(move |button| {
                if button.is_active() {
                    selected.set(i);
                    title.set_text(&format!("{} files", GROUPS[group.get()].len()));
                    populate(&grid, group.get(), view.get());
                }
            });
            strip.add(&styled(b, "ku-button"));
        }
    }
    sliding_face(&views);
    title.set_text(&format!("{} files", GROUPS[0].len()));
    populate(&grid, 0, 0);
    let well = styled(column(0), "segment-well");
    well.add(&views);
    let toolbar = row();
    toolbar.pack_start(&title, true, true, 0);
    toolbar.add(&well);
    page.add(&tabs);
    let panel = styled(column(18), "ku-panel studio-hero");
    panel.add(&toolbar);
    panel.add(&grid);
    page.add(&panel);
    page.add(&supporting(
        "Use the tabs to switch collections. Your view stays selected.",
    ));
    page
}
