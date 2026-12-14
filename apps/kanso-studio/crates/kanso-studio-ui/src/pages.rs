use crate::settings::{self, field, group, percentage, preference, toggle};
use gtk::prelude::*;
use gtk::{Box, DrawingArea, TextBuffer};
use kanso_ui::{Action::*, *};

pub fn build(id: &str, editor: &TextBuffer) -> Box {
    match id {
        "sound" => sound(),
        "gradients" => crate::gradients::page(DEVICES),
        "compare" => compare(),
        "foundations" => foundations(),
        "materials" => materials(),
        "type" => typography(),
        "buttons" => buttons(),
        "layouts" => crate::layouts::page(),
        "inputs" => inputs(),
        "specialized" => crate::specialized::page(),
        "examples" => settings::examples(),
        "selection" => selection(),
        "progress" => crate::progress::page(),
        "navigation" => crate::tabs::page(),
        "scrolling" => scrolling(),
        "floating" => crate::floating::page(),
        "dialogs" => crate::dialogs::page(),
        "feedback" => crate::feedback::page(),
        "content" => crate::content::page(),
        "windows" => crate::windows::page(),
        "overlays" => overlays(),
        "lab" => lab(editor),
        _ => unreachable!(),
    }
}

pub fn mark() -> DrawingArea {
    let area = styled(DrawingArea::new(), "studio-mark");
    area.set_size_request(32, 32);
    area.connect_draw(|canvas, cr| {
        let c = canvas.style_context().color(gtk::StateFlags::NORMAL);
        cr.translate(16., f64::from(canvas.allocated_height()) / 2.);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        cr.set_line_width(3.);
        for (dy, opacity) in [(7., 0.4), (0., 0.7), (-7., 1.)] {
            cr.set_source_rgba(c.red(), c.green(), c.blue(), opacity);
            cr.move_to(-13., dy);
            cr.line_to(0., dy + 6.);
            cr.line_to(13., dy);
            if dy < 0. {
                cr.line_to(0., dy - 6.);
                cr.close_path();
                let _ = cr.fill_preserve();
            }
            let _ = cr.stroke();
        }
        gtk::glib::Propagation::Proceed
    });
    area
}

const DEVICES: &[(&str, &str)] = &[
    ("audio-headphones-symbolic", "Studio headphones"),
    ("audio-speakers-symbolic", "Desk speakers"),
    ("video-display-symbolic", "Display audio"),
];

fn volume() -> Box {
    let line = row();
    let mute = icon_button("audio-volume-high-symbolic", "Mute preview");
    let slider = slider(68., "Preview volume");
    let value = label("68%", "kanso-body-medium");
    value.set_width_chars(5);
    value.set_xalign(1.);
    line.add(&mute);
    line.pack_start(&slider, true, true, 0);
    line.add(&value);
    let muted = slider.clone();
    mute.connect_clicked(move |b| {
        let was_muted = !muted.is_sensitive();
        muted.set_sensitive(was_muted);
        b.set_image(Some(&icon(if was_muted {
            "audio-volume-high-symbolic"
        } else {
            "audio-volume-muted-symbolic"
        })));
        let name = if was_muted {
            "Mute preview"
        } else {
            "Unmute preview"
        };
        b.set_tooltip_text(Some(name));
        if let Some(a) = b.accessible() {
            a.set_name(name);
        }
    });
    slider.connect_value_changed(move |s| value.set_text(&format!("{:.0}%", s.value())));
    line
}

fn devices() -> gtk::ListBox {
    let list = choices_with_role(DEVICES, 0, "kanso-body-lg");
    crate::focus::mark_rows(&list);
    list
}

