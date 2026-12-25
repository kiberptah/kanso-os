//! Compare lower-volume checkbox and radio faces matching `kanso_ui::Segmented` (`A`–`D`) against the current extruded keycap (`E`).
use gtk::cairo::Context;
use gtk::prelude::*;
use kanso_ui::{settings::toggle, *};
use std::cell::Cell;
use std::f64::consts::TAU;
use std::rc::Rc;

const DEFAULT_VARIANT: usize = 2;

const VARIANTS: [(&str, &str, &str, &str); 5] = [
    (
        "A",
        "A · Soft satin",
        "Flat @ku_segment_face, top bevel and soft shadow; no gloss or lip.",
        "sel-satin",
    ),
    (
        "B",
        "B · Satin sheen",
        "@ku_segment_face with subtle top-to-bottom sheen and soft shadow; no lip.",
        "sel-sheen",
    ),
    (
        "C",
        "C · Subtle dome",
        "Matches shared Segmented (Window state): gentle gloss and soft bottom edge.",
        "sel-dome",
    ),
    (
        "D",
        "D · Soft keycap",
        "@ku_key_face with toned-down gloss and a soft 1 px lip.",
        "sel-soft-keycap",
    ),
    (
        "E",
        "E · Extruded · Current",
        "Current shared B · Extruded keycap with full gloss, 1 px lip and cast shadow.",
        "sel-current",
    ),
];

fn apply_variant(widget: &impl IsA<gtk::Widget>, variant: &str) {
    let style = widget.style_context();
    for &(_, _, _, class) in &VARIANTS {
        style.remove_class(class);
    }
    if variant == "sel-current" {
        style.add_class("ku-extruded");
    } else {
        style.remove_class("ku-extruded");
    }
    style.add_class(variant);
}

fn indicator_center(widget: &gtk::Widget) -> (f64, f64) {
    let style = widget.style_context();
    let x = if style.has_class("selectors-bare") {
        f64::from(widget.allocated_width()) / 2.
    } else if widget.direction() == gtk::TextDirection::Rtl {
        f64::from(widget.allocated_width()) - 10.
    } else {
        10.
    };
    let y = f64::from(widget.allocated_height()) / 2.;
    (x, y)
}

fn draw_radio_dot(button: &gtk::RadioButton, cr: &Context) -> Result<(), gtk::cairo::Error> {
    if !button.is_active() {
        return Ok(());
    }
    let style = button.style_context();
    let role = if button.is_sensitive() {
        "kanso_accent"
    } else {
        "kanso_fg_disabled"
    };
    let color = style
        .lookup_color(role)
        .unwrap_or_else(|| style.color(style.state()));
    let (cx, cy) = indicator_center(button.upcast_ref());
    let pressed = style.state().contains(gtk::StateFlags::ACTIVE);
    let travel = if pressed && style.has_class("sel-current") {
        1.
    } else {
        0.
    };
    let radius = if pressed && !style.has_class("sel-current") {
        4.5
    } else {
        5.
    };
    cr.set_source_rgba(color.red(), color.green(), color.blue(), color.alpha());
    cr.arc(cx, cy + travel, radius, 0., TAU);
    cr.fill()
}

fn make_check(text: Option<&str>, variant: &str, name: &str) -> gtk::CheckButton {
    let check = match text {
        Some(label) => styled(
            gtk::CheckButton::with_label(label),
            "ku-indicator kanso-body",
        ),
        None => styled(
            gtk::CheckButton::new(),
            "ku-indicator kanso-body selectors-bare",
        ),
    };
    apply_variant(&check, variant);
    if let Some(a) = check.accessible() {
        a.set_name(name);
    }
    check
}

