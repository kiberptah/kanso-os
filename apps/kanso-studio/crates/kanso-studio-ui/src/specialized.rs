//! Editable examples for a fictional studio session. No shortcuts are installed.
use gtk::{
    gdk::{keys::constants as key, ModifierType},
    glib,
    prelude::*,
};
use kanso_studio_core::specialized::rgb;
use kanso_ui::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

fn name(widget: &impl IsA<gtk::Widget>, title: &str) {
    if let Some(a) = widget.accessible() {
        a.set_name(title);
    }
}

fn number(title: &str, min: f64, max: f64, initial: f64) -> gtk::SpinButton {
    let spin = styled(
        gtk::SpinButton::with_range(min, max, 1.),
        "ku-entry kanso-body session-number",
    );
    name(&spin, title);
    spin.set_width_chars(2);
    spin.set_numeric(true);
    spin.set_update_policy(gtk::SpinButtonUpdatePolicy::IfValid);
    if min == 0. {
        spin.set_wrap(true);
        // Keep both fields in 24-hour notation, including midnight.
        spin.connect_local("output", false, |args| {
            let spin = args[0].get::<gtk::SpinButton>().unwrap();
            let text = format!("{:02}", spin.value_as_int());
            if spin.text() != text {
                spin.set_text(&text);
            }
            Some(true.to_value())
        });
    }
    spin.set_value(initial);
    // GTK's native steppers focus the entry on press. Clear that focus
    // synchronously, after GTK has committed the edit and started auto-repeat
    // but before a frame can show the caret at the start of the new value.
    spin.connect_event_after(|spin, event| {
        if event.event_type() != gtk::gdk::EventType::ButtonPress || !spin.is_focus() {
            return;
        }
        let Some(target) = event.window() else { return };
        // The text and step buttons have separate input windows. Compare
        // their positions in the shared parent, independent of text direction.
        let x = target.position().0 - spin.allocation().x();
        let text = spin.text_area();
        if !(text.x()..text.x() + text.width()).contains(&x) {
            if let Some(window) = spin.toplevel().and_downcast::<gtk::Window>() {
                crate::end_edit(&window, spin.upcast_ref());
            }
        }
    });
    crate::focus::side_mark(&spin);
    spin
}

fn password() -> gtk::Box {
    let line = row();
    let input = styled(gtk::Entry::new(), "ku-entry kanso-body");
    input.set_visibility(false);
    input.set_input_purpose(gtk::InputPurpose::Password);
    input.set_text("Blue hour");
    name(&input, "Sample password");
    line.pack_start(&input, true, true, 0);
    let eye = icon_button("view-reveal-symbolic", "Show password");
    eye.connect_clicked(move |b| {
        let show = !input.property::<bool>("visibility");
        input.set_visibility(show);
        let (symbol, action) = if show {
            ("view-conceal-symbolic", "Hide password")
        } else {
            ("view-reveal-symbolic", "Show password")
        };
        b.set_image(Some(&icon(symbol)));
        b.set_tooltip_text(Some(action));
        name(b, action);
    });
    line.add(&eye);
    line
}

