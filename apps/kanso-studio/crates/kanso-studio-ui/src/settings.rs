//! Settings compositions under evaluation in Studio.
use gtk::prelude::*;
use gtk::Box;
use kanso_ui::*;

pub fn page() -> Box {
    column(28)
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

pub fn menu(options: &[&str]) -> gtk::ComboBoxText {
    let menu = gtk::ComboBoxText::new();
    for option in options {
        menu.append_text(option);
    }
    menu.set_active(Some(0));
    menu
}

fn line(title: &str, detail: Option<&str>, control: &impl IsA<gtk::Widget>) -> Box {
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

pub fn examples() -> Box {
    let page = page();
    let display = column(GAP);
    let brightness = column(6);
    brightness.add(&label("Brightness", "kanso-body-lg"));
    brightness.add(&percentage(65., "Brightness"));
    display.add(&brightness);
    display.add(&line(
        "Night light",
        Some("Use warmer colors from sunset to sunrise."),
        &toggle(true),
    ));
    page.add(&group("Display", &display));

    let power = column(GAP);
    power.add(&field(
        "Power mode",
        &menu(&["Balanced", "Power saver", "Performance"]),
    ));
    power.add(&field(
        "Turn screen off after",
        &menu(&["5 minutes", "10 minutes", "30 minutes", "Never"]),
    ));
    page.add(&group("Power", &power));

    let alerts = column(GAP);
    let banners = toggle(true);
    alerts.add(&preference("Notification banners", &banners));
    let details = line(
        "Show message previews",
        Some("Include message text in banners."),
        &toggle(false),
    );
    banners
        .bind_property("active", &details, "sensitive")
        .sync_create()
        .build();
    alerts.add(&details);
    page.add(&group("Notifications", &alerts));
    page
}
