//! Quiet settings layout shared by the gallery and native pages.
use crate::{column, label, row, slider, styled, supporting};
use gtk::{prelude::*, Box};

pub const SECTION_GAP: i32 = 28;

pub fn page() -> Box {
    column(SECTION_GAP)
}

pub fn group(title: &str, content: &impl IsA<gtk::Widget>) -> Box {
    let section = column(8);
    section.add(&label(title, "kanso-subtitle"));
    section.add(content);
    section
}

pub fn toggle(on: bool) -> gtk::Switch {
    let switch = styled(gtk::Switch::new(), "ku-switch");
    switch.set_active(on);
    switch
}

pub fn setting_row(title: &str, detail: Option<&str>) -> (Box, gtk::Label) {
    let line = row();
    line.set_height_request(if detail.is_some() { 56 } else { 40 });
    let text = column(3);
    text.set_valign(gtk::Align::Center);
    let name = label(title, "kanso-body-lg");
    name.set_line_wrap(true);
    text.add(&name);
    if let Some(detail) = detail {
        text.add(&supporting(detail));
    }
    line.pack_start(&text, true, true, 0);
    (line, name)
}

pub fn line(title: &str, detail: Option<&str>, control: &impl IsA<gtk::Widget>) -> Box {
    let (line, _) = setting_row(title, detail);
    control.set_valign(gtk::Align::Center);
    if let Some(accessible) = control.accessible() {
        accessible.set_name(title);
        if let Some(detail) = detail {
            accessible.set_description(detail);
        }
    }
    line.add(control);
    line
}

pub fn preference(title: &str, control: &impl IsA<gtk::Widget>) -> Box {
    line(title, None, control)
}

pub fn field(title: &str, control: &impl IsA<gtk::Widget>) -> Box {
    control.set_width_request(280);
    preference(title, control)
}

pub fn require_text(
    entry: &gtk::Entry,
    dependent: &impl IsA<gtk::Widget>,
    message: &'static str,
) -> gtk::Label {
    let error = styled(supporting(message), "ku-error");
    error.set_no_show_all(true);
    let hint = error.clone();
    let dependent = dependent.upcast_ref::<gtk::Widget>().clone();
    let validate = move |entry: &gtk::Entry| {
        let blank = entry.text().trim().is_empty();
        dependent.set_sensitive(!blank);
        hint.set_visible(blank);
        if blank {
            entry.style_context().add_class("error");
        } else {
            entry.style_context().remove_class("error");
        }
        if let Some(a) = entry.accessible() {
            a.set_description(if blank { message } else { "" });
        }
    };
    validate(entry);
    entry.connect_changed(validate);
    error
}

pub fn percentage(initial: f64, title: &str) -> Box {
    let line = row();
    let scale = slider(initial, title);
    let value = label(&format!("{initial:.0}%"), "kanso-body-medium");
    value.set_width_chars(5);
    value.set_xalign(1.);
    line.add(&scale);
    line.add(&value);
    scale.connect_value_changed(move |s| value.set_text(&format!("{:.0}%", s.value())));
    line
}

/// Emphasize the current device or account above its primary control.
pub struct Summary {
    pub panel: Box,
    pub header: Box,
    pub icon: gtk::Image,
    pub title: gtk::Label,
}

impl Summary {
    pub fn new(caption: &str, name: &str, symbol: &str) -> Self {
        let panel = styled(column(16), "ku-panel ku-hero");
        let header = row();
        let icon = styled(crate::icon(symbol), "ku-badge");
        icon.set_pixel_size(24);
        icon.set_valign(gtk::Align::Center);
        header.add(&icon);
        let text = column(3);
        text.set_valign(gtk::Align::Center);
        text.add(&supporting(caption));
        let title = label(name, "kanso-subtitle");
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text.add(&title);
        header.pack_start(&text, true, true, 0);
        panel.add(&header);
        Self {
            panel,
            header,
            icon,
            title,
        }
    }

    pub fn set_device(&self, symbol: &str, name: &str) {
        if self.title.text() != name {
            self.title.set_text(name);
            self.title.set_tooltip_text(Some(name));
        }
        if self.icon.icon_name().as_deref() != Some(symbol) {
            self.icon
                .set_from_icon_name(Some(symbol), gtk::IconSize::Dialog);
        }
    }
}

pub fn disclosure(title: &str, content: &impl IsA<gtk::Widget>) -> gtk::Expander {
    let disclosure = gtk::Expander::new(None);
    disclosure.set_label_widget(Some(&label(title, "kanso-body-lg")));
    content.set_margin_top(crate::GAP);
    disclosure.add(content);
    crate::focus::side_mark(&disclosure);
    disclosure
}
