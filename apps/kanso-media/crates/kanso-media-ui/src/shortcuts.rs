//! Wayfire owns the global shortcuts. Only grab keys while editing a row.
use gtk::{
    gdk::{self, keys::constants as key, ModifierType as Mod},
    gio, glib,
    prelude::*,
};
use kanso_media_core::shortcuts::{self, Change, ACTIONS};
use kanso_ui::{self as ui, Action};
use std::{cell::RefCell, rc::Rc};

#[cfg(test)]
pub fn hint() -> String {
    let keys = shortcuts::labels();
    format!("Media {}   ·   Save {}", keys[0], keys[1])
}

#[cfg(test)]
pub fn watch_hint(label: &gtk::Label) {
    let weak = label.downgrade();
    watch(label, move || {
        if let Some(label) = weak.upgrade() {
            label.set_text(&hint());
        }
    });
}

pub fn hint_strip() -> gtk::Box {
    let strip = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    strip.set_valign(gtk::Align::Center);
    let keys = shortcuts::labels();
    let open_key = ui::label(&keys[0], "kanso-caption kanso-monospace media-keycap");
    let save_key = ui::label(&keys[1], "kanso-caption kanso-monospace media-keycap");
    strip.add(&open_key);
    strip.add(&ui::label("Overlay", "kanso-caption ku-muted"));
    let dot = ui::label("·", "kanso-caption ku-muted");
    dot.set_margin_start(4);
    dot.set_margin_end(4);
    strip.add(&dot);
    strip.add(&save_key);
    strip.add(&ui::label("Save replay", "kanso-caption ku-muted"));
    let open_weak = open_key.downgrade();
    let save_weak = save_key.downgrade();
    watch(&strip, move || {
        let keys = shortcuts::labels();
        if let Some(l) = open_weak.upgrade() {
            l.set_text(&keys[0]);
        }
        if let Some(l) = save_weak.upgrade() {
            l.set_text(&keys[1]);
        }
    });
    strip
}

// Re-read after a WCM save, including atomic replacement, or on remap if
// monitoring is unavailable. The callback must not own the watched widget.
fn watch(owner: &impl IsA<gtk::Widget>, refresh: impl Fn() + 'static) {
    let refresh = Rc::new(refresh);
    let on_map = refresh.clone();
    owner.connect_map(move |_| on_map());
    let path = shortcuts::path();
    let file = gio::File::for_path(path.canonicalize().unwrap_or(path));
    if let Ok(monitor) = file.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) {
        let on_change = refresh.clone();
        monitor.connect_changed(move |_, _, _, _| on_change());
        owner.connect_destroy(move |_| {
            monitor.cancel();
        });
    }
    refresh();
}

struct Capture {
    index: usize,
    button: glib::WeakRef<gtk::Button>,
    seat: gdk::Seat,
}

thread_local! {
    static CAPTURE: RefCell<Option<Capture>> = const { RefCell::new(None) };
}

pub fn cancel() -> bool {
    let Some(capture) = CAPTURE.take() else {
        return false;
    };
    capture.seat.ungrab();
    if let Some(button) = capture.button.upgrade() {
        button.set_label(&shortcuts::labels()[capture.index]);
        ui::set_action(&button, Action::Secondary);
    }
    true
}

fn capturing(index: usize) -> bool {
    CAPTURE.with_borrow(|capture| capture.as_ref().is_some_and(|c| c.index == index))
}

fn start(button: &gtk::Button, index: usize, status: &gtk::Label) {
    if capturing(index) {
        cancel();
        return;
    }
    cancel();
    button.grab_focus();
    let Some(window) = button.window() else {
        return;
    };
    let Some(seat) = window.display().default_seat() else {
        return;
    };
    // A GDK keyboard-only grab asks Wayland to inhibit existing compositor
    // shortcuts while recording (so a conflicting action will not run).
    if seat.grab(
        &window,
        gdk::SeatCapabilities::KEYBOARD,
        true,
        None,
        None,
        None,
    ) != gdk::GrabStatus::Success
    {
        status.set_text("Keyboard unavailable. Try again.");
        return;
    }
    CAPTURE.set(Some(Capture {
        index,
        button: button.downgrade(),
        seat,
    }));
    ui::set_action(button, Action::Primary);
    button.set_label("Press keys…");
    status.set_text("Esc or Tab cancels. Backspace clears the binding.");
}

fn edit(index: usize, button: &gtk::Button, status: &gtk::Label, change: anyhow::Result<Change>) {
    cancel();
    let action = ACTIONS[index];
    match change.and_then(|ch| shortcuts::apply(action, ch)) {
        Ok(()) => {
            let label = &shortcuts::labels()[index];
            button.set_label(label);
            status.set_text(&format!("{}  ·  {label}", action.title));
        }
        Err(e) => status.set_text(&e.to_string()),
    }
}

