//! Primary destinations and the quieter labels that organize them.
//! Keep the type scale in typography.css, including on older installations.
use crate::{choice_row, focus, wrapping_label};
use gtk::prelude::*;

pub const NAME: &str = "kanso-subtitle";
pub const GROUP: &str = "kanso-body-medium ku-muted";

/// A selectable destination. The focus mark and selection never change its type.
pub fn row(symbol: &str, name: &str) -> gtk::ListBoxRow {
    let row = choice_row(symbol, name, NAME);
    focus::side_mark(&row);
    row
}

/// A named category above its contents, as in the launcher's Categories view.
pub fn heading(name: &str) -> gtk::Label {
    heading_label(name, NAME)
}

/// An organizing label, such as a sidebar group or alphabetical divider.
pub fn group(name: &str) -> gtk::Label {
    heading_label(name, GROUP)
}

fn heading_label(name: &str, role: &str) -> gtk::Label {
    let label = wrapping_label(name, role);
    if let Some(a) = label.accessible() {
        a.set_role(gtk::atk::Role::Heading);
    }
    label
}
