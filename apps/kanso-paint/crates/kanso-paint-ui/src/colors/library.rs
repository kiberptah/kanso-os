use super::*;

pub(super) const PER_PAGE: usize = 8;

fn update(a: &Rc<App>, change: impl FnOnce(&mut Library)) {
    let mut lib = a.palette.borrow().library.clone();
    change(&mut lib);
    let mut p = a.palette.borrow_mut();
    if p.read_only {
        drop(p);
        error(
            a,
            "The saved palette library could not be read. It has been left untouched.",
        );
        return;
    }
    if lib == p.library {
        return;
    }
    if let Err(e) = lib.save(&config()) {
        drop(p);
        error(a, &e);
        return;
    }
    let previous = std::mem::replace(&mut p.library, lib);
    p.undo.push(previous);
    if p.undo.len() > 32 {
        p.undo.remove(0);
    }
    p.redo.clear();
    p.source = Collection::Saved;
    drop(p);
    sync(a)
}

pub(super) fn history(a: &Rc<App>, undo: bool) {
    let mut p = a.palette.borrow_mut();
    let source = if undo { &p.undo } else { &p.redo };
    let Some(mut next) = source.last().cloned() else {
        a.status.set_text(if undo {
            "No palette edits to undo"
        } else {
            "No palette edits to redo"
        });
        return;
    };
    next.recent = p.library.recent.clone();
    if let Err(e) = next.save(&config()) {
        drop(p);
        error(a, &e);
        return;
    }
    let old = std::mem::replace(&mut p.library, next);
    if undo {
        p.undo.pop();
        p.redo.push(old)
    } else {
        p.redo.pop();
        p.undo.push(old)
    }
    p.source = Collection::Saved;
    p.page = 0;
    drop(p);
    sync(a)
}

fn add_palette(a: &Rc<App>, mut pal: Palette) {
    let Some(name) = prompt(a, "Palette name", &pal.name) else {
        return;
    };
    pal.name = name;
    a.palette.borrow_mut().page = 0;
    update(a, |lib| {
        lib.active = lib.palettes.len();
        lib.palettes.push(pal)
    })
}

fn current(a: &App) -> Palette {
    let p = a.palette.borrow();
    let name = match p.source {
        Collection::Recent => "Recent",
        Collection::Document => "Document",
        Collection::Saved => &p.library.palettes[p.library.active].name,
    };
    Palette {
        name: name.to_string(),
        colors: p.colors.clone(),
    }
}

fn rename(a: &Rc<App>) {
    if a.palette.borrow().source != Collection::Saved {
        add_palette(a, current(a));
        return;
    }
    if let Some(name) = prompt(a, "Rename palette", &current(a).name) {
        update(a, |lib| lib.active_mut().name = name)
    }
}

fn remove(a: &Rc<App>) {
    if a.palette.borrow().source != Collection::Saved
        || a.palette.borrow().library.palettes.len() == 1
    {
        a.status.set_text("Keep at least one saved palette.");
        return;
    }
    if question(
        a,
        "Remove palette?",
        &format!("Remove “{}” from saved palettes?", current(a).name),
        ("Remove", Action::Destructive),
        None,
    ) == 1
    {
        update(a, |lib| {
            lib.palettes.remove(lib.active);
            lib.active = lib.active.min(lib.palettes.len() - 1);
        })
    }
}

fn import(a: &Rc<App>) {
    let Some(path) = choose(a, "Import a Paint JSON or GIMP palette", None) else {
        return;
    };
    match Palette::import(&path) {
        Ok(palette) => add_palette(a, palette),
        Err(e) => error(a, &e),
    }
}

fn export(a: &Rc<App>) {
    let Some(mut path) = choose(a, "Export palette as JSON", Some("Palette.json")) else {
        return;
    };
    if path.extension().is_none() {
        path.set_extension("json");
    }
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
    {
        error(a, "Use a .json extension for the palette.");
        return;
    }
    let Some(mode) = destination(a, &path) else {
        return;
    };
    match current(a).export(&path, mode) {
        Ok(actual) => a.notify.set_text(&format!("Saved {}", actual.display())),
        Err(e) => error(a, &e),
    }
}

fn extract(a: &Rc<App>) {
    let image = try_render(&a.state.borrow().doc);
    match image {
        Ok(img) => add_palette(a, Palette::new("Image colors", palette::extract(&img))),
        Err(e) => error(a, &e.to_string()),
    }
}

