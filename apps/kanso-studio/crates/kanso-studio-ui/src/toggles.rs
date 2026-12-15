//! Toolbar toggle button treatments compared side by side for global review.
use gtk::prelude::*;
use kanso_ui::{Action::Quiet, *};

const VARIANTS: [(&str, &str, &str, &str); 5] = [
    (
        "A",
        "A · Current",
        "Flat @kanso_active fill (shared Quiet ToggleButton)",
        "toggle-current",
    ),
    (
        "B",
        "B · Tab underline",
        "Tab-inspired soft tint with a 2 px accent underline",
        "toggle-tab",
    ),
    (
        "C",
        "C · Recessed latch",
        "Sinks into a recessed well with an accent edge",
        "toggle-recessed",
    ),
    (
        "D",
        "D · Raised keycap",
        "Lifts to a top-lit keycap face matching Segmented",
        "toggle-extruded",
    ),
    (
        "E",
        "E · Solid accent",
        "Subtle chip off; flips to solid accent when on",
        "toggle-solid",
    ),
];

fn icon_label_toggle(symbol: &str, text: &str, active: bool, variant: &str) -> gtk::ToggleButton {
    let btn = action_button(gtk::ToggleButton::new(), Quiet);
    let style = btn.style_context();
    style.add_class("ku-compact");
    style.add_class(variant);
    let inner = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    inner.set_halign(gtk::Align::Center);
    inner.set_valign(gtk::Align::Center);
    let glyph = icon(symbol);
    glyph.set_pixel_size(14);
    let caption = label(text, "kanso-caption");
    inner.pack_start(&glyph, false, false, 0);
    inner.pack_start(&caption, false, false, 0);
    btn.add(&inner);
    btn.set_active(active);
    btn.set_valign(gtk::Align::Center);
    btn.set_halign(gtk::Align::Center);
    if let Some(a) = btn.accessible() {
        a.set_name(text);
    }
    btn
}

fn icon_only_toggle(symbol: &str, name: &str, active: bool, variant: &str) -> gtk::ToggleButton {
    let btn = action_button(gtk::ToggleButton::new(), Quiet);
    let style = btn.style_context();
    style.add_class("ku-icon");
    style.add_class("ku-compact");
    style.add_class(variant);
    let glyph = icon(symbol);
    glyph.set_pixel_size(14);
    btn.set_image(Some(&glyph));
    btn.set_always_show_image(true);
    btn.set_tooltip_text(Some(name));
    btn.set_active(active);
    btn.set_valign(gtk::Align::Center);
    btn.set_halign(gtk::Align::Center);
    if let Some(a) = btn.accessible() {
        a.set_name(name);
    }
    btn
}

fn text_only_toggle(text: &str, active: bool, variant: &str) -> gtk::ToggleButton {
    let btn = action_button(gtk::ToggleButton::new(), Quiet);
    let style = btn.style_context();
    style.add_class("ku-compact");
    style.add_class(variant);
    let caption = label(text, "kanso-caption");
    btn.add(&caption);
    btn.set_active(active);
    btn.set_valign(gtk::Align::Center);
    btn.set_halign(gtk::Align::Center);
    if let Some(a) = btn.accessible() {
        a.set_name(text);
    }
    btn
}