fn recorder() -> gtk::Box {
    let group = column(6);
    let line = row();
    let record = button("Record shortcut", Action::Secondary);
    const PREVIEW: &str = "Preview only. No desktop shortcut is assigned.";
    let hint = supporting(PREVIEW);
    let saved = Rc::new(RefCell::new("Record shortcut".to_owned()));
    let finish = {
        let saved = saved.clone();
        let hint = hint.clone();
        move |b: &gtk::Button| {
            b.style_context().remove_class("shortcut-recording");
            b.set_label(&saved.borrow());
            hint.set_text(PREVIEW);
        }
    };
    let cancel = finish.clone();
    record.connect_focus_out_event(move |b, _| {
        cancel(b);
        glib::Propagation::Proceed
    });
    let cancel = finish.clone();
    record.connect_unmap(move |b| cancel(b));
    let prompt = hint.clone();
    let cancel = finish.clone();
    record.connect_clicked(move |b| {
        if b.style_context().has_class("shortcut-recording") {
            cancel(b);
            return;
        }
        b.grab_focus();
        b.style_context().add_class("shortcut-recording");
        b.set_label("Press keys…");
        prompt.set_text("Press a combination, or Escape to cancel.");
    });
    group.add(&line);
    group.add(&hint);
    record.connect_key_press_event(move |b, e| {
        if !b.style_context().has_class("shortcut-recording") {
            return glib::Propagation::Proceed;
        }
        let mods = e.state() & gtk::accelerator_get_default_mod_mask();
        let k = e.keyval();
        if e.is_modifier() {
            return glib::Propagation::Stop;
        }
        if k == key::BackSpace && mods.is_empty() {
            *saved.borrow_mut() = "Record shortcut".into();
        } else if k != key::Escape {
            if !gtk::accelerator_valid(*k, mods)
                || (mods - ModifierType::SHIFT_MASK).is_empty()
                    && !(key::F1..=key::F12).contains(&k)
            {
                hint.set_text("Use Ctrl, Alt or Super with a key, or press F1–F12.");
                return glib::Propagation::Stop;
            }
            if let Some(text) = gtk::accelerator_get_label(*k.to_lower(), mods) {
                *saved.borrow_mut() = text.to_string();
            }
        }
        finish(b);
        glib::Propagation::Stop
    });
    record.set_tooltip_text(Some(
        "Record a shortcut. Press Backspace while recording to clear it.",
    ));
    line.pack_start(&body("Shortcut"), true, true, 0);
    line.add(&record);
    group
}

fn notes() -> gtk::Box {
    let group = column(8);
    let head = row();
    head.pack_start(&label("Notes", "kanso-subtitle"), true, true, 0);
    let count = supporting("");
    head.add(&count);
    let select = button("Select all", Action::Quiet);
    head.add(&select);
    group.add(&head);
    let editor = styled(gtk::TextView::new(), "studio-editor kanso-body");
    name(&editor, "Session notes");
    editor.set_wrap_mode(gtk::WrapMode::WordChar);
    editor.set_pixels_below_lines(4);
    editor.set_accepts_tab(false);
    let buffer = editor.buffer().unwrap();
    buffer.connect_changed(move |b| count.set_text(&format!("{} characters", b.char_count())));
    buffer.set_text("Meet at the harbor before sunset.\nBring a tripod and a spare battery.");
    let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_min_content_height(194);
    scroll.set_can_focus(false);
    scroll.add(&editor);
    group.add(&scroll);
    select.connect_clicked(move |_| {
        editor.grab_focus();
        let (start, end) = buffer.bounds();
        buffer.select_range(&end, &start);
    });
    group
}

fn swatch(value: [u8; 3], size: i32, picked: bool) -> gtk::gdk_pixbuf::Pixbuf {
    use gtk::cairo::{Context, Format, ImageSurface};
    let surface = ImageSurface::create(Format::ARgb32, size, size).unwrap();
    let cr = Context::new(&surface).unwrap();
    let [r, g, b] = value.map(|n| f64::from(n) / 255.);
    let mid = f64::from(size) / 2.;
    cr.arc(mid, mid, mid - 1., 0., std::f64::consts::TAU);
    cr.set_source_rgb(r, g, b);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(0., 0., 0., 0.18);
    cr.set_line_width(1.);
    let _ = cr.stroke();
    if picked {
        cr.set_source_rgba(0., 0., 0., 0.8);
        cr.set_line_width(2.);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        cr.move_to(mid - 5., mid);
        cr.line_to(mid - 1.5, mid + 3.5);
        cr.line_to(mid + 5., mid - 4.);
        let _ = cr.stroke();
    }
    gtk::gdk::pixbuf_get_from_surface(&surface, 0, 0, size, size).unwrap()
}

