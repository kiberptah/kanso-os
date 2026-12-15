//! Shared `kanso_ui::Toggle` (keycap in intruded well) compared with earlier alternatives.
use gtk::prelude::*;
use kanso_ui::{Action::Quiet, *};

const DEFAULT_VARIANT: usize = 5;

const VARIANTS: [(&str, &str, &str, &str); 6] = [
    (
        "A",
        "A · Flat fill",
        "Earlier Quiet ToggleButton with flat @kanso_active fill",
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
        "Lifts to a top-lit keycap face without an outer well",
        "toggle-extruded",
    ),
    (
        "E",
        "E · Solid accent",
        "Subtle chip off; flips to solid accent when on",
        "toggle-solid",
    ),
    (
        "F",
        "F · Keycap in well · Default",
        "Shared kanso_ui::Toggle (raised keycap inside an intruded well)",
        "toggle-well",
    ),
];

fn wrap_toggle(btn: &gtk::ToggleButton, variant: &str) -> gtk::Box {
    let host = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    host.set_halign(gtk::Align::Center);
    host.set_valign(gtk::Align::Center);
    if variant == "toggle-well" {
        host.style_context().add_class("ku-toggle");
        host.style_context().add_class("ku-compact");
    }
    host.add(btn);
    host
}

fn icon_label_sample(
    symbol: &str,
    text: &str,
    active: bool,
    variant: &str,
) -> (gtk::Box, gtk::ToggleButton) {
    if variant == "toggle-well" {
        let toggle = Toggle::with_icon(symbol, text, active).compact();
        toggle.button().style_context().add_class(variant);
        return (toggle.widget().clone(), toggle.button().clone());
    }
    let btn = action_button(gtk::ToggleButton::new(), Quiet);
    let style = btn.style_context();
    style.add_class("ku-compact");
    style.add_class(variant);
    let inner = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    inner.set_halign(gtk::Align::Center);
    inner.set_valign(gtk::Align::Center);
    let glyph = icon(symbol);
    glyph.set_pixel_size(14);
    let caption = gtk::Label::new(Some(text));
    inner.pack_start(&glyph, false, false, 0);
    inner.pack_start(&caption, false, false, 0);
    btn.add(&inner);
    btn.set_active(active);
    btn.set_valign(gtk::Align::Center);
    btn.set_halign(gtk::Align::Center);
    if let Some(a) = btn.accessible() {
        a.set_name(text);
    }
    let host = wrap_toggle(&btn, variant);
    (host, btn)
}

fn icon_only_sample(
    symbol: &str,
    name: &str,
    active: bool,
    variant: &str,
) -> (gtk::Box, gtk::ToggleButton) {
    if variant == "toggle-well" {
        let toggle = Toggle::icon_only(symbol, name, active).compact();
        toggle.button().style_context().add_class(variant);
        return (toggle.widget().clone(), toggle.button().clone());
    }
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
    let host = wrap_toggle(&btn, variant);
    (host, btn)
}

fn text_only_sample(text: &str, active: bool, variant: &str) -> (gtk::Box, gtk::ToggleButton) {
    if variant == "toggle-well" {
        let toggle = Toggle::new(text, active).compact();
        toggle.button().style_context().add_class(variant);
        return (toggle.widget().clone(), toggle.button().clone());
    }
    let btn = action_button(gtk::ToggleButton::new(), Quiet);
    let style = btn.style_context();
    style.add_class("ku-compact");
    style.add_class(variant);
    let caption = gtk::Label::new(Some(text));
    btn.add(&caption);
    btn.set_active(active);
    btn.set_valign(gtk::Align::Center);
    btn.set_halign(gtk::Align::Center);
    if let Some(a) = btn.accessible() {
        a.set_name(text);
    }
    let host = wrap_toggle(&btn, variant);
    (host, btn)
}