pub fn page() -> gtk::Box {
    let page = column(18);
    page.add(&supporting(
        "Compare five compact toolbar toggle treatments across active, inactive, icon-only, and text controls. Click or press Space to toggle.",
    ));

    let matrix = gtk::Grid::new();
    matrix.set_column_spacing(14);
    matrix.set_row_spacing(8);

    for (col, heading) in [
        (0, "Treatment"),
        (1, "Active"),
        (2, "Inactive"),
        (3, "Icon"),
        (4, "Text"),
    ] {
        let title = label(heading, "kanso-caption ku-muted");
        title.set_xalign(if col == 0 { 0. } else { 0.5 });
        matrix.attach(&title, col, 0, 1, 1);
    }

    for (idx, (_, name, note, class)) in VARIANTS.iter().enumerate() {
        let row_idx = idx as i32 + 1;

        let desc = column(1);
        desc.set_hexpand(true);
        desc.set_valign(gtk::Align::Center);
        let heading = label(name, "kanso-body-medium");
        heading.set_line_wrap(true);
        let caption = label(note, "kanso-caption ku-muted");
        caption.set_line_wrap(true);
        desc.add(&heading);
        desc.add(&caption);
        matrix.attach(&desc, 0, row_idx, 1, 1);

        let on = icon_label_toggle("view-grid-symbolic", "Grid", true, class);
        on.set_tooltip_text(Some("Grid snapping enabled"));
        matrix.attach(&on, 1, row_idx, 1, 1);

        let off = icon_label_toggle("view-grid-symbolic", "Grid", false, class);
        off.set_tooltip_text(Some("Grid snapping disabled"));
        matrix.attach(&off, 2, row_idx, 1, 1);

        let pin = icon_only_toggle("view-pin-symbolic", "Pin", true, class);
        matrix.attach(&pin, 3, row_idx, 1, 1);

        let snap = text_only_toggle("Snap", true, class);
        snap.set_tooltip_text(Some("Snap items"));
        matrix.attach(&snap, 4, row_idx, 1, 1);
    }
    page.add(&matrix);

    // Live context bar matching the Launcher header (All apps icon-only Segmented | Pinned Grid toggle).
    let preview = styled(column(12), "ku-panel toggles-preview");
    let top = row();
    let title = label("In a pane header", "kanso-heading");
    title.set_valign(gtk::Align::Center);
    top.pack_start(&title, true, true, 0);

    let selector = Segmented::new(&["A", "B", "C", "D", "E"], 0).compact();
    selector.widget().set_valign(gtk::Align::Center);
    top.add(selector.widget());
    preview.add(&top);

    let bar = styled(
        gtk::Box::new(gtk::Orientation::Horizontal, 0),
        "toggles-bar",
    );

    let left = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    left.set_hexpand(true);
    let apps_title = category::group("All apps");
    apps_title.set_valign(gtk::Align::Center);
    let grouping = Segmented::icon_only(
        &[
            ("view-list-symbolic", "A–Z"),
            ("folder-symbolic", "Categories"),
        ],
        0,
    )
    .compact();
    grouping.widget().set_valign(gtk::Align::Center);
    left.pack_start(&apps_title, true, true, 0);
    left.pack_end(grouping.widget(), false, false, 0);
    bar.pack_start(
        &styled(left, "toggles-pane toggles-pane-left"),
        true,
        true,
        0,
    );

    let right = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    right.set_hexpand(true);
    let pinned_title = category::group("Pinned");
    pinned_title.set_valign(gtk::Align::Center);
    let live_grid = icon_label_toggle("view-grid-symbolic", "Grid", true, VARIANTS[0].3);
    live_grid.style_context().add_class("toggles-live-grid");
    live_grid.set_tooltip_text(Some("Snap pinned tiles to grid"));
    let live_pin = icon_only_toggle("view-pin-symbolic", "Keep pinned", false, VARIANTS[0].3);
    live_pin.style_context().add_class("toggles-live-pin");
    let live_disabled = icon_label_toggle("view-grid-symbolic", "Locked", true, VARIANTS[0].3);
    live_disabled
        .style_context()
        .add_class("toggles-live-disabled");
    live_disabled.set_sensitive(false);
    right.pack_start(&pinned_title, true, true, 0);
    right.pack_end(&live_disabled, false, false, 0);
    right.pack_end(&live_pin, false, false, 0);
    right.pack_end(&live_grid, false, false, 0);
    bar.pack_start(&styled(right, "toggles-pane"), true, true, 0);

    preview.add(&bar);

    let targets = [live_grid, live_pin, live_disabled];
    selector.connect_changed(move |index| {
        let next = VARIANTS[index].3;
        for btn in &targets {
            let style = btn.style_context();
            for &(_, _, _, class) in &VARIANTS {
                style.remove_class(class);
            }
            style.add_class(next);
        }
    });

    page.add(&preview);
    page
}

#[cfg(test)]
pub fn verify(view: &gtk::ScrolledWindow) {
    let buttons = crate::find::<gtk::ToggleButton>(view.upcast_ref());
    for &(_, _, _, class) in &VARIANTS {
        let samples: Vec<_> = buttons
            .iter()
            .filter(|b| b.style_context().has_class(class) && b.is_sensitive())
            .collect();
        assert!(
            samples.len() >= 4,
            "expected at least 4 interactive samples for {class}, found {}",
            samples.len()
        );
        let was_active = samples[0].is_active();
        samples[0].emit_clicked();
        assert_ne!(samples[0].is_active(), was_active);
        samples[0].emit_clicked();
        assert_eq!(samples[0].is_active(), was_active);
    }

    let live = buttons
        .iter()
        .find(|b| b.style_context().has_class("toggles-live-grid"))
        .expect("live preview Grid toggle must exist");
    assert!(live.style_context().has_class("toggle-current"));

    let radios = crate::find::<gtk::RadioButton>(view.upcast_ref());
    let pick_b = radios
        .iter()
        .find(|r| r.label().as_deref() == Some("B"))
        .expect("variant B selector must exist");
    pick_b.set_active(true);
    assert!(live.style_context().has_class("toggle-tab"));
    assert!(!live.style_context().has_class("toggle-current"));

    let pick_a = radios
        .iter()
        .find(|r| r.label().as_deref() == Some("A"))
        .expect("variant A selector must exist");
    pick_a.set_active(true);
    assert!(live.style_context().has_class("toggle-current"));
}
