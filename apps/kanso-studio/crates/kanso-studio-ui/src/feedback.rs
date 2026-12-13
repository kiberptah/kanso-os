//! A local photo library. Nothing is sent to the desktop or clipboard.
use gtk::{cairo::ImageSurface, glib, prelude::*};
use kanso_ui::*;
use std::cell::RefCell;
use std::time::Duration;

// These cards share one GTK window with the illustration. Wayfire cannot
// blur between siblings, so resample the landscape under each rounded face.
fn landscape(
    area: &gtk::Box,
    cr: &gtk::cairo::Context,
    cache: &RefCell<Option<((i32, i32), ImageSurface)>>,
) -> glib::Propagation {
    use gtk::cairo::{Context, Format};
    use std::f64::consts::FRAC_PI_2;
    let draw = |ctx: &Context| crate::floating::draw_coast(area, ctx, 0.54);
    let _ = cr.save();
    draw(cr);
    let _ = cr.restore();
    const STEP: i32 = 18;
    // The cards move over a static landscape. Only a resize changes the
    // sampled image. Recompute the clip for the current cards on each draw.
    let size = (area.allocated_width(), area.allocated_height());
    let mut last = cache.borrow_mut();
    let buffer = match last.as_ref() {
        Some((old, buffer)) if *old == size => buffer,
        _ => {
            let Ok(buffer) =
                ImageSurface::create(Format::ARgb32, size.0 / STEP + 1, size.1 / STEP + 1)
            else {
                return glib::Propagation::Proceed;
            };
            let Ok(small) = Context::new(&buffer) else {
                return glib::Propagation::Proceed;
            };
            small.scale(1. / STEP as f64, 1. / STEP as f64);
            draw(&small);
            &last.insert((size, buffer)).1
        }
    };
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
    let _ = cr.set_source_surface(buffer, 0., 0.);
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

#[derive(Clone)]
struct Toasts {
    slot: gtk::Box,
    archive: glib::WeakRef<gtk::Button>,
}

impl Toasts {
    fn dismiss(&self, card: &gtk::Widget) {
        if card.parent().as_ref() != Some(self.slot.upcast_ref()) {
            return;
        }
        if self.slot.focus_child().as_ref() == Some(card) {
            if let Some(source) = self.archive.upgrade() {
                source.grab_focus();
            }
        }
        self.slot.remove(card);
    }

    fn show(&self, message: &str, can_undo: bool) {
        for old in self.slot.children() {
            self.dismiss(&old);
        }
        let card = styled(row(), "feedback-glass");
        card.add(&icon("emblem-ok-symbolic"));
        let text = body(message);
        text.set_line_wrap(true);
        card.add(&text);
        if can_undo {
            let undo = button("Undo", Action::Secondary);
            let source = self.archive.clone();
            undo.connect_clicked(move |_| {
                if let Some(source) = source.upgrade() {
                    source.grab_focus();
                    source.emit_clicked();
                }
            });
            card.add(&undo);
        }
        self.slot.add(&card);
        card.show_all();
        // Dismiss only this toast, even if a different task finished meanwhile.
        let weak = card.downgrade();
        let toasts = self.clone();
        glib::timeout_add_local_once(Duration::from_secs(6), move || {
            if let Some(card) = weak.upgrade() {
                toasts.dismiss(card.upcast_ref());
            }
        });
    }
}

fn update_count(count: &gtk::Label, total: usize) {
    count.set_text(&total.to_string());
    if let Some(a) = count.accessible() {
        a.set_name(&format!("Notifications, {total}"));
    }
}

fn notifications(add: &gtk::Button, stack: &gtk::Box, count: &gtk::Label, slot: &Toasts) {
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
        let heading = label(title, "kanso-body-medium");
        heading.set_line_wrap(true);
        card.pack_start(&heading, true, true, 0);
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
                    let position = parent.children().iter().position(|w| w == &item).unwrap();
                    inbox.borrow_mut().dismiss(id);
                    parent.remove(&item);
                    let cards = parent.children();
                    update_count(&count, cards.len());
                    if let Some(next) = cards.get(position).or_else(|| cards.last()) {
                        next.child_focus(if acted {
                            gtk::DirectionType::TabForward
                        } else {
                            gtk::DirectionType::TabBackward
                        });
                    } else if let Some(add) = origin.upgrade() {
                        add.grab_focus();
                    }
                    if acted {
                        slot.show(result, false);
                    }
                }
            });
            card.add(control);
        }
        stack.add(&card);
        stack.reorder_child(&card, 0);
        update_count(&count, stack.children().len());
        card.show_all();
    });
    add.emit_clicked();
}