fn palette() -> gtk::Box {
    let group = column(8);
    group.add(&label("Label color", "kanso-subtitle"));
    let line = row();
    line.set_spacing(4);
    let hex = styled(gtk::Entry::new(), "ku-entry kanso-body");
    hex.set_width_chars(11);
    hex.set_max_width_chars(11);
    name(&hex, "Hex color");
    let mut choices = vec![];
    for (title, value) in [
        ("Rose", "#D96892"),
        ("Apricot", "#F29A60"),
        ("Mint", "#31B997"),
        ("Sky", "#499BF1"),
        ("Iris", "#9674EF"),
    ] {
        let b = styled(gtk::Button::new(), "ku-button ku-quiet color-choice");
        let image = gtk::Image::new();
        b.add(&image);
        b.set_tooltip_text(Some(title));
        name(&b, title);
        let input = hex.downgrade();
        b.connect_clicked(move |_| {
            if let Some(input) = input.upgrade() {
                input.set_text(value)
            }
        });
        line.add(&b);
        choices.push((rgb(value).unwrap(), b, image));
    }
    hex.set_halign(gtk::Align::End);
    hex.set_icon_activatable(gtk::EntryIconPosition::Primary, false);
    line.pack_start(&hex, true, true, 0);
    group.add(&line);
    let hint = supporting("Choose a swatch or enter a six-digit hex color.");
    group.add(&hint);
    hex.connect_changed(move |input| {
        let color = rgb(&input.text());
        for &(value, ref b, ref image) in &choices {
            let picked = color == Some(value);
            image.set_from_pixbuf(Some(&swatch(value, 24, picked)));
            if picked {
                b.style_context().add_class("picked");
            } else {
                b.style_context().remove_class("picked");
            }
        }
        if let Some(value) = color {
            input.style_context().remove_class("error");
            hint.style_context().remove_class("ku-error");
            hint.set_text("Choose a swatch or enter a six-digit hex color.");
            input.set_icon_from_pixbuf(
                gtk::EntryIconPosition::Primary,
                Some(&swatch(value, 18, false)),
            );
        } else {
            input.style_context().add_class("error");
            hint.style_context().add_class("ku-error");
            hint.set_text("Enter six hex digits, for example #499BF1.");
        }
    });
    hex.set_text("#9674EF");
    group
}

fn selected_date(c: &gtk::Calendar) -> Option<glib::DateTime> {
    let (year, month, day) = c.date();
    glib::DateTime::from_local(year as i32, month as i32 + 1, day as i32, 12, 0, 0.).ok()
}

fn day_window(calendar: &gtk::Calendar) -> Option<gtk::gdk::Window> {
    let bounds = calendar.allocation();
    calendar.window()?.children().into_iter().find(|w| {
        let (x, y, width, height) = w.geometry();
        x >= bounds.x()
            && y >= bounds.y()
            && x + width <= bounds.x() + bounds.width()
            && y + height <= bounds.y() + bounds.height()
            && width > bounds.width() / 2
            && height > bounds.height() / 2
    })
}

// GTK paints a selected date across the entire column. Inset the fill to
// a square around the number and give the inner edge a 6px corner radius.
fn day_shape(calendar: &gtk::Calendar) {
    let provider = gtk::CssProvider::new();
    calendar
        .style_context()
        .add_provider(&provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
    let previous = Cell::new(None);
    let update = move |cal: &gtk::Calendar| {
        let Some(window) = day_window(cal) else {
            return;
        };
        let (w, h) = (window.width() / 7, window.height() / 6);
        if previous.replace(Some((w, h))) == Some((w, h)) {
            return;
        }
        if w < 1 || h < 1 {
            return;
        }
        // Day text is top-aligned. Keep the existing gap below each number.
        let side = (h - 7).clamp(1, w);
        let left = (w - side) / 2;
        let right = w - side - left;
        let bottom = h - side;
        let css = format!(
            "calendar.session-date:selected, calendar.session-date.day-hover {{
            border-width: 0 {right}px {bottom}px {left}px;
            border-radius: {l}px {r}px {r}px {l}px / 6px 6px {b}px {b}px;
        }}",
            l = left + 6,
            r = right + 6,
            b = bottom + 6
        );
        provider.load_from_data(css.as_bytes()).unwrap();
    };
    // Initial allocation can precede creation of the calendar's input window.
    let on_map = update.clone();
    calendar.connect_map(on_map);
    calendar.connect_size_allocate(move |cal, _| update(cal));
}