pub fn panel() -> gtk::Box {
    let panel = ui::column(8);
    panel.add(&ui::supporting(
        "Select a shortcut and press new keys. Wayfire Config Manager lists these under Command.",
    ));
    let status = ui::supporting("Esc or Tab cancels. Backspace clears the binding.");
    let mut buttons = Vec::new();
    for (index, action) in ACTIONS.iter().enumerate() {
        let button = ui::button("", Action::Secondary);
        let row = ui::setting(action.title, &button);
        let reset = ui::icon_button(
            "edit-undo-symbolic",
            &format!("Restore default for {}", action.title),
        );
        row.add(&reset);
        panel.add(&row);
        buttons.push(button.clone());
        let hint = status.clone();
        button.connect_clicked(move |button| start(button, index, &hint));
        button.connect_focus_out_event(move |_, _| {
            if capturing(index) {
                cancel();
            }
            glib::Propagation::Proceed
        });
        let hint = status.clone();
        button.connect_key_press_event(move |btn, event| {
            if !capturing(index) {
                return glib::Propagation::Proceed;
            }
            // GDK's Wayland backend does not always set is_modifier on
            // key press. Do not commit until the non-modifier key arrives.
            if event.is_modifier()
                || matches!(
                    event.keyval(),
                    key::Control_L
                        | key::Control_R
                        | key::Shift_L
                        | key::Shift_R
                        | key::Super_L
                        | key::Super_R
                        | key::Meta_L
                        | key::Meta_R
                        | key::Alt_L
                        | key::Alt_R
                        | key::ISO_Level3_Shift
                )
            {
                return glib::Propagation::Stop;
            }
            let modifiers = event.state();
            let change = match event.keyval() {
                key::Escape | key::Tab | key::ISO_Left_Tab => {
                    cancel();
                    return glib::Propagation::Stop;
                }
                key::BackSpace => Ok(Change::Clear),
                _ => shortcuts::binding(
                    event.hardware_keycode(),
                    modifiers.intersects(Mod::SUPER_MASK | Mod::MOD4_MASK | Mod::META_MASK),
                    modifiers.contains(Mod::CONTROL_MASK),
                    modifiers.contains(Mod::MOD1_MASK),
                    modifiers.contains(Mod::SHIFT_MASK),
                )
                .map(Change::Set),
            };
            edit(index, btn, &hint, change);
            glib::Propagation::Stop
        });
        let hint = status.clone();
        reset.connect_clicked(move |_| edit(index, &button, &hint, Ok(Change::Reset)));
    }
    panel.add(&status);
    panel.connect_unmap(|_| {
        cancel();
    });
    watch(&panel, move || {
        for (index, label) in shortcuts::labels().iter().enumerate() {
            if !capturing(index) {
                buttons[index].set_label(label);
            }
        }
    });
    panel
}

#[cfg(test)]
mod tests {
    use super::*;
    use glib::translate::IntoGlib;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    fn wait_for(ready: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !ready() {
            assert!(Instant::now() < deadline, "Shortcut UI failed to update");
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn record_cancel_and_watch_external_replacement() {
        ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let path = shortcuts::path();
        assert_eq!(path, glib::user_config_dir().join("wayfire.ini"));
        let initial = "[command]\ncommand_1 = kanso-media toggle\nbinding_1 = KEY_F9\n";
        fs::write(&path, initial).unwrap();

        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        let _style = ui::foundation::initialize(&window, "");
        let page = panel();
        let reminder = ui::supporting("");
        watch_hint(&reminder);
        page.add(&reminder);
        window.add(&page);
        window.show_all();
        let row = page.children()[1].clone().downcast::<gtk::Box>().unwrap();
        let button = row.children()[1].clone().downcast::<gtk::Button>().unwrap();
        wait_for(|| button.is_mapped() && reminder.text().contains("F9"));
        let press = |key: gdk::keys::Key, code: u16, mods: Mod| {
            button.emit_clicked();
            assert!(capturing(0));
            let mut event = gdk::Event::new(gdk::EventType::KeyPress);
            if mods.contains(Mod::MOD4_MASK) {
                let modifier = event.downcast_mut::<gdk::EventKey>().unwrap().as_mut();
                modifier.keyval = key::Super_L.into_glib();
                modifier.hardware_keycode = 133;
                assert!(button.emit_by_name::<bool>("key-press-event", &[&event]));
                assert!(capturing(0));
            }
            let key_event = event.downcast_mut::<gdk::EventKey>().unwrap().as_mut();
            key_event.keyval = key.into_glib();
            key_event.hardware_keycode = code;
            key_event.state = mods.into_glib();
            assert!(button.emit_by_name::<bool>("key-press-event", &[&event]));
            assert!(!capturing(0));
        };
        press(key::Escape, 9, Mod::empty());
        press(key::Tab, 23, Mod::empty());
        assert_eq!(initial, fs::read_to_string(&path).unwrap());
        press(key::g, 42, Mod::MOD4_MASK);
        wait_for(|| reminder.text().contains("Super+G"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            initial.replace("KEY_F9", "<super> KEY_G")
        );
        let replacement = path.with_extension("tmp");
        fs::write(&replacement, initial.replace("KEY_F9", "KEY_F7")).unwrap();
        fs::rename(replacement, &path).unwrap();
        wait_for(|| reminder.text().contains("F7") && button.label().as_deref() == Some("F7"));
        button.emit_clicked();
        page.hide();
        assert!(!capturing(0));
        window.close();
    }
}