fn task(
    name: &str,
    busy: &str,
    done: &'static str,
    slot: &Toasts,
    fallback: &gtk::Button,
) -> gtk::Button {
    let start = styled(button(name, Action::Secondary), "feedback-task");
    if let Some(a) = start.accessible() {
        a.set_name(name);
    }
    let faces = gtk::Stack::new();
    faces.set_halign(gtk::Align::Center);
    let ready = label(name, "kanso-body-medium");
    ready.set_xalign(0.5);
    faces.add_named(&ready, "ready");
    let working = row();
    let spinner = gtk::Spinner::new();
    working.add(&spinner);
    working.add(&label(busy, "kanso-body-medium"));
    faces.add_named(&working, "busy");
    start.remove(&start.child().unwrap());
    start.add(&faces);
    let slot = slot.clone();
    let fallback = fallback.downgrade();
    let busy = busy.to_owned();
    start.connect_clicked(move |b| {
        let focused = b.is_focus();
        b.set_sensitive(false);
        if focused
            && !b
                .parent()
                .is_some_and(|parent| parent.child_focus(gtk::DirectionType::TabForward))
        {
            if let Some(fallback) = fallback.upgrade() {
                fallback.grab_focus();
            }
        }
        if let Some(a) = b.accessible() {
            a.set_description(&busy);
        }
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
                if let Some(a) = b.accessible() {
                    a.set_description("");
                }
                slot.show(done, false);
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
    let backdrop = RefCell::new(None);
    preview.connect_draw(move |area, cr| landscape(area, cr, &backdrop));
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
    let slot = Toasts {
        slot,
        archive: archive.downgrade(),
    };
    notifications(&add, &stack, &count, &slot);
    let target = slot.clone();
    copy.connect_clicked(move |_| target.show("Link copied", false));
    let target = slot.clone();
    let archived = std::cell::Cell::new(false);
    archive.connect_clicked(move |b| {
        archived.set(!archived.get());
        if archived.get() {
            b.set_label("Restore");
            state.set_text("Archived");
            target.show("Photo archived", true);
        } else {
            b.set_label("Archive");
            state.set_text("In library");
            target.show("Photo restored", false);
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
    tasks.add(&task("Sync album", "Syncing…", "Album synced", &slot, &add));
    tasks.add(&task(
        "Export photo",
        "Exporting…",
        "Photo exported",
        &slot,
        &add,
    ));
    let note = supporting("Simulated actions only. Your files stay unchanged.");
    note.set_max_width_chars(28);
    tasks.add(&note);
    below.add(&tasks);
    page.add(&below);
    page
}

#[cfg(test)]
pub fn verify(view: &gtk::ScrolledWindow) {
    use crate::find;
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
    let action = |name: &str| {
        buttons()
            .into_iter()
            .find(|b| b.label().as_deref() == Some(name))
            .unwrap()
    };
    action("Undo").grab_focus();
    click("Copy link");
    assert!(action("Restore").is_focus());
    click("Restore");
    click("Archive");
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
    controls[0].grab_focus();
    controls[0].emit_clicked();
    assert!(!controls[0].is_sensitive() && controls[1].is_sensitive());
    assert!(controls[1].is_focus());
    assert!(!find::<gtk::Spinner>(view.upcast_ref())[0].is_active());
    settings.set_property("gtk-enable-animations", true);
    controls[1].emit_clicked();
    assert!(action("Notify").is_focus());
    assert!(find::<gtk::Spinner>(view.upcast_ref())[1].is_active());
    settings.set_property("gtk-enable-animations", previous);
}