fn sound() -> Box {
    let page = settings::page();
    let panel = styled(column(16), "ku-panel studio-hero");
    let top = row();
    let badge = styled(icon(DEVICES[0].0), "studio-badge");
    badge.set_pixel_size(24);
    top.add(&badge);
    let caption = column(3);
    caption.add(&supporting("Output volume"));
    let name = label(DEVICES[0].1, "kanso-subtitle");
    caption.add(&name);
    top.pack_start(&caption, true, true, 0);
    panel.add(&top);
    panel.add(&volume());
    page.add(&panel);
    let devices = devices();
    devices.connect_row_selected(move |_, item| {
        if let Some(item) = item {
            let (symbol, text) = DEVICES[item.index() as usize];
            badge.set_from_icon_name(Some(symbol), gtk::IconSize::Dialog);
            name.set_text(text);
        }
    });
    page.add(&group("Output device", &devices));
    let options = column(GAP);
    options.add(&preference("System sounds", &toggle(true)));
    let advanced = gtk::Expander::new(None);
    advanced.set_label_widget(Some(&label("Advanced", "kanso-body-lg")));
    let extra = column(GAP);
    extra.set_margin_top(GAP);
    extra.add(&preference("Balance", &slider(50., "Balance")));
    extra.add(&preference("Mono audio", &toggle(false)));
    advanced.add(&extra);
    crate::focus::side_mark(&advanced);
    options.add(&advanced);
    page.add(&options);
    page.add(&supporting("Preview only. System settings stay unchanged."));
    page
}

fn compare() -> Box {
    let page = column(SECTION);
    let pair = row();
    pair.set_homogeneous(true);
    for (heading, dense) in [("Quiet · Default", false), ("Framed", true)] {
        let group = section(heading);
        let caption = |text| {
            let hint = label(text, "kanso-caption ku-muted");
            hint.set_line_wrap(true);
            hint
        };
        if dense {
            styled(group.clone(), "ku-panel studio-dense");
            group.add(&caption("Choose the default audio output device."));
        } else {
            group.set_margin_top(18);
        }
        let list = if dense {
            let list = choices_with_role(DEVICES, 0, "kanso-caption-strong");
            crate::focus::mark_rows(&list);
            list
        } else {
            devices()
        };
        group.add(&list);
        if dense {
            group.add(&caption("Master volume for the active output device."));
        }
        group.add(&volume());
        pair.add(&group);
    }
    page.add(&pair);
    page.add(&supporting(
        "The fill shows selection. A short mark beside the icon shows keyboard focus.",
    ));
    let studies = gtk::Expander::new(None);
    studies.set_label_widget(Some(&label("Compare indicator styles", "kanso-subtitle")));
    let indicators = column(GAP);
    indicators.set_margin_top(GAP);
    indicators.add(&supporting(
        "Selection uses B · Extruded for checkboxes and radio buttons.",
    ));
    indicators.add(&crate::indicators::comparison());
    studies.add(&indicators);
    crate::focus::side_mark(&studies);
    page.add(&studies);
    page
}

fn foundations() -> Box {
    let page = column(SECTION);
    let colors = section("Semantic colors");
    for (title, name, class) in [
        ("Accent", "kanso_accent", "studio-accent"),
        ("Selection", "kanso_active", "studio-active"),
        ("Text", "kanso_fg", "studio-fg"),
        ("Supporting text", "kanso_fg_muted", "studio-muted"),
        ("Control edge", "kanso_control_edge", "studio-edge"),
        ("Top bevel", "kanso_top_bevel", "studio-bevel"),
        ("Destructive", "kanso_urgent", "studio-urgent"),
    ] {
        let line = row();
        line.add(&styled(styled(column(0), "studio-swatch"), class));
        line.pack_start(&body(title), true, true, 0);
        let token = label(&format!("@{name}"), "kanso-monospace ku-muted");
        token.set_selectable(true);
        crate::focus::side_mark(&token);
        line.add(&token);
        colors.add(&line);
    }
    page.add(&colors);
    let spaces = section("Spacing");
    let line = row();
    for px in [4, 8, GAP, 16, SECTION, 28, 32] {
        let bar = styled(column(0), "studio-accent");
        bar.set_size_request(px, 20);
        line.add(&bar);
        line.add(&body(&px.to_string()));
    }
    spaces.add(&line);
    page.add(&spaces);
    page
}

