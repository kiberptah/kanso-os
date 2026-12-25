//! Keep the controls alive across preview updates so GTK retains pointer
//! grabs, keyboard focus and any uncommitted hex input.
use crate::*;
use palette::{hex, hsv, parse_hex, rgb, Library, Palette, Swatch};

mod library;
mod picker;

#[derive(Clone)]
struct Controls {
    hex: gtk::Entry,
    slots: [gtk::Button; 2],
    picker: gtk::Box,
    palette: ku::Dropdown,
    add: gtk::Button,
    chips: gtk::DrawingArea,
    pager: [gtk::Button; 2],
}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Collection {
    #[default]
    Saved,
    Recent,
    Document,
}

#[derive(Default)]
pub struct PaletteUi {
    widgets: Option<Controls>,
    library: Library,
    source: Collection,
    undo: Vec<Library>,
    redo: Vec<Library>,
    secondary: bool,
    hsv: [f64; 3],
    page: usize,
    drag: Option<usize>,
    picker_drag: bool,
    read_only: bool,
    colors: Vec<Swatch>,
}

fn config() -> PathBuf {
    glib::user_config_dir().join("kanso-paint/palettes.json")
}

fn active(a: &App) -> Color {
    let options = a.options.borrow();
    if a.palette.borrow().secondary {
        options.secondary
    } else {
        options.color
    }
}

fn select(a: &Rc<App>, color: Color) {
    let secondary = a.palette.borrow().secondary;
    set_color(a, color, secondary);
}

pub fn record(a: &Rc<App>, color: Color) {
    let mut p = a.palette.borrow_mut();
    if p.library.recent.first() == Some(&color) {
        return;
    }
    p.library.remember(color);
    if !p.read_only {
        if let Err(e) = p.library.save(&config()) {
            a.status.set_text(&e)
        }
    }
}

pub fn sync(a: &Rc<App>) {
    let current = active(a);
    let mut p = a.palette.borrow_mut();
    let Some(w) = p.widgets.clone() else { return };
    if !p.picker_drag && rgb(p.hsv, current[3]) != current {
        p.hsv = hsv(current, p.hsv[0])
    }
    let secondary = p.secondary;
    let mut names: Vec<_> = p.library.palettes.iter().map(|p| p.name.clone()).collect();
    let selected = match p.source {
        Collection::Saved => p.library.active,
        Collection::Recent => names.len(),
        Collection::Document => names.len() + 1,
    };
    names.extend(["Recent".into(), "Document".into()]);
    p.colors = match p.source {
        Collection::Saved => p.library.palettes[p.library.active].colors.clone(),
        Collection::Recent => p
            .library
            .recent
            .iter()
            .copied()
            .map(Swatch::plain)
            .collect(),
        Collection::Document => palette::document(&a.state.borrow().doc).colors,
    };
    p.page = p
        .page
        .min(p.colors.len().saturating_sub(1) / library::PER_PAGE);
    let page = p.page;
    let count = p.colors.len();
    let writable = p.source == Collection::Saved && !p.read_only;
    drop(p);
    w.palette.set_options(&names, &names[selected]);
    w.add.set_sensitive(writable);
    for b in &w.pager {
        b.set_visible(count > library::PER_PAGE)
    }
    w.pager[0].set_sensitive(page > 0);
    w.pager[1].set_sensitive((page + 1) * library::PER_PAGE < count);
    if !w.hex.has_focus() {
        w.hex.set_text(&hex(current))
    }
    for (index, slot) in w.slots.iter().enumerate() {
        select_class(slot, (index == 1) == secondary);
        slot.queue_draw();
    }
    w.picker.queue_draw();
    w.chips.queue_draw();
}

fn slot(a: &Rc<App>, secondary: bool) -> gtk::Button {
    let name = if secondary {
        "Secondary color · Stroke"
    } else {
        "Primary color · Fill"
    };
    let btn = button(a, "", Action::Quiet, move |a| {
        a.palette.borrow_mut().secondary = secondary;
        sync(a);
    });
    btn.style_context().add_class("ku-icon");
    btn.set_tooltip_text(Some(name));
    if let Some(access) = btn.accessible() {
        access.set_name(name)
    }
    let chip = gtk::DrawingArea::new();
    chip.set_size_request(24, 24);
    chip.set_halign(gtk::Align::Center);
    chip.set_valign(gtk::Align::Center);
    let app = Rc::downgrade(a);
    chip.connect_draw(move |w, ctx| {
        if let Some(a) = app.upgrade() {
            let opts = a.options.borrow();
            picker::chip(
                ctx,
                0.,
                0.,
                f64::from(w.allocated_width()),
                f64::from(w.allocated_height()),
                if secondary {
                    opts.secondary
                } else {
                    opts.color
                },
                a.palette.borrow().secondary == secondary,
            );
        }
        glib::Propagation::Stop
    });
    btn.add(&chip);
    btn
}

