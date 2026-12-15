//! Local slider experiments: current ku-scale (A), base accented keycap (B) and seven
//! matched-well and proportional-well keycap studies (C–I).
use gtk::prelude::*;
use kanso_ui::*;

const DEFAULT_VARIANT: usize = 2;

const VARIANTS: [(&str, &str, &str, &str); 9] = [
    (
        "A",
        "A · Current",
        "24 px grooved knob on 8 px rail (shared ku-scale)",
        "slider-current",
    ),
    (
        "B",
        "B · Keycap + line",
        "10 × 18 keycap + 2 × 8 accent line on 6 px well",
        "slider-mark-rail",
    ),
    (
        "C",
        "C · Flush circle · 14",
        "14 px round keycap + accent dot flush in 14 px pill well",
        "slider-circle-14",
    ),
    (
        "D",
        "D · Wide tab · 10 well",
        "14 × 18 wide tab keycap + accent line on 10 px well",
        "slider-wide-10",
    ),
    (
        "E",
        "E · Wide tab · 14 well",
        "14 × 18 wide tab keycap + accent line on 14 px well",
        "slider-wide-14",
    ),
    (
        "F",
        "F · Slim keycap · 10 well",
        "10 × 18 narrower B handle + accent line on 10 px well",
        "slider-slim-10",
    ),
    (
        "G",
        "G · Slim keycap · 14 well",
        "10 × 18 narrower B handle + accent line on 14 px well",
        "slider-slim-14",
    ),
    (
        "H",
        "H · Flush tab · 18",
        "14 × 18 wide tab keycap + accent line flush in 18 px well",
        "slider-wide-18",
    ),
    (
        "I",
        "I · Flush dot · 16",
        "10 × 16 keycap + accent dot flush in 16 px well",
        "slider-dot-16",
    ),
];

fn variant_slider(value: f64, name: &str, variant: &str) -> gtk::Scale {
    let scale = slider(value, name);
    scale.style_context().add_class(variant);
    scale.set_valign(gtk::Align::Center);
    scale
}

fn format_balance(value: f64) -> String {
    let delta = (value.round() as i32) - 50;
    if delta == 0 {
        "Center".to_owned()
    } else if delta < 0 {
        format!("L {}%", -delta * 2)
    } else {
        format!("R {}%", delta * 2)
    }
}