fn materials() -> Box {
    let page = column(SECTION);
    let samples = styled(column(20), "studio-backdrop");
    let backdrop = menu(&["Tinted gradient", "Bright", "Dim"]);
    let context = samples.style_context();
    backdrop.connect_changed(move |combo| {
        context.remove_class("bright");
        context.remove_class("dim");
        match combo.active() {
            Some(1) => context.add_class("bright"),
            Some(2) => context.add_class("dim"),
            _ => {}
        }
    });
    page.add(&setting("Backdrop", &backdrop));
    let surface = styled(column(SECTION), "studio-acrylic studio-sample");
    surface.add(&label("Acrylic window", "kanso-heading"));
    let pair = row();
    pair.set_homogeneous(true);
    let panel = styled(column(GAP), "ku-panel");
    panel.add(&body("Elevated panel"));
    let well = styled(column(0), "studio-recessed studio-sample");
    well.add(&body("Recessed well"));
    panel.add(&well);
    pair.add(&panel);
    let shell = column(0);
    let menu = styled(column(GAP), "kanso-extruded seam-bottom studio-sample");
    menu.add(&body("Attached flyout"));
    menu.add(&volume());
    shell.add(&menu);
    let bar = styled(column(0), "kanso-extruded seam-top studio-sample");
    bar.add(&body("Parent surface"));
    shell.add(&bar);
    pair.add(&shell);
    surface.add(&pair);
    samples.add(&surface);
    page.add(&samples);
    page.add(&supporting("The samples use Kanso’s real surface layers. Wayfire applies blur behind the outer window."));
    page
}

fn typography() -> Box {
    let page = column(18);
    for (name, role, sample) in [
        ("Page title", "kanso-page-title", "Sound settings"),
        ("Settings section", "kanso-subtitle", "Output device"),
        ("Group heading", "kanso-heading", "Playback"),
        ("Setting", "kanso-body-lg", "System sounds"),
        ("Body", "kanso-body", "Studio headphones"),
        ("Action or value", "kanso-body-medium", "Apply · 68%"),
        (
            "Supporting",
            "kanso-body ku-muted",
            "Connect a device to see it here.",
        ),
        ("Caption", "kanso-caption ku-muted", "48 kHz · Stereo"),
        ("Monospace", "kanso-monospace", "audio.output.default"),
    ] {
        let group = column(8);
        let line = row();
        line.pack_start(&body(name), true, true, 0);
        line.add(&label(role, "kanso-monospace ku-muted"));
        group.add(&line);
        group.add(&label(sample, role));
        page.add(&group);
    }
    page
}

fn buttons() -> Box {
    let page = column(SECTION);
    let family = section("Actions");
    let actions = row();
    let result = supporting("Choose an action to test its response.");
    for (name, action) in [
        ("Apply", Primary),
        ("Cancel", Secondary),
        ("Later", Quiet),
        ("Remove", Destructive),
    ] {
        let b = button(name, action);
        let feedback = result.clone();
        b.connect_clicked(move |_| {
            feedback.set_text(&format!("“{name}” activated in the preview."))
        });
        actions.add(&b);
    }
    let add = icon_button("list-add-symbolic", "Add");
    let message = result.clone();
    add.connect_clicked(move |_| message.set_text("“Add” activated in the preview."));
    actions.add(&add);
    family.add(&actions);
    family.add(&result);
    page.add(&family);
    let examples = section("Interaction states");
    examples.set_halign(gtk::Align::Start);
    let matrix = gtk::Grid::new();
    matrix.set_column_spacing(GAP as u32);
    matrix.set_row_spacing(10);
    let columns = [
        ("Primary", Primary),
        ("Secondary", Secondary),
        ("Quiet", Quiet),
        ("Destructive", Destructive),
    ];
    for (i, (heading, _)) in columns.iter().enumerate() {
        let title = label(heading, "kanso-caption ku-muted");
        title.set_xalign(0.5);
        matrix.attach(&title, i as i32 + 1, 0, 1, 1);
    }
    for (n, (name, flag)) in [
        ("Resting", gtk::StateFlags::NORMAL),
        ("Hovered", gtk::StateFlags::PRELIGHT),
        ("Pressed", gtk::StateFlags::ACTIVE),
        ("Focused", gtk::StateFlags::FOCUSED),
        ("Disabled", gtk::StateFlags::INSENSITIVE),
    ]
    .into_iter()
    .enumerate()
    {
        let n = n as i32 + 1;
        matrix.attach(&body(name), 0, n, 1, 1);
        for (i, (heading, action)) in columns.into_iter().enumerate() {
            let b = button("Action", action);
            b.set_can_focus(false);
            if let Some(a) = b.accessible() {
                a.set_role(gtk::atk::Role::Image);
                a.set_name(&format!("{heading}, {name}"));
            }
            if flag == gtk::StateFlags::FOCUSED {
                // Show the real action cue without adding a tab stop.
                b.style_context().add_class("studio-focus-sample");
            } else if flag == gtk::StateFlags::INSENSITIVE {
                b.set_sensitive(false);
            } else {
                b.set_state_flags(flag, false);
            }
            matrix.attach(&b, i as i32 + 1, n, 1, 1);
        }
    }
    // Keep the state chart static. Pointer interaction belongs to Actions above.
    let chart = gtk::EventBox::new();
    chart.set_visible_window(false);
    chart.set_above_child(true);
    chart.add(&matrix);
    examples.add(&chart);
    page.add(&examples);
    page
}