// GtkCalendar has one input window for all six weeks. Use its coordinates
// so the weekday strip and the month controls never participate in hover.
fn day_hover(calendar: &gtk::Calendar) {
    use gtk::gdk::EventMask;
    calendar.add_events(
        EventMask::POINTER_MOTION_MASK
            | EventMask::ENTER_NOTIFY_MASK
            | EventMask::LEAVE_NOTIFY_MASK,
    );
    let hover = Rc::new(Cell::new(None));
    let current = hover.clone();
    calendar.connect_event(move |cal, event| {
        use gtk::gdk::EventType::{EnterNotify, LeaveNotify, MotionNotify};
        let hit = match event.event_type() {
            EnterNotify | MotionNotify => {
                event
                    .window()
                    .zip(event.coords())
                    .and_then(|(window, (x, y))| {
                        let (left, top, width, height) = window.geometry();
                        let (w, h) = (width / 7, height / 6);
                        if x < 0. || y < 0. || x >= f64::from(w * 7) || y >= f64::from(h * 6) {
                            return None;
                        }
                        let bounds = cal.allocation();
                        Some((
                            left - bounds.x() + (x as i32 / w) * w,
                            top - bounds.y() + (y as i32 / h) * h,
                            w,
                            h,
                        ))
                    })
            }
            LeaveNotify => None,
            _ => return glib::Propagation::Proceed,
        };
        if current.replace(hit) != hit {
            cal.queue_draw();
        }
        glib::Propagation::Proceed
    });
    // Paint below the native day text and solid selection.
    calendar.connect_draw(move |cal, cr| {
        if let Some((x, y, w, h)) = hover.get() {
            let style = cal.style_context();
            style.save();
            style.add_class("day-hover");
            gtk::render_background(&style, cr, x.into(), y.into(), w.into(), h.into());
            style.restore();
        }
        glib::Propagation::Proceed
    });
}

fn date_picker(date: gtk::Label) -> gtk::Box {
    let picker = styled(column(2), "date-picker");
    let calendar = styled(gtk::Calendar::new(), "session-date kanso-body");
    calendar.set_show_heading(false);
    day_shape(&calendar);
    day_hover(&calendar);
    crate::focus::side_mark(&calendar);
    name(&calendar, "Session date");
    let header = row();
    let month = label("", "kanso-body-medium");
    let year = label("", "kanso-body-medium");
    for (caption, step, prev, next) in [
        (&month, 1, "Previous month", "Next month"),
        (&year, 12, "Previous year", "Next year"),
    ] {
        let group = row();
        group.set_spacing(2);
        caption.set_xalign(0.5);
        caption.set_width_chars(if step == 1 { 10 } else { 5 });
        for (symbol, tip, delta) in [
            ("go-previous-symbolic", prev, -step),
            ("go-next-symbolic", next, step),
        ] {
            if delta > 0 {
                group.add(caption);
            }
            let arrow = styled(icon_button(symbol, tip), "date-arrow");
            let cal = calendar.clone();
            arrow.connect_clicked(move |_| {
                if let Some(new) = selected_date(&cal).and_then(|d| d.add_months(delta).ok()) {
                    // Clear the old day before switching to a shorter month.
                    cal.select_day(0);
                    cal.select_month(new.month() as u32 - 1, new.year() as u32);
                    cal.select_day(new.day_of_month() as u32);
                }
            });
            group.add(&arrow);
        }
        if step == 1 {
            header.add(&group);
        } else {
            header.pack_end(&group, false, false, 0);
        }
    }
    let update = move |c: &gtk::Calendar| {
        if let Some(d) = selected_date(c) {
            month.set_text(&d.format("%B").unwrap());
            year.set_text(&d.format("%Y").unwrap());
            date.set_text(&d.format("%Y-%m-%d").unwrap());
        }
    };
    update(&calendar);
    calendar.connect_month_changed(update.clone());
    calendar.connect_day_selected(update);
    calendar.set_height_request(200);
    picker.add(&header);
    picker.add(&calendar);
    picker
}

