//! Reusable GTK3 components. Load CSS after the shared Kanso theme layers.
use gtk::prelude::*;
use gtk::{Box, Button, IconSize, Image, Label, Orientation};

pub mod category;
pub mod dialog;
mod dropdown;
pub mod file_picker;
pub mod focus;
pub mod foundation;
pub use dropdown::Dropdown;
mod segmented;
pub use segmented::{segmented, Segmented};
pub mod settings;
mod sidebar;
pub use sidebar::{sidebar, sidebar_fade, sidebar_headers};
mod toggle;
pub use toggle::Toggle;

/// Load after the palette and type roles, before application overrides.
pub fn stylesheet(dark: bool) -> &'static str {
    if dark {
        concat!(
            include_str!("components.css"),
            "\n",
            include_str!("components-dark.css")
        )
    } else {
        CSS
    }
}

pub const CSS: &str = include_str!("components.css");
/// Append to CSS in dark mode, before any user overrides.
pub const DARK_CSS: &str = include_str!("components-dark.css");
pub const GAP: i32 = 12;
pub const SECTION: i32 = 24;

pub fn styled<T: IsA<gtk::Widget>>(widget: T, classes: &str) -> T {
    for class in classes.split_whitespace() {
        widget.style_context().add_class(class);
    }
    if widget.is::<gtk::Button>() || widget.is::<gtk::Switch>() {
        pointer_feedback(widget.upcast_ref());
    } else if let Some(view) = widget
        .upcast_ref::<gtk::Widget>()
        .downcast_ref::<gtk::ScrolledWindow>()
    {
        attach_scrollbars(view);
    }
    widget
}

// GTK3 controls often share their drawing window with siblings. Change the
// cursor on the input window that received the crossing event instead.
fn pointer_feedback(widget: &gtk::Widget) {
    use gtk::{gdk, glib::Propagation};
    if widget.style_context().has_class("ku-pointer") {
        return;
    }
    widget.style_context().add_class("ku-pointer");
    if let Some(button) = widget.downcast_ref::<Button>() {
        // A busy or boundary action can become insensitive under the pointer
        // without ever receiving a crossing event.
        button.connect_state_flags_changed(|button, old| {
            if (old ^ button.state_flags()).contains(gtk::StateFlags::INSENSITIVE) {
                update_button_cursor(button);
            }
        });
    }
    widget.add_events(gdk::EventMask::ENTER_NOTIFY_MASK | gdk::EventMask::LEAVE_NOTIFY_MASK);
    widget.connect_enter_notify_event(|widget, event| {
        if !widget.is_sensitive() {
            return Propagation::Proceed;
        }
        if let Some(window) = event.window() {
            let cursor = gdk::Cursor::from_name(&window.display(), "pointer");
            window.set_cursor(cursor.as_ref());
        }
        Propagation::Proceed
    });
    widget.connect_leave_notify_event(|_, event| {
        if let Some(window) = event.window() {
            window.set_cursor(None);
        }
        Propagation::Proceed
    });
}

pub fn row() -> Box {
    Box::new(Orientation::Horizontal, GAP)
}

pub fn column(gap: i32) -> Box {
    Box::new(Orientation::Vertical, gap)
}

pub fn label(text: &str, role: &str) -> Label {
    let l = styled(Label::new(Some(text)), role);
    l.set_xalign(0.);
    l
}

fn wrapping_label(text: &str, role: &str) -> Label {
    let name = label(text, role);
    name.set_line_wrap(true);
    name.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
    name
}

pub fn body(text: &str) -> Label {
    label(text, "kanso-body")
}

pub fn supporting(text: &str) -> Label {
    let l = label(text, "kanso-body ku-muted");
    l.set_line_wrap(true);
    l.set_max_width_chars(55);
    l
}

pub fn section(title: &str) -> Box {
    let panel = column(GAP);
    panel.add(&label(title, "kanso-heading"));
    panel
}

