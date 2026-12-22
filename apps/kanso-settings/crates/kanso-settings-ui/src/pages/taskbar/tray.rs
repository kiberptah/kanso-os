use super::{add_switch_row, make_section, DropdownButton, TaskbarPageSettings};
use crate::pages::{make_setting_row_with_label, UndoFooter};
use gtk::{gio, prelude::*, Box as GtkBox, Switch};
use kanso_settings_core::{
    paths::KansoPaths,
    tray_icons::{self, app_label, Placement, TrayIcons},
};
use std::{cell::RefCell, rc::Rc};

const CHOICES: [(&str, Placement); 3] = [
    ("Automatic", Placement::Automatic),
    ("Show on taskbar", Placement::Show),
    ("Hide in drawer", Placement::Hide),
];

fn selected(placement: Placement) -> &'static str {
    CHOICES.iter().find(|(_, p)| *p == placement).unwrap().0
}

pub(super) struct Section {
    pub card: GtkBox,
    paths: KansoPaths,
    state: Rc<RefCell<TaskbarPageSettings>>,
    footer: UndoFooter,
    record: Rc<dyn Fn()>,
    hide_new: Switch,
    attention: Switch,
    list: GtkBox,
    rows: RefCell<Vec<(String, DropdownButton)>>,
    monitor: Option<gio::FileMonitor>,
}

impl Section {
    pub fn new(
        paths: &KansoPaths,
        state: &Rc<RefCell<TaskbarPageSettings>>,
        footer: &UndoFooter,
        record: &Rc<dyn Fn()>,
    ) -> Rc<Self> {
        let card = make_section(
            "Tray icons",
            Some("Drag icons between the drawer and the taskbar, or choose their placement here. Pinned icons return when space frees up."),
        );
        let hide_new = add_switch_row(
            &card, "Hide new app icons automatically",
            "Applies to icons set to Automatic. Network and Bluetooth stay on the taskbar by default.",
            state.borrow().tray_icons.hide_new,
        );
        let attention = add_switch_row(
            &card,
            "Show attention indicator",
            "Mark the drawer arrow when a hidden app requests attention.",
            state.borrow().tray_icons.attention,
        );
        let list = kanso_ui::column(kanso_ui::GAP);
        card.add(&list);
        let monitor = gio::File::for_path(tray_icons::directory(paths))
            .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
            .ok();
        let section = Rc::new(Self {
            card,
            paths: paths.clone(),
            state: state.clone(),
            footer: footer.clone(),
            record: record.clone(),
            hide_new,
            attention,
            list,
            rows: RefCell::default(),
            monitor,
        });
        let weak = Rc::downgrade(&section);
        section.hide_new.connect_active_notify(move |sw| {
            if let Some(section) = weak.upgrade() {
                section.edit(|cfg| cfg.hide_new = sw.is_active());
            }
        });
        let weak = Rc::downgrade(&section);
        section.attention.connect_active_notify(move |sw| {
            if let Some(section) = weak.upgrade() {
                section.edit(|cfg| cfg.attention = sw.is_active());
            }
        });
        if let Some(monitor) = &section.monitor {
            let weak = Rc::downgrade(&section);
            monitor.connect_changed(move |_, file, other, _| {
                let matches = std::iter::once(file).chain(other).any(|file| {
                    matches!(
                        file.basename().as_deref().and_then(|name| name.to_str()),
                        Some(tray_icons::PREFERENCES | tray_icons::ORDER)
                    )
                });
                if matches {
                    if let Some(section) = weak.upgrade() {
                        section.reload();
                    }
                }
            });
        }
        section.reload();
        section
    }

    fn edit(self: &Rc<Self>, change: impl FnOnce(&mut TrayIcons)) {
        let before = self.state.borrow().tray_icons.clone();
        let mut next = before.clone();
        change(&mut next);
        if next == before {
            return;
        }
        if let Err(err) = next.apply(&self.paths, &before) {
            self.footer
                .set_status_warn(&format!("Could not update tray icons: {err}"));
            self.sync();
            return;
        }
        self.state.borrow_mut().tray_icons = next;
        (self.record)();
        self.footer.set_status_ok("Tray icons updated.");
    }

    fn reload(self: &Rc<Self>) {
        match TrayIcons::load(&self.paths) {
            Ok(icons) => {
                if self.state.borrow().tray_icons != icons {
                    self.state.borrow_mut().tray_icons = icons;
                    (self.record)();
                }
                self.sync();
            }
            Err(err) => self
                .footer
                .set_status_warn(&format!("Could not load tray icons: {err}")),
        }
    }