fn inputs() -> Box {
    let page = settings::page();
    let form = column(GAP);
    let device = styled(gtk::Entry::new(), "ku-entry kanso-body");
    device.set_text("Studio headphones");
    let name = column(3);
    name.add(&field("Name", &device));
    let profile = menu(&["Stereo", "Mono", "Surround"]);
    let error = settings::require_text(
        &device,
        &profile,
        "Enter a device name to choose a profile.",
    );
    error.set_halign(gtk::Align::End);
    name.add(&error);
    form.add(&name);
    form.add(&field("Profile", &profile));
    let limit = toggle(true);
    let block = column(6);
    block.add(&preference("Volume limit", &limit));
    let volume = percentage(75., "Volume limit");
    limit
        .bind_property("active", &volume, "sensitive")
        .sync_create()
        .build();
    block.add(&volume);
    form.add(&block);
    let search = column(GAP);
    let field = styled(gtk::SearchEntry::new(), "ku-entry kanso-body");
    field.set_placeholder_text(Some("Search devices"));
    if let Some(a) = field.accessible() {
        a.set_name("Search devices");
    }
    let items = devices();
    let empty = supporting("No matching devices. Try another name.");
    empty.show();
    items.set_placeholder(Some(&empty));
    let rows = items.children();
    field.connect_changed(move |field| {
        let term = field.text().trim().to_lowercase();
        for (row, (_, name)) in rows.iter().zip(DEVICES) {
            row.set_visible(name.to_lowercase().contains(&term));
        }
    });
    search.add(&field);
    search.add(&items);
    page.add(&group("Device preferences", &form));
    page.add(&group("Devices", &search));
    page
}

fn selection() -> Box {
    let page = column(SECTION);
    let controls = styled(crate::indicators::controls(), "parallel-columns");
    let switches = column(2);
    for (name, on, enabled) in [
        ("Play sounds", true, true),
        ("Repeat alerts", false, true),
        ("Unavailable", false, false),
    ] {
        let control = toggle(on);
        control.set_sensitive(enabled);
        control.set_valign(gtk::Align::Center);
        control.set_halign(gtk::Align::Start);
        let caption = label(name, "kanso-body");
        caption.set_line_wrap(true);
        caption.set_sensitive(enabled);
        caption.set_mnemonic_widget(Some(&control));
        if let Some(accessible) = control.accessible() {
            accessible.set_name(name);
        }
        let sample = row();
        sample.set_height_request(32);
        sample.add(&control);
        sample.add(&caption);
        switches.add(&sample);
    }
    controls.add(&group("Switches", &switches));
    page.add(&controls);
    let list = column(8);
    let heading = row();
    heading.add(&label("Single selection", "kanso-subtitle"));
    heading.add(&supporting(
        "Use the arrow keys to select. Hold Ctrl to move focus only.",
    ));
    list.add(&heading);
    list.add(&crate::focus::choices(DEVICES, 1));
    page.add(&list);
    page
}