fn make_radio(
    text: Option<&str>,
    group: Option<&gtk::RadioButton>,
    variant: &str,
    name: &str,
) -> gtk::RadioButton {
    let radio = match (text, group) {
        (Some(label), Some(peer)) => styled(
            gtk::RadioButton::with_label_from_widget(peer, label),
            "ku-indicator kanso-body",
        ),
        (Some(label), None) => styled(
            gtk::RadioButton::with_label(label),
            "ku-indicator kanso-body",
        ),
        (None, Some(peer)) => styled(
            gtk::RadioButton::from_widget(peer),
            "ku-indicator kanso-body selectors-bare",
        ),
        (None, None) => styled(
            gtk::RadioButton::new(),
            "ku-indicator kanso-body selectors-bare",
        ),
    };
    apply_variant(&radio, variant);
    if let Some(a) = radio.accessible() {
        a.set_name(name);
    }
    radio.connect_local("draw", true, |args| {
        let button = args[0].get::<gtk::RadioButton>().unwrap();
        if button.is_active() {
            let cr = args[1].get::<Context>().unwrap();
            let _ = draw_radio_dot(&button, &cr);
        }
        Some(false.to_value())
    });
    radio
}

pub fn page() -> gtk::Box {
    let page = column(12);
    page.add(&supporting(
        "Compare checkbox and radio volume along the Segmented control ladder (A–D) against the current extruded keycap (E).",
    ));

    let matrix = gtk::Grid::new();
    matrix.set_column_spacing(10);
    matrix.set_row_spacing(6);

    for (col, heading) in [
        (0, "Treatment"),
        (1, "Check"),
        (2, "Mixed"),
        (3, "Off"),
        (4, "Radio"),
        (5, "Off"),
        (6, "Disabled"),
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

        let check_on = make_check(None, class, &format!("{name} check on"));
        check_on.set_active(true);
        check_on.set_halign(gtk::Align::Center);
        check_on.set_valign(gtk::Align::Center);
        check_on
            .style_context()
            .add_class("selectors-matrix-check-on");
        matrix.attach(&check_on, 1, row_idx, 1, 1);

        let check_mixed = make_check(None, class, &format!("{name} check mixed"));
        check_mixed.set_inconsistent(true);
        check_mixed.set_halign(gtk::Align::Center);
        check_mixed.set_valign(gtk::Align::Center);
        check_mixed
            .style_context()
            .add_class("selectors-matrix-check-mixed");
        matrix.attach(&check_mixed, 2, row_idx, 1, 1);

        let check_off = make_check(None, class, &format!("{name} check off"));
        check_off.set_halign(gtk::Align::Center);
        check_off.set_valign(gtk::Align::Center);
        check_off
            .style_context()
            .add_class("selectors-matrix-check-off");
        matrix.attach(&check_off, 3, row_idx, 1, 1);

        let radio_on = make_radio(None, None, class, &format!("{name} radio on"));
        radio_on.set_active(true);
        radio_on.set_halign(gtk::Align::Center);
        radio_on.set_valign(gtk::Align::Center);
        radio_on
            .style_context()
            .add_class("selectors-matrix-radio-on");
        matrix.attach(&radio_on, 4, row_idx, 1, 1);

        let radio_off = make_radio(None, Some(&radio_on), class, &format!("{name} radio off"));
        radio_off.set_halign(gtk::Align::Center);
        radio_off.set_valign(gtk::Align::Center);
        radio_off
            .style_context()
            .add_class("selectors-matrix-radio-off");
        matrix.attach(&radio_off, 5, row_idx, 1, 1);

        let disabled_pair = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        disabled_pair.set_halign(gtk::Align::Center);
        disabled_pair.set_valign(gtk::Align::Center);
        let dis_check = make_check(None, class, &format!("{name} disabled check"));
        dis_check.set_active(true);
        dis_check.set_sensitive(false);
        dis_check
            .style_context()
            .add_class("selectors-matrix-disabled-check");
        let dis_radio = make_radio(None, None, class, &format!("{name} disabled radio"));
        dis_radio.set_sensitive(false);
        dis_radio
            .style_context()
            .add_class("selectors-matrix-disabled-radio");
        disabled_pair.add(&dis_check);
        disabled_pair.add(&dis_radio);
        matrix.attach(&disabled_pair, 6, row_idx, 1, 1);
    }
    page.add(&matrix);

    let preview = styled(column(10), "ku-panel selectors-preview");
    let top = row();
    let title = label("In context", "kanso-heading");
    title.set_valign(gtk::Align::Center);
    top.pack_start(&title, true, true, 0);

    let codes: Vec<&str> = VARIANTS.iter().map(|v| v.0).collect();
    let selector = Segmented::new(&codes, DEFAULT_VARIANT).compact().accented();
    selector
        .widget()
        .style_context()
        .add_class("selectors-picker");
    selector.widget().set_valign(gtk::Align::Center);
    top.add(selector.widget());
    preview.add(&top);

    let surface = styled(row(), "selectors-surface");
    surface.set_homogeneous(true);
    surface.set_spacing(16);
    let default_class = VARIANTS[DEFAULT_VARIANT].3;

    // Column 1: Interactive checkboxes (All alerts mixed + children)
    let alerts_col = column(2);
    alerts_col.add(&label("Alerts", "kanso-body-medium"));
    let all = make_check(Some("All alerts"), default_class, "All alerts");
    all.style_context().remove_class("kanso-body");
    all.style_context().add_class("kanso-body-medium");
    all.style_context().add_class("selectors-live-all");
    all.set_inconsistent(true);
    alerts_col.add(&all);

    let msg = make_check(Some("Messages"), default_class, "Messages");
    msg.set_margin_start(20);
    msg.set_active(true);
    msg.style_context().add_class("selectors-live-msg");
    alerts_col.add(&msg);

    let rem = make_check(Some("Reminders"), default_class, "Reminders");
    rem.set_margin_start(20);
    rem.style_context().add_class("selectors-live-rem");
    alerts_col.add(&rem);

    let updating = Rc::new(Cell::new(false));
    let children = [msg.clone(), rem.clone()];
    for child in &children {
        let parent = all.downgrade();
        let peers = children.each_ref().map(|w| w.downgrade());
        let updating = updating.clone();
        child.connect_toggled(move |_| {
            let Some(parent) = parent.upgrade() else {
                return;
            };
            if updating.replace(true) {
                return;
            }
            let count = peers
                .iter()
                .filter_map(|w| w.upgrade())
                .filter(|w| w.is_active())
                .count();
            parent.set_inconsistent(count > 0 && count < peers.len());
            parent.set_active(count == peers.len());
            updating.set(false);
        });
    }
    {
        let children = children.clone();
        all.connect_toggled(move |parent| {
            if updating.replace(true) {
                return;
            }
            parent.set_inconsistent(false);
            for child in &children {
                child.set_active(parent.is_active());
            }
            updating.set(false);
        });
    }
    surface.add(&alerts_col);

    // Column 2: Interactive radio buttons
    let playback_col = column(2);
    playback_col.add(&label("Playback", "kanso-body-medium"));
    let play = make_radio(Some("Play now"), None, default_class, "Play now");
    play.style_context().add_class("selectors-live-play");
    let wait = make_radio(Some("Ask first"), Some(&play), default_class, "Ask first");
    wait.style_context().add_class("selectors-live-wait");
    let unavailable_radio = make_radio(
        Some("Unavailable"),
        Some(&play),
        default_class,
        "Unavailable radio",
    );
    unavailable_radio.set_sensitive(false);
    unavailable_radio
        .style_context()
        .add_class("selectors-live-radio-disabled");
    for item in [&play, &wait, &unavailable_radio] {
        playback_col.add(item);
    }
    surface.add(&playback_col);

    // Column 3: Shared reference controls (Window state Segmented + Switch)
    let reference_col = column(8);
    reference_col.add(&label("Reference", "kanso-body-medium"));
    let state_switch = Segmented::new(&["Active", "Inactive"], 0).compact();
    state_switch.widget().set_halign(gtk::Align::Start);
    reference_col.add(state_switch.widget());

    let sw_line = row();
    sw_line.set_height_request(32);
    let sw = toggle(true);
    sw.set_valign(gtk::Align::Center);
    sw.set_halign(gtk::Align::Start);
    let sw_label = label("Play sounds", "kanso-body");
    sw_label.set_mnemonic_widget(Some(&sw));
    if let Some(a) = sw.accessible() {
        a.set_name("Play sounds");
    }
    sw_line.add(&sw);
    sw_line.add(&sw_label);
    reference_col.add(&sw_line);
    surface.add(&reference_col);

    preview.add(&surface);

    let targets: [gtk::Widget; 6] = [
        all.upcast(),
        msg.upcast(),
        rem.upcast(),
        play.upcast(),
        wait.upcast(),
        unavailable_radio.upcast(),
    ];
    selector.connect_changed(move |index| {
        let next = VARIANTS[index].3;
        for widget in &targets {
            apply_variant(widget, next);
            widget.queue_draw();
        }
    });

    page.add(&preview);
    page
}

