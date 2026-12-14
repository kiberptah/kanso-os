use super::{
    make_page_scaffold, make_section, make_setting_row, make_setting_row_with_label, BuiltPage,
};
use crate::bluetooth::{self, Discovery, Watch};
use gtk::{
    gio, glib, prelude::*, Box as GtkBox, Button, Label, Menu, MenuButton, MenuItem, Orientation,
};
use kanso_settings_core::bluetooth::{Action, Adapter, Device, Snapshot};
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;
use std::time::Duration;

struct Page {
    controls: GtkBox,
    saved: GtkBox,
    nearby: GtkBox,
    progress: GtkBox,
    message: Label,
    cancel: Button,
    pairing: RefCell<Option<String>>,
    watch: RefCell<Option<Rc<Watch>>>,
    scan: RefCell<Option<Discovery>>,
    generation: Cell<u64>,
    state: RefCell<Snapshot>,
    adapter: RefCell<String>,
    busy: Cell<bool>,
}

pub fn build_bluetooth_page() -> BuiltPage {
    let (scroller, body) = make_page_scaffold("Bluetooth", &[]);
    let controls = make_section("This computer", None);
    let saved = make_section("My devices", None);
    let nearby = make_section(
        "Nearby devices",
        Some("Put your device in pairing mode. Pair & connect saves it as a trusted device."),
    );
    let section = |card: &GtkBox| {
        let list = kanso_ui::column(kanso_ui::GAP);
        card.pack_start(&list, false, false, 0);
        body.pack_start(card, false, false, 0);
        list
    };
    let message = caption("Reading Bluetooth status…");
    let page = Rc::new(Page {
        controls: section(&controls),
        saved: section(&saved),
        nearby: section(&nearby),
        progress: GtkBox::new(Orientation::Horizontal, 8),
        message: message.clone(),
        cancel: button("Cancel pairing", false),
        pairing: RefCell::default(),
        watch: RefCell::default(),
        scan: RefCell::default(),
        generation: Cell::new(0),
        state: RefCell::default(),
        adapter: RefCell::default(),
        busy: Cell::new(false),
    });
    let progress = page.progress.clone();
    progress.set_no_show_all(true);
    progress.pack_start(&message, true, true, 0);
    page.cancel.set_no_show_all(true);
    progress.pack_end(&page.cancel, false, false, 0);
    let weak = Rc::downgrade(&page);
    page.cancel.connect_clicked(move |button| {
        let Some(p) = weak.upgrade() else { return };
        let Some(path) = p.pairing.borrow().clone() else {
            return;
        };
        let Some(bus) = p.watch.borrow().as_ref().map(|w| w.bus.clone()) else {
            return;
        };
        button.hide();
        glib::MainContext::default().spawn_local(async move {
            if let Err(e) = bluetooth::cancel_pairing(&bus, &path).await {
                if p.pairing.borrow().as_ref() == Some(&path) {
                    p.feedback(&e, true);
                }
            }
        });
    });
    controls.pack_start(&progress, false, false, 0);
    message.show();
    progress.show();
    let on_show = page.clone();
    scroller.connect_map(move |_| on_show.start());
    let on_hide = page.clone();
    scroller.connect_unmap(move |_| {
        on_hide.stop_scan();
        on_hide.redraw_controls();
        on_hide.watch.borrow_mut().take();
    });
    BuiltPage {
        root: scroller.clone().upcast(),
        scroller,
        undo: None,
        reload: Some(Rc::new(move || page.refresh())),
        anchors: Default::default(),
    }
    .with_anchor("status", &controls)
    .with_anchor("devices", &saved)
    .with_anchor("nearby", &nearby)
}

fn caption(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.set_xalign(0.);
    label.set_line_wrap(true);
    label.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.style_context().add_class("kanso-caption");
    label.style_context().add_class("kanso-muted");
    label
}

fn button(label: &str, primary: bool) -> Button {
    kanso_ui::button(
        label,
        if primary {
            kanso_ui::Action::Primary
        } else {
            kanso_ui::Action::Secondary
        },
    )
}

fn clear(list: &GtkBox) {
    for w in list.children() {
        list.remove(&w);
    }
}

