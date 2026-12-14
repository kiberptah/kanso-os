//! Floating modal cards. Wayfire supplies blur for translucent windows.
use crate::{column, styled, SECTION};
use gtk::{gdk, glib, prelude::*};

pub fn card(acrylic: bool) -> gtk::Box {
    let card = styled(column(SECTION), "ku-dialog-card");
    if acrylic {
        card.style_context().add_class("acrylic");
    }
    card
}

/// The parent window must wrap its content in a GtkOverlay. Connect the
/// caller's confirm handler first so it can read the form before dismissal.
pub fn present(
    opener: &gtk::Button,
    heading: &str,
    card: &gtk::Box,
    cancel: &gtk::Button,
    confirm: &gtk::Button,
    destructive: bool,
    focus: &gtk::Widget,
) {
    let parent = opener
        .toplevel()
        .unwrap()
        .downcast::<gtk::Window>()
        .unwrap();
    let host = parent.child().unwrap().downcast::<gtk::Overlay>().unwrap();
    let content = host.child().unwrap();
    let shade = styled(gtk::EventBox::new(), "ku-dialog-dim");
    host.add_overlay(&shade);
    content.set_sensitive(false);
    let window = styled(
        gtk::Window::new(gtk::WindowType::Toplevel),
        "ku-dialog-window",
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
    window.add(card);
    let pointer = crate::focus::configure_focus(&window);
    window.connect_destroy(move |_| pointer.reset());
    let default = if destructive { cancel } else { confirm };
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
    // A resident Settings window hides on close. Its modal must leave
    // with it, including when a separate process issued the hide command.
    let modal = window.downgrade();
    let on_hide = parent.connect_hide(move |_| {
        if let Some(modal) = modal.upgrade() {
            modal.close();
        }
    });
    let on_hide = std::cell::Cell::new(Some(on_hide));
    let restore = opener.downgrade();
    let dim = shade.downgrade();
    let background = content.downgrade();
    let host = host.downgrade();
    window.connect_destroy(move |w| {
        if let Some(parent) = w.transient_for() {
            if let Some(handler) = on_hide.take() {
                parent.disconnect(handler);
            }
            crate::focus::transfer_focus_cue(w, &parent);
        }
        if let (Some(host), Some(dim)) = (host.upgrade(), dim.upgrade()) {
            host.remove(&dim);
        }
        if let Some(content) = background.upgrade() {
            content.set_sensitive(true);
        }
        if let Some(opener) = restore.upgrade() {
            opener.grab_focus();
        }
    });
    for b in [cancel, confirm] {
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