#[cfg(test)]
pub fn verify(view: &gtk::ScrolledWindow) {
    let checks = crate::find::<gtk::CheckButton>(view.upcast_ref());
    let radios = crate::find::<gtk::RadioButton>(view.upcast_ref());

    for &(_, _, _, class) in &VARIANTS {
        let check_on = checks
            .iter()
            .find(|c| {
                c.style_context().has_class("selectors-matrix-check-on")
                    && c.style_context().has_class(class)
            })
            .unwrap_or_else(|| panic!("missing matrix check-on for {class}"));
        let check_mixed = checks
            .iter()
            .find(|c| {
                c.style_context().has_class("selectors-matrix-check-mixed")
                    && c.style_context().has_class(class)
            })
            .unwrap_or_else(|| panic!("missing matrix check-mixed for {class}"));
        let check_off = checks
            .iter()
            .find(|c| {
                c.style_context().has_class("selectors-matrix-check-off")
                    && c.style_context().has_class(class)
            })
            .unwrap_or_else(|| panic!("missing matrix check-off for {class}"));
        let radio_on = radios
            .iter()
            .find(|r| {
                r.style_context().has_class("selectors-matrix-radio-on")
                    && r.style_context().has_class(class)
            })
            .unwrap_or_else(|| panic!("missing matrix radio-on for {class}"));
        let radio_off = radios
            .iter()
            .find(|r| {
                r.style_context().has_class("selectors-matrix-radio-off")
                    && r.style_context().has_class(class)
            })
            .unwrap_or_else(|| panic!("missing matrix radio-off for {class}"));

        assert!(check_on.is_sensitive() && check_on.is_active());
        assert!(check_mixed.is_sensitive() && check_mixed.is_inconsistent());
        assert!(check_off.is_sensitive() && !check_off.is_active());
        assert!(radio_on.is_sensitive() && radio_on.is_active());
        assert!(radio_off.is_sensitive() && !radio_off.is_active());

        radio_off.set_active(true);
        assert!(radio_off.is_active() && !radio_on.is_active());
        radio_on.set_active(true);
        assert!(radio_on.is_active() && !radio_off.is_active());
    }

    let live_msg = checks
        .iter()
        .find(|c| c.style_context().has_class("selectors-live-msg"))
        .expect("missing live Messages checkbox");
    let live_play = radios
        .iter()
        .find(|r| r.style_context().has_class("selectors-live-play"))
        .expect("missing live Play radio");
    assert!(live_msg
        .style_context()
        .has_class(VARIANTS[DEFAULT_VARIANT].3));
    assert!(live_play
        .style_context()
        .has_class(VARIANTS[DEFAULT_VARIANT].3));

    let boxes = crate::find::<gtk::Box>(view.upcast_ref());
    let picker = boxes
        .iter()
        .find(|b| b.style_context().has_class("selectors-picker"))
        .expect("selectors variant picker must exist");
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
        assert!(
            live_msg.style_context().has_class(class),
            "live checkbox did not switch to {class}"
        );
        assert!(
            live_play.style_context().has_class(class),
            "live radio did not switch to {class}"
        );
        assert_eq!(
            live_msg.style_context().has_class("ku-extruded"),
            class == "sel-current"
        );
    }
    pick(VARIANTS[DEFAULT_VARIANT].0);
}
