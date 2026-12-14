//! Floating modal dialogs for the simulated photo. Wayfire blurs each window.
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
    let acrylic = toggle(true);
    page.add(&preference("Translucent acrylic", &acrylic));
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
        let acrylic = acrylic.clone();
        let photo = photo.clone();
        open.connect_clicked(move |b| {
            show(b, acrylic.is_active(), example, &photo);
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

fn show(opener: &gtk::Button, acrylic: bool, example: Example, photo: &Photo) {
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
    let window = styled(
        gtk::Window::new(gtk::WindowType::Toplevel),
        "studio dialog-window",
    );
    window.set_title(heading);
    window.set_transient_for(Some(&parent));
    window.set_modal(true);
    window.set_destroy_with_parent(true);
    // An explicit titlebar requests client-side decoration on Wayland.
    // Keep it hidden because the card already contains the heading.
    let titlebar = column(0);
    titlebar.set_no_show_all(true);
    window.set_titlebar(Some(&titlebar));
    window.set_resizable(false);
    window.set_position(gtk::WindowPosition::CenterOnParent);
    if let Some(visual) = parent.visual() {
        window.set_visual(Some(&visual));
    }
    window.add(&card);
    let pointer = crate::configure_focus(&window);
    window.connect_destroy(move |_| pointer.reset());
    let default = if example == Example::Delete {
        &cancel
    } else {
        &confirm
    };
    default.set_can_default(true);
    window.set_default(Some(default));
    let quit = cancel.downgrade();
    window.connect_key_press_event(move |_, e| {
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
    window.connect_destroy(move |w| {
        if let Some(parent) = w.transient_for() {
            crate::transfer_focus_cue(w, &parent);
        }
        if let (Some(host), Some(dim)) = (host.upgrade(), dim.upgrade()) {
            host.remove(&dim);
        }
        if let Some(gallery) = background.upgrade() {
            gallery.set_sensitive(true);
        }
        if let Some(opener) = restore.upgrade() {
            opener.grab_focus();
        }
    });
    for b in [&cancel, &confirm] {
        let owner = window.downgrade();
        b.connect_clicked(move |_| {
            if let Some(w) = owner.upgrade() {
                w.close();
            }
        });
    }
    shade.show_all();
    window.show_all();
    focus.grab_focus();
}

#[cfg(test)]
pub fn verify() {
    let parent = gtk::Window::new(gtk::WindowType::Toplevel);
    let host = gtk::Overlay::new();
    let gallery = page();
    host.add(&gallery);
    parent.add(&host);
    let pointer = crate::configure_focus(&parent);
    parent.show_all();
    let options = crate::find::<gtk::Switch>(gallery.upcast_ref());
    assert_eq!(options.len(), 1);
    let acrylic_switch = &options[0];
    assert!(acrylic_switch.is_active());
    let button = |root: &gtk::Widget, label: &str| {
        crate::find::<gtk::Button>(root)
            .into_iter()
            .find(|b| b.label().as_deref() == Some(label))
            .unwrap()
    };
    let status = crate::find::<gtk::Label>(gallery.upcast_ref())
        .into_iter()
        .find(|l| l.text().starts_with("Preview only"))
        .unwrap();
    let original = status.text();
    for acrylic in [true, false, true] {
        acrylic_switch.set_active(acrylic);
        for example in ["Delete", "Preferences", "Rename"] {
            let opener = button(gallery.upcast_ref(), example);
            parent.set_focus_visible(true);
            opener.emit_clicked();
            assert!(!opener.is_sensitive());
            let owner = gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Window>().ok())
                .find(|w| w.transient_for().as_ref() == Some(&parent))
                .unwrap();
            assert!(owner != parent && owner.is_modal());
            assert!(owner.titlebar().is_some_and(|t| !t.is_visible()));
            let cancel = button(owner.upcast_ref(), "Cancel");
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
            if example == "Delete" {
                assert!(cancel.has_default());
            }
            if example == "Rename" {
                let entry = owner.focused_widget().and_downcast::<gtk::Entry>().unwrap();
                pointer.emit_by_name::<()>("pressed", &[&1i32, &0f64, &0f64]);
                assert!(entry.is_focus());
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
            assert_eq!(status.text(), original);
        }
    }
    parent.close();
}
