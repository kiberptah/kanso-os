//! Compare a transient window with a sheet on the same simulated photo.
use crate::settings::{preference, toggle};
use gtk::{gdk, glib, prelude::*};
use kanso_ui::*;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, PartialEq)]
enum Example {
    Rename,
    Delete,
    Preferences,
}

#[derive(Clone)]
struct Photo {
    name: gtk::Label,
    status: gtk::Label,
    captions: Rc<Cell<bool>>,
    location: Rc<Cell<bool>>,
    date: Rc<Cell<bool>>,
}

pub fn page() -> gtk::Box {
    let page = column(SECTION);
    let sheet = toggle(false);
    let acrylic = toggle(false);
    let options = column(GAP);
    options.add(&preference("Attach dialogs to the top of Studio", &sheet));
    options.add(&preference("Translucent acrylic", &acrylic));
    page.add(&options);
    let scene = styled(column(0), "coast-scene");
    let bar = styled(row(), "coast-toolbar");
    let photo = Photo {
        name: label("Coast.jpg", "kanso-subtitle"),
        status: supporting("Preview only. Your files and settings stay unchanged."),
        captions: Rc::new(Cell::new(true)),
        location: Rc::new(Cell::new(false)),
        date: Rc::new(Cell::new(true)),
    };
    photo.name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    photo.name.set_max_width_chars(24);
    bar.add(&icon("image-x-generic-symbolic"));
    bar.pack_start(&photo.name, true, true, 0);
    for (name, example) in [
        ("Preferences", Example::Preferences),
        ("Rename", Example::Rename),
        ("Delete", Example::Delete),
    ] {
        let open = button(name, Action::Secondary);
        let sheet = sheet.clone();
        let acrylic = acrylic.clone();
        let photo = photo.clone();
        open.connect_clicked(move |b| {
            show(b, sheet.is_active(), acrylic.is_active(), example, &photo);
        });
        bar.add(&open);
    }
    scene.add(&bar);
    let image = crate::floating::coastline();
    image.set_height_request(288);
    scene.add(&image);
    page.add(&scene);
    page.add(&photo.status);
    page
}

// Wayfire blurs separate windows, but a sheet shares Studio's surface.
// Sample the dimmed gallery before GTK paints the sheet and its controls.
fn frost_sheet(card: &gtk::Box) {
    use gtk::cairo::{Context, Extend, Filter, Format, ImageSurface, Operator};
    use std::f64::consts::{FRAC_PI_2, PI};

    const STEP: i32 = 18;
    const R: f64 = 18.; // .dialog-card.attached bottom corners
    let cache = std::cell::RefCell::new(None);
    card.connect_draw(move |card, cr| {
        let (w, h) = (card.allocated_width(), card.allocated_height());
        let (x, y) = cr.user_to_device(0., 0.);
        let key = (x, y, w, h);
        let mut last = cache.borrow_mut();
        let buffer = match last.as_ref() {
            Some((old, buffer)) if *old == key => buffer,
            _ => {
                let Ok(buffer) = ImageSurface::create(Format::ARgb32, w / STEP + 1, h / STEP + 1)
                else {
                    return glib::Propagation::Proceed;
                };
                let Ok(small) = Context::new(&buffer) else {
                    return glib::Propagation::Proceed;
                };
                small.scale(1. / STEP as f64, 1. / STEP as f64);
                let _ = small.set_source_surface(cr.target(), -x, -y);
                small.source().set_filter(Filter::Good);
                let _ = small.paint();
                &last.insert((key, buffer)).1
            }
        };
        // The CSS margins reserve space for the shadow outside the glass.
        let style = card.style_context();
        let margin = style.margin(style.state());
        let left = f64::from(margin.left);
        let top = f64::from(margin.top);
        let right = f64::from(w) - f64::from(margin.right);
        let bottom = f64::from(h) - f64::from(margin.bottom);
        let _ = cr.save();
        cr.move_to(left, top);
        cr.line_to(right, top);
        cr.arc(right - R, bottom - R, R, 0., FRAC_PI_2);
        cr.arc(left + R, bottom - R, R, FRAC_PI_2, PI);
        cr.clip();
        cr.scale(STEP as f64, STEP as f64);
        let _ = cr.set_source_surface(buffer, 0., 0.);
        cr.source().set_extend(Extend::Pad);
        cr.source().set_filter(Filter::Bilinear);
        cr.set_operator(Operator::Source);
        let _ = cr.paint();
        let _ = cr.restore();
        glib::Propagation::Proceed
    });
}

