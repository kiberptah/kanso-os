//! Two independent navigation controls over a local file sample.
use gtk::prelude::*;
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

pub fn page() -> gtk::Box {
    let page = column(SECTION);
    let tabs = styled(row(), "file-tabs");
    tabs.set_spacing(4);
    let grid = gtk::Grid::new();
    grid.set_column_homogeneous(true);
    grid.set_column_spacing(12);
    grid.set_row_spacing(8);
    let title = label("", "kanso-subtitle");
    let group = Rc::new(Cell::new(0));
    let view = Rc::new(Cell::new(0));
    let names = ["Recent", "Starred", "Downloads"];
    let first = gtk::RadioButton::with_label(names[0]);
    for (i, text) in names.into_iter().enumerate() {
        let b = if i == 0 {
            first.clone()
        } else {
            gtk::RadioButton::with_label_from_widget(&first, text)
        };
        b.set_mode(false);
        let (group, view) = (group.clone(), view.clone());
        let (grid, title) = (grid.clone(), title.clone());
        b.connect_toggled(move |button| {
            if button.is_active() {
                group.set(i);
                title.set_text(&format!("{} files", GROUPS[group.get()].len()));
                populate(&grid, group.get(), view.get());
            }
        });
        tabs.add(&styled(b, "ku-button"));
    }

    let views = segmented(&["List", "Tiles", "Grid"], 0);
    {
        let (group, view) = (group.clone(), view.clone());
        let (grid, title) = (grid.clone(), title.clone());
        views.connect_changed(move |selected| {
            view.set(selected);
            title.set_text(&format!("{} files", GROUPS[group.get()].len()));
            populate(&grid, group.get(), view.get());
        });
    }
    title.set_text(&format!("{} files", GROUPS[0].len()));
    populate(&grid, 0, 0);
    let toolbar = row();
    toolbar.pack_start(&title, true, true, 0);
    toolbar.add(views.widget());
    page.add(&tabs);
    let panel = styled(column(18), "ku-panel ku-hero");
    panel.add(&toolbar);
    panel.add(&grid);
    page.add(&panel);
    page.add(&supporting(
        "Use the tabs to switch collections. Your view stays selected.",
    ));
    page
}
