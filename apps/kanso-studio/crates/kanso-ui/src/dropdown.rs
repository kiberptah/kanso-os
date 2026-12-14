//! A live list of choices. Updating from a backend must never reapply a setting.
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone)]
pub struct Dropdown {
    pub button: gtk::ComboBoxText,
    updating: Rc<Cell<bool>>,
    labels: Rc<RefCell<Vec<String>>>,
}

impl Dropdown {
    pub fn new(options: &[&str], selected: &str) -> Self {
        let button = crate::menu(options);
        button.set_valign(gtk::Align::Center);
        button.set_halign(gtk::Align::End);
        button.set_popup_fixed_width(false);
        for cell in button.cells() {
            if let Ok(text) = cell.downcast::<gtk::CellRendererText>() {
                text.set_ellipsize(gtk::pango::EllipsizeMode::End);
                text.set_max_width_chars(16);
            }
        }
        // Wheel events belong to the surrounding page.
        button.connect_scroll_event(|button, _| {
            button.stop_signal_emission_by_name("scroll-event");
            gtk::glib::Propagation::Proceed
        });
        let result = Self {
            button,
            updating: Rc::new(Cell::new(false)),
            labels: Rc::new(RefCell::new(
                options.iter().map(|s| s.to_string()).collect(),
            )),
        };
        result.set_width(155);
        result.set_label_quiet(selected);
        result
    }

    pub fn set_width(&self, width: i32) {
        self.button.set_width_request(width);
    }

    pub fn set_options(&self, labels: &[String], selected: &str) {
        if self.labels.borrow().as_slice() != labels {
            self.updating.set(true);
            self.button.remove_all();
            for label in labels {
                self.button.append_text(label);
            }
            self.labels.replace(labels.to_vec());
            self.updating.set(false);
        }
        self.set_label_quiet(selected);
    }

    pub fn set_label_quiet(&self, selected: &str) {
        let index = self
            .labels
            .borrow()
            .iter()
            .position(|label| label == selected)
            .map(|i| i as u32);
        if self.button.active() != index {
            self.updating.set(true);
            self.button.set_active(index);
            self.updating.set(false);
        }
    }

    pub fn connect_selected(&self, on_select: impl Fn(usize, &str) + 'static) {
        let updating = self.updating.clone();
        self.button.connect_changed(move |combo| {
            if !updating.get() {
                if let (Some(index), Some(label)) = (combo.active(), combo.active_text()) {
                    on_select(index as usize, &label);
                }
            }
        });
    }
}
