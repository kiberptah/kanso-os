//! Synthetic drive contents. The list is also the keyboard interface to the map.
use gtk::{glib, prelude::*};
use kanso_ui::*;
use std::{cell::Cell, rc::Rc};

type Group = (&'static str, u32, &'static str);
const GROUPS: [[Group; 6]; 2] = [
    [
        ("Games", 128, "applications-games-symbolic"),
        ("Videos", 72, "folder-videos-symbolic"),
        ("Projects", 48, "folder-symbolic"),
        ("Downloads", 32, "folder-download-symbolic"),
        ("Pictures", 24, "folder-pictures-symbolic"),
        ("System", 16, "drive-harddisk-symbolic"),
    ],
    [
        ("Video", 96, "video-x-generic-symbolic"),
        ("Game data", 80, "applications-games-symbolic"),
        ("Archives", 56, "package-x-generic-symbolic"),
        ("Images", 40, "image-x-generic-symbolic"),
        ("Audio", 28, "audio-x-generic-symbolic"),
        ("Other", 20, "text-x-generic-symbolic"),
    ],
];

fn total(groups: &[Group]) -> u32 {
    groups.iter().map(|g| g.1).sum()
}

#[derive(Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

// Bisect the longer edge near half the weight, preserving list order.
fn partition(groups: &[Group], rect: Rect, tiles: &mut [Rect]) {
    if groups.len() == 1 {
        tiles[0] = rect;
        return;
    }
    let sum = total(groups);
    let n = (1..groups.len())
        .min_by_key(|&i| (2 * total(&groups[..i])).abs_diff(sum))
        .unwrap();
    let share = f64::from(total(&groups[..n])) / f64::from(sum);
    let (mut a, mut b) = (rect, rect);
    if rect.w >= rect.h {
        a.w *= share;
        b.x += a.w;
        b.w -= a.w;
    } else {
        a.h *= share;
        b.y += a.h;
        b.h -= a.h;
    }
    partition(&groups[..n], a, &mut tiles[..n]);
    partition(&groups[n..], b, &mut tiles[n..]);
}

fn tiles(area: &gtk::DrawingArea, groups: &[Group]) -> [Rect; 6] {
    let frame = Rect {
        x: 0.,
        y: 0.,
        w: area.allocated_width().into(),
        h: area.allocated_height().into(),
    };
    let mut result = [frame; 6];
    partition(groups, frame, &mut result);
    result
}

// Chart artwork only. Selection and text follow the current GTK palette.
const INKS: [(f64, f64, f64); 6] = [
    (0.24, 0.52, 0.88),
    (0.55, 0.41, 0.85),
    (0.12, 0.66, 0.60),
    (0.86, 0.53, 0.23),
    (0.84, 0.38, 0.51),
    (0.46, 0.56, 0.67),
];

fn hit(area: &gtk::DrawingArea, mode: usize, x: f64, y: f64) -> Option<usize> {
    tiles(area, &GROUPS[mode])
        .iter()
        .position(|r| x >= r.x + 2. && x < r.x + r.w - 2. && y >= r.y + 2. && y < r.y + r.h - 2.)
}

fn map(list: &gtk::ListBox, mode: Rc<Cell<usize>>) -> gtk::DrawingArea {
    let area = styled(gtk::DrawingArea::new(), "kanso-body");
    area.set_size_request(100, 260);
    area.add_events(gtk::gdk::EventMask::BUTTON_PRESS_MASK);
    let target = list.downgrade();
    let current = mode.clone();
    area.connect_button_press_event(move |area, event| {
        let (x, y) = event.position();
        if event.button() == 1 {
            if let (Some(list), Some(i)) = (target.upgrade(), hit(area, current.get(), x, y)) {
                list.select_row(list.row_at_index(i as i32).as_ref());
            }
        }
        glib::Propagation::Proceed
    });
    let current = mode.clone();
    area.set_has_tooltip(true);
    area.connect_query_tooltip(move |area, x, y, _, tip| {
        let Some(i) = hit(area, current.get(), x.into(), y.into()) else {
            return false;
        };
        let (name, size, _) = GROUPS[current.get()][i];
        tip.set_text(Some(&format!("{name} · {size} GB")));
        true
    });
    let target = list.downgrade();
    area.connect_draw(move |area, cr| {
        let groups = &GROUPS[mode.get()];
        let selected = target
            .upgrade()
            .and_then(|l| l.selected_row())
            .map(|r| r.index() as usize);
        let style = area.style_context();
        let fg = style.color(area.state_flags());
        let accent = style.lookup_color("kanso_accent").unwrap_or(fg);
        for (i, r) in tiles(area, groups).iter().enumerate() {
            let active = selected == Some(i);
            let (red, green, blue) = INKS[i];
            let fill = gtk::cairo::LinearGradient::new(r.x, r.y, r.x + r.w, r.y + r.h);
            fill.add_color_stop_rgba(0., red, green, blue, 0.48);
            fill.add_color_stop_rgba(1., red, green, blue, 0.24);
            let _ = cr.set_source(&fill);
            let (left, top, right, bottom) = (r.x + 7., r.y + 7., r.x + r.w - 7., r.y + r.h - 7.);
            let quarter = std::f64::consts::FRAC_PI_2;
            cr.new_path();
            for (x, y, start) in [
                (right, top, -quarter),
                (right, bottom, 0.),
                (left, bottom, quarter),
                (left, top, 2. * quarter),
            ] {
                cr.arc(x, y, 5., start, start + quarter);
            }
            cr.close_path();
            let _ = cr.fill();
            if active {
                cr.set_source_rgba(accent.red(), accent.green(), accent.blue(), 1.);
                cr.set_line_width(2.);
                cr.set_line_join(gtk::cairo::LineJoin::Round);
                cr.rectangle(r.x + 3., r.y + 3., r.w - 6., r.h - 6.);
                let _ = cr.stroke();
            }
            let (name, size, _) = groups[i];
            let layout = area.create_pango_layout(None);
            layout.set_markup(&format!("<b>{name}</b>\n{size} GB"));
            if f64::from(layout.pixel_size().0) + 20. > r.w
                || f64::from(layout.pixel_size().1) + 16. > r.h
            {
                layout.set_text(&format!("{size} GB"));
            }
            let (w, h) = layout.pixel_size();
            if f64::from(w) + 16. <= r.w && f64::from(h) + 12. <= r.h {
                gtk::render_layout(
                    &style,
                    cr,
                    (r.x + 12.).round(),
                    (r.y + (r.h - f64::from(h)) / 2.).round(),
                    &layout,
                );
            }
        }
        glib::Propagation::Proceed
    });
    area
}

