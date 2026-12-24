//! Shared `kanso_ui::Segmented` (A · Soft satin) compared with slightly glossy in-between steps and the legacy keycap.
use gtk::prelude::*;
use kanso_ui::{Action::*, *};

const DEFAULT_VARIANT: usize = 0;

const VARIANTS: [(&str, &str, &str, &str); 6] = [
    (
        "A",
        "A · Soft satin · Current",
        "10 px / 7 px · shallow trough, flat satin face, soft shadow, no gloss or lip (shared)",
        "seg-current",
    ),
    (
        "B",
        "B · Satin sheen",
        "10 px / 7 px · shallow trough, subtle top-to-bottom sheen, soft shadow, no lip",
        "seg-sheen",
    ),
    (
        "C",
        "C · Subtle dome",
        "10 px / 7 px · slightly deeper trough, gentle gloss gradient, soft bottom edge",
        "seg-dome",
    ),
    (
        "D",
        "D · Soft keycap",
        "10 px / 7 px · medium inset well, toned-down gloss, soft 1 px key lip",
        "seg-soft-keycap",
    ),
    (
        "E",
        "E · Sculpted pillow",
        "11 px / 8 px · medium-deep well, balanced gloss, crisp top highlight and 1 px lip",
        "seg-pillow",
    ),
    (
        "F",
        "F · Legacy keycap",
        "13 px / 9 px · earlier deep inset well, full gloss gradient, 1 px lip, dark shadow",
        "seg-legacy",
    ),
];

fn styled_segment(seg: Segmented, variant: &str) -> Segmented {
    seg.widget().style_context().add_class(variant);
    seg.widget().set_halign(gtk::Align::Center);
    seg.widget().set_valign(gtk::Align::Center);
    seg
}

pub fn page() -> gtk::Box {
    let page = column(12);
    page.add(&supporting(
        "Shared kanso_ui::Segmented uses A · Soft satin (10 px / 7 px, 36 px tall). Compare it with slightly glossy in-between steps (B–E) and the legacy keycap (F).",
    ));

    let matrix = gtk::Grid::new();
    matrix.set_column_spacing(14);
    matrix.set_row_spacing(6);

    for (col, heading) in [(0, "Treatment"), (1, "Collection"), (2, "Icon")] {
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

        let collection = styled_segment(Segmented::new(&["List", "Tiles", "Grid"], 0), class);
        collection
            .widget()
            .style_context()
            .add_class("segments-matrix-collection");
        matrix.attach(collection.widget(), 1, row_idx, 1, 1);

        let icons = styled_segment(
            Segmented::icon_only(
                &[
                    ("view-list-symbolic", "A–Z"),
                    ("folder-symbolic", "Categories"),
                ],
                0,
            )
            .compact(),
            class,
        );
        icons
            .widget()
            .style_context()
            .add_class("segments-matrix-icons");
        matrix.attach(icons.widget(), 2, row_idx, 1, 1);
    }
    page.add(&matrix);

    let preview = styled(column(10), "ku-panel segments-preview");
    let top = row();
    let title = label("In context", "kanso-heading");
    title.set_valign(gtk::Align::Center);
    top.pack_start(&title, true, true, 0);

    let codes: Vec<&str> = VARIANTS.iter().map(|v| v.0).collect();
    let selector = Segmented::new(&codes, DEFAULT_VARIANT).compact().accented();
    selector
        .widget()
        .style_context()
        .add_class("segments-picker");
    selector.widget().set_valign(gtk::Align::Center);
    top.add(selector.widget());
    preview.add(&top);

    let surface = styled(column(10), "segments-surface");
    let default_class = VARIANTS[DEFAULT_VARIANT].3;

    // Row 1: Standard segmented control alongside real Cancel and Apply buttons.
    let toolbar = row();
    let live_views = styled_segment(Segmented::new(&["List", "Tiles", "Grid"], 0), default_class);
    live_views
        .widget()
        .style_context()
        .add_class("segments-live-views");
    live_views.widget().set_halign(gtk::Align::Start);

    let actions = row();
    actions.set_spacing(8);
    actions.set_valign(gtk::Align::Center);
    let cancel = button("Cancel", Secondary);
    cancel.set_valign(gtk::Align::Center);
    let apply = button("Apply", Primary);
    apply.set_valign(gtk::Align::Center);
    actions.add(&cancel);
    actions.add(&apply);

    toolbar.pack_start(live_views.widget(), true, true, 0);
    toolbar.pack_end(&actions, false, false, 0);
    surface.add(&toolbar);

    // Row 2: Compact 2-way, disabled segment, and compact icon-only controls.
    let compact_row = row();
    let live_mode = styled_segment(
        Segmented::new(&["Dark", "Light"], 0).compact(),
        default_class,
    );
    live_mode
        .widget()
        .style_context()
        .add_class("segments-live-mode");
    live_mode.widget().set_halign(gtk::Align::Start);

    let live_state = styled_segment(
        Segmented::new(&["Auto", "Manual", "Locked"], 0).compact(),
        default_class,
    );
    live_state.set_sensitive_at(2, false);
    live_state
        .widget()
        .style_context()
        .add_class("segments-live-state");
    live_state.widget().set_hexpand(true);
    live_state.widget().set_halign(gtk::Align::Center);

    let live_icons = styled_segment(
        Segmented::icon_only(
            &[
                ("view-list-symbolic", "A–Z"),
                ("folder-symbolic", "Categories"),
            ],
            0,
        )
        .compact(),
        default_class,
    );
    live_icons
        .widget()
        .style_context()
        .add_class("segments-live-icons");
    live_icons.widget().set_halign(gtk::Align::End);

    compact_row.pack_start(live_mode.widget(), false, false, 0);
    compact_row.pack_start(live_state.widget(), true, true, 0);
    compact_row.pack_end(live_icons.widget(), false, false, 0);
    surface.add(&compact_row);

    preview.add(&surface);

    let targets = [
        live_views.widget().clone(),
        live_mode.widget().clone(),
        live_state.widget().clone(),
        live_icons.widget().clone(),
    ];
    selector.connect_changed(move |index| {
        let next = VARIANTS[index].3;
        for well in &targets {
            let style = well.style_context();
            for &(_, _, _, class) in &VARIANTS {
                style.remove_class(class);
            }
            style.add_class(next);
            well.queue_draw();
        }
    });

    page.add(&preview);
    page
}

