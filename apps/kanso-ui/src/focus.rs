//! Leading keyboard cursor shared by lists, choices and disclosure headings.
use gtk::{cairo::Context, gdk, glib::Propagation, prelude::*};

pub fn choices(items: &[(&str, &str)], initial: usize) -> gtk::ListBox {
    let list = crate::choices(items, initial);
    mark_rows(&list);
    list
}

pub fn mark_rows(list: &gtk::ListBox) {
    for row in list.children() {
        side_mark(&row);
    }
}

fn invalidate_side_mark_gutter(w: &gtk::Widget) {
    if !w.is_mapped() {
        return;
    }
    let Some(window) = w.toplevel() else { return };
    if let Some((x, y)) = w.translate_coordinates(&window, 0, 0) {
        window.queue_draw_area(x - 10, y, w.allocated_width() + 20, w.allocated_height());
    }
}

pub fn side_mark(widget: &impl IsA<gtk::Widget>) {
    if widget.style_context().has_class("ku-side-mark") {
        return;
    }
    widget.style_context().add_class("ku-side-mark");
    widget.connect_draw(|w, cr| {
        draw_focus_mark(w.upcast_ref(), cr);
        Propagation::Proceed
    });
    // Marks and the leading end of a gradient extend into the gutter.
    // Invalidate it on every transition frame, including the last clear one.
    widget.connect_style_updated(|w| invalidate_side_mark_gutter(w.upcast_ref()));
}

/// Programmatically show or hide the shared leading focus mark on rows hosted
/// inside non-focusable layer-shell popups (e.g., output drawers or window menus).
pub fn set_side_mark_active(widget: &impl IsA<gtk::Widget>, active: bool) {
    let style = widget.style_context();
    let had = style.has_class("ku-side-mark-active");
    if active == had {
        return;
    }
    if active {
        style.add_class("ku-side-mark-active");
    } else {
        style.remove_class("ku-side-mark-active");
    }
    invalidate_side_mark_gutter(widget.upcast_ref());
}

/// Keep the keyboard cursor separate from the selected fill, including
/// when Ctrl+Up/Down moves it to an unselected row.
fn draw_focus_mark(widget: &gtk::Widget, cr: &Context) {
    if !widget.has_visible_focus() && !widget.style_context().has_class("ku-side-mark-active") {
        return;
    }
    let Some(color) = widget.style_context().lookup_color("kanso_focus_ring") else {
        return;
    };
    let x = if widget.direction() == gtk::TextDirection::Rtl {
        f64::from(widget.allocated_width()) + 7.5
    } else {
        -7.5
    };
    // Keep an expanded section's cursor beside its heading.
    let heading = widget
        .downcast_ref::<gtk::Expander>()
        .and_then(|e| e.label_widget());
    let (center, height) = heading
        .and_then(|label| {
            let height = label.allocated_height();
            label
                .translate_coordinates(widget, 0, height / 2)
                .map(|(_, y)| (f64::from(y), height))
        })
        .unwrap_or((
            f64::from(widget.allocated_height()) / 2.,
            widget.allocated_height(),
        ));
    let half = (f64::from(height) / 2. - 1.5).clamp(1., 9.5);
    if cr.save().is_ok() {
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        for (width, alpha) in [(9., 0.04), (7., 0.07), (5., 0.12), (3., 1.)] {
            cr.set_source_rgba(
                color.red(),
                color.green(),
                color.blue(),
                color.alpha() * alpha,
            );
            cr.set_line_width(width);
            cr.move_to(x, center - half);
            cr.line_to(x, center + half);
            let _ = cr.stroke();
        }
        let _ = cr.restore();
    }
}

fn text_field(widget: &gtk::Widget) -> bool {
    widget.is::<gtk::Entry>() || widget.is::<gtk::TextView>()
}

pub fn end_edit(window: &gtk::Window, field: &gtk::Widget) {
    window.set_focus(None::<&gtk::Widget>);
    if let Some(entry) = field.downcast_ref::<gtk::Entry>() {
        entry.select_region(entry.position(), entry.position());
    } else if let Some(label) = field.downcast_ref::<gtk::Label>() {
        label.select_region(0, 0);
    } else if let Some(view) = field.downcast_ref::<gtk::TextView>() {
        if let Some(buf) = view.buffer() {
            buf.place_cursor(&buf.iter_at_offset(buf.cursor_position()));
        }
    }
}