pub fn page() -> gtk::Box {
    let page = styled(row(), "specialized");
    page.set_homogeneous(true);
    page.set_spacing(32);
    let left = column(SECTION);
    let form = column(16);
    form.add(&label("Session", "kanso-subtitle"));
    form.add(&setting("Seats", &number("Seats", 1., 99., 8.)));
    form.add(&setting("Password", &password()));
    form.add(&recorder());
    left.add(&form);
    left.add(&notes());
    page.pack_start(&left, true, true, 0);
    let right = column(SECTION);
    let schedule = column(GAP);
    let head = row();
    head.pack_start(&label("Schedule", "kanso-subtitle"), true, true, 0);
    let date = label("", "kanso-body ku-muted");
    head.add(&date);
    schedule.add(&head);
    schedule.add(&date_picker(date));
    let time = row();
    time.set_spacing(5);
    time.add(&number("Hours", 0., 23., 18.));
    time.add(&label(":", "kanso-subtitle"));
    time.add(&number("Minutes", 0., 59., 5.));
    schedule.add(&setting("Start time", &time));
    right.add(&schedule);
    right.add(&palette());
    page.pack_start(&right, true, true, 0);
    page
}

#[cfg(test)]
pub fn verify(view: &gtk::ScrolledWindow) {
    use crate::find;
    let root = view.upcast_ref();
    let buttons = find::<gtk::Button>(root);
    let tip = |s: &str| {
        buttons
            .iter()
            .find(|b| b.tooltip_text().as_deref() == Some(s))
            .unwrap()
    };
    let entries = find::<gtk::Entry>(root);
    let password = entries
        .iter()
        .find(|e| e.input_purpose() == gtk::InputPurpose::Password)
        .unwrap();
    assert!(!password.property::<bool>("visibility"));
    tip("Show password").emit_clicked();
    assert!(password.property::<bool>("visibility"));
    tip("Hide password").emit_clicked();
    assert!(!password.property::<bool>("visibility"));
    let spins = find::<gtk::SpinButton>(root);
    for (index, spin) in spins.iter().enumerate() {
        verify_stepper(spin, index == 0);
    }
    assert_eq!(spins[2].text(), "05");
    spins[1].set_value(23.);
    spins[1].spin(gtk::SpinType::StepForward, 1.);
    assert_eq!(spins[1].text(), "00");
    let calendar = find::<gtk::Calendar>(root).pop().unwrap();
    calendar.select_day(0);
    calendar.select_month(1, 2028);
    calendar.select_day(29);
    verify_hover(&calendar);
    assert!(find::<gtk::Label>(root)
        .iter()
        .any(|l| l.text() == "2028-02-29"));
    tip("Next year").emit_clicked();
    assert_eq!(calendar.date(), (2029, 1, 28));
    tip("Previous month").emit_clicked();
    assert_eq!(calendar.date(), (2029, 0, 28));
    let hex = entries.iter().find(|e| e.text() == "#9674EF").unwrap();
    hex.set_text("#zzz");
    assert!(hex.style_context().has_class("error"));
    tip("Mint").emit_clicked();
    assert_eq!(hex.text(), "#31B997");
    assert!(!hex.style_context().has_class("error"));
    assert!(tip("Mint").style_context().has_class("picked"));
    let notes = find::<gtk::TextView>(root).pop().unwrap().buffer().unwrap();
    buttons
        .iter()
        .find(|b| b.label().as_deref() == Some("Select all"))
        .unwrap()
        .emit_clicked();
    let (a, b) = notes.selection_bounds().unwrap();
    assert_eq!(b.offset() - a.offset(), notes.char_count());
}

