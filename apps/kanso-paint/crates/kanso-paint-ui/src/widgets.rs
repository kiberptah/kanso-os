use crate::*;
pub fn row(gap: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, gap)
}
pub fn clear(b: &impl IsA<gtk::Container>) {
    for child in b.children() {
        b.remove(&child)
    }
}
pub fn scroll(child: &impl IsA<gtk::Widget>, horizontal: bool) -> gtk::ScrolledWindow {
    let view = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    ku::style_scroll(&view);
    view.style_context().add_class("paint-scroll");
    use gtk::PolicyType::{Automatic, External, Never};
    if horizontal {
        // GTK reserves a scrollbar's height even when an automatic bar is
        // hidden. Let single-row toolbars grow only when they overflow.
        view.set_policy(External, Never);
        let weak = view.downgrade();
        view.hadjustment().connect_changed(move |adj| {
            if let Some(view) = weak.upgrade() {
                let policy = if adj.upper() - adj.lower() > adj.page_size() {
                    Automatic
                } else {
                    External
                };
                if view.policy().0 != policy {
                    view.set_policy(policy, Never);
                }
            }
        });
    } else {
        view.set_policy(Never, Automatic)
    }
    view.add(child);
    view
}
fn action(a: &Rc<App>, b: gtk::Button, f: impl Fn(&Rc<App>) + 'static) -> gtk::Button {
    let weak = Rc::downgrade(a);
    b.connect_clicked(move |_| {
        if let Some(a) = weak.upgrade() {
            f(&a)
        }
    });
    b
}
pub fn button(
    a: &Rc<App>,
    text: &str,
    kind: Action,
    f: impl Fn(&Rc<App>) + 'static,
) -> gtk::Button {
    action(
        a,
        if text.is_empty() {
            ku::action_button(gtk::Button::new(), kind)
        } else {
            ku::button(text, kind)
        },
        f,
    )
}
pub fn icon(a: &Rc<App>, name: &str, tip: &str, f: impl Fn(&Rc<App>) + 'static) -> gtk::Button {
    action(a, ku::icon_button(name, tip), f)
}
pub fn choice(
    a: &Rc<App>,
    labels: &[&str],
    selected: usize,
    f: impl Fn(&Rc<App>, usize) + 'static,
) -> gtk::ComboBoxText {
    let combo = ku::menu(labels);
    combo.set_active(Some(selected as u32));
    let app = a.clone();
    combo.connect_changed(move |w| {
        if let Some(i) = w.active() {
            f(&app, i as usize)
        }
    });
    combo.connect_scroll_event(|w, _| {
        w.stop_signal_emission_by_name("scroll-event");
        glib::Propagation::Proceed
    });
    combo
}
pub fn toggle(
    a: &Rc<App>,
    label: &str,
    selected: bool,
    f: impl Fn(&Rc<App>, bool) + 'static,
) -> gtk::Box {
    let t = ku::Toggle::new(label, selected).compact();
    let app = a.clone();
    t.connect_toggled(move |v| f(&app, v));
    t.widget().clone()
}
pub fn short(text: &str, width: i32) -> gtk::Label {
    let l = ku::body(text);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l.set_single_line_mode(true);
    l.set_max_width_chars(width);
    l.set_tooltip_text(Some(text));
    l
}
pub fn select_class(widget: &impl IsA<gtk::Widget>, on: bool) {
    if on {
        widget.style_context().add_class("paint-current")
    } else {
        widget.style_context().remove_class("paint-current")
    }
}
pub fn modal(
    a: &Rc<App>,
    title: &str,
    body: &gtk::Box,
    confirm: (&str, Action),
    other: Option<(&str, Action)>,
) -> u8 {
    let content = ku::dialog::card(!a.prefs.borrow().opaque);
    content.add(&ku::label(title, "kanso-subtitle"));
    content.add(body);
    let buttons = row(8);
    buttons.set_halign(gtk::Align::End);
    let cancel = ku::button("Cancel", Action::Quiet);
    let ok = ku::button(confirm.0, confirm.1);
    let cancel_default =
        matches!(confirm.1, Action::Destructive) || matches!(other, Some((_, Action::Destructive)));
    let result = Rc::new(Cell::new(0));
    if confirm.0 == "OK" && other.is_none() {
        cancel.set_no_show_all(true);
    }
    buttons.add(&cancel);
    if let Some((text, role)) = other {
        let alt = ku::button(text, role);
        let r = result.clone();
        let c = cancel.clone();
        alt.connect_clicked(move |_| {
            r.set(2);
            c.emit_clicked()
        });
        buttons.add(&alt);
    }
    let r = result.clone();
    ok.connect_clicked(move |_| r.set(1));
    buttons.add(&ok);
    content.add(&buttons);
    let main = glib::MainLoop::new(None, false);
    let quit = main.clone();
    content.connect_destroy(move |_| quit.quit());
    fn first_input(widget: &gtk::Widget) -> Option<gtk::Widget> {
        if widget.is::<gtk::TextView>()
            || widget.is::<gtk::Entry>()
            || widget.is::<gtk::CheckButton>()
        {
            return Some(widget.clone());
        }
        widget
            .downcast_ref::<gtk::Container>()?
            .children()
            .iter()
            .find_map(first_input)
    }
    let focus = if cancel_default {
        cancel.clone().upcast()
    } else {
        first_input(body.upcast_ref()).unwrap_or_else(|| ok.clone().upcast())
    };
    // Use a persistent header action as opener. The initiating canvas or
    // transient menu item may already be gone by the time this closes.
    ku::dialog::present(
        &a.undo,
        title,
        &content,
        &cancel,
        &ok,
        cancel_default,
        &focus,
    );
    main.run();
    a.canvas.grab_focus();
    result.get()
}
pub fn question(
    a: &Rc<App>,
    title: &str,
    text: &str,
    confirm: (&str, Action),
    alt: Option<(&str, Action)>,
) -> u8 {
    let body = ku::column(8);
    let message = ku::supporting(text);
    message.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
    message.set_max_width_chars(44);
    let view = scroll(&message, false);
    view.set_propagate_natural_width(true);
    view.set_propagate_natural_height(true);
    view.set_max_content_height(240);
    body.add(&view);
    modal(a, title, &body, confirm, alt)
}
pub fn error(a: &Rc<App>, message: &str) {
    question(a, "Kanso Paint", message, ("OK", Action::Primary), None);
}
pub fn prompt(a: &Rc<App>, title: &str, initial: &str) -> Option<String> {
    let entry = ku::entry();
    entry.set_width_chars(32);
    entry.set_text(initial);
    entry.set_activates_default(true);
    let form = ku::column(8);
    form.add(&entry);
    let answer = modal(a, title, &form, ("Apply", Action::Primary), None);
    let value = entry.text().trim().to_owned();
    (answer == 1 && !value.is_empty()).then_some(value)
}
pub fn number(label: &str, v: f64, min: f64, max: f64) -> gtk::SpinButton {
    let field = gtk::SpinButton::with_range(min, max, 1.);
    field.style_context().add_class("ku-entry");
    field.set_numeric(true);
    field.set_value(v);
    let digits = min
        .floor()
        .to_string()
        .len()
        .max(max.ceil().to_string().len()) as i32;
    field.set_width_chars(digits.max(4));
    field.connect_digits_notify(move |field| {
        let decimals = field.digits() as i32;
        field.set_width_chars((digits + decimals + i32::from(decimals != 0)).max(4));
    });
    if let Some(access) = field.accessible() {
        access.set_name(label)
    }
    field.set_tooltip_text(Some(label));
    field.add_events(gdk::EventMask::SCROLL_MASK | gdk::EventMask::SMOOTH_SCROLL_MASK);
    let carry = Cell::new(0.);
    field.connect_scroll_event(move |w, e| {
        let d = match e.direction() {
            gdk::ScrollDirection::Up => 1.,
            gdk::ScrollDirection::Down => -1.,
            gdk::ScrollDirection::Smooth => -e.delta().1,
            _ => return glib::Propagation::Proceed,
        };
        let total = carry.get() + d;
        carry.set(total.fract());
        let step = if e.state().contains(gdk::ModifierType::CONTROL_MASK) {
            5.
        } else {
            1.
        };
        w.set_value(w.value() + step * w.adjustment().step_increment() * total.trunc());
        glib::Propagation::Stop
    });
    field
}
pub fn field(
    a: &Rc<App>,
    label: &str,
    value: f64,
    min: f64,
    max: f64,
    f: impl Fn(&Rc<App>, f64) + 'static,
) -> gtk::Box {
    let input = number(label, value, min, max);
    let a = a.clone();
    input.connect_value_changed(move |w| f(&a, w.value()));
    let line = row(8);
    line.pack_start(&ku::body(label), true, true, 0);
    line.add(&input);
    line
}