fn show(
    opener: &gtk::Button,
    attached: bool,
    acrylic: bool,
    example: Example,
    photo: &Photo,
) -> gtk::Button {
    let parent = opener
        .toplevel()
        .unwrap()
        .downcast::<gtk::Window>()
        .unwrap();
    let host = parent.child().unwrap().downcast::<gtk::Overlay>().unwrap();
    let gallery = host.child().unwrap();
    let shade = styled(gtk::EventBox::new(), "dialog-dim");
    host.add_overlay(&shade);
    gallery.set_sensitive(false);
    let card = styled(column(SECTION), "dialog-card");
    if acrylic {
        card.style_context().add_class("acrylic");
    }
    let (heading, action) = match example {
        Example::Rename => ("Rename photo", "Rename"),
        Example::Delete => ("Delete photo?", "Delete"),
        Example::Preferences => ("Photo preferences", "Save"),
    };
    if example == Example::Preferences {
        card.style_context().add_class("preferences");
    }
    card.add(&label(heading, "kanso-heading"));
    let buttons = row();
    buttons.set_halign(gtk::Align::End);
    let cancel = button("Cancel", Action::Secondary);
    let confirm = button(
        action,
        if example == Example::Delete {
            Action::Destructive
        } else {
            Action::Primary
        },
    );
    buttons.add(&cancel);
    buttons.add(&confirm);
    let mut focus = cancel.clone().upcast::<gtk::Widget>();
    let status = photo.status.clone();
    match example {
        Example::Delete => {
            let text = supporting(&format!(
                "“{}” will be permanently deleted. This action can’t be undone.",
                photo.name.text()
            ));
            text.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
            text.set_max_width_chars(40);
            card.add(&text);
            confirm.connect_clicked(move |_| {
                status.set_text("Deletion simulated. The preview photo is still available.")
            });
        }
        Example::Rename => {
            let entry = styled(gtk::Entry::new(), "ku-entry kanso-body");
            if let Some(a) = entry.accessible() {
                a.set_name("File name");
            }
            entry.set_text(&photo.name.text());
            entry.set_max_length(64);
            entry.set_activates_default(true);
            let field = column(3);
            field.add(&entry);
            field.add(&crate::settings::require_text(
                &entry,
                &confirm,
                "Enter a file name.",
            ));
            card.add(&crate::settings::group("File name", &field));
            focus = entry.clone().upcast();
            let name = photo.name.clone();
            let weak = entry.downgrade();
            confirm.connect_clicked(move |_| {
                if let Some(entry) = weak.upgrade() {
                    name.set_text(entry.text().trim());
                    status.set_text("Renamed in this preview only.");
                }
            });
        }
        Example::Preferences => {
            let rows = column(16);
            let mut edits = Vec::new();
            for (title, saved) in [
                ("Show captions", &photo.captions),
                ("Show capture date", &photo.date),
                ("Include location when sharing", &photo.location),
            ] {
                let edit = toggle(saved.get());
                rows.add(&preference(title, &edit));
                edits.push((saved.clone(), edit));
            }
            focus = edits[0].1.clone().upcast();
            card.add(&rows);
            confirm.connect_clicked(move |_| {
                for (saved, edit) in &edits {
                    saved.set(edit.is_active());
                }
                status.set_text("Preferences saved for this preview only.");
            });
        }
    }
    card.add(&buttons);
    let window = if attached {
        card.style_context().add_class("attached");
        if acrylic {
            frost_sheet(&card);
        }
        card.set_halign(gtk::Align::Center);
        card.set_valign(gtk::Align::Start);
        shade.add(&card);
        parent.clone()
    } else {
        let dialog = styled(
            gtk::Window::new(gtk::WindowType::Toplevel),
            "studio dialog-window",
        );
        dialog.set_title(heading);
        dialog.set_transient_for(Some(&parent));
        dialog.set_modal(true);
        dialog.set_destroy_with_parent(true);
        // An explicit titlebar requests client-side decoration on Wayland.
        // Keep it hidden because the card already contains the heading.
        let titlebar = column(0);
        titlebar.set_no_show_all(true);
        dialog.set_titlebar(Some(&titlebar));
        dialog.set_resizable(false);
        dialog.set_position(gtk::WindowPosition::CenterOnParent);
        if let Some(visual) = parent.visual() {
            dialog.set_visual(Some(&visual));
        }
        dialog.add(&card);
        let pointer = crate::configure_focus(&dialog);
        dialog.connect_destroy(move |_| pointer.reset());
        dialog
    };
    let default = if example == Example::Delete {
        &cancel
    } else {
        &confirm
    };
    default.set_can_default(true);
    window.set_default(Some(default));
    let quit = cancel.downgrade();
    let handler = window.connect_key_press_event(move |_, e| {
        if e.keyval() == gdk::keys::constants::Escape {
            if let Some(button) = quit.upgrade() {
                button.emit_clicked();
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    let restore = opener.downgrade();
    let dim = shade.downgrade();
    let background = gallery.downgrade();
    let host = host.downgrade();
    let handler = Cell::new(Some(handler));
    let dismiss = move |w: &gtk::Window| {
        if let Some(id) = handler.take() {
            if !attached {
                if let Some(parent) = w.transient_for() {
                    crate::transfer_focus_cue(w, &parent);
                }
            }
            w.disconnect(id);
            w.set_default(None::<&gtk::Widget>);
            if let (Some(host), Some(dim)) = (host.upgrade(), dim.upgrade()) {
                host.remove(&dim);
            }
            if let Some(gallery) = background.upgrade() {
                gallery.set_sensitive(true);
            }
            if let Some(opener) = restore.upgrade() {
                opener.grab_focus();
            }
        }
    };
    if attached {
        let dismiss = Rc::new(dismiss);
        for b in [&cancel, &confirm] {
            let owner = window.downgrade();
            let dismiss = dismiss.clone();
            b.connect_clicked(move |_| {
                if let Some(w) = owner.upgrade() {
                    dismiss(&w);
                }
            });
        }
    } else {
        window.connect_destroy(dismiss);
        for b in [&cancel, &confirm] {
            let owner = window.downgrade();
            b.connect_clicked(move |_| {
                if let Some(w) = owner.upgrade() {
                    w.close();
                }
            });
        }
    }
    shade.show_all();
    if !attached {
        window.show_all();
    }
    focus.grab_focus();
    cancel
}

#[cfg(test)]
pub fn verify() {
    let parent = gtk::Window::new(gtk::WindowType::Toplevel);
    let host = gtk::Overlay::new();
    let opener = button("Open", Action::Secondary);
    host.add(&opener);
    parent.add(&host);
    let pointer = crate::configure_focus(&parent);
    parent.show_all();
    let photo = Photo {
        name: body("Coast.jpg"),
        status: supporting("Unchanged"),
        captions: Rc::new(Cell::new(true)),
        location: Rc::new(Cell::new(false)),
        date: Rc::new(Cell::new(true)),
    };
    for (attached, acrylic) in [(false, false), (false, true), (true, true), (true, false)] {
        for example in [Example::Delete, Example::Preferences, Example::Rename] {
            parent.set_focus_visible(true);
            let cancel = show(&opener, attached, acrylic, example, &photo);
            assert!(!opener.is_sensitive());
            let owner = cancel
                .toplevel()
                .unwrap()
                .downcast::<gtk::Window>()
                .unwrap();
            assert_eq!(owner == parent, attached);
            let card = crate::find::<gtk::Box>(owner.upcast_ref())
                .into_iter()
                .find(|b| b.style_context().has_class("dialog-card"))
                .unwrap();
            let style = card.style_context();
            let fill = style
                .style_property_for_state("background-color", style.state())
                .get::<gdk::RGBA>()
                .unwrap();
            assert!(fill.alpha() > 0.);
            assert_eq!(fill.alpha() < 1., acrylic);
            assert_eq!(card.opacity(), 1.);
            assert!(
                owner.gets_focus_visible() && owner.style_context().has_class("keyboard-focus")
            );
            if !attached {
                assert!(!owner.titlebar().unwrap().is_visible());
            }
            if example == Example::Delete {
                assert!(cancel.has_default());
            }
            if example == Example::Rename {
                let entry = owner.focused_widget().and_downcast::<gtk::Entry>().unwrap();
                if attached {
                    pointer.emit_by_name::<()>("pressed", &[&1i32, &0f64, &0f64]);
                    assert!(entry.is_focus());
                }
                let confirm = owner.default_widget().unwrap();
                entry.set_text("   ");
                assert!(entry.style_context().has_class("error") && !confirm.is_sensitive());
                entry.set_text("New name.jpg");
                assert!(!entry.style_context().has_class("error") && confirm.is_sensitive());
            }
            owner.set_focus_visible(false);
            cancel.emit_clicked();
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
            assert!(opener.is_sensitive());
            assert!(!parent.gets_focus_visible());
            assert_eq!(parent.focused_widget().as_ref(), Some(opener.upcast_ref()));
            assert_eq!(host.children().len(), 1);
            assert_eq!(photo.status.text(), "Unchanged");
        }
    }
    parent.close();
}