#[cfg(test)]
fn verify_stepper(spin: &gtk::SpinButton, check_repeat: bool) {
    use gtk::{gdk, glib::translate::ToGlibPtr};
    let parent = spin.window().unwrap();
    let bounds = spin.allocation();
    let mut targets: Vec<_> = parent
        .children()
        .into_iter()
        .filter(|w| {
            let (x, y) = w.position();
            (bounds.x()..bounds.x() + bounds.width()).contains(&x)
                && (bounds.y()..bounds.y() + bounds.height()).contains(&y)
        })
        .collect();
    targets.sort_by_key(|w| w.position().0);
    if spin.direction() == gtk::TextDirection::Rtl {
        targets.reverse();
    }
    let [entry, minus, plus] = targets.as_slice() else {
        panic!("expected entry and two step buttons")
    };
    let send = |window: &gdk::Window, kind| {
        let mut event = gdk::Event::new(kind);
        let device = window.display().default_seat().unwrap().pointer();
        event.set_device(device.as_ref());
        let button = event.downcast_mut::<gdk::EventButton>().unwrap().as_mut();
        button.window = window.to_glib_full();
        button.button = 1;
        button.x = 10.;
        button.y = 10.;
        gtk::main_do_event(&mut event);
    };
    use gdk::EventType::{ButtonPress, ButtonRelease};
    let value = spin.value_as_int();
    send(entry, ButtonPress);
    send(entry, ButtonRelease);
    assert!(spin.is_focus());
    spin.select_region(0, -1);
    send(plus, ButtonPress);
    assert_eq!(spin.value_as_int(), value + 1);
    assert!(
        !spin.is_focus(),
        "stepper has a caret before the next frame"
    );
    assert!(spin.selection_bounds().is_none());
    send(plus, ButtonRelease);
    send(minus, ButtonPress);
    assert_eq!(spin.value_as_int(), value);
    assert!(!spin.is_focus());
    send(minus, ButtonRelease);
    if check_repeat {
        send(plus, ButtonPress);
        let wait = glib::MainLoop::new(None, false);
        let finish = wait.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(850), move || finish.quit());
        wait.run();
        send(plus, ButtonRelease);
        assert!(spin.value_as_int() > value + 1, "holding + should repeat");
        assert!(!spin.is_focus());
        spin.set_value(value.into());
    }
}

#[cfg(test)]
fn verify_hover(calendar: &gtk::Calendar) {
    use gtk::{gdk, glib::translate::ToGlibPtr};
    let bounds = calendar.allocation();
    let target = day_window(calendar).unwrap();
    let render = || {
        use gtk::cairo::{Context, Format, ImageSurface};
        let mut surface =
            ImageSurface::create(Format::ARgb32, bounds.width(), bounds.height()).unwrap();
        calendar.draw(&Context::new(&surface).unwrap());
        let pixels = surface.data().unwrap().to_vec();
        pixels
    };
    let before = render();
    let mut event = gdk::Event::new(gdk::EventType::MotionNotify);
    let device = target.display().default_seat().unwrap().pointer();
    event.set_device(device.as_ref());
    let motion = event.downcast_mut::<gdk::EventMotion>().unwrap().as_mut();
    motion.window = target.to_glib_full();
    motion.x = target.width() as f64 / 2.;
    motion.y = target.height() as f64 * 2.5 / 6.;
    gtk::main_do_event(&mut event);
    let after = render();
    let change: Vec<_> = before
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.as_chunks::<4>().0)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| (i as i32 % bounds.width(), i as i32 / bounds.width()))
        .collect();
    let (x, y, w, h) = target.geometry();
    // GTK truncates each cell to whole pixels, leaving the remainder outside the grid.
    let left = x - bounds.x() + 3 * (w / 7);
    let top = y - bounds.y() + 2 * (h / 6);
    assert!(!change.is_empty());
    assert!(change
        .iter()
        .all(|(x, y)| (left..left + w / 7).contains(x) && (top..top + h / 6).contains(y)));
    let extent = |axis: fn(&(i32, i32)) -> i32| {
        let coords = change.iter().map(axis);
        coords.clone().max().unwrap() - coords.min().unwrap() + 1
    };
    let width = extent(|p| p.0);
    let height = extent(|p| p.1);
    assert!(
        (width - height).abs() <= 1 && width >= 16,
        "expected a square day highlight"
    );
    let x0 = change.iter().map(|p| p.0).min().unwrap();
    let y0 = change.iter().map(|p| p.1).min().unwrap();
    for x in [x0, x0 + width - 1] {
        for y in [y0, y0 + height - 1] {
            assert!(
                !change.contains(&(x, y)),
                "date highlight must have rounded corners"
            );
        }
    }
    let mut leave = gdk::Event::new(gdk::EventType::LeaveNotify);
    leave.set_device(device.as_ref());
    leave
        .downcast_mut::<gdk::EventCrossing>()
        .unwrap()
        .as_mut()
        .window = target.to_glib_full();
    gtk::main_do_event(&mut leave);
    assert_eq!(calendar.date(), (2028, 1, 29));
    assert!(
        before == render(),
        "hover remained after leaving the calendar"
    );
}
