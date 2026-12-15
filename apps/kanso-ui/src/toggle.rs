//! Latched toolbar toggle button: a raised top-lit keycap seated inside an intruded well.
use gtk::glib;
use gtk::prelude::*;

/// Latched on/off toolbar button matching Kanso's `Segmented` recessed well and raised keycap.
#[derive(Clone)]
pub struct Toggle {
    well: gtk::Box,
    button: gtk::ToggleButton,
}

impl Toggle {
    /// Text-only toolbar toggle button.
    pub fn new(text: &str, active: bool) -> Self {
        let button = gtk::ToggleButton::with_label(text);
        if let Some(a) = button.accessible() {
            a.set_name(text);
        }
        Self::from_button(button, active)
    }

    /// Icon-and-label toolbar toggle button (e.g. a pane-header mode toggle).
    pub fn with_icon(symbol: &str, text: &str, active: bool) -> Self {
        let button = gtk::ToggleButton::new();
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        content.set_halign(gtk::Align::Center);
        content.set_valign(gtk::Align::Center);
        let glyph = crate::icon(symbol);
        glyph.set_pixel_size(14);
        let caption = gtk::Label::new(Some(text));
        content.pack_start(&glyph, false, false, 0);
        content.pack_start(&caption, false, false, 0);
        button.add(&content);
        if let Some(a) = button.accessible() {
            a.set_name(text);
        }
        Self::from_button(button, active)
    }

    /// Icon-only toolbar toggle button with a required tooltip and accessible name.
    pub fn icon_only(symbol: &str, description: &str, active: bool) -> Self {
        let button = gtk::ToggleButton::new();
        let glyph = crate::icon(symbol);
        glyph.set_pixel_size(14);
        button.set_image(Some(&glyph));
        button.set_always_show_image(true);
        button.set_tooltip_text(Some(description));
        if let Some(a) = button.accessible() {
            a.set_name(description);
        }
        button.style_context().add_class("ku-icon");
        Self::from_button(button, active)
    }

    fn from_button(button: gtk::ToggleButton, active: bool) -> Self {
        let well = crate::styled(gtk::Box::new(gtk::Orientation::Horizontal, 0), "ku-toggle");
        well.set_halign(gtk::Align::Center);
        well.set_valign(gtk::Align::Center);

        let button = crate::action_button(button, crate::Action::Quiet);
        button.set_relief(gtk::ReliefStyle::None);
        button.set_active(active);
        button.set_halign(gtk::Align::Center);
        button.set_valign(gtk::Align::Center);
        well.add(&button);

        Self { well, button }
    }

    /// Use tighter padding and height (`30 px` total) for compact toolbars and pane headers.
    pub fn compact(self) -> Self {
        self.well.style_context().add_class("ku-compact");
        self.button.style_context().add_class("ku-compact");
        self
    }

    /// Outer intruded well widget to pack into a toolbar or header.
    pub fn widget(&self) -> &gtk::Box {
        &self.well
    }

    /// Underlying interactive `gtk::ToggleButton`.
    pub fn button(&self) -> &gtk::ToggleButton {
        &self.button
    }

    pub fn is_active(&self) -> bool {
        self.button.is_active()
    }

    pub fn set_active(&self, active: bool) {
        if self.button.is_active() != active {
            self.button.set_active(active);
        }
    }

    pub fn connect_toggled<F: Fn(bool) + 'static>(&self, handler: F) -> glib::SignalHandlerId {
        self.button
            .connect_toggled(move |button| handler(button.is_active()))
    }
}