pub fn setting(title: &str, control: &impl IsA<gtk::Widget>) -> Box {
    let line = row();
    let name = body(title);
    name.set_line_wrap(true);
    line.pack_start(&name, true, true, 0);
    control.set_valign(gtk::Align::Center);
    if let Some(accessible) = control.accessible() {
        accessible.set_name(title);
    }
    line.add(control);
    line
}

#[derive(Clone, Copy)]
pub enum Action {
    Primary,
    Secondary,
    Quiet,
    Destructive,
}

pub fn button(text: &str, action: Action) -> Button {
    action_button(Button::with_label(text), action)
}

pub fn action_button<T: IsA<Button>>(button: T, action: Action) -> T {
    set_action(&button, action);
    button
}

pub fn set_action(button: &impl IsA<Button>, action: Action) {
    let class = match action {
        Action::Primary => "ku-primary",
        Action::Secondary => "ku-secondary",
        Action::Quiet => "ku-quiet",
        Action::Destructive => "ku-destructive",
    };
    let btn = button.upcast_ref::<Button>();
    let style = btn.style_context();
    for old in ["ku-primary", "ku-secondary", "ku-quiet", "ku-destructive"] {
        if old != class {
            style.remove_class(old);
        }
    }
    for c in ["ku-button", "kanso-body-medium", class] {
        style.add_class(c);
    }
    pointer_feedback(btn.upcast_ref());
}

pub fn icon(name: &str) -> Image {
    Image::from_icon_name(Some(name), IconSize::Button)
}

pub fn icon_button(name: &str, description: &str) -> Button {
    icon_button_with_image(name, description).0
}

/// Retain the image for controls that update in place with their device state.
pub fn icon_button_with_image(name: &str, description: &str) -> (Button, Image) {
    let b = styled(Button::new(), "ku-button ku-quiet ku-icon");
    let image = configure_icon(&b, name, description);
    (b, image)
}

fn configure_icon(b: &Button, name: &str, description: &str) -> Image {
    let image = icon(name);
    b.set_always_show_image(true);
    b.set_image(Some(&image));
    b.set_tooltip_text(Some(description));
    if let Some(accessible) = b.accessible() {
        accessible.set_name(description);
    }
    image
}

/// Native floating commands and submenus. GTK owns the popup surface, grab
/// and keyboard navigation. Reserve a check column only when an item needs it.
pub fn context_menu() -> gtk::Menu {
    let menu = styled(gtk::Menu::new(), "ku-context-menu");
    menu.set_reserve_toggle_size(false);
    menu
}

/// The taller Settings variant shares the same popup surface.
pub fn actions_menu() -> gtk::Menu {
    styled(context_menu(), "ku-actions")
}

/// Append an ordinary command. Rich items can be appended directly to the menu.
pub fn append_command(menu: &gtk::Menu, label: &str, activate: impl Fn() + 'static) {
    let item = gtk::MenuItem::with_label(label);
    item.connect_activate(move |_| activate());
    menu.append(&item);
    item.show_all();
}

/// Anchor a command menu to an accessible icon button for pointer and keyboard use.
pub fn icon_menu_button(name: &str, description: &str, menu: &gtk::Menu) -> gtk::MenuButton {
    let b = styled(gtk::MenuButton::new(), "ku-button ku-quiet ku-icon");
    configure_icon(b.upcast_ref(), name, description);
    b.set_popup(Some(menu));
    b
}

/// Single selection with GTK's keyboard navigation and selection semantics.
pub fn choices(items: &[(&str, &str)], initial: usize) -> gtk::ListBox {
    choices_with_role(items, initial, "kanso-body")
}

pub fn choice_list() -> gtk::ListBox {
    let list = styled(gtk::ListBox::new(), "ku-choices");
    list.set_selection_mode(gtk::SelectionMode::Browse);
    list
}

pub fn choices_with_role(items: &[(&str, &str)], initial: usize, role: &str) -> gtk::ListBox {
    let list = choice_list();
    for &(symbol, text) in items {
        list.add(&choice_row(symbol, text, role));
    }
    list.select_row(list.row_at_index(initial as i32).as_ref());
    list
}

