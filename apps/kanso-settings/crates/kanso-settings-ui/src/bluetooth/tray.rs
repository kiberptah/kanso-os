use super::{act, agent, power, system_bus, Watch};
use glib::{translate::from_glib_full, Variant};
use gtk::{gio, glib, prelude::*, Menu, MenuItem, SeparatorMenuItem};
use kanso_settings_core::{
    bluetooth::{Action, Snapshot},
    paths::KansoPaths,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{c_char, CStr, OsStr};
use std::process::ExitCode;
use std::rc::Rc;

// Ayatana exports GTK menus as StatusNotifierItem + DBusMenu to sfwbar,
// including when the panel restarts. Keep the indicator alive with its menu.
#[link(name = "ayatana-appindicator3")]
extern "C" {
    fn app_indicator_new(
        id: *const c_char,
        icon: *const c_char,
        category: i32,
    ) -> *mut glib::gobject_ffi::GObject;
    fn app_indicator_set_title(indicator: *mut glib::gobject_ffi::GObject, title: *const c_char);
    fn app_indicator_set_menu(
        indicator: *mut glib::gobject_ffi::GObject,
        menu: *mut gtk::ffi::GtkMenu,
    );
    fn app_indicator_set_status(indicator: *mut glib::gobject_ffi::GObject, status: i32);
    fn app_indicator_set_icon_full(
        indicator: *mut glib::gobject_ffi::GObject,
        icon: *const c_char,
        description: *const c_char,
    );
}

struct Tray {
    indicator: glib::Object,
    menu: Menu,
    last: RefCell<Option<Snapshot>>,
    busy: Cell<bool>,
    bus: gio::DBusConnection,
}

pub(super) fn notify(title: &str, body: &str) {
    let args = (
        "Bluetooth",
        0u32,
        "bluetooth-active",
        title,
        glib::markup_escape_text(body).as_str(),
        Vec::<String>::new(),
        HashMap::<String, Variant>::new(),
        5000i32,
    )
        .to_variant();
    glib::MainContext::default().spawn_local(async move {
        if let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await {
            let _ = bus
                .call_future(
                    Some("org.freedesktop.Notifications"),
                    "/org/freedesktop/Notifications",
                    "org.freedesktop.Notifications",
                    "Notify",
                    Some(&args),
                    None,
                    gio::DBusCallFlags::NONE,
                    3000,
                )
                .await;
        }
    });
}

fn settings() {
    let executable = std::env::current_exe().unwrap_or_else(|_| "kanso-settings".into());
    if let Err(e) = gio::Subprocess::newv(
        &[
            executable.as_os_str(),
            OsStr::new("--page"),
            OsStr::new("bluetooth"),
        ],
        gio::SubprocessFlags::NONE,
    ) {
        notify("Cannot open Bluetooth settings", &e.to_string());
    }
}

impl Tray {
    fn new(bus: gio::DBusConnection) -> Self {
        let menu = kanso_ui::context_menu();
        // SAFETY: app_indicator_new returns an owned GObject. All calls are on
        // GTK's main thread with live objects and static NUL-terminated strings.
        let indicator = unsafe {
            let raw = app_indicator_new(
                c"kanso-bluetooth".as_ptr(),
                c"bluetooth-disabled".as_ptr(),
                3, /* Hardware */
            );
            assert!(!raw.is_null());
            app_indicator_set_title(raw, c"Bluetooth".as_ptr());
            app_indicator_set_menu(raw, menu.as_ptr());
            app_indicator_set_status(raw, 1 /* Active */);
            from_glib_full(raw)
        };
        Self {
            indicator,
            menu,
            last: RefCell::default(),
            busy: Cell::new(false),
            bus,
        }
    }

    fn icon(&self, name: &CStr, description: &CStr) {
        // SAFETY: see new(). Ayatana copies both strings.
        unsafe {
            app_indicator_set_icon_full(
                self.indicator.as_ptr(),
                name.as_ptr(),
                description.as_ptr(),
            );
        }
    }

    fn update(self: &Rc<Self>, result: Result<Snapshot, String>) {
        let Ok(mut state) = result else {
            self.last.take();
            agent::devices(&Snapshot::default());
            self.render();
            return;
        };
        agent::devices(&state);
        // Keep the menu stable while the Settings page discovers nearby devices.
        state.devices.retain(|d| d.paired || d.connected);
        let mut last = self.last.borrow_mut();
        if let Some(old) = last.as_ref() {
            if old == &state {
                return;
            }
            for d in &state.devices {
                let previous = old.device(&d.path);
                if d.ready() && !previous.is_some_and(|d| d.ready()) {
                    notify(
                        if d.gamepad {
                            "Controller ready"
                        } else {
                            "Bluetooth connected"
                        },
                        &d.name,
                    );
                } else if d.paired && !previous.is_some_and(|d| d.paired) && !d.ready() {
                    notify("Bluetooth paired", &format!("{} · {}", d.name, d.status()));
                }
            }
            for d in old.devices.iter().filter(|d| d.ready()) {
                if !state.device(&d.path).is_some_and(|d| d.connected) {
                    notify("Bluetooth disconnected", &d.name);
                }
            }
        }
        *last = Some(state);
        drop(last);
        self.render();
    }

    fn item(&self, label: &str, enabled: bool, action: impl Fn() + 'static) {
        let item = MenuItem::with_label(label);
        item.set_sensitive(enabled);
        item.connect_activate(move |_| action());
        self.menu.append(&item);
    }

    fn render(self: &Rc<Self>) {
        for child in self.menu.children() {
            self.menu.remove(&child);
        }
        let last = self.last.borrow();
        let state = last.as_ref();
        let powered = state.is_some_and(|s| s.adapters.iter().any(|a| a.powered));
        if state.is_some_and(|s| s.devices.iter().any(|d| d.ready())) {
            self.icon(c"bluetooth-online", c"Bluetooth connected");
        } else if powered {
            self.icon(c"bluetooth-active", c"Bluetooth on");
        } else {
            self.icon(c"bluetooth-disabled", c"Bluetooth off");
        }
        if let Some(s) = state {
            if s.adapters.is_empty() {
                self.item("No Bluetooth adapter", false, || {});
            }
            for a in &s.adapters {
                let name = if s.adapters.len() > 1 {
                    format!("{} · {}", a.name, a.address)
                } else {
                    "Bluetooth".into()
                };
                let label = if a.powered {
                    format!("Turn off {name}")
                } else {
                    format!("Turn on {name}")
                };
                let weak = Rc::downgrade(self);
                let adapter = a.clone();
                self.item(&label, !self.busy.get(), move || {
                    if let Some(tray) = weak.upgrade() {
                        let path = adapter.path.clone();
                        let on = !adapter.powered;
                        tray.perform(move |bus| async move { power(&bus, &path, on).await });
                    }
                });
                if !a.powered {
                    continue;
                }
                for d in s
                    .devices
                    .iter()
                    .filter(|d| d.adapter == a.path && !d.blocked)
                {
                    let action = d.primary();
                    let battery = d
                        .battery
                        .filter(|_| d.connected)
                        .map(|p| format!(" · {p}%"))
                        .unwrap_or_default();
                    let label = format!(
                        "{}  {}{}",
                        if action == Action::Pair {
                            "Finish pairing…"
                        } else {
                            action.label()
                        },
                        d.name.chars().take(40).collect::<String>(),
                        battery
                    );
                    let weak = Rc::downgrade(self);
                    let device = d.clone();
                    self.item(&label, !self.busy.get(), move || {
                        if action == Action::Pair {
                            settings();
                            return;
                        }
                        if let Some(tray) = weak.upgrade() {
                            let device = device.clone();
                            tray.perform(
                                move |bus| async move { act(&bus, &device, action).await },
                            );
                        }
                    });
                }
            }
        } else {
            self.item("Bluetooth unavailable", false, || {});
        }
        self.menu.append(&SeparatorMenuItem::new());
        self.item("Bluetooth Settings…", true, settings);
        self.menu.show_all();
    }

    fn perform<F: std::future::Future<Output = Result<(), String>> + 'static>(
        self: &Rc<Self>,
        op: impl FnOnce(gio::DBusConnection) -> F + 'static,
    ) {
        if self.busy.replace(true) {
            return;
        }
        let tray = self.clone();
        glib::MainContext::default().spawn_local(async move {
            tray.render();
            if let Err(e) = op(tray.bus.clone()).await {
                notify("Bluetooth action failed", &e);
            }
            tray.busy.set(false);
            tray.render();
        });
    }
}

fn start() -> Result<(), String> {
    gtk::init().map_err(|e| e.to_string())?;
    let app = gio::Application::new(
        Some("org.kansoos.Bluetooth"),
        gio::ApplicationFlags::empty(),
    );
    app.register(gio::Cancellable::NONE)
        .map_err(|e| e.to_string())?;
    if app.is_remote() {
        return Ok(());
    }
    let _style = crate::style::create_provider(&KansoPaths::from_env());
    let bus = glib::MainContext::default().block_on(system_bus())?;
    agent::install(&bus).map_err(|e| e.to_string())?;
    let tray = Rc::new(Tray::new(bus.clone()));
    let _watch = Watch::new(bus, move |result| tray.update(result));
    gtk::main();
    Ok(())
}

pub fn run() -> ExitCode {
    if let Err(e) = start() {
        eprintln!("Bluetooth applet failed: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
