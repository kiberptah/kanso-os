//! Sample settings. Production controls live in kanso-ui.
use gtk::prelude::*;
use gtk::Box;
pub use kanso_ui::settings::*;
use kanso_ui::*;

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