pub fn range_pointer(scale: &gtk::Range) {
    use gtk::gdk::{Cursor, EventMask, EventType};
    if scale.style_context().has_class("ku-pointer") {
        return;
    }
    scale.style_context().add_class("ku-pointer");
    let display = scale.display();
    let open = Cursor::from_name(&display, "grab");
    let closed = Cursor::from_name(&display, "grabbing");
    scale.add_events(
        EventMask::POINTER_MOTION_MASK
            | EventMask::ENTER_NOTIFY_MASK
            | EventMask::LEAVE_NOTIFY_MASK,
    );
    // The input window extends above and below GTK's draggable area.
    // Wait for GtkRange to accept the press before showing a closed hand.
    scale.connect_event_after(move |scale, event| {
        if !matches!(
            event.event_type(),
            EventType::ButtonPress
                | EventType::ButtonRelease
                | EventType::GrabBroken
                | EventType::MotionNotify
                | EventType::EnterNotify
                | EventType::LeaveNotify
        ) {
            return;
        }
        let Some(window) = event.window() else { return };
        let scrollable = !scale.is::<gtk::Scrollbar>() || {
            let adj = scale.adjustment();
            adj.upper() - adj.lower() > adj.page_size()
        };
        let cursor = if !scale.is_sensitive() || !scrollable {
            None
        } else if scale.has_grab() {
            closed.as_ref()
        } else if event.event_type() != EventType::LeaveNotify
            && event.coords().is_some_and(|(x, y)| {
                let (start, end) = scale.slider_range();
                let rail = scale.range_rect();
                if scale.orientation() == gtk::Orientation::Vertical {
                    return (f64::from(start)..f64::from(end)).contains(&y)
                        && (f64::from(rail.x())..f64::from(rail.x() + rail.width())).contains(&x);
                }
                if scale.is::<gtk::Scrollbar>() {
                    return (f64::from(start)..f64::from(end)).contains(&x)
                        && (f64::from(rail.y())..f64::from(rail.y() + rail.height())).contains(&y);
                }
                let dx = (x - f64::from(start + end) / 2.).abs();
                let dy = (y - f64::from(rail.y()) - f64::from(rail.height()) / 2.).abs();
                // GTK reports the slider's margin box (6 px wide for the 10 × 18 keycap
                // with margin: -6px -2px). Extend to the painted keycap bounds.
                let half_w = f64::from(end - start) / 2. + 2.;
                let half_h = 9.;
                dx <= half_w && dy <= half_h
            })
        {
            open.as_ref()
        } else {
            None
        };
        if window.cursor().as_ref() != cursor {
            window.set_cursor(cursor);
        }
    });
}