fn swatch_dialog(a: &Rc<App>, i: usize) {
    let Some(s) = a.palette.borrow().colors.get(i).cloned() else {
        return;
    };
    if a.palette.borrow().source != Collection::Saved {
        a.status.set_text("Save a copy to edit these swatches.");
        return;
    }
    let body = ku::column(6);
    let name = ku::entry();
    name.set_text(&s.name);
    let value = ku::entry();
    value.set_text(&hex(s.color));
    body.add(&ku::setting("Name", &name));
    body.add(&ku::setting("Color", &value));
    match modal(
        a,
        "Edit swatch",
        &body,
        ("Apply", Action::Primary),
        Some(("Remove", Action::Destructive)),
    ) {
        1 => {
            let Some(color) = parse_hex(&value.text()) else {
                error(a, "Enter a valid RGB or RGBA hex color.");
                return;
            };
            update(a, |lib| {
                lib.active_mut().colors[i] = Swatch {
                    name: name.text().trim().to_string(),
                    color,
                };
            })
        }
        2 => update(a, |lib| {
            lib.active_mut().colors.remove(i);
        }),
        _ => {}
    }
}

fn edit_active(a: &Rc<App>) {
    let chosen = active(a);
    let index = a
        .palette
        .borrow()
        .colors
        .iter()
        .position(|s| s.color == chosen);
    if let Some(i) = index {
        swatch_dialog(a, i)
    } else {
        a.status.set_text("Choose a swatch first.")
    }
}

fn options(a: &Rc<App>) -> gtk::Button {
    let more = ku::icon_button(
        "view-more-horizontal-symbolic",
        "Color values, palettes and history",
    );
    let actions: &[Command] = &[
        ("RGB values…", |a| picker::precise(a, false)),
        ("HSV values…", |a| picker::precise(a, true)),
        ("New palette…", |a| {
            add_palette(a, Palette::new("New palette", []))
        }),
        ("Save a copy…", |a| {
            let mut p = current(a);
            p.name.push_str(" copy");
            add_palette(a, p)
        }),
        ("Rename palette…", rename),
        ("Remove palette…", remove),
        ("Edit swatch…", edit_active),
        ("From image…", extract),
        ("Import…", import),
        ("Export…", export),
        ("Undo palette edit", |a| history(a, true)),
        ("Redo palette edit", |a| history(a, false)),
    ];
    let app = Rc::downgrade(a);
    more.connect_clicked(move |b| {
        if let Some(a) = app.upgrade() {
            let content = ku::column(2);
            content.set_border_width(8);
            for &(label, action) in actions {
                let item = popup_action(&a, label, action);
                item.style_context().add_class("ku-compact");
                content.add(&item)
            }
            popup(b, &content)
        }
    });
    more
}

fn index(p: &PaletteUi, area: &gtk::DrawingArea, x: f64) -> Option<usize> {
    let width = f64::from(area.allocated_width());
    if x < 0. || x >= width {
        return None;
    }
    let i = p.page * PER_PAGE + (x * PER_PAGE as f64 / width) as usize;
    (i < p.colors.len()).then_some(i)
}

fn page(a: &Rc<App>, delta: isize) {
    let mut p = a.palette.borrow_mut();
    p.page = p
        .page
        .saturating_add_signed(delta)
        .min(p.colors.len().saturating_sub(1) / PER_PAGE);
    drop(p);
    sync(a)
}

