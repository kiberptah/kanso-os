//! A local photo library. Nothing is sent to the desktop or clipboard.
use gtk::{glib, prelude::*};
use kanso_ui::*;
use std::time::Duration;

// These cards share one GTK window with the illustration. Wayfire cannot
// blur between siblings, so resample the landscape under each rounded face.
fn landscape(area: &gtk::Box, cr: &gtk::cairo::Context) -> glib::Propagation {
    use gtk::cairo::{Context, Format, ImageSurface};
    use std::f64::consts::FRAC_PI_2;
    let draw = |ctx: &Context| crate::floating::draw_coast(area, ctx, 0.54);
    let _ = cr.save();
    draw(cr);
    let _ = cr.restore();
    const STEP: i32 = 18;
    let Ok(buffer) = ImageSurface::create(
        Format::ARgb32,
        area.allocated_width() / STEP + 1,
        area.allocated_height() / STEP + 1,
    ) else {
        return glib::Propagation::Proceed;
    };
    let Ok(small) = Context::new(&buffer) else {
        return glib::Propagation::Proceed;
    };
    small.scale(1. / STEP as f64, 1. / STEP as f64);
    draw(&small);
    let _ = cr.save();
    for group in area.children() {
        for card in group.downcast::<gtk::Box>().unwrap().children() {
            let Some((x, y)) = card.translate_coordinates(area, 0, 0) else {
                continue;
            };
            let (x, y) = (x as f64, y as f64);
            let right = x + card.allocated_width() as f64;
            let bottom = y + card.allocated_height() as f64;
            const R: f64 = 16.;
            cr.new_sub_path();
            for (i, (cx, cy)) in [
                (right - R, y + R),
                (right - R, bottom - R),
                (x + R, bottom - R),
                (x + R, y + R),
            ]
            .into_iter()
            .enumerate()
            {
                let end = i as f64 * FRAC_PI_2;
                cr.arc(cx, cy, R, end - FRAC_PI_2, end);
            }
            cr.close_path();
        }
    }
    cr.clip();
    cr.scale(STEP as f64, STEP as f64);
    let _ = cr.set_source_surface(&buffer, 0., 0.);
    cr.source().set_filter(gtk::cairo::Filter::Bilinear);
    let _ = cr.paint();
    let _ = cr.restore();
    glib::Propagation::Proceed
}

fn badge(text: &str) -> gtk::Label {
    let pill = label(text, "kanso-body-medium feedback-badge");
    pill.set_valign(gtk::Align::Center);
    pill.set_xalign(0.5);
    pill
}

// Each timeout owns only its original card, so replacing a toast resets its lifetime.
fn toast(slot: &gtk::Box, message: &str, archive: Option<&gtk::Button>) {
    for old in slot.children() {
        slot.remove(&old);
    }
    let card = styled(row(), "feedback-glass");
    card.add(&icon("emblem-ok-symbolic"));
    card.add(&body(message));
    if let Some(archive) = archive {
        let undo = button("Undo", Action::Secondary);
        let source = archive.downgrade();
        undo.connect_clicked(move |_| {
            if let Some(source) = source.upgrade() {
                source.grab_focus();
                source.emit_clicked();
            }
        });
        card.add(&undo);
    }
    slot.add(&card);
    card.show_all();
    let weak = card.downgrade();
    let source = archive.map(|b| b.downgrade());
    glib::timeout_add_local_once(Duration::from_secs(6), move || {
        if let Some(card) = weak.upgrade() {
            if card.focus_child().is_some() {
                if let Some(b) = source.and_then(|s| s.upgrade()) {
                    b.grab_focus();
                }
            }
            if let Some(parent) = card.parent().and_downcast::<gtk::Box>() {
                parent.remove(&card);
            }
        }
    });
}