fn reveals_focus(event: &gdk::EventKey, focused: Option<&gtk::Widget>) -> bool {
    use gdk::{keys::constants as key, ModifierType as Mod};
    if event.event_type() != gdk::EventType::KeyPress {
        return false;
    }
    let mods = event.state() & gtk::accelerator_get_default_mod_mask();
    if matches!(event.keyval(), key::Tab | key::ISO_Left_Tab | key::KP_Tab) {
        return (mods - Mod::SHIFT_MASK).is_empty();
    }
    if focused.is_some_and(|w| {
        text_field(w)
            || w.style_context().has_class("shortcut-recording")
            || w.style_context().has_class("kanso-recording")
    }) {
        return false;
    }
    (mods - Mod::SHIFT_MASK - Mod::CONTROL_MASK).is_empty()
        && matches!(
            event.keyval(),
            key::Left
                | key::Right
                | key::Up
                | key::Down
                | key::Home
                | key::End
                | key::Page_Up
                | key::Page_Down
                | key::KP_Left
                | key::KP_Right
                | key::KP_Up
                | key::KP_Down
                | key::KP_Home
                | key::KP_End
                | key::KP_Page_Up
                | key::KP_Page_Down
        )
}

pub(crate) fn transfer_focus_cue(from: &gtk::Window, to: &gtk::Window) {
    let visible = from.gets_focus_visible();
    if visible {
        to.style_context().add_class("keyboard-focus");
    } else {
        to.style_context().remove_class("keyboard-focus");
    }
    to.set_focus_visible(visible);
}

pub fn configure_focus(window: &gtk::Window) -> gtk::GestureMultiPress {
    if let Some(parent) = window.transient_for() {
        transfer_focus_cue(&parent, window);
    } else {
        window.set_focus_visible(false);
    }
    // GTK may reveal focus on either half of any keystroke. Filter only
    // transitions into keyboard mode so an existing cue survives typing.
    window.connect_focus_visible_notify(|window| {
        if !window.gets_focus_visible() || window.style_context().has_class("keyboard-focus") {
            return;
        }
        let Some(event) = gtk::current_event().and_then(|e| e.downcast::<gdk::EventKey>().ok())
        else {
            return;
        };
        if !reveals_focus(&event, window.focused_widget().as_ref()) {
            window.set_focus_visible(false);
        }
    });
    window.connect_focus_visible_notify(|window| {
        let style = window.style_context();
        if window.gets_focus_visible() {
            style.add_class("keyboard-focus");
        } else {
            style.remove_class("keyboard-focus");
        }
        // GTK3 can cache an ancestor selector through a change in input
        // method. Update the actual target too, including a stationary thumb.
        if let Some(target) = window.focused_widget() {
            if window.gets_focus_visible() {
                target.style_context().add_class("ku-key-target");
            } else {
                target.style_context().remove_class("ku-key-target");
            }
        }
        // The focused row may not change when the input method changes.
        window.queue_draw();
    });

    window.connect_set_focus(|win, child| {
        if let Some(old) = win.focused_widget() {
            old.style_context().remove_class("ku-key-target");
        }
        if let Some(child) = child.filter(|_| win.gets_focus_visible()) {
            child.style_context().add_class("ku-key-target");
        }
    });
    // Observe the press before a child consumes it. Keep GTK focus and leave
    // the sequence unclaimed so dragging the thumb or selecting a row works.
    let pointer = gtk::GestureMultiPress::new(window);
    pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
    pointer.set_button(0);
    let weak = window.downgrade();
    pointer.connect_pressed(move |_, _, x, y| {
        if let Some(window) = weak.upgrade() {
            window.set_focus_visible(false);
            // A modal dialog keeps its active field on background clicks.
            if window.default_widget().is_some() {
                return;
            }
            if let Some(field) = window.focused_widget().filter(|w| {
                text_field(w)
                    || w.downcast_ref::<gtk::Label>()
                        .is_some_and(|l| l.is_selectable())
            }) {
                let inside = window
                    .translate_coordinates(&field, x as i32, y as i32)
                    .is_some_and(|(x, y)| {
                        x >= 0
                            && y >= 0
                            && x < field.allocated_width()
                            && y < field.allocated_height()
                    });
                if !inside {
                    end_edit(&window, &field);
                }
            }
        }
    });
    pointer
}
