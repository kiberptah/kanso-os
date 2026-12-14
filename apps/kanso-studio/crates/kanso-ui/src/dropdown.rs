//! A live list of choices. Updating from a backend must never reapply a setting.
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

// A backend can report a value outside the available presets, such as a
// custom mix. Display it without assigning it a selectable option index.
const CURRENT_ONLY: &str = "current-only";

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
                let id = button.id_column();
                button.set_cell_data_func(
                    &text,
                    Some(Box::new(move |_, cell, model, iter| {
                        let value = model
                            .value(iter, id)
                            .get::<Option<String>>()
                            .unwrap_or_default();
                        cell.set_sensitive(value.as_deref() != Some(CURRENT_ONLY));
                    })),
                );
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
        let labels = self.labels.borrow();
        let index = labels
            .iter()
            .position(|label| label == selected)
            .map(|i| i as u32);
        let end = labels.len() as i32;
        drop(labels);
        let extra = self
            .button
            .model()
            .is_some_and(|model| model.iter_n_children(None) > end);
        if extra
            && self.button.active_id().as_deref() == Some(CURRENT_ONLY)
            && self.button.active_text().as_deref() == Some(selected)
        {
            return;
        }
        self.updating.set(true);
        if extra {
            ComboBoxTextExt::remove(&self.button, end);
        }
        if index.is_none() && !selected.is_empty() {
            self.button.append(Some(CURRENT_ONLY), selected);
            self.button.set_active(Some(end as u32));
        } else if self.button.active() != index {
            self.button.set_active(index);
        }
        self.updating.set(false);
    }

    pub fn connect_selected(&self, on_select: impl Fn(usize, &str) + 'static) {
        let updating = self.updating.clone();
        self.button.connect_changed(move |combo| {
            if !updating.get() && combo.active_id().as_deref() != Some(CURRENT_ONLY) {
                if let (Some(index), Some(label)) = (combo.active(), combo.active_text()) {
                    on_select(index as usize, &label);
                }
            }
        });
    }
}