fn notifications(add: &gtk::Button, stack: &gtk::Box, count: &gtk::Label, slot: &gtk::Box) {
    let stack = stack.clone();
    let count = count.clone();
    let slot = slot.clone();
    use kanso_studio_core::feedback::{Inbox, NOTICES};
    let inbox = std::rc::Rc::new(std::cell::RefCell::new(Inbox::default()));
    add.connect_clicked(move |add| {
        let (id, previous) = inbox.borrow_mut().notify();
        if let Some(position) = previous {
            stack.remove(&stack.children()[position]);
        }
        let (symbol, title, action, result) = NOTICES[id];
        let card = styled(row(), "feedback-glass");
        card.add(&icon(symbol));
        card.pack_start(&label(title, "kanso-body-medium"), true, true, 0);
        let accept = button(action, Action::Secondary);
        let close = icon_button("window-close-symbolic", "Dismiss notification");
        for control in [&accept, &close] {
            let item = card.downgrade();
            let origin = add.downgrade();
            let count = count.clone();
            let slot = slot.clone();
            let inbox = inbox.clone();
            let acted = control == &accept;
            control.connect_clicked(move |_| {
                if let Some(item) = item.upgrade() {
                    let parent = item.parent().unwrap().downcast::<gtk::Box>().unwrap();
                    if let Some(add) = origin.upgrade() {
                        add.grab_focus();
                    }
                    inbox.borrow_mut().dismiss(id);
                    parent.remove(&item);
                    count.set_text(&parent.children().len().to_string());
                    if acted {
                        toast(&slot, result, None);
                    }
                }
            });
            card.add(control);
        }
        stack.add(&card);
        stack.reorder_child(&card, 0);
        count.set_text(&stack.children().len().to_string());
        card.show_all();
    });
    add.emit_clicked();
}

fn task(name: &str, busy: &str, done: &'static str, slot: &gtk::Box) -> gtk::Button {
    let start = styled(button(name, Action::Secondary), "feedback-task");
    let faces = gtk::Stack::new();
    faces.set_halign(gtk::Align::Center);
    let ready = body(name);
    ready.set_xalign(0.5);
    faces.add_named(&ready, "ready");
    let working = row();
    let spinner = gtk::Spinner::new();
    working.add(&spinner);
    working.add(&body(busy));
    faces.add_named(&working, "busy");
    start.remove(&start.child().unwrap());
    start.add(&faces);
    let slot = slot.downgrade();
    start.connect_clicked(move |b| {
        b.set_sensitive(false);
        faces.set_visible_child_name("busy");
        let animate = b.settings().is_some_and(|s| s.is_gtk_enable_animations());
        spinner.set_visible(animate);
        if animate {
            spinner.start();
        }
        let weak = b.downgrade();
        let spinner = spinner.clone();
        let faces = faces.clone();
        let slot = slot.clone();
        glib::timeout_add_local_once(Duration::from_secs(3), move || {
            if let Some(b) = weak.upgrade() {
                spinner.stop();
                faces.set_visible_child_name("ready");
                b.set_sensitive(true);
                if let Some(slot) = slot.upgrade() {
                    toast(&slot, done, None);
                }
            }
        });
    });
    start
}

