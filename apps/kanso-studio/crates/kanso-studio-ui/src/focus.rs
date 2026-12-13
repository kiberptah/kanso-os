//! Leading keyboard cursor shared by lists, choices and disclosure headings.
use gtk::{cairo::Context, glib::Propagation, prelude::*};

pub fn choices(items: &[(&str, &str)], initial: usize) -> gtk::ListBox {
    let list = kanso_ui::choices(items, initial);
    mark_rows(&list);
    list
}

pub fn mark_rows(list: &gtk::ListBox) {
    for row in list.children() {
        side_mark(&row);
    }
}

pub fn side_mark(widget: &impl IsA<gtk::Widget>) {
    widget.style_context().add_class("studio-side-mark");
    widget.connect_draw(|w, cr| {
        draw_focus_mark(w.upcast_ref(), cr);
        Propagation::Proceed
    });
    // Marks and the leading end of a gradient extend into the gutter.
    // Invalidate it on every transition frame, including the last clear one.
    widget.connect_style_updated(|w| {
        if !w.is_mapped() {
            return;
        }
        let Some(window) = w.toplevel() else { return };
        if let Some((x, y)) = w.translate_coordinates(&window, 0, 0) {
            window.queue_draw_area(x - 10, y, w.allocated_width() + 20, w.allocated_height());
        }
    });
}

/// Keep the keyboard cursor separate from the selected fill, including
/// when Ctrl+Up/Down moves it to an unselected row.
fn draw_focus_mark(widget: &gtk::Widget, cr: &Context) {
    if !widget.has_visible_focus() {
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

// Include internal children such as the toggle button in GtkComboBoxText.
// A new focusable widget needs a Studio treatment before joining the gallery.
#[cfg(test)]
pub fn verify_coverage(widget: &gtk::Widget) {
    if widget.can_focus() {
        let style = widget.style_context();
        let covered = style.has_class("studio-side-mark")
            || (widget.is::<gtk::CheckButton>() && style.has_class("studio-indicator"))
            || (widget.is::<gtk::Button>()
                && !style.has_class("gradient-sample")
                && (style.has_class("ku-button") || style.has_class("combo")))
            || (widget.is::<gtk::Entry>() && style.has_class("ku-entry"))
            || (widget.is::<gtk::TextView>() && style.has_class("studio-editor"))
            || (widget.is::<gtk::Scale>() && style.has_class("ku-scale"))
            || (widget.is::<gtk::Switch>()
                && style.has_class("ku-switch")
                && style.has_class("studio-switch"))
            || (widget.is::<gtk::Paned>() && style.has_class("album-split"))
            || widget.is::<gtk::ScrolledWindow>();
        assert!(covered, "Missing Studio keyboard cue on {}", widget.type_());
    }
    if let Some(container) = widget.downcast_ref::<gtk::Container>() {
        let mut children = Vec::new();
        container.forall(|child| children.push(child.clone()));
        for child in children {
            verify_coverage(&child);
        }
    }
}