/// Keep the pointer offset within the thumb for the entire drag. Only an
/// initial press on the empty track centers the thumb under the pointer.
pub fn scrollbar_drag(bar: &gtk::Range) {
    use gtk::{
        gdk::{self, EventType},
        glib::Propagation,
    };
    use std::{cell::Cell, rc::Rc};
    if bar.style_context().has_class("ku-scrollbar-drag") {
        return;
    }
    bar.style_context().add_class("ku-scrollbar-drag");
    let anchor = Rc::new(Cell::new(None::<f64>));
    let cancel = {
        let anchor = Rc::clone(&anchor);
        move |bar: &gtk::Range| {
            if anchor.take().is_some() {
                bar.grab_remove();
            }
        }
    };
    bar.connect_unmap(cancel.clone());
    bar.connect_event(move |bar, event| {
        let dragging = anchor.get().is_some();
        match event.event_type() {
            EventType::ButtonRelease if dragging && event.button() == Some(1) => {
                cancel(bar);
                return Propagation::Stop;
            }
            EventType::GrabBroken => {
                if event
                    .downcast_ref::<gdk::EventGrabBroken>()
                    .is_some_and(|e| !e.is_keyboard())
                {
                    cancel(bar);
                }
                return Propagation::Proceed;
            }
            EventType::DoubleButtonPress | EventType::TripleButtonPress
                if dragging && event.button() == Some(1) =>
            {
                return Propagation::Stop
            }
            EventType::ButtonPress if event.button() == Some(1) && bar.is_sensitive() => (),
            EventType::MotionNotify if dragging => {
                // A popup may have received the release while we held the grab.
                if !event
                    .state()
                    .is_some_and(|s| s.contains(gdk::ModifierType::BUTTON1_MASK))
                {
                    cancel(bar);
                    return Propagation::Proceed;
                }
            }
            // GTK can queue the first motion beyond the rail until the next
            // input event. The crossing already carries the new coordinates.
            EventType::LeaveNotify
                if dragging
                    && event
                        .downcast_ref::<gdk::EventCrossing>()
                        .is_some_and(|e| e.mode() == gdk::CrossingMode::Normal) => {}
            _ => return Propagation::Proceed,
        }
        let Some((x, y)) = event.coords() else {
            return Propagation::Proceed;
        };
        let horizontal = bar.orientation() == gtk::Orientation::Horizontal;
        let pos = if horizontal { x } else { y };
        let (start, end) = bar.slider_range();
        let thumb = f64::from(end - start);
        let extent = if horizontal {
            bar.allocated_width()
        } else {
            bar.allocated_height()
        };
        let travel = f64::from(extent) - thumb;
        if travel <= 0. {
            return Propagation::Proceed;
        }
        let adj = bar.adjustment();
        let span = adj.upper() - adj.lower() - adj.page_size();
        if span <= 0. {
            return Propagation::Proceed;
        }
        let inverted = bar.is_inverted()
            ^ (horizontal && bar.is_flippable() && bar.direction() == gtk::TextDirection::Rtl);
        let frac = (adj.value() - adj.lower()) / span;
        let thumb_origin = if inverted {
            (1. - frac) * travel
        } else {
            frac * travel
        };
        if event.event_type() == EventType::ButtonPress {
            bar.grab_add();
            if (f64::from(start)..f64::from(end)).contains(&pos) {
                anchor.set(Some(pos - thumb_origin));
                return Propagation::Stop;
            }
            anchor.set(Some(thumb / 2.));
        }
        if let Some(offset) = anchor.get() {
            let next_origin = (pos - offset).clamp(0., travel);
            // Guard exact integer pixel origins against IEEE-754 round-down before GTK's integer truncation.
            let target = if next_origin > 0. {
                (next_origin + 1e-9).min(travel)
            } else {
                0.
            };
            let next_frac = if inverted {
                1. - target / travel
            } else {
                target / travel
            };
            adj.set_value(adj.lower() + next_frac * span);
        }
        Propagation::Stop
    });
}

/// Reserve both scrollbar targets and attach drag and pointer handling.
/// Keep the host's classes, axis policies and edge clearances.
pub fn attach_scrollbars(view: &gtk::ScrolledWindow) {
    view.set_overlay_scrolling(false);
    for bar in [view.vscrollbar(), view.hscrollbar()].into_iter().flatten() {
        if let Ok(range) = bar.downcast::<gtk::Range>() {
            scrollbar_drag(&range);
            range_pointer(&range);
        }
    }
}

/// Style a scrolled window with Kanso's static-width floating scrollbars,
/// open/closed hand cursors, and offset-preserving thumb drag.
pub fn style_scroll(view: &gtk::ScrolledWindow) {
    view.style_context().add_class("ku-scroll");
    attach_scrollbars(view);
}

pub fn slider(value: f64, name: &str) -> gtk::Scale {
    let scale = range(0., 100., 1., name);
    scale.set_value(value);
    scale.set_hexpand(true);
    scale
}