fn overlays() -> Box {
    let page = column(SECTION);
    let group = section("Transient controls");
    let button = button("Open volume", Secondary);
    button.set_halign(gtk::Align::Start);
    button.set_tooltip_text(Some("Show the volume popover"));
    let pop = gtk::Popover::new(gtk::Widget::NONE);
    let flyout = styled(column(GAP), "studio-sample");
    flyout.set_width_request(320);
    flyout.add(&label("Studio headphones", "kanso-heading"));
    flyout.add(&volume());
    pop.add(&flyout);
    // A hidden popover attached before its viewport is realized receives
    // resize events without a GDK window when switching gallery pages.
    button.connect_clicked(move |button| {
        pop.set_relative_to(Some(button));
        pop.show_all();
        pop.popup();
    });
    group.add(&button);
    group.add(&supporting(
        "Hover for a tooltip. Open the popover and press Escape to dismiss it.",
    ));
    page.add(&group);
    let panel = styled(section("Notification"), "ku-panel");
    let line = row();
    line.add(&icon("audio-headphones-symbolic"));
    let text = body("Studio headphones connected");
    line.pack_start(&text, true, true, 0);
    let dismiss = icon_button("window-close-symbolic", "Dismiss notification");
    line.add(&dismiss);
    let show = kanso_ui::button("Show again", Quiet);
    show.set_halign(gtk::Align::Start);
    show.set_no_show_all(true);
    let again = show.downgrade();
    let sample = line.downgrade();
    dismiss.connect_clicked(move |_| {
        if let (Some(again), Some(sample)) = (again.upgrade(), sample.upgrade()) {
            again.show();
            again.grab_focus();
            sample.hide();
        }
    });
    panel.add(&line);
    show.connect_clicked(move |b| {
        line.show();
        dismiss.grab_focus();
        b.hide();
    });
    panel.add(&show);
    page.add(&panel);
    page
}

fn lab(buffer: &TextBuffer) -> Box {
    let page = column(SECTION);
    let preview = styled(column(GAP), "ku-panel");
    preview.add(&crate::focus::choices(&DEVICES[..2], 0));
    preview.add(&volume());
    page.add(&preview);
    let edit = section("Live stylesheet");
    edit.add(&supporting("Try a rule here, then visit any page. Changes stay inside Studio and disappear when you close it."));
    let editor = styled(
        gtk::TextView::with_buffer(buffer),
        "studio-editor kanso-monospace",
    );
    editor.set_wrap_mode(gtk::WrapMode::WordChar);
    if let Some(a) = editor.accessible() {
        a.set_name("Live stylesheet");
    }
    editor.set_accepts_tab(false);
    let scroll = crate::scroll(&editor);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_can_focus(false);
    scroll.set_min_content_height(164);
    edit.add(&scroll);
    let actions = row();
    let example = button("Try squared rows", Secondary);
    let code = buffer.clone();
    example.connect_clicked(move |_| code.set_text("list.ku-choices row { border-radius: 2px; }\nlist.ku-choices row:selected {\n    background: @kanso_accent_subtle;\n    box-shadow: inset 3px 0 @kanso_accent;\n}"));
    actions.add(&example);
    let reset = button("Clear CSS", Quiet);
    let code = buffer.clone();
    reset.connect_clicked(move |_| code.set_text(""));
    actions.add(&reset);
    edit.add(&actions);
    page.add(&edit);
    page
}

#[cfg(test)]
pub fn verify_mute() {
    let line = volume();
    crate::focus::verify_coverage(line.upcast_ref());
    let children = line.children();
    let mute = children[0].clone().downcast::<gtk::Button>().unwrap();
    let level = children[1].clone().downcast::<gtk::Scale>().unwrap();
    mute.emit_clicked();
    assert!(!level.is_sensitive());
    mute.emit_clicked();
    assert!(level.is_sensitive());
    level.set_value(42.);
    assert_eq!(
        children[2].clone().downcast::<gtk::Label>().unwrap().text(),
        "42%"
    );
}