fn populate(list: &gtk::ListBox, groups: &[Group]) {
    for child in list.children() {
        list.remove(&child);
    }
    for &(name, size, symbol) in groups {
        let line = row();
        line.add(&icon(symbol));
        let title = body(name);
        title.set_width_chars(11);
        line.pack_start(&title, true, true, 0);
        let amount = body(&format!("{size} GB"));
        amount.set_width_chars(7);
        amount.set_xalign(1.);
        line.add(&amount);
        let item = gtk::ListBoxRow::new();
        item.add(&line);
        if let Some(a) = item.accessible() {
            a.set_name(&format!("{name}, {size} GB"));
        }
        list.add(&item);
    }
    crate::focus::mark_rows(list);
    list.show_all();
    list.select_row(list.row_at_index(0).as_ref());
}

pub fn page() -> gtk::Box {
    let page = column(SECTION);
    let drive = styled(column(12), "ku-panel ku-hero");
    let title = row();
    let disk = icon("drive-harddisk-symbolic");
    disk.set_pixel_size(28);
    title.add(&disk);
    title.pack_start(&label("System drive", "kanso-body-medium"), true, true, 0);
    title.add(&supporting("Sample data"));
    drive.add(&title);
    let bar = styled(gtk::ProgressBar::new(), "ku-progress");
    let used = total(&GROUPS[0]);
    bar.set_fraction(f64::from(used) / 512.);
    drive.add(&bar);
    let stats = row();
    stats.pack_start(&body(&format!("{used} GB of 512 GB used")), true, true, 0);
    stats.add(&supporting(&format!("{} GB free", 512 - used)));
    drive.add(&stats);
    page.add(&drive);

    let panel = styled(column(12), "ku-panel");
    let toolbar = row();
    let picker = segmented(&["Folders", "File types"], 0);
    toolbar.pack_start(&label("Space used", "kanso-body-medium"), true, true, 0);
    toolbar.add(picker.widget());
    panel.add(&toolbar);
    let split = row();
    split.set_spacing(16);
    let list = choice_list();
    let mode = Rc::new(Cell::new(0));
    let area = map(&list, mode.clone());
    split.add(&list);
    split.pack_start(&area, true, true, 0);
    panel.add(&split);
    let detail = supporting("");
    panel.add(&detail);
    let current = mode.clone();
    list.connect_row_selected(move |_, row| {
        if let Some(row) = row {
            let groups = &GROUPS[current.get()];
            let (name, size, _) = groups[row.index() as usize];
            detail.set_text(&format!(
                "{name}  ·  {size} GB  ·  {:.1}% of used space",
                f64::from(size) * 100. / f64::from(total(groups))
            ));
            area.queue_draw();
        }
    });
    populate(&list, &GROUPS[0]);
    picker.connect_changed(move |i| {
        mode.set(i);
        populate(&list, &GROUPS[i]);
    });
    page.add(&panel);
    page
}

#[test]
fn map_preserves_usage() {
    for groups in GROUPS {
        assert_eq!(total(&groups), 320);
        let frame = Rect {
            x: 0.,
            y: 0.,
            w: 480.,
            h: 260.,
        };
        let mut result = [frame; 6];
        partition(&groups, frame, &mut result);
        for (tile, (_, size, _)) in result.iter().zip(groups) {
            assert!((tile.w * tile.h / (frame.w * frame.h) - f64::from(size) / 320.).abs() < 1e-9);
        }
    }
}

#[cfg(test)]
pub fn verify(view: &gtk::ScrolledWindow) {
    let list = crate::find::<gtk::ListBox>(view.upcast_ref())
        .pop()
        .unwrap();
    list.select_row(list.row_at_index(1).as_ref());
    assert!(crate::find::<gtk::Label>(view.upcast_ref())
        .iter()
        .any(|l| l.text().contains("22.5% of used space")));
    let modes = crate::find::<gtk::RadioButton>(view.upcast_ref());
    modes[1].set_active(true);
    assert_eq!(list.selected_row().unwrap().index(), 0);
    assert!(crate::find::<gtk::Label>(view.upcast_ref())
        .iter()
        .any(|l| l.text().contains("30.0% of used space")));
}
