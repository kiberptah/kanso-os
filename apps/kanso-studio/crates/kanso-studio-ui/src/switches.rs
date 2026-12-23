//! Compare a shared switch with three ways to mark the on state in a neutral track.
use gtk::prelude::*;
use kanso_ui::{settings::preference, settings::toggle, *};

const DEFAULT_VARIANT: usize = 1;

const VARIANTS: [(&str, &str, &str, &str); 4] = [
    (
        "A",
        "A · Current",
        "The accent fills the track.",
        "sw-current",
    ),
    (
        "B",
        "B · Pilot light",
        "A single dot appears in the recess.",
        "sw-pilot",
    ),
    (
        "C",
        "C · Rail",
        "The thumb uncovers a short line of color.",
        "sw-rail",
    ),
    (
        "D",
        "D · Accent thumb",
        "Only the moving part changes color.",
        "sw-thumb",
    ),
];

fn variant_switch(active: bool, name: &str, variant: &str) -> gtk::Switch {
    let sw = toggle(active);
    set_variant(&sw, variant);
    sw.set_halign(gtk::Align::Center);
    sw.set_valign(gtk::Align::Center);
    if let Some(a) = sw.accessible() {
        a.set_name(name);
    }
    sw
}

fn set_variant(sw: &gtk::Switch, variant: &str) {
    let style = sw.style_context();
    for &(_, _, _, class) in &VARIANTS {
        style.remove_class(class);
    }
    style.add_class(variant);
    if variant == "sw-current" {
        style.remove_class("sw-neutral");
    } else {
        style.add_class("sw-neutral");
    }
}

pub fn page() -> gtk::Box {
    let page = column(12);
    page.add(&supporting(
        "Compare the current switch with three ways to show On while keeping the same recessed track.",
    ));

    let matrix = gtk::Grid::new();
    matrix.set_column_spacing(16);
    matrix.set_row_spacing(6);

    for (col, heading) in [(0, "Treatment"), (1, "On"), (2, "Off"), (3, "Disabled")] {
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

        let on = variant_switch(true, &format!("{name} on"), class);
        on.style_context().add_class("switches-matrix-on");
        matrix.attach(&on, 1, row_idx, 1, 1);

        let off = variant_switch(false, &format!("{name} off"), class);
        off.style_context().add_class("switches-matrix-off");
        matrix.attach(&off, 2, row_idx, 1, 1);

        let disabled = variant_switch(true, &format!("{name} disabled"), class);
        disabled
            .style_context()
            .add_class("switches-matrix-disabled");
        disabled.set_sensitive(false);
        matrix.attach(&disabled, 3, row_idx, 1, 1);
    }
    page.add(&matrix);

    let preview = styled(column(10), "ku-panel switches-preview");
    let top = row();
    let title = label("In context", "kanso-heading");
    title.set_valign(gtk::Align::Center);
    top.pack_start(&title, true, true, 0);

    let codes: Vec<&str> = VARIANTS.iter().map(|v| v.0).collect();
    let selector = Segmented::new(&codes, DEFAULT_VARIANT).compact().accented();
    selector
        .widget()
        .style_context()
        .add_class("switches-picker");
    selector.widget().set_valign(gtk::Align::Center);
    top.add(selector.widget());
    preview.add(&top);

    let surface = styled(row(), "switches-surface");
    surface.set_homogeneous(true);
    surface.set_spacing(24);
    let default_class = VARIANTS[DEFAULT_VARIANT].3;

    let live_sounds = variant_switch(true, "Play sounds", default_class);
    live_sounds
        .style_context()
        .add_class("switches-live-sounds");
    let live_alerts = variant_switch(false, "Repeat alerts", default_class);
    live_alerts
        .style_context()
        .add_class("switches-live-alerts");
    let live_limit = variant_switch(true, "Volume limit", default_class);
    live_limit.style_context().add_class("switches-live-limit");
    let live_disabled = variant_switch(true, "Unavailable", default_class);
    live_disabled
        .style_context()
        .add_class("switches-live-disabled");
    live_disabled.set_sensitive(false);

    let left = column(4);
    left.add(&preference("Play sounds", &live_sounds));
    left.add(&preference("Repeat alerts", &live_alerts));
    surface.add(&left);

    let right = column(4);
    right.add(&preference("Volume limit", &live_limit));
    let unavailable = preference("Unavailable", &live_disabled);
    unavailable.set_sensitive(false);
    right.add(&unavailable);
    surface.add(&right);

    preview.add(&surface);

    let targets = [live_sounds, live_alerts, live_limit, live_disabled];
    selector.connect_changed(move |index| {
        let next = VARIANTS[index].3;
        for sw in &targets {
            set_variant(sw, next);
            sw.queue_draw();
        }
    });

    page.add(&preview);
    page
}

