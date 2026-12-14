//! Floating modal dialogs for the simulated photo. Wayfire blurs each window.
use crate::settings::{preference, toggle};
#[cfg(test)]
use gtk::gdk;
use gtk::prelude::*;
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
    let card = dialog::card(acrylic);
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
            let entry = kanso_ui::entry();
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
    dialog::present(
        opener,
        heading,
        &card,
        &cancel,
        &confirm,
        example == Example::Delete,
        &focus,
    );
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
                .find(|b| b.style_context().has_class("ku-dialog-card"))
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
    // A daemon-style parent can be hidden without being destroyed.
    let opener = button(gallery.upcast_ref(), "Delete");
    opener.emit_clicked();
    assert!(!opener.is_sensitive());
    parent.hide();
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
    assert!(opener.is_sensitive());
    assert_eq!(host.children().len(), 1);
    parent.close();
}