pub fn page() -> gtk::Box {
    let page = column(10);
    page.add(&supporting(
        "Shared ku-scale (A) and B compared with flush-matched wells (C, H, I) and wider/narrower accented keycaps on 10 px and 14 px wells (D–G).",
    ));

    let matrix = gtk::Grid::new();
    matrix.set_column_spacing(12);
    matrix.set_row_spacing(3);

    for (col, heading, align) in [
        (0, "Treatment", 0.),
        (1, "Interactive", 0.),
        (2, "Value", 1.),
    ] {
        let title = label(heading, "kanso-caption ku-muted");
        title.set_xalign(align);
        if col == 1 {
            title.set_margin_start(10);
        }
        matrix.attach(&title, col, 0, 1, 1);
    }

    for (idx, (_, name, note, class)) in VARIANTS.iter().enumerate() {
        let row_idx = idx as i32 + 1;

        let desc = styled(row(), "sliders-row-desc");
        desc.set_spacing(8);
        desc.set_valign(gtk::Align::Center);
        let heading = label(name, "kanso-body-medium");
        heading.set_valign(gtk::Align::Center);
        heading.set_width_chars(21);
        heading.set_line_wrap(true);
        let caption = label(note, "kanso-caption ku-muted");
        caption.set_valign(gtk::Align::Center);
        caption.set_line_wrap(true);
        caption.set_hexpand(false);
        desc.add(&heading);
        desc.add(&caption);
        matrix.attach(&desc, 0, row_idx, 1, 1);

        let scale = variant_slider(68., name, class);
        scale.style_context().add_class("sliders-matrix-scale");
        matrix.attach(&scale, 1, row_idx, 1, 1);

        let readout = label("68%", "kanso-body-medium sliders-matrix-value");
        readout.set_width_chars(4);
        readout.set_xalign(1.);
        readout.set_valign(gtk::Align::Center);
        let out = readout.clone();
        scale.connect_value_changed(move |s| out.set_text(&format!("{:.0}%", s.value())));
        matrix.attach(&readout, 2, row_idx, 1, 1);
    }
    page.add(&matrix);

    let preview = styled(column(8), "ku-panel sliders-preview");
    let top = row();
    let title = label("In context", "kanso-heading");
    title.set_valign(gtk::Align::Center);
    top.pack_start(&title, true, true, 0);

    let codes: Vec<&str> = VARIANTS.iter().map(|v| v.0).collect();
    let selector = Segmented::new(&codes, DEFAULT_VARIANT).compact();
    selector
        .widget()
        .style_context()
        .add_class("sliders-picker");
    selector.widget().set_valign(gtk::Align::Center);
    top.add(selector.widget());
    preview.add(&top);

    let surface = styled(column(6), "sliders-surface");
    let default_class = VARIANTS[DEFAULT_VARIANT].3;

    // Output volume row with live mute toggle to inspect muted-rail and muted-mark states.
    let volume_row = row();
    let (mute, mute_icon) = icon_button_with_image("audio-volume-high-symbolic", "Mute preview");
    mute.style_context().add_class("sliders-live-mute");
    mute.set_valign(gtk::Align::Center);
    let live_volume = variant_slider(72., "Preview volume", default_class);
    live_volume.style_context().add_class("sliders-live-volume");
    let vol_value = label("72%", "kanso-body-medium");
    vol_value.set_width_chars(4);
    vol_value.set_xalign(1.);
    vol_value.set_valign(gtk::Align::Center);
    let out = vol_value.clone();
    live_volume.connect_value_changed(move |s| out.set_text(&format!("{:.0}%", s.value())));

    let muted_scale = live_volume.clone();
    mute.connect_clicked(move |b| {
        let style = muted_scale.style_context();
        let next_muted = !style.has_class("ku-muted");
        if next_muted {
            style.add_class("ku-muted");
        } else {
            style.remove_class("ku-muted");
        }
        mute_icon.set_from_icon_name(
            Some(if next_muted {
                "audio-volume-muted-symbolic"
            } else {
                "audio-volume-high-symbolic"
            }),
            gtk::IconSize::Button,
        );
        let tip = if next_muted {
            "Unmute preview"
        } else {
            "Mute preview"
        };
        b.set_tooltip_text(Some(tip));
        if let Some(a) = b.accessible() {
            a.set_name(tip);
        }
    });
    volume_row.add(&mute);
    volume_row.pack_start(&live_volume, true, true, 0);
    volume_row.add(&vol_value);
    surface.add(&volume_row);

    // Side-by-side secondary rows: marked Balance and Disabled limit.
    let pair = row();
    pair.set_homogeneous(true);
    pair.set_spacing(20);

    let balance_col = column(2);
    let balance_head = row();
    balance_head.pack_start(&label("Balance", "kanso-body"), true, true, 0);
    let balance_value = label("Center", "kanso-caption ku-muted");
    balance_value.set_xalign(1.);
    balance_head.add(&balance_value);
    let live_balance = variant_slider(50., "Balance", default_class);
    live_balance
        .style_context()
        .add_class("sliders-live-balance");
    live_balance.add_mark(50., gtk::PositionType::Bottom, None);
    let out = balance_value.clone();
    live_balance.connect_value_changed(move |s| out.set_text(&format_balance(s.value())));
    balance_col.add(&balance_head);
    balance_col.add(&live_balance);
    pair.add(&balance_col);

    let disabled_col = column(2);
    let disabled_head = row();
    let disabled_title = label("Unavailable", "kanso-body ku-muted");
    disabled_head.pack_start(&disabled_title, true, true, 0);
    let disabled_value = label("45%", "kanso-caption ku-muted");
    disabled_value.set_xalign(1.);
    disabled_head.add(&disabled_value);
    let live_disabled = variant_slider(45., "Unavailable", default_class);
    live_disabled
        .style_context()
        .add_class("sliders-live-disabled");
    live_disabled.set_sensitive(false);
    disabled_col.add(&disabled_head);
    disabled_col.add(&live_disabled);
    pair.add(&disabled_col);

    surface.add(&pair);
    preview.add(&surface);

    let targets = [live_volume, live_balance, live_disabled];
    selector.connect_changed(move |index| {
        let next = VARIANTS[index].3;
        for scale in &targets {
            let style = scale.style_context();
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
    let scales = crate::find::<gtk::Scale>(view.upcast_ref());
    for &(_, _, _, class) in &VARIANTS {
        let matrix_scale = scales
            .iter()
            .find(|s| {
                s.style_context().has_class("sliders-matrix-scale")
                    && s.style_context().has_class(class)
            })
            .unwrap_or_else(|| panic!("missing matrix slider for {class}"));
        assert!(matrix_scale.is_sensitive());
        let before = matrix_scale.value();
        matrix_scale.set_value(42.);
        assert_eq!(matrix_scale.value(), 42.);
        matrix_scale.set_value(before);
    }

    let live_volume = scales
        .iter()
        .find(|s| s.style_context().has_class("sliders-live-volume"))
        .expect("live preview volume slider must exist");
    let live_balance = scales
        .iter()
        .find(|s| s.style_context().has_class("sliders-live-balance"))
        .expect("live preview balance slider must exist");
    let live_disabled = scales
        .iter()
        .find(|s| s.style_context().has_class("sliders-live-disabled"))
        .expect("live preview disabled slider must exist");

    assert!(live_volume.is_sensitive());
    assert!(live_balance.is_sensitive());
    assert!(!live_disabled.is_sensitive());
    assert!(live_volume
        .style_context()
        .has_class(VARIANTS[DEFAULT_VARIANT].3));

    let mute = crate::find::<gtk::Button>(view.upcast_ref())
        .into_iter()
        .find(|b| b.style_context().has_class("sliders-live-mute"))
        .expect("mute button must exist");
    assert!(!live_volume.style_context().has_class("ku-muted"));
    mute.emit_clicked();
    assert!(live_volume.style_context().has_class("ku-muted"));
    mute.emit_clicked();
    assert!(!live_volume.style_context().has_class("ku-muted"));

    let radios = crate::find::<gtk::RadioButton>(view.upcast_ref());
    let pick = |label: &str| {
        radios
            .iter()
            .find(|r| r.label().as_deref() == Some(label))
            .unwrap_or_else(|| panic!("variant {label} selector must exist"))
            .set_active(true);
    };

    for (code, _, _, class) in VARIANTS {
        pick(code);
        for scale in [live_volume, live_balance, live_disabled] {
            assert!(
                scale.style_context().has_class(class),
                "context slider did not switch to {class}"
            );
        }
    }
    pick(VARIANTS[DEFAULT_VARIANT].0);
}
