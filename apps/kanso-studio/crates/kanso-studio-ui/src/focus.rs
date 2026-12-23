#[cfg(test)]
use gtk::prelude::*;
pub use kanso_ui::focus::{choices, mark_rows, side_mark};

// Include internal children such as the toggle button in GtkComboBoxText.
// A new focusable widget needs a Studio treatment before joining the gallery.
#[cfg(test)]
pub fn verify_coverage(widget: &gtk::Widget) {
    if widget.can_focus() {
        let style = widget.style_context();
        let covered = style.has_class("ku-side-mark")
            || (widget.is::<gtk::CheckButton>() && style.has_class("ku-indicator"))
            || (widget.is::<gtk::Button>()
                && !style.has_class("gradient-sample")
                && (style.has_class("ku-button") || style.has_class("combo")))
            || (widget.is::<gtk::Entry>() && style.has_class("ku-entry"))
            || (widget.is::<gtk::TextView>() && style.has_class("ku-editor"))
            || (widget.is::<gtk::Scale>() && style.has_class("ku-scale"))
            || (widget.is::<gtk::Switch>() && style.has_class("ku-switch"))
            || (widget.is::<gtk::Paned>() && style.has_class("album-split"))
            || (widget.is::<gtk::TreeView>() && style.has_class("storage-tree"))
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