pub fn page() -> gtk::Box {
    let page = column(SECTION);
    let scene = styled(column(0), "coast-scene");
    let bar = styled(row(), "coast-toolbar");
    let state = badge("In library");
    bar.add(&label("Coast.jpg", "kanso-subtitle"));
    bar.add(&state);
    let copy = button("Copy link", Action::Secondary);
    copy.set_halign(gtk::Align::End);
    bar.pack_start(&copy, true, true, 0);
    let archive = button("Archive", Action::Secondary);
    bar.add(&archive);
    let add = button("Notify", Action::Primary);
    bar.add(&add);
    let count = styled(badge("0"), "feedback-count");
    bar.add(&count);
    scene.add(&bar);
    let preview = row();
    preview.connect_draw(landscape);
    preview.set_height_request(266);
    let slot = column(0);
    slot.set_halign(gtk::Align::Start);
    slot.set_valign(gtk::Align::End);
    slot.set_margin_start(22);
    slot.set_margin_bottom(24);
    preview.pack_start(&slot, true, true, 0);
    let stack = column(GAP);
    stack.set_valign(gtk::Align::Start);
    stack.set_margin_top(20);
    stack.set_margin_end(22);
    preview.add(&stack);
    scene.add(&preview);
    page.add(&scene);
    notifications(&add, &stack, &count, &slot);
    let target = slot.clone();
    copy.connect_clicked(move |_| toast(&target, "Link copied", None));
    let target = slot.clone();
    let archived = std::cell::Cell::new(false);
    archive.connect_clicked(move |b| {
        archived.set(!archived.get());
        if archived.get() {
            b.set_label("Restore");
            state.set_text("Archived");
            toast(&target, "Photo archived", Some(b));
        } else {
            b.set_label("Archive");
            state.set_text("In library");
            toast(&target, "Photo restored", None);
        }
    });

    let below = row();
    below.set_spacing(SECTION);
    let alerts = section("Inline alerts");
    let grid = gtk::Grid::new();
    grid.set_column_spacing(GAP as u32);
    grid.set_row_spacing(GAP as u32);
    grid.set_column_homogeneous(true);
    for (i, (tone, symbol, title, message)) in [
        (
            "info",
            "dialog-information-symbolic",
            "Information",
            "Only you can see this album.",
        ),
        (
            "success",
            "emblem-ok-symbolic",
            "Success",
            "All photos are backed up.",
        ),
        (
            "warning",
            "dialog-warning-symbolic",
            "Warning",
            "Storage is almost full.",
        ),
        (
            "error",
            "dialog-error-symbolic",
            "Error",
            "Couldn’t load the preview.",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let alert = styled(row(), &format!("feedback-alert tone-{tone}"));
        alert.add(&icon(symbol));
        let copy = column(2);
        copy.add(&label(title, "kanso-body-medium"));
        copy.add(&supporting(message));
        alert.add(&copy);
        grid.attach(&alert, i as i32 % 2, i as i32 / 2, 1, 1);
    }
    alerts.add(&grid);
    below.pack_start(&alerts, true, true, 0);
    let tasks = section("Busy controls");
    tasks.add(&task("Sync album", "Syncing…", "Album synced", &slot));
    tasks.add(&task("Export photo", "Exporting…", "Photo exported", &slot));
    let note = supporting("Simulated actions only. Your files stay unchanged.");
    note.set_max_width_chars(28);
    tasks.add(&note);
    below.add(&tasks);
    page.add(&below);
    page
}

#[cfg(test)]
pub fn verify(view: &gtk::ScrolledWindow) {
    fn find<T: IsA<gtk::Widget>>(root: &gtk::Widget) -> Vec<T> {
        let mut items = Vec::new();
        if let Ok(item) = root.clone().downcast::<T>() {
            items.push(item);
        }
        if let Some(container) = root.downcast_ref::<gtk::Container>() {
            for child in container.children() {
                items.extend(find::<T>(&child));
            }
        }
        items
    }
    let buttons = || find::<gtk::Button>(view.upcast_ref());
    let click = |name: &str| {
        buttons()
            .into_iter()
            .find(|b| b.label().as_deref() == Some(name))
            .unwrap()
            .emit_clicked()
    };
    let has = |name: &str| {
        find::<gtk::Label>(view.upcast_ref())
            .iter()
            .any(|l| l.text() == name)
    };
    click("Copy link");
    assert!(has("Link copied"));
    click("Archive");
    assert!(has("Archived") && !has("Link copied"));
    click("Undo");
    assert!(has("In library") && has("Photo restored"));
    for _ in 0..3 {
        click("Notify");
    }
    assert!(has("3"));
    click("Join");
    assert!(has("2") && has("Joined Travel"));
    buttons()
        .into_iter()
        .find(|b| b.tooltip_text().as_deref() == Some("Dismiss notification"))
        .unwrap()
        .emit_clicked();
    assert!(has("1") && has("Joined Travel"));
    for _ in 0..3 {
        click("Notify");
    }
    assert!(has("3"));
    click("Archive");
    let controls = buttons()
        .into_iter()
        .filter(|b| !find::<gtk::Spinner>(b.upcast_ref()).is_empty())
        .collect::<Vec<_>>();
    let settings = gtk::Settings::default().unwrap();
    let previous = settings.is_gtk_enable_animations();
    settings.set_property("gtk-enable-animations", false);
    controls[0].emit_clicked();
    assert!(!controls[0].is_sensitive() && controls[1].is_sensitive());
    assert!(!find::<gtk::Spinner>(view.upcast_ref())[0].is_active());
    settings.set_property("gtk-enable-animations", true);
    controls[1].emit_clicked();
    assert!(find::<gtk::Spinner>(view.upcast_ref())[1].is_active());
    settings.set_property("gtk-enable-animations", previous);
}