    pub fn sync(self: &Rc<Self>) {
        let cfg = self.state.borrow().tray_icons.clone();
        self.hide_new.set_active(cfg.hide_new);
        self.attention.set_active(cfg.attention);
        let ids = match cfg.known_apps(&self.paths) {
            Ok(ids) => ids,
            Err(err) => {
                self.footer
                    .set_status_warn(&format!("Could not list tray apps: {err}"));
                return;
            }
        };
        // Preserve focus and open menus when only placements change.
        let mut rows = self.rows.borrow_mut();
        if rows.iter().map(|(id, _)| id).eq(&ids) {
            for (id, menu) in rows.iter() {
                menu.set_label_quiet(selected(cfg.placement(id)));
            }
            return;
        }
        for row in self.list.children() {
            self.list.remove(&row);
        }
        rows.clear();
        for id in ids {
            let (row, controls, label) = make_setting_row_with_label(app_label(&id), "");
            // Some SNI clients only expose a long reverse-domain ID.
            label.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
            let menu =
                DropdownButton::new(&CHOICES.map(|(name, _)| name), selected(cfg.placement(&id)));
            menu.set_width(220);
            let key = id.clone();
            let weak = Rc::downgrade(self);
            menu.connect_selected(move |idx, _| {
                if let Some(section) = weak.upgrade() {
                    section.edit(|prefs| prefs.set_placement(&key, CHOICES[idx].1));
                }
            });
            controls.add(&menu.button);
            self.list.add(&row);
            rows.push((id, menu));
        }
        self.list.show_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::taskbar::build_taskbar_page;
    use std::fs;
    use std::time::{Duration, Instant};

    fn controls<T: IsA<gtk::Widget>>(root: &gtk::Widget) -> Vec<T> {
        if let Ok(widget) = root.clone().downcast::<T>() {
            return vec![widget];
        }
        root.downcast_ref::<gtk::Container>()
            .map(|c| c.children().iter().flat_map(controls::<T>).collect())
            .unwrap_or_default()
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn tray_placement_follows_live_drops_and_undo_without_a_bar_restart() {
        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let root = std::env::temp_dir().join("tray-icons-test");
        let paths = KansoPaths::new(root.join("home"), root.join("sys"));
        let dir = tray_icons::directory(&paths);
        fs::create_dir_all(&dir).unwrap();
        let order = dir.join(tray_icons::ORDER);
        fs::write(
            &order,
            "sni:Steam\nsni:Steam#2\nwidget:audio\nsni:kanso-media\n",
        )
        .unwrap();
        let page = build_taskbar_page(paths.clone());
        let card = &page.anchors["tray-icons"];
        let undo = page.undo.as_ref().unwrap();
        let switches = controls::<Switch>(card);
        let dropdowns = controls::<gtk::ComboBoxText>(card);
        assert_eq!(switches.len(), 2);
        assert_eq!(dropdowns.len(), 1);
        let menu = &dropdowns[0];
        let file = dir.join(tray_icons::PREFERENCES);
        assert_eq!(menu.active(), Some(0));
        assert!(!file.exists());
        menu.set_active(Some(1));
        let load = || TrayIcons::load(&paths).unwrap();
        assert_eq!(load().placement("sni:Steam"), Placement::Show);
        switches[0].set_active(false);
        switches[1].set_active(false);
        assert!(!load().hide_new && !load().attention);
        assert!(undo.undo() && undo.undo() && undo.undo());
        assert_eq!(load(), TrayIcons::default());
        assert!(switches.iter().all(|sw| sw.is_active()));
        assert_eq!(menu.active(), Some(0));
        assert!(undo.redo());
        assert_eq!(menu.active(), Some(1));

        let mut dropped = load();
        dropped.set_placement("sni:Steam", Placement::Hide);
        dropped.apply(&paths, &load()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let wait = |probe: &dyn Fn() -> bool| {
            while !probe() {
                assert!(Instant::now() < deadline, "tray watch timed out");
                gtk::glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        wait(&|| menu.active() == Some(2));
        kanso_settings_core::fs_util::write_atomic(&order, "sni:Steam\nsni:nm-applet\n").unwrap();
        wait(&|| controls::<gtk::ComboBoxText>(card).len() == 2);
        assert_eq!(load(), dropped);
        let menus = controls::<gtk::ComboBoxText>(card);
        menus[1].set_active(Some(0));
        assert_eq!(load().placement("sni:Steam"), Placement::Automatic);
        assert!(!paths.sfwbar_config().exists());
    }
}