pub fn build(a: &Rc<App>) {
    let path = config();
    if path.exists() {
        match Library::load(&path) {
            Ok(lib) => a.palette.borrow_mut().library = lib,
            Err(e) => {
                a.palette.borrow_mut().read_only = true;
                a.status.set_text(&format!("Could not load palettes. {e}"));
            }
        }
    }
    let header = row(2);
    let picker = ku::column(5);
    let reveal = gtk::Revealer::new();
    reveal.set_transition_type(gtk::RevealerTransitionType::SlideDown);
    reveal.set_transition_duration(150);
    reveal.set_reveal_child(true);
    let target = reveal.clone();
    let hide = button(a, "Color", Action::Quiet, move |_| {
        target.set_reveal_child(!target.reveals_child());
    });
    hide.style_context().add_class("ku-compact");
    let arrow = ku::icon("pan-down-symbolic");
    hide.set_always_show_image(true);
    hide.set_image_position(gtk::PositionType::Right);
    hide.set_image(Some(&arrow));
    reveal.connect_reveal_child_notify(move |w| {
        let icon = if w.reveals_child() {
            "pan-down-symbolic"
        } else {
            "pan-end-symbolic"
        };
        arrow.set_from_icon_name(Some(icon), gtk::IconSize::Button);
    });
    hide.set_tooltip_text(Some("Collapse or expand the color picker"));
    let slots = [slot(a, false), slot(a, true)];
    let entry = ku::entry();
    entry.set_width_chars(10);
    entry.set_max_width_chars(10);
    entry.set_tooltip_text(Some("Hex color · #RRGGBB or #RRGGBBAA"));
    if let Some(access) = entry.accessible() {
        access.set_name("Hex color")
    }
    let app = Rc::downgrade(a);
    entry.connect_changed(|w| {
        let ctx = w.style_context();
        if parse_hex(&w.text()).is_some() {
            ctx.remove_class("error");
        }
    });
    entry.connect_key_press_event({
        let app = Rc::downgrade(a);
        move |w, e| {
            if e.keyval() == gdk::keys::constants::Escape {
                if let Some(a) = app.upgrade() {
                    w.set_text(&hex(active(&a)));
                    a.canvas.grab_focus();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    });
    entry.connect_activate(move |w| {
        if let Some(a) = app.upgrade() {
            if let Some(c) = parse_hex(&w.text()) {
                w.set_text(&hex(c));
                select(&a, c);
                a.canvas.grab_focus()
            } else {
                w.style_context().add_class("error");
                w.select_region(0, -1);
                a.status.set_text("Enter RGB or RGBA as hex digits")
            }
        }
    });
    let app = Rc::downgrade(a);
    entry.connect_focus_out_event(move |w, _| {
        if let Some(a) = app.upgrade() {
            let old = active(&a);
            let value = parse_hex(&w.text()).unwrap_or(old);
            w.set_text(&hex(value));
            if value != old {
                select(&a, value)
            }
        }
        glib::Propagation::Proceed
    });
    header.add(&hide);
    for slot in &slots {
        header.add(slot)
    }
    header.pack_start(&entry, true, true, 0);
    a.colors.add(&header);
    picker::build(a, &picker);
    reveal.add(&picker);
    a.colors.add(&reveal);
    let (palette, add, chips, pager) = library::build(a);
    a.palette.borrow_mut().widgets = Some(Controls {
        hex: entry,
        slots,
        picker,
        palette,
        add,
        chips,
        pager,
    });
    sync(a)
}

pub fn secondary(a: &Rc<App>) -> bool {
    a.palette.borrow().secondary
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn picker_gesture_and_palette_edits_have_independent_undo() {
        ku::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let mut doc = Document::new(80, 60);
        let fill = [10, 20, 30, 255];
        doc.layers[0].objects.push(Object::new(
            "Badge",
            Content::Shape {
                shape: Shape::Rectangle,
                fill: Some(fill),
                stroke: None,
                width: 2.,
                radius: 3.,
                points: vec![],
            },
            0.,
            0.,
            40.,
            30.,
        ));
        let (a, _style) = workspace(doc.clone(), None);
        a.state.borrow_mut().selected = vec![0];
        set_tool(&a, Tool::Move);
        let controls = a.palette.borrow().widgets.clone().unwrap();
        assert!(!secondary(&a));
        for (alpha, release) in [(0.7, false), (0.6, false), (0.5, true)] {
            picker::adjust(&a, picker::Channel::Alpha, (alpha, 0.), release)
        }
        assert_eq!(a.tabs.borrow()[0].history.cursor, 1);
        let edited = a.state.borrow().doc.clone();
        let Content::Shape { fill: Some(c), .. } = edited.layers[0].objects[0].kind else {
            panic!()
        };
        assert_eq!(c[3], 128);
        assert_eq!(controls.hex.text().as_str(), hex(c));
        let original = a.palette.borrow().colors.len();
        controls.add.emit_clicked();
        assert_eq!(a.palette.borrow().colors.len(), original + 1);
        assert_eq!(a.palette.borrow().colors[original].color, c);
        library::history(&a, true);
        assert_eq!(a.palette.borrow().colors.len(), original);
        library::history(&a, false);
        assert_eq!(
            Library::load(&config()).unwrap(),
            a.palette.borrow().library
        );
        assert_eq!(a.state.borrow().doc, edited);
        undo(&a, -1);
        assert_eq!(a.state.borrow().doc, doc);
        undo(&a, 1);
        assert_eq!(a.state.borrow().doc, edited);
        controls.slots[1].emit_clicked();
        assert!(secondary(&a));
        controls.palette.button.set_active(Some(1));
        assert_eq!(a.palette.borrow().library.active, 1);
    }
}