pub fn range(min: f64, max: f64, step: f64, name: &str) -> gtk::Scale {
    let scale = gtk::Scale::with_range(Orientation::Horizontal, min, max, step);
    scale.set_draw_value(false);
    style_range(&scale, name);
    scale
}

pub fn style_range(scale: &gtk::Scale, name: &str) {
    scale.style_context().add_class("ku-scale");
    range_pointer(scale.upcast_ref());
    if let Some(accessible) = scale.accessible() {
        accessible.set_name(name);
    }
}

fn update_button_cursor(button: &gtk::Button) {
    if let Some(window) = button.event_window() {
        let cursor = gtk::gdk::Cursor::from_name(&window.display(), "pointer");
        window.set_cursor(if button.is_sensitive() {
            cursor.as_ref()
        } else {
            None
        });
    }
}

/// Flat text choices. Keep GTK's own menu, grabs and arrow-key navigation.
pub fn menu(options: &[&str]) -> gtk::ComboBoxText {
    let combo = styled(gtk::ComboBoxText::new(), "ku-dropdown kanso-body");
    let mut header = None;
    combo.forall(|child| {
        if let Some(container) = child.downcast_ref::<gtk::Container>() {
            container.forall(|control| {
                if control.style_context().has_class("combo") {
                    header = control.clone().downcast::<gtk::Button>().ok();
                }
            });
        }
    });
    if let Some(button) = &header {
        button.connect_realize(update_button_cursor);
        button.connect_state_flags_changed(|button, _| update_button_cursor(button));
        let parent = combo.downgrade();
        button.connect_realize(move |button| {
            let Some(combo) = parent.upgrade() else {
                return;
            };
            if let (Some(a), Some(name)) = (
                button.accessible(),
                combo.accessible().and_then(|a| a.accessible_name()),
            ) {
                a.set_name(&name);
            }
        });
    }
    for option in options {
        combo.append_text(option);
    }
    for popup in gtk::Menu::for_attach_widget(&combo) {
        if let Some(menu) = popup.downcast_ref::<gtk::Menu>() {
            menu.style_context().add_class("ku-popup");
            // While the menu owns the grab, it receives the header's crossing
            // events. Reapply the cursor only over this combo's input window.
            if let Some(button) = &header {
                let weak = button.downgrade();
                menu.connect_event_after(move |menu, event| {
                    use gtk::gdk::EventType;
                    if !matches!(
                        event.event_type(),
                        EventType::EnterNotify | EventType::LeaveNotify | EventType::ButtonRelease
                    ) {
                        return;
                    }
                    let Some(button) = weak.upgrade() else { return };
                    let Some(pointer) = button
                        .display()
                        .default_seat()
                        .and_then(|seat| seat.pointer())
                    else {
                        return;
                    };
                    let Some(header) = button.event_window() else {
                        return;
                    };
                    let target = pointer.window_at_position().0;
                    let on = target.as_ref() == Some(&header);
                    let cursor = header.cursor().filter(|_| on);
                    if let Some(window) = menu.window() {
                        window.set_cursor(cursor.as_ref());
                    }
                    // Refresh the underlying surface after changing the grab cursor.
                    if let Some(target) = target {
                        target.set_cursor(target.cursor().as_ref());
                    }
                });
            }
            menu.connect_show(position_menu);
        }
    }
    // GTK uses PRELIGHT for the moving cursor. Mark the committed value
    // separately so it remains visible while browsing another option.
    combo.connect_changed(mark_selection);
    combo.connect_popup_shown_notify(mark_selection);
    combo.set_active(Some(0));
    combo
}

// GTK anchors the menu at the combo midpoint. Flipping that anchor alone
// covers the trigger on Wayland, so choose the joining edge before mapping.
fn position_menu(menu: &gtk::Menu) {
    let Some(anchor) = menu.attach_widget() else {
        return;
    };
    let height = anchor.allocated_height();
    let popup = menu.preferred_height().1;
    let above = anchor.toplevel().is_some_and(|window| {
        anchor
            .translate_coordinates(&window, 0, 0)
            .is_some_and(|(_, top)| {
                top >= popup && window.allocated_height() - top - height < popup
            })
    });
    for style in [menu.style_context(), anchor.style_context()] {
        if above {
            style.add_class("ku-above");
        } else {
            style.remove_class("ku-above");
        }
    }
    menu.set_rect_anchor_dy(if above {
        -popup - height / 2
    } else {
        height - height / 2
    });
}