#[cfg(test)]
pub fn verify(view: &gtk::ScrolledWindow) {
    let boxes = crate::find::<gtk::Box>(view.upcast_ref());
    for &(_, _, _, class) in &VARIANTS {
        let collection = boxes
            .iter()
            .find(|b| {
                b.style_context().has_class("segments-matrix-collection")
                    && b.style_context().has_class(class)
            })
            .unwrap_or_else(|| panic!("missing matrix collection switcher for {class}"));
        let radios = crate::find::<gtk::RadioButton>(collection.upcast_ref());
        assert_eq!(radios.len(), 3, "expected 3 choices for {class}");
        assert!(radios[0].is_active());
        radios[2].set_active(true);
        assert!(radios[2].is_active());
        radios[0].set_active(true);

        let icons = boxes
            .iter()
            .find(|b| {
                b.style_context().has_class("segments-matrix-icons")
                    && b.style_context().has_class(class)
            })
            .unwrap_or_else(|| panic!("missing matrix icon switcher for {class}"));
        let icon_radios = crate::find::<gtk::RadioButton>(icons.upcast_ref());
        assert_eq!(icon_radios.len(), 2, "expected 2 icon choices for {class}");
    }

    let find_live = |class: &str| {
        boxes
            .iter()
            .find(|b| b.style_context().has_class(class))
            .unwrap_or_else(|| panic!("missing live preview control {class}"))
    };
    let live_views = find_live("segments-live-views");
    let live_mode = find_live("segments-live-mode");
    let live_state = find_live("segments-live-state");
    let live_icons = find_live("segments-live-icons");
    let live = [live_views, live_mode, live_state, live_icons];

    let state_radios = crate::find::<gtk::RadioButton>(live_state.upcast_ref());
    assert_eq!(state_radios.len(), 3);
    assert!(state_radios[0].is_sensitive());
    assert!(state_radios[1].is_sensitive());
    assert!(!state_radios[2].is_sensitive());

    for control in live {
        assert!(control
            .style_context()
            .has_class(VARIANTS[DEFAULT_VARIANT].3));
    }

    let picker = boxes
        .iter()
        .find(|b| b.style_context().has_class("segments-picker"))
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
        for control in live {
            assert!(
                control.style_context().has_class(class),
                "context switcher did not switch to {class}"
            );
        }
    }
    pick(VARIANTS[DEFAULT_VARIANT].0);
}