pub fn page() -> gtk::Box {
    let page = column(14);
    page.add(&supporting(
        "Shared kanso_ui::Toggle uses F · Keycap in well. Compare it side by side with earlier alternatives across active, inactive, icon-only, and text controls.",
    ));

    let matrix = gtk::Grid::new();
    matrix.set_column_spacing(14);
    matrix.set_row_spacing(6);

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

        let (on_host, on) = icon_label_sample("view-grid-symbolic", "Grid", true, class);
        on.set_tooltip_text(Some("Grid snapping enabled"));
        matrix.attach(&on_host, 1, row_idx, 1, 1);

        let (off_host, off) = icon_label_sample("view-grid-symbolic", "Grid", false, class);
        off.set_tooltip_text(Some("Grid snapping disabled"));
        matrix.attach(&off_host, 2, row_idx, 1, 1);

        let (pin_host, _) = icon_only_sample("view-pin-symbolic", "Pin", true, class);
        matrix.attach(&pin_host, 3, row_idx, 1, 1);

        let (snap_host, snap) = text_only_sample("Snap", true, class);
        snap.set_tooltip_text(Some("Snap items"));
        matrix.attach(&snap_host, 4, row_idx, 1, 1);
    }
    page.add(&matrix);

    // Live context bar matching the Launcher header (All apps icon-only Segmented | Pinned Grid toggle).
    let preview = styled(column(10), "ku-panel toggles-preview");
    let top = row();
    let title = label("In a pane header", "kanso-heading");
    title.set_valign(gtk::Align::Center);
    top.pack_start(&title, true, true, 0);

    let selector = Segmented::new(&["A", "B", "C", "D", "E", "F"], DEFAULT_VARIANT).compact();
    selector
        .widget()
        .style_context()
        .add_class("toggles-picker");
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

    let default_class = VARIANTS[DEFAULT_VARIANT].3;
    let (live_grid_host, live_grid) =
        icon_label_sample("view-grid-symbolic", "Grid", true, default_class);
    live_grid.style_context().add_class("toggles-live-grid");
    live_grid.set_tooltip_text(Some("Snap pinned tiles to grid"));

    let (live_pin_host, live_pin) =
        icon_only_sample("view-pin-symbolic", "Keep pinned", false, default_class);
    live_pin.style_context().add_class("toggles-live-pin");

    let (live_disabled_host, live_disabled) =
        icon_label_sample("view-grid-symbolic", "Locked", true, default_class);
    live_disabled
        .style_context()
        .add_class("toggles-live-disabled");
    live_disabled.set_sensitive(false);

    right.pack_start(&pinned_title, true, true, 0);
    right.pack_end(&live_disabled_host, false, false, 0);
    right.pack_end(&live_pin_host, false, false, 0);
    right.pack_end(&live_grid_host, false, false, 0);
    bar.pack_start(&styled(right, "toggles-pane"), true, true, 0);

    preview.add(&bar);

    let targets = [
        (live_grid, live_grid_host),
        (live_pin, live_pin_host),
        (live_disabled, live_disabled_host),
    ];
    selector.connect_changed(move |index| {
        let next = VARIANTS[index].3;
        let is_shared = next == "toggle-well";
        for (btn, host) in &targets {
            let style = btn.style_context();
            for &(_, _, _, class) in &VARIANTS {
                style.remove_class(class);
            }
            style.add_class(next);
            let host_style = host.style_context();
            if is_shared {
                host_style.add_class("ku-toggle");
                host_style.add_class("ku-compact");
            } else {
                host_style.remove_class("ku-toggle");
                host_style.remove_class("ku-compact");
            }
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
    let live_host = live
        .parent()
        .expect("live preview Grid toggle must sit inside a host box");
    assert!(live.style_context().has_class("toggle-well"));
    assert!(live_host.style_context().has_class("ku-toggle"));
    assert!(live_host.style_context().has_class("ku-compact"));

    let radios = crate::find::<gtk::RadioButton>(view.upcast_ref());
    let pick = |label: &str| {
        radios
            .iter()
            .find(|r| r.label().as_deref() == Some(label))
            .unwrap_or_else(|| panic!("variant {label} selector must exist"))
            .set_active(true);
    };

    pick("B");
    assert!(live.style_context().has_class("toggle-tab"));
    assert!(!live_host.style_context().has_class("ku-toggle"));

    pick("A");
    assert!(live.style_context().has_class("toggle-current"));
    assert!(!live_host.style_context().has_class("ku-toggle"));

    pick("F");
    assert!(live.style_context().has_class("toggle-well"));
    assert!(live_host.style_context().has_class("ku-toggle"));
}