#[cfg(test)]
pub fn verify(view: &gtk::ScrolledWindow) {
    let switches = crate::find::<gtk::Switch>(view.upcast_ref());
    for &(_, _, _, class) in &VARIANTS {
        let on = switches
            .iter()
            .find(|s| {
                s.style_context().has_class("switches-matrix-on")
                    && s.style_context().has_class(class)
            })
            .unwrap_or_else(|| panic!("missing matrix on switch for {class}"));
        let off = switches
            .iter()
            .find(|s| {
                s.style_context().has_class("switches-matrix-off")
                    && s.style_context().has_class(class)
            })
            .unwrap_or_else(|| panic!("missing matrix off switch for {class}"));
        let disabled = switches
            .iter()
            .find(|s| {
                s.style_context().has_class("switches-matrix-disabled")
                    && s.style_context().has_class(class)
            })
            .unwrap_or_else(|| panic!("missing matrix disabled switch for {class}"));

        assert!(on.is_sensitive() && on.is_active());
        assert!(off.is_sensitive() && !off.is_active());
        assert!(!disabled.is_sensitive() && disabled.is_active());

        on.set_active(false);
        assert!(!on.is_active());
        on.set_active(true);
        assert!(on.is_active());
    }

    let find_live = |class: &str| {
        switches
            .iter()
            .find(|s| s.style_context().has_class(class))
            .unwrap_or_else(|| panic!("missing live preview switch {class}"))
    };
    let live_sounds = find_live("switches-live-sounds");
    let live_alerts = find_live("switches-live-alerts");
    let live_limit = find_live("switches-live-limit");
    let live_disabled = find_live("switches-live-disabled");
    let live = [live_sounds, live_alerts, live_limit, live_disabled];

    assert!(live_sounds.is_sensitive() && live_sounds.is_active());
    assert!(live_alerts.is_sensitive() && !live_alerts.is_active());
    assert!(live_limit.is_sensitive() && live_limit.is_active());
    assert!(!live_disabled.is_sensitive() && live_disabled.is_active());

    for sw in live {
        assert!(sw.style_context().has_class(VARIANTS[DEFAULT_VARIANT].3));
    }

    let boxes = crate::find::<gtk::Box>(view.upcast_ref());
    let picker = boxes
        .iter()
        .find(|b| b.style_context().has_class("switches-picker"))
        .expect("variant picker must exist");
    let picker_radios = crate::find::<gtk::RadioButton>(picker.upcast_ref());
    let pick = |label: &str| {
        picker_radios
            .iter()
            .find(|r| r.label().as_deref() == Some(label))
            .unwrap_or_else(|| panic!("variant {label} selector must exist"))
            .set_active(true);
    };

    for (code, _, _, class) in VARIANTS {
        pick(code);
        for sw in live {
            assert_eq!(sw.style_context().has_class("sw-neutral"), code != "A");
            assert_eq!(
                VARIANTS
                    .iter()
                    .filter(|v| sw.style_context().has_class(v.3))
                    .count(),
                1
            );
            assert!(
                sw.style_context().has_class(class),
                "context switch did not switch to {class}"
            );
        }
    }
    pick(VARIANTS[DEFAULT_VARIANT].0);
}