impl Page {
    fn start(self: &Rc<Self>) {
        let page = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let bus = bluetooth::system_bus().await;
            if !page.controls.is_mapped() || page.watch.borrow().is_some() {
                return;
            }
            match bus {
                Ok(bus) => {
                    let weak = Rc::downgrade(&page);
                    let watch = Watch::new(bus, move |result| {
                        if let Some(page) = weak.upgrade() {
                            page.update(result);
                        }
                    });
                    page.watch.replace(Some(watch));
                }
                Err(e) => page.update(Err(e)),
            }
        });
    }

    fn feedback(&self, text: &str, error: bool) {
        let style = self.message.style_context();
        if error {
            style.add_class("kanso-status-warn");
        } else {
            style.remove_class("kanso-status-warn");
        }
        self.message.set_text(text);
        self.progress.set_visible(!text.is_empty());
    }

    fn refresh(&self) {
        if let Some(w) = self.watch.borrow().as_ref() {
            w.refresh();
        }
    }

    fn update(self: &Rc<Self>, result: Result<Snapshot, String>) {
        let snapshot = match result {
            Err(e) => {
                self.stop_scan();
                self.state.replace(Snapshot::default());
                for list in [&self.controls, &self.saved, &self.nearby] {
                    clear(list);
                }
                let retry = button("Retry", false);
                let page = Rc::downgrade(self);
                retry.connect_clicked(move |_| {
                    if let Some(p) = page.upgrade() {
                        if p.watch.borrow().is_none() {
                            p.start();
                        } else {
                            p.refresh();
                        }
                    }
                });
                self.controls.add(&retry);
                self.controls.show_all();
                self.feedback(&format!("Bluetooth unavailable. {e}"), true);
                return;
            }
            Ok(state) => state,
        };
        if !self.busy.get() && self.state.borrow().adapters.is_empty() {
            self.feedback("", false);
        }
        let current = self.adapter.borrow().clone();
        let adapter = snapshot
            .adapters
            .iter()
            .find(|a| a.path == current)
            .or_else(|| snapshot.adapters.iter().find(|a| a.powered))
            .or_else(|| snapshot.adapters.first());
        if !adapter.is_some_and(|a| a.powered && a.path == current)
            || (self.scan.borrow().is_some() && !adapter.is_some_and(|a| a.discovering))
        {
            self.stop_scan();
        }
        let path = adapter.map(|a| a.path.clone()).unwrap_or_default();
        let changed = self.adapter.replace(path.clone()) != path;
        let old = self.state.replace(snapshot);
        let state = self.state.borrow();
        if state.adapters.is_empty() {
            for list in [&self.controls, &self.saved, &self.nearby] {
                clear(list);
            }
            self.controls.add(&caption(
                "No Bluetooth adapter found. Connect an adapter to get started.",
            ));
            self.controls.show_all();
            return;
        }
        let a = state.adapters.iter().find(|a| a.path == path).unwrap();
        if changed || old.adapters != state.adapters || self.controls.children().is_empty() {
            self.render_controls(&state, a);
        }
        for (saved, list) in [(true, &self.saved), (false, &self.nearby)] {
            let belongs = |d: &&Device| d.adapter == path && (d.saved() || d.connected) == saved;
            if !changed
                && !list.children().is_empty()
                && old
                    .devices
                    .iter()
                    .filter(belongs)
                    .eq(state.devices.iter().filter(belongs))
                && state.adapters == old.adapters
            {
                continue;
            }
            clear(list);
            for d in state.devices.iter().filter(belongs) {
                self.device_row(list, d, a.powered);
            }
            if list.children().is_empty() {
                let text = if saved {
                    "No saved devices."
                } else if !a.powered {
                    "Bluetooth is off."
                } else if a.discovering {
                    "Searching for devices…"
                } else {
                    "Start a scan to find devices."
                };
                list.add(&caption(text));
            }
            list.show_all();
        }
    }

    fn render_controls(self: &Rc<Self>, state: &Snapshot, a: &Adapter) {
        clear(&self.controls);
        if state.adapters.len() > 1 {
            let (row, ctrl) =
                make_setting_row("Adapter", "Choose which Bluetooth radio to manage.");
            let selector = kanso_ui::menu(&[]);
            super::disable_scroll_wheel(&selector);
            for adapter in &state.adapters {
                selector.append(Some(&adapter.path), &adapter.address);
            }
            selector.set_active_id(Some(&a.path));
            let weak = Rc::downgrade(self);
            selector.connect_changed(move |combo| {
                if let (Some(p), Some(id)) = (weak.upgrade(), combo.active_id()) {
                    p.stop_scan();
                    p.adapter.replace(id.to_string());
                    let snapshot = p.state.take();
                    p.update(Ok(snapshot));
                }
            });
            ctrl.add(&selector);
            self.controls.add(&row);
        }
        let (row, ctrl, title) = make_setting_row_with_label(&a.name, &a.address);
        title.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
        let toggle = kanso_ui::settings::toggle(a.powered);
        let weak = Rc::downgrade(self);
        let path = a.path.clone();
        toggle.connect_state_set(move |_, on| {
            if let Some(p) = weak.upgrade() {
                p.stop_scan();
                let path = path.clone();
                p.perform("Changing Bluetooth power…", move |bus| async move {
                    bluetooth::power(&bus, &path, on).await
                });
            }
            glib::Propagation::Stop
        });
        ctrl.add(&toggle);
        self.controls.add(&row);
        let (row, ctrl) = make_setting_row(
            "Visibility",
            "Let nearby devices find this computer for two minutes.",
        );
        let visible = a.discoverable;
        let show = button(if visible { "Hide" } else { "Make visible" }, false);
        show.set_sensitive(a.powered);
        let weak = Rc::downgrade(self);
        let path = a.path.clone();
        show.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                let path = path.clone();
                p.perform("Changing visibility…", move |bus| async move {
                    bluetooth::visible(&bus, &path, !visible).await
                });
            }
        });
        ctrl.add(&show);
        self.controls.add(&row);
        let (row, ctrl) = make_setting_row(
            "Find devices",
            "Scan for one minute or until you leave this page.",
        );
        let scanning = self.scan.borrow().is_some();
        let scan = button(if scanning { "Stop scan" } else { "Scan" }, !scanning);
        scan.set_sensitive(a.powered);
        let weak = Rc::downgrade(self);
        let path = a.path.clone();
        scan.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                if scanning {
                    p.stop_scan();
                    p.redraw_controls();
                } else {
                    p.start_scan(path.clone());
                }
            }
        });
        ctrl.add(&scan);
        self.controls.add(&row);
        self.controls.show_all();
    }

    fn redraw_controls(self: &Rc<Self>) {
        let state = self.state.borrow();
        if let Some(a) = state
            .adapters
            .iter()
            .find(|a| a.path == *self.adapter.borrow())
        {
            self.render_controls(&state, a);
        }
    }

    fn stop_scan(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.scan.borrow_mut().take();
    }

    fn start_scan(self: &Rc<Self>, path: String) {
        let page = self.clone();
        let generation = self.generation.get();
        self.perform("Starting scan…", move |bus| async move {
            let scan = Discovery::start(&bus, &path).await?;
            if page.generation.get() == generation {
                page.scan.replace(Some(scan));
                page.redraw_controls();
                let weak = Rc::downgrade(&page);
                glib::timeout_add_local_once(Duration::from_secs(60), move || {
                    if let Some(p) = weak.upgrade().filter(|p| p.generation.get() == generation) {
                        p.stop_scan();
                        p.redraw_controls();
                    }
                });
            }
            Ok(())
        });
    }

    fn perform<F: Future<Output = Result<(), String>> + 'static>(
        self: &Rc<Self>,
        status: &str,
        op: impl FnOnce(gio::DBusConnection) -> F + 'static,
    ) {
        let Some(bus) = self.watch.borrow().as_ref().map(|w| w.bus.clone()) else {
            return;
        };
        if self.busy.replace(true) {
            return;
        }
        self.feedback(status, false);
        self.sensitive(false);
        let page = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let result = op(bus).await;
            page.pairing.take();
            page.cancel.hide();
            page.busy.set(false);
            page.sensitive(true);
            match result {
                Ok(()) => page.feedback("", false),
                Err(e) => {
                    page.redraw_controls();
                    page.feedback(&e, true);
                }
            }
            page.refresh();
        });
    }

    fn sensitive(&self, on: bool) {
        for w in [&self.controls, &self.saved, &self.nearby] {
            w.set_sensitive(on);
        }
    }

    fn device_row(self: &Rc<Self>, list: &GtkBox, d: &Device, powered: bool) {
        let (row, ctrl, title) = make_setting_row_with_label(&d.name, &d.description());
        title.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
        title.set_max_width_chars(32);
        let primary = d.primary();
        let main = button(
            primary.label(),
            matches!(primary, Action::Pair | Action::Connect | Action::Reconnect),
        );
        main.set_sensitive(powered || d.blocked);
        if primary == Action::Pair {
            main.set_tooltip_text(Some("Pair and trust this device for future connections"));
        }
        let path = d.path.clone();
        let weak = Rc::downgrade(self);
        main.connect_clicked(move |btn| {
            if let Some(p) = weak.upgrade() {
                p.device_action(btn, &path, primary);
            }
        });
        ctrl.add(&main);
        if d.saved() || d.connected {
            let more = MenuButton::new();
            more.set_image(Some(&gtk::Image::from_icon_name(
                Some("view-more-symbolic"),
                gtk::IconSize::Button,
            )));
            more.set_always_show_image(true);
            more.set_tooltip_text(Some("Device options"));
            kanso_ui::set_action(&more, kanso_ui::Action::Quiet);
            more.style_context().add_class("ku-icon");
            let menu = kanso_ui::styled(Menu::new(), "ku-actions");
            let mut actions = Vec::new();
            if d.connected && primary != Action::Disconnect {
                actions.push(Action::Disconnect);
            }
            if d.paired && !d.blocked {
                actions.push(Action::Trust(!d.trusted));
            }
            if !d.blocked {
                actions.push(Action::Block(true));
            }
            actions.push(Action::Forget);
            for action in actions {
                let item = MenuItem::with_label(action.label());
                let weak = Rc::downgrade(self);
                let path = d.path.clone();
                let opener = more.downgrade();
                item.connect_activate(move |_| {
                    if let (Some(p), Some(button)) = (weak.upgrade(), opener.upgrade()) {
                        p.device_action(button.upcast_ref(), &path, action);
                    }
                });
                menu.append(&item);
            }
            menu.show_all();
            more.set_popup(Some(&menu));
            ctrl.add(&more);
        }
        list.pack_start(&row, false, false, 0);
    }

    fn device_action(self: &Rc<Self>, opener: &Button, path: &str, action: Action) {
        let Some(d) = self.state.borrow().device(path).cloned() else {
            return;
        };
        if action == Action::Forget {
            let heading = format!("Forget {}?", d.name);
            let card = kanso_ui::dialog::card(true);
            let title = kanso_ui::label(&heading, "kanso-subtitle");
            title.set_line_wrap(true);
            title.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
            title.set_max_width_chars(36);
            card.add(&title);
            card.add(&kanso_ui::supporting(
                "This removes the saved pairing. To use the device again, you’ll need to pair it.",
            ));
            let cancel = kanso_ui::button("Cancel", kanso_ui::Action::Secondary);
            let forget = kanso_ui::button("Forget", kanso_ui::Action::Destructive);
            let actions = kanso_ui::row();
            actions.set_halign(gtk::Align::End);
            actions.add(&cancel);
            actions.add(&forget);
            card.add(&actions);
            let page = self.clone();
            forget.connect_clicked(move |_| page.apply(d.clone(), action));
            kanso_ui::dialog::present(
                opener,
                &heading,
                &card,
                &cancel,
                &forget,
                true,
                cancel.upcast_ref(),
            );
        } else {
            self.apply(d, action);
        }
    }

    fn apply(self: &Rc<Self>, device: Device, action: Action) {
        if self.busy.get() || self.watch.borrow().is_none() {
            return;
        }
        if action == Action::Pair {
            self.pairing.replace(Some(device.path.clone()));
            self.cancel.show();
        }
        let status = match action {
            Action::Pair => "Pairing… Keep the device close and check for a confirmation prompt.",
            Action::Reconnect => "Reconnecting… Wake the controller if it turns off.",
            _ => "Updating device…",
        };
        self.perform(status, move |bus| async move {
            bluetooth::act(&bus, &device, action).await
        });
    }
}
