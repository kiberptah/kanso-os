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
    page.add(&preference("Attach dialogs to the top of Studio", &sheet));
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
        let photo = photo.clone();
        open.connect_clicked(move |b| {
            show(b, sheet.is_active(), example, &photo);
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

fn show(opener: &gtk::Button, attached: bool, example: Example, photo: &Photo) -> gtk::Button {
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
    for attached in [false, true] {
        for example in [Example::Delete, Example::Preferences, Example::Rename] {
            parent.set_focus_visible(true);
            let cancel = show(&opener, attached, example, &photo);
            assert!(!opener.is_sensitive());
            let owner = cancel
                .toplevel()
                .unwrap()
                .downcast::<gtk::Window>()
                .unwrap();
            assert_eq!(owner == parent, attached);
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