fn chips(a: &Rc<App>) -> gtk::DrawingArea {
    let field = gtk::DrawingArea::new();
    field.set_size_request(120, 32);
    field.set_can_focus(true);
    field.set_has_tooltip(true);
    if let Some(access) = field.accessible() {
        access.set_name(
            "Palette swatches. Arrow keys choose colors. Page Up and Page Down change pages.",
        )
    }
    field.add_events(
        gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::SCROLL_MASK,
    );
    let app = Rc::downgrade(a);
    field.connect_draw(move |w, c| {
        let Some(a) = app.upgrade() else {
            return glib::Propagation::Proceed;
        };
        let target = active(&a);
        let p = a.palette.borrow();
        let step = f64::from(w.allocated_width()) / PER_PAGE as f64;
        let h = f64::from(w.allocated_height());
        for (i, swatch) in p
            .colors
            .iter()
            .skip(p.page * PER_PAGE)
            .take(PER_PAGE)
            .enumerate()
        {
            picker::chip(
                c,
                i as f64 * step + 2.,
                2.,
                step - 4.,
                h - 4.,
                swatch.color,
                swatch.color == target,
            )
        }
        glib::Propagation::Stop
    });
    let app = Rc::downgrade(a);
    field.connect_query_tooltip(move |w, x, _, _, tip| {
        let Some(a) = app.upgrade() else { return false };
        let p = a.palette.borrow();
        let Some(i) = index(&p, w, f64::from(x)) else {
            return false;
        };
        let s = &p.colors[i];
        tip.set_text(Some(&format!(
            "{}  ·  {}\nDrag to reorder, right-click to edit",
            s.name,
            hex(s.color)
        )));
        true
    });
    let app = Rc::downgrade(a);
    field.connect_button_press_event(move |w, e| {
        let Some(a) = app.upgrade() else {
            return glib::Propagation::Proceed;
        };
        w.grab_focus();
        let i = index(&a.palette.borrow(), w, e.position().0);
        if e.button() == 3 {
            if let Some(i) = i {
                swatch_dialog(&a, i)
            }
        } else if e.button() == 1 {
            a.palette.borrow_mut().drag = i
        }
        glib::Propagation::Stop
    });
    let app = Rc::downgrade(a);
    field.connect_button_release_event(move |w, e| {
        let Some(a) = app.upgrade().filter(|_| e.button() == 1) else {
            return glib::Propagation::Proceed;
        };
        let mut p = a.palette.borrow_mut();
        let Some(from) = p.drag.take() else {
            return glib::Propagation::Proceed;
        };
        let Some(to) = index(&p, w, e.position().0) else {
            return glib::Propagation::Stop;
        };
        let color = p.colors[to].color;
        let saved = p.source == Collection::Saved;
        drop(p);
        if from == to {
            select(&a, color)
        } else if saved {
            update(&a, |lib| {
                let colors = &mut lib.active_mut().colors;
                let item = colors.remove(from);
                colors.insert(to, item);
            })
        }
        glib::Propagation::Stop
    });
    let app = Rc::downgrade(a);
    field.connect_scroll_event(move |_, e| {
        if let Some(a) = app.upgrade() {
            page(
                &a,
                if matches!(
                    e.direction(),
                    gdk::ScrollDirection::Up | gdk::ScrollDirection::Left
                ) {
                    -1
                } else {
                    1
                },
            )
        }
        glib::Propagation::Stop
    });
    let app = Rc::downgrade(a);
    field.connect_key_press_event(move |_, e| {
        use gdk::keys::constants as k;
        let Some(a) = app.upgrade() else {
            return glib::Propagation::Proceed;
        };
        match e.keyval() {
            k::Page_Down => page(&a, 1),
            k::Page_Up => page(&a, -1),
            k::Right | k::Left | k::Home | k::End => {
                let chosen = active(&a);
                let mut p = a.palette.borrow_mut();
                if p.colors.is_empty() {
                    return glib::Propagation::Proceed;
                }
                let selected = p.colors.iter().position(|s| s.color == chosen);
                let last = p.colors.len() - 1;
                let i = match e.keyval() {
                    k::Home => 0,
                    k::End => last,
                    k::Right => selected.map_or(0, |j| (j + 1).min(last)),
                    _ => selected.map_or(last, |j| j.saturating_sub(1)),
                };
                p.page = i / PER_PAGE;
                let c = p.colors[i].color;
                drop(p);
                select(&a, c)
            }
            k::Return => edit_active(&a),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    field
}

pub(super) fn build(
    a: &Rc<App>,
) -> (
    ku::Dropdown,
    gtk::Button,
    gtk::DrawingArea,
    [gtk::Button; 2],
) {
    let bar = row(2);
    let menu = ku::Dropdown::new(&[], "");
    menu.set_width(110);
    menu.button.set_halign(gtk::Align::Fill);
    let app = Rc::downgrade(a);
    menu.connect_selected(move |i, _| {
        let Some(a) = app.upgrade() else { return };
        let mut p = a.palette.borrow_mut();
        let n = p.library.palettes.len();
        p.page = 0;
        p.source = if i == n {
            Collection::Recent
        } else if i == n + 1 {
            Collection::Document
        } else {
            p.library.active = i;
            if !p.read_only {
                if let Err(e) = p.library.save(&config()) {
                    a.status.set_text(&e)
                }
            }
            Collection::Saved
        };
        drop(p);
        sync(&a)
    });
    let add = icon(
        a,
        "list-add-symbolic",
        "Add current color to palette",
        |a| {
            let color = active(a);
            let mut p = a.palette.borrow_mut();
            p.page = p.library.active_mut().colors.len() / PER_PAGE;
            drop(p);
            update(a, |lib| lib.active_mut().colors.push(Swatch::plain(color)))
        },
    );
    bar.pack_start(&menu.button, true, true, 0);
    bar.add(&add);
    bar.add(&icon(
        a,
        "color-select-symbolic",
        "Pick from image (I)",
        |a| set_tool(a, Tool::Picker),
    ));
    bar.add(&options(a));
    a.colors.add(&bar);
    let swatches = chips(a);
    let line = row(2);
    let prev = icon(a, "go-previous-symbolic", "Previous swatches", |a| {
        page(a, -1)
    });
    let next = icon(a, "go-next-symbolic", "Next swatches", |a| page(a, 1));
    prev.set_no_show_all(true);
    next.set_no_show_all(true);
    line.add(&prev);
    line.pack_start(&swatches, true, true, 0);
    line.add(&next);
    a.colors.add(&line);
    (menu, add, swatches, [prev, next])
}