fn scrolling() -> Box {
    let tracks = [
        ("First Light", "3:42"),
        ("Glasshouse", "4:18"),
        ("Tidal Pool", "2:55"),
        ("Low Clouds", "5:02"),
        ("Sundial", "3:16"),
        ("Open Water", "4:39"),
        ("Interlude", "1:28"),
        ("Northbound", "3:54"),
        ("Blue Hour", "4:07"),
        ("After Rain", "2:47"),
        ("Half Moon", "4:24"),
        ("Paper Lanterns", "3:08"),
        ("Soft Focus", "4:54"),
        ("Driftwood", "2:36"),
        ("Slow Orbit", "5:14"),
        ("Shoreline", "3:31"),
        ("Quiet Streets", "4:13"),
        ("High Tide", "3:28"),
        ("In Transit", "2:49"),
        ("Still Life", "3:40"),
        ("Daybreak", "4:21"),
        ("Last Ferry", "3:58"),
        ("Nightfall", "4:05"),
        ("Home", "2:32"),
    ];
    let page = column(SECTION);
    let samples = row();
    samples.set_homogeneous(true);
    samples.set_spacing(20);
    for count in [24, 16, 12] {
        let name = format!("{count} tracks");
        let panel = styled(column(14), "ku-panel scroll-sample");
        panel.add(&label(&name, "kanso-subtitle"));
        let view = styled(
            gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE),
            "minimal",
        );
        view.set_overlay_scrolling(false);
        view.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Always);
        view.set_min_content_height(396);
        if let Some(a) = view.accessible() {
            a.set_name(&name);
        }
        let bar = view.vscrollbar().unwrap().downcast::<gtk::Range>().unwrap();
        scrollbar_drag(&bar);
        range_pointer(&bar);
        let list = column(0);
        list.set_margin_end(8);
        for (i, (title, duration)) in tracks.iter().take(count).enumerate() {
            let line = row();
            line.set_height_request(44);
            let number = supporting(&format!("{:02}", i + 1));
            number.set_width_chars(2);
            line.add(&number);
            let song = body(title);
            song.set_ellipsize(gtk::pango::EllipsizeMode::End);
            line.pack_start(&song, true, true, 0);
            line.add(&supporting(duration));
            list.add(&line);
        }
        view.add(&list);
        panel.add(&view);
        samples.add(&panel);
    }
    page.add(&samples);
    page.add(&supporting("Scroll each playlist independently. Drag a handle or use Tab and the arrow keys to compare."));
    page
}

// Keep the pointer offset within the thumb for the entire drag. Only an
// initial press on the empty track should seek to the pointer position.
fn scrollbar_drag(bar: &gtk::Range) {
    use gtk::{gdk::EventType, glib::Propagation};
    let anchor = std::cell::Cell::new(None::<f64>);
    bar.connect_event(move |bar, event| {
        match event.event_type() {
            EventType::ButtonRelease if event.button() == Some(1) && anchor.take().is_some() => {
                bar.grab_remove();
                return Propagation::Stop;
            }
            EventType::GrabBroken if anchor.take().is_some() => {
                bar.grab_remove();
                return Propagation::Proceed;
            }
            EventType::ButtonPress if event.button() == Some(1) => (),
            EventType::MotionNotify if anchor.get().is_some() => (),
            _ => return Propagation::Proceed,
        }
        let Some((_, y)) = event.coords() else {
            return Propagation::Proceed;
        };
        let (top, bottom) = bar.slider_range();
        let height = f64::from(bottom - top);
        let travel = f64::from(bar.allocated_height()) - height;
        if travel <= 0. {
            return Propagation::Proceed;
        }
        let adj = bar.adjustment();
        let span = adj.upper() - adj.lower() - adj.page_size();
        if span <= 0. {
            return Propagation::Proceed;
        }
        if event.event_type() == EventType::ButtonPress {
            bar.grab_add();
            if (f64::from(top)..f64::from(bottom)).contains(&y) {
                anchor.set(Some(y - (adj.value() - adj.lower()) * travel / span));
                return Propagation::Stop;
            }
            anchor.set(Some(height / 2.));
        }
        if let Some(offset) = anchor.get() {
            adj.set_value(adj.lower() + (y - offset) * span / travel);
        }
        Propagation::Stop
    });
}