fn mark_selection(combo: &gtk::ComboBoxText) {
    for popup in gtk::Menu::for_attach_widget(combo) {
        if let Some(menu) = popup.downcast_ref::<gtk::Menu>() {
            for (index, item) in menu.children().iter().enumerate() {
                let style = item.style_context();
                if Some(index as u32) == combo.active() {
                    style.add_class("ku-current");
                } else {
                    style.remove_class("ku-current");
                }
            }
        }
    }
}

pub fn entry() -> gtk::Entry {
    styled(gtk::Entry::new(), "ku-entry kanso-body")
}

pub fn checkbox(text: &str) -> gtk::CheckButton {
    styled(
        gtk::CheckButton::with_label(text),
        "ku-indicator ku-extruded kanso-body",
    )
}

pub fn radio(text: &str, group: Option<&gtk::RadioButton>) -> gtk::RadioButton {
    let button = match group {
        Some(peer) => gtk::RadioButton::with_label_from_widget(peer, text),
        None => gtk::RadioButton::with_label(text),
    };
    style_radio(button)
}

/// Group an indicator with rich content, e.g. a name and a description.
pub fn radio_row(
    name: &str,
    content: &impl IsA<gtk::Widget>,
    group: Option<&gtk::RadioButton>,
) -> gtk::RadioButton {
    let button = group.map(gtk::RadioButton::from_widget).unwrap_or_default();
    if let Some(a) = button.accessible() {
        a.set_name(name);
    }
    button.add(content);
    style_radio(button)
}

fn style_radio(button: gtk::RadioButton) -> gtk::RadioButton {
    // Draw the solid accent dot after GTK's indicator background.
    button.connect_local("draw", true, |args| {
        let button = args[0].get::<gtk::RadioButton>().unwrap();
        if button.is_active() {
            let cr = args[1].get::<gtk::cairo::Context>().unwrap();
            let style = button.style_context();
            let color = style
                .lookup_color("kanso_accent")
                .unwrap_or_else(|| style.color(style.state()));
            let travel = if style.state().contains(gtk::StateFlags::ACTIVE) {
                1.
            } else {
                0.
            };
            let x = if button.direction() == gtk::TextDirection::Rtl {
                f64::from(button.allocated_width()) - 10.
            } else {
                10.
            };
            cr.set_source_rgb(color.red(), color.green(), color.blue());
            cr.arc(
                x,
                f64::from(button.allocated_height()) / 2. + travel,
                6.,
                0.,
                std::f64::consts::TAU,
            );
            let _ = cr.fill();
        }
        Some(false.to_value())
    });
    styled(button, "ku-indicator ku-extruded kanso-body")
}

pub fn choice_row(symbol: &str, text: &str, role: &str) -> gtk::ListBoxRow {
    let line = row();
    line.add(&icon(symbol));
    line.pack_start(&wrapping_label(text, role), true, true, 0);
    let item = gtk::ListBoxRow::new();
    if let Some(a) = item.accessible() {
        a.set_name(text);
    }
    item.add(&line);
    item
}

#[cfg(test)]
mod tests {
    use super::CSS;

    #[test]
    fn sidebar_scrolledwindow_avoids_negative_margins() {
        let block = CSS
            .split(".ku-sidebar scrolledwindow")
            .nth(1)
            .and_then(|rest| rest.split('}').next())
            .expect("missing .ku-sidebar scrolledwindow rule");
        assert!(
            !block.contains("-10px"),
            "negative margins on .ku-sidebar scrolledwindow clip child scrollbar GdkWindows: {block}"
        );
    }
}
