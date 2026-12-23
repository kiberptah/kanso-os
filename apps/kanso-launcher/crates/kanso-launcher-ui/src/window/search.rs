use super::*;
use gtk::gio;
use kanso_launcher_core::desktop::{desktop_actions, is_new_window};
use kanso_launcher_core::engine::{Lookup, Results, SearchConfig, SearchEngine, FILE_NAME};
use kanso_launcher_core::model::LauncherSection;
use kanso_launcher_core::paths::fingerprint_files;
use kanso_launcher_core::sources::{LocalSources, Usage};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

pub(super) struct SearchPane {
    pub(super) engine: SearchEngine,
    pub(super) stack: gtk::Stack,
    apps_header: GtkBox,
    preview: GtkBox,
    preview_scroll: ScrolledWindow,
    icons: RefCell<IconCache>,
    fingerprint: u64,
    cancelled: Arc<AtomicBool>,
    snapshot: u64,
    browser: Option<LauncherItem>,
    pub(super) secondary: RefCell<Option<Button>>,
    copy_button: WeakRef<Button>,
    ordinary: bool,
}

impl SearchPane {
    pub(super) fn new(paths: &KansoLauncherPaths, pinned: &GtkBox, apps_header: GtkBox) -> Self {
        let stack = gtk::Stack::new();
        stack.add_named(pinned, "pinned");
        let preview_scroll = launcher_scroll(true);
        preview_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        let preview = GtkBox::new(Orientation::Vertical, ui::GAP);
        preview.set_margin_start(24);
        preview.set_margin_end(16);
        preview.set_margin_top(24);
        preview.set_margin_bottom(24);
        preview_scroll.add(&preview);
        stack.add_named(&preview_scroll, "preview");
        let mut pane = Self {
            stack,
            preview,
            preview_scroll,
            apps_header,
            icons: RefCell::new(IconCache::new(64)),
            engine: SearchEngine::default(),
            fingerprint: 0,
            cancelled: Arc::default(),
            snapshot: 0,
            browser: None,
            secondary: RefCell::default(),
            copy_button: WeakRef::new(),
            ordinary: false,
        };
        pane.reload(paths, true);
        pane
    }

    pub(super) fn reload(&mut self, paths: &KansoLauncherPaths, force: bool) -> bool {
        let dir = paths.kanso_config_dir();
        let fingerprint = fingerprint_files(&[dir.join(FILE_NAME)]);
        if !force && self.fingerprint == fingerprint {
            return false;
        }
        self.fingerprint = fingerprint;
        match SearchConfig::load(&dir) {
            Ok(config) => {
                self.engine.usage = if config.history {
                    Usage::load(paths)
                } else {
                    Usage::default()
                };
                self.engine.sources = LocalSources::default();
                self.engine.windows.clear();
                self.engine.config = config;
                true
            }
            Err(err) => {
                eprintln!("[kanso-launcher] {err}");
                false
            }
        }
    }

    pub(super) fn invalidate_icons(&mut self) {
        self.icons.get_mut().invalidate(64);
    }

    fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.browser = None;
        self.ordinary = false;
    }

    pub(super) fn dismiss(&mut self) {
        self.cancel();
        self.snapshot += 1;
        self.engine.windows.clear();
    }

    pub(super) fn browse(&mut self) {
        self.cancel();
        self.apps_header.show();
        self.stack.set_visible_child_name("pinned");
        self.clear_preview();
    }

    fn clear_preview(&self) {
        self.copy_button.set(None);
        self.secondary.borrow_mut().take();
        for child in self.preview.children() {
            self.preview.remove(&child);
        }
        self.preview_scroll.vadjustment().set_value(0.);
    }

    pub(super) fn buttons(&self) -> impl Iterator<Item = Widget> {
        self.preview
            .children()
            .into_iter()
            .filter(|w| w.is::<Button>() && w.is_sensitive() && w.is_visible())
    }

    fn label(&self, text: &str, role: &str) -> Label {
        let label = ui::label(text, role);
        label.set_max_width_chars(28);
        label.set_line_wrap(true);
        label.set_line_wrap_mode(WrapMode::WordChar);
        label.set_ellipsize(EllipsizeMode::End);
        label.set_lines(6);
        self.preview.pack_start(&label, false, false, 0);
        label
    }

    fn button(
        &self,
        label: &str,
        style: Action,
        secondary: bool,
        action: impl Fn() + 'static,
    ) -> Button {
        let b = ui::button(label, style);
        if let Some(label) = b.child().and_then(|w| w.downcast::<Label>().ok()) {
            label.set_max_width_chars(24);
            label.set_ellipsize(EllipsizeMode::End);
        }
        if secondary {
            b.set_tooltip_text(Some("Ctrl+Enter"));
            self.secondary.replace(Some(b.clone()));
        }
        b.connect_clicked(move |_| action());
        self.preview.pack_start(&b, false, false, 0);
        b
    }
}

impl LauncherDaemon {
    pub(super) fn load_search_sources(&mut self) {
        self.search.snapshot += 1;
        let generation = self.search.snapshot;
        let weak = self.self_weak.clone();
        let paths = self.paths.clone();
        let cfg = self.search.engine.config.clone();
        let windows = self.visible && cfg.windows && !paths.is_explicit_home();
        if !windows && !cfg.recent && !cfg.places {
            return;
        }
        glib::MainContext::default().spawn_local(async move {
            let Ok((local, windows)) = gio::spawn_blocking(move || {
                let windows = if windows {
                    crate::launch::open_windows()
                } else {
                    vec![]
                };
                (LocalSources::load(&paths, &cfg), windows)
            })
            .await
            else {
                return;
            };
            let Some(daemon) = weak.upgrade() else { return };
            let Ok(mut state) = daemon.try_borrow_mut() else {
                return;
            };
            if state.search.snapshot != generation {
                return;
            }
            state.search.engine.sources = local;
            state.search.engine.windows = windows;
            if !state.showing_search_results || !state.search.ordinary {
                return;
            }
            let results = state.search.engine.search(
                &state.index.items,
                state.paths.home_dir(),
                &state.search_entry.text(),
            );
            if state.first_selectable_app_row().is_none() {
                state.render_search(results);
            } else {
                // New sources may only append. Never move the highlighted
                // row or change its Enter action during an asynchronous update.
                for section in results.sections {
                    if section.items.iter().all(|new| {
                        state
                            .displayed_rows
                            .iter()
                            .flatten()
                            .all(|old| old.id != new.id)
                    }) {
                        state.append_section(section);
                    }
                }
                state.app_list.show_all();
            }
        });
    }

    pub(super) fn apply_search_query(&mut self, raw: &str) {
        self.cancel_app_list_drag();
        self.suppress_cancelled_app_list_release = false;
        self.search.cancel();
        if raw.trim().is_empty() {
            if self.showing_search_results {
                self.populate_app_list(self.active_grouping);
            }
            return;
        }
        if !self.showing_search_results {
            self.app_scroll
                .set_policy(PolicyType::Never, PolicyType::Automatic);
            self.showing_search_results = true;
        }
        self.search.apps_header.hide();
        self.search.stack.set_visible_child_name("preview");
        let mut results = self
            .search
            .engine
            .search(&self.index.items, self.paths.home_dir(), raw);
        self.search.ordinary = results.ordinary;
        self.search.browser = results.browser.take();
        if let Some(work) = results.pending.take() {
            let cancel = Arc::new(AtomicBool::new(false));
            self.search.cancelled = cancel.clone();
            let weak = self.self_weak.clone();
            let home = self.paths.home_dir().clone();
            glib::MainContext::default().spawn_local(async move {
                let delay = match work {
                    Lookup::Files(_) => 130,
                    Lookup::Translate { .. } => 300,
                    _ => 0,
                };
                if delay > 0 {
                    glib::timeout_future(Duration::from_millis(delay)).await;
                }
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let cancelled = cancel.clone();
                let result = gio::spawn_blocking(move || {
                    work.complete(&home, || cancelled.load(Ordering::Relaxed), true)
                })
                .await;
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if let (Some(daemon), Ok(results)) = (weak.upgrade(), result) {
                    daemon.borrow_mut().render_search(results);
                }
            });
        }
        self.render_search(results);
    }

    fn append_section(&mut self, section: LauncherSection) {
        let header = build_section_header_row(&section.title, self.displayed_rows.is_empty());
        self.app_list.add(&header);
        self.displayed_rows.push(None);
        let theme = IconTheme::default();
        for item in section.items {
            let row = build_app_row(&item, theme.as_ref(), &mut self.icon_cache, false);
            self.app_list.add(&row);
            self.displayed_rows.push(Some(item));
        }
    }

    fn render_search(&mut self, results: Results) {
        self.pending_app_rows.clear();
        self.displayed_rows.clear();
        self.category_header_rows.clear();
        self.empty_clear_btn = None;
        for child in self.app_list.children() {
            self.app_list.remove(&child);
        }
        if results.sections.is_empty() {
            self.add_empty_search_row(
                results
                    .hint
                    .as_deref()
                    .unwrap_or("No matches. Try another search."),
            );
        }
        for section in results.sections {
            self.append_section(section)
        }
        self.app_list.show_all();
        premeasure_labels_by_weight(&[self.app_list.clone().upcast()]);
        self.app_scroll.vadjustment().set_value(0.);
        if let Some(first) = self.first_selectable_app_row() {
            self.app_list.select_row(Some(&first));
        }
        self.update_preview();
    }

    pub(super) fn activate_result(daemon: &Rc<RefCell<Self>>, item: LauncherItem) {
        let Ok(mut state) = daemon.try_borrow_mut() else {
            return;
        };
        if item.kind == ItemKind::PowerAction {
            // Keep the layer-shell keyboard grab. An explicit second action
            // in the preview is required, with Cancel focused by default.
            state.confirm_power(item);
            return;
        }
        state.run_result(&item);
    }

    fn run_result(&mut self, item: &LauncherItem) {
        if !item.keeps_launcher_open() {
            self.hide(false);
        }
        let result = if item.kind == ItemKind::Application {
            let result = self.current_app(item).and_then(launch_item);
            if result.is_ok() && self.search.engine.config.history {
                self.search.engine.usage.record(&self.paths, &item.id);
            }
            result
        } else {
            cancel_pending_focus();
            spawn_item(item)
        };
        if let Err(err) = result {
            eprintln!("[kanso-launcher] {err}");
        } else if matches!(item.action, LaunchAction::CopyText { .. }) {
            self.show_copied();
        }
    }

    fn show_copied(&self) {
        self.focus_search_without_selecting();
        let Some(button) = self.search.copy_button.upgrade() else {
            return;
        };
        let Some(label) = button.label() else { return };
        if label == "Copied" {
            return;
        }
        button.set_label("Copied");
        // A new query or selection gets a new preview. Never relabel its button.
        let original = button.downgrade();
        glib::timeout_add_local_once(Duration::from_secs(1), move || {
            if let Some(button) = original.upgrade() {
                button.set_label(&label);
            }
        });
    }

    fn confirm_power(&self, item: LauncherItem) {
        let pane = &self.search;
        pane.clear_preview();
        pane.label(&format!("{} now?", item.title), "kanso-subtitle");
        if matches!(&item.action,LaunchAction::SessionPower{verb} if matches!(verb.as_str(),"logout"|"shutdown"|"reboot"))
        {
            pane.label("Unsaved changes may be lost.", "kanso-body ku-muted");
        }
        let weak = self.self_weak.clone();
        let cancel = pane.button("Cancel", Action::Secondary, false, move || {
            if let Some(d) = weak.upgrade() {
                let state = d.borrow();
                state.update_preview();
                state.focus_search_without_selecting();
            }
        });
        let weak = self.self_weak.clone();
        let label = item.title.clone();
        pane.button(&label, Action::Destructive, false, move || {
            if let Some(d) = weak.upgrade() {
                d.borrow_mut().run_result(&item);
            }
        });
        pane.preview.show_all();
        cancel.grab_focus();
    }

    pub(super) fn update_preview(&self) {
        if !self.showing_search_results {
            return;
        }
        let pane = &self.search;
        pane.clear_preview();
        if let Some(item) = self.selected_app_item() {
            let image = pane
                .icons
                .borrow_mut()
                .image_for(item.icon.as_deref(), IconTheme::default().as_ref());
            image.set_halign(Align::Start);
            pane.preview.pack_start(&image, false, false, 0);
            if item.kind == ItemKind::Color {
                if let Some(hex) = self
                    .displayed_rows
                    .iter()
                    .flatten()
                    .next()
                    .map(|i| &i.title)
                {
                    if let Ok(rgba) = gtk::gdk::RGBA::parse(hex) {
                        let swatch = gtk::DrawingArea::new();
                        swatch.set_height_request(44);
                        swatch.connect_draw(move |_, cr| {
                            cr.set_source_rgba(rgba.red(), rgba.green(), rgba.blue(), rgba.alpha());
                            let _ = cr.paint();
                            glib::Propagation::Stop
                        });
                        pane.preview.pack_start(&swatch, false, false, 0);
                    }
                }
            }
            pane.label(&item.title, "kanso-subtitle");
            if let Some(text) = item
                .subtitle
                .as_deref()
                .filter(|_| !matches!(item.action, LaunchAction::CopyText { .. }))
            {
                pane.label(text, "kanso-body ku-muted");
            }
            if let LaunchAction::OpenPath { path } = &item.action {
                self.file_details(path.clone(), &image);
            }
            let label = match item.kind {
                ItemKind::Setting => "Open setting",
                ItemKind::Window => "Switch to window",
                ItemKind::Web if matches!(item.action, LaunchAction::CopyAndOpen { .. }) => {
                    "Copy prompt and open"
                }
                ItemKind::Web => "Open in browser",
                ItemKind::Command => "Run command",
                ItemKind::PowerAction => "Review action",
                ItemKind::SystemAction => &item.title,
                _ if matches!(item.action, LaunchAction::CopyText { .. }) => {
                    item.subtitle.as_deref().unwrap_or("Copy")
                }
                _ => "Open",
            };
            let weak = self.self_weak.clone();
            let primary = item.clone();
            let primary_button = pane.button(label, Action::Primary, false, move || {
                if let Some(d) = weak.upgrade() {
                    Self::activate_result(&d, primary.clone())
                }
            });
            if matches!(item.action, LaunchAction::CopyText { .. }) {
                pane.copy_button.set(Some(&primary_button));
            } else if item.kind == ItemKind::Application {
                self.app_actions(&item);
            } else if let LaunchAction::OpenPath { path } = item.action {
                let weak = self.self_weak.clone();
                let reveal = path.clone();
                pane.button("Show in Thunar", Action::Secondary, true, move || {
                    if let Some(d) = weak.upgrade() {
                        d.borrow_mut().hide(false);
                        reveal_in_thunar(reveal.clone());
                    }
                });
                let weak = self.self_weak.clone();
                let copy = pane.button("Copy path", Action::Quiet, false, move || {
                    if let Some(d) = weak.upgrade() {
                        gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD)
                            .set_text(&path.to_string_lossy());
                        d.borrow().show_copied();
                    }
                });
                pane.copy_button.set(Some(&copy));
            }
        } else if self.search.browser.is_none() {
            pane.label("Launcher Search", "kanso-subtitle");
            let weak = self.self_weak.clone();
            pane.button("Edit search shortcuts", Action::Quiet, false, move || {
                if let Some(d) = weak.upgrade() {
                    d.borrow_mut().hide(false);
                    let _ = spawn_detached(
                        &[
                            "kanso-settings".into(),
                            "--page".into(),
                            "launcher#shortcuts".into(),
                        ],
                        None,
                    );
                }
            });
        }
        if self.search.ordinary {
            if let Some(alias) = pane.engine.config.files.first() {
                let entry = self.search_entry.clone();
                let query = format!("{alias} {}", entry.text().trim());
                let files = pane.button("Search files", Action::Quiet, false, move || {
                    entry.set_text(&query);
                    entry.grab_focus_without_selecting();
                    entry.set_position(-1);
                });
                pane.preview
                    .set_child_packing(&files, true, true, 0, gtk::PackType::End);
                files.set_valign(Align::End);
            }
        }
        if let Some(browser) = pane.browser.clone() {
            let weak = self.self_weak.clone();
            pane.button("Open in browser", Action::Secondary, true, move || {
                if let Some(d) = weak.upgrade() {
                    Self::activate_result(&d, browser.clone())
                }
            });
        }
        pane.preview.show_all();
    }

    fn app_actions(&self, item: &LauncherItem) {
        let pane = &self.search;
        let pinned = is_pinned(&self.config.pinned_items, &item.id);
        let weak = self.self_weak.clone();
        let app_id = item.id.clone();
        let pin = pane.button(
            if pinned {
                "Unpin from Start"
            } else {
                "Pin to Start"
            },
            Action::Quiet,
            false,
            move || {
                if let Some(d) = weak.upgrade() {
                    let mut s = d.borrow_mut();
                    if pinned {
                        s.unpin_app_and_save(&app_id)
                    } else {
                        s.pin_app_and_save(&app_id)
                    }
                }
            },
        );
        let current = pin.downgrade();
        let app = item.clone();
        let weak = self.self_weak.clone();
        glib::MainContext::default().spawn_local(async move {
            let app_id = app.id.clone();
            let Ok(actions) = gio::spawn_blocking(move || desktop_actions(&app)).await else {
                return;
            };
            let Some(d) = weak.upgrade() else { return };
            let Ok(state) = d.try_borrow() else { return };
            if current.upgrade().is_none_or(|b| b.parent().is_none())
                || !state.showing_search_results
                || state.selected_app_item().is_none_or(|i| i.id != app_id)
            {
                return;
            }
            let pane = &state.search;
            for (id, name) in actions.into_iter().take(4) {
                let weak = weak.clone();
                let item = state.index.find_item_by_id(&app_id).cloned();
                pane.button(&name, Action::Secondary, is_new_window(&id), move || {
                    if let Some(d) = weak.upgrade() {
                        if let Some(action) =
                            item.as_ref().and_then(|i| resolve_desktop_action(i, &id))
                        {
                            d.borrow_mut().hide(false);
                            let _ = spawn_item(&action);
                        }
                    }
                });
            }
            pane.preview.show_all();
        });
    }

    fn file_details(&self, path: PathBuf, image: &Image) {
        let details = self.search.label("", "kanso-caption ku-muted");
        let label = details.downgrade();
        let image = image.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let file = GioFile::for_path(path);
            let Ok(info) = file
                .query_info_future(
                    "standard::type,standard::size,standard::content-type,time::modified",
                    gio::FileQueryInfoFlags::NONE,
                    glib::Priority::DEFAULT,
                )
                .await
            else {
                return;
            };
            let Some(label) = label.upgrade() else { return };
            let time =
                glib::DateTime::from_unix_local(info.attribute_uint64("time::modified") as i64)
                    .and_then(|d| d.format("%x %H:%M"))
                    .unwrap_or_default();
            let regular = info.file_type() == gio::FileType::Regular;
            let size = if regular {
                format!("{}  ·  ", glib::format_size(info.size().max(0) as u64))
            } else {
                String::new()
            };
            label.set_text(&format!("{size}Modified {time}"));
            if regular
                && info.size() <= 16 * 1024 * 1024
                && info.content_type().is_some_and(|ty| {
                    matches!(ty.as_str(), "image/png" | "image/jpeg" | "image/webp")
                })
            {
                if let Ok(stream) = file.read_future(glib::Priority::DEFAULT).await {
                    if let Ok(pixbuf) = gtk::gdk_pixbuf::Pixbuf::from_stream_at_scale_future(
                        &stream, 160, 112, true,
                    )
                    .await
                    {
                        if let Some(image) = image.upgrade() {
                            image.set_from_pixbuf(Some(&pixbuf));
                        }
                    }
                }
            }
        });
    }
}

fn reveal_in_thunar(path: PathBuf) {
    use glib::variant::ToVariant;
    glib::MainContext::default().spawn_local(async move {
        let uri = GioFile::for_path(&path).uri().to_string();
        let args = (vec![uri], String::new()).to_variant();
        if let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await {
            if bus
                .call_future(
                    Some("org.freedesktop.FileManager1"),
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1",
                    "ShowItems",
                    Some(&args),
                    None,
                    gio::DBusCallFlags::NONE,
                    2000,
                )
                .await
                .is_ok()
            {
                return;
            }
        }
        if let Some(parent) = path.parent() {
            let _ = spawn_detached(
                &["thunar".into(), parent.to_string_lossy().into_owned()],
                None,
            );
        }
    });
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn launcher_search_preview_shortcuts_and_cancellation() {
    ui::foundation::assert_isolated_session();
    gtk::init().unwrap();
    gtk::Settings::default()
        .unwrap()
        .set_gtk_enable_animations(false);
    let tmp = tempfile::tempdir().unwrap();
    let paths = KansoLauncherPaths::new(Some(tmp.path().to_path_buf()));
    let apps = paths.data_home().join("applications");
    fs::create_dir_all(&apps).unwrap();
    fs::write(apps.join("editor.desktop"),"[Desktop Entry]\nType=Application\nName=Editor\nExec=true\nActions=new-window;\n\n[Desktop Action new-window]\nName=New window\nExec=true\n").unwrap();
    fs::write(tmp.path().join("project-notes.txt"), "test").unwrap();
    let mut cfg = SearchConfig::default();
    cfg.save(&paths.kanso_config_dir()).unwrap();
    let daemon = LauncherDaemon::new(paths.clone());
    let entry = daemon.borrow().search_entry.clone();
    let pump = |millis| {
        let end = Instant::now() + Duration::from_millis(millis);
        while Instant::now() < end {
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
            thread::sleep(Duration::from_millis(2));
        }
    };
    let selected = || daemon.borrow().selected_app_item().unwrap();
    let buttons = || {
        daemon
            .borrow()
            .search
            .buttons()
            .filter_map(|w| w.downcast::<Button>().ok()?.label())
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
    };
    let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
    let click_copy = |label: &str| {
        let button = daemon
            .borrow()
            .search
            .buttons()
            .filter_map(|w| w.downcast::<Button>().ok())
            .find(|b| b.label().as_deref() == Some(label))
            .unwrap();
        let query = entry.text();
        let before = selected();
        button.grab_focus();
        button.emit_clicked();
        pump(40);
        assert!(daemon.borrow().visible);
        assert_eq!(entry.text(), query);
        assert_eq!(selected(), before);
        assert_eq!(button.label().as_deref(), Some("Copied"));
        assert_eq!(
            daemon.borrow().window.focused_widget(),
            Some(entry.clone().upcast())
        );
    };
    daemon.borrow_mut().show(None, None, None);
    pump(75);
    let original = daemon.borrow().window.size();
    entry.set_text("ed");
    entry.set_text("edit");
    pump(100);
    assert_eq!(
        daemon.borrow().search.stack.visible_child_name().as_deref(),
        Some("preview")
    );
    assert_eq!(selected().id, "editor.desktop");
    assert_eq!(buttons().iter().filter(|s| *s == "New window").count(), 1);
    assert!(buttons().contains(&"Pin to Start".to_string()));
    entry.set_text("refresh rate");
    assert_eq!(selected().id, "settings:displays#display");
    entry.set_text("time zone");
    assert_eq!(selected().id, "settings:time#system");
    entry.set_text("tr jp おはよう");
    assert!(matches!(selected().action,LaunchAction::OpenUrl{url} if url.contains("tl=ja")));
    entry.set_text("f project-notes");
    entry.set_text("!yt quick test");
    pump(210);
    assert!(matches!(selected().action,LaunchAction::OpenUrl{url} if url.contains("quick%20test")));
    cfg.files = vec!["find".into(), "ff".into()];
    cfg.save(&paths.kanso_config_dir()).unwrap();
    pump(350);
    assert_eq!(daemon.borrow().search.engine.config.files, ["find", "ff"]);
    entry.set_text("f project-notes");
    assert!(daemon.borrow().selected_app_item().is_none());
    entry.set_text("ff project-notes");
    pump(300);
    assert_eq!(selected().title, "project-notes.txt");
    click_copy("Copy path");
    assert_eq!(
        clipboard.wait_for_text().as_deref(),
        tmp.path().join("project-notes.txt").to_str()
    );
    entry.set_text("#3b82f6");
    daemon.borrow().move_app_selection(1);
    click_copy("Copy RGB");
    assert_eq!(
        clipboard.wait_for_text().as_deref(),
        Some("rgb(59, 130, 246)")
    );
    entry.set_text("reboot");
    assert_eq!(selected().kind, ItemKind::PowerAction);
    // Exercise the confirmation without activating either power command.
    daemon.borrow().confirm_power(selected());
    let cancel = daemon
        .borrow()
        .window
        .focused_widget()
        .unwrap()
        .downcast::<Button>()
        .unwrap();
    assert_eq!(cancel.label().as_deref(), Some("Cancel"));
    cancel.emit_clicked();
    assert!(daemon.borrow().visible);
    entry.set_text("128 * 1024");
    pump(50);
    assert_eq!(daemon.borrow().window.size(), original);
    entry.emit_activate();
    pump(40);
    assert!(daemon.borrow().visible);
    assert_eq!(entry.text(), "128 * 1024");
    assert_eq!(clipboard.wait_for_text().as_deref(), Some("131072"));
    assert!(buttons().contains(&"Copied".to_string()));
    pump(1050);
    click_copy("Copy answer");
    entry.set_text("72f to c");
    let converted = selected().title;
    entry.emit_activate();
    assert!(daemon.borrow().visible);
    assert_eq!(
        clipboard.wait_for_text().as_deref(),
        Some(converted.as_str())
    );
    entry.set_text("time Tokyo");
    pump(300);
    click_copy("Copy time");
    assert_eq!(
        clipboard.wait_for_text().as_deref(),
        Some(selected().title.as_str())
    );
    daemon.borrow_mut().hide(false);
    pump(40);
    assert!(!daemon.borrow().visible);
    assert_eq!(
        daemon.borrow().search.stack.visible_child_name().as_deref(),
        Some("pinned")
    );
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn dragging_search_result_to_pinned_resets_search() {
    ui::foundation::assert_isolated_session();
    gtk::init().unwrap();
    gtk::Settings::default()
        .unwrap()
        .set_gtk_enable_animations(false);
    let tmp = tempfile::tempdir().unwrap();
    let paths = KansoLauncherPaths::new(Some(tmp.path().to_path_buf()));
    let apps = paths.data_home().join("applications");
    fs::create_dir_all(&apps).unwrap();
    fs::write(
        apps.join("unity-hub.desktop"),
        "[Desktop Entry]\nType=Application\nName=Unity Hub\nExec=true\nIcon=applications-development\n",
    )
    .unwrap();
    fs::write(
        apps.join("alpha.desktop"),
        "[Desktop Entry]\nType=Application\nName=Alpha Browser\nExec=true\nIcon=applications-internet\n",
    )
    .unwrap();
    let mut cfg = LauncherConfig {
        pinned_initialized: true,
        ..LauncherConfig::default()
    };
    cfg.pinned_items = vec![PinnedAppEntry {
        desktop_id: "alpha.desktop".to_string(),
        size: PinnedTileSize::Big,
        grid_col: 0,
        grid_row: 0,
        free_x: 12,
        free_y: 14,
    }];
    save_launcher_config(&paths, &cfg).unwrap();

    let daemon = LauncherDaemon::new(paths);
    let entry = daemon.borrow().search_entry.clone();
    let pump = |millis| {
        let end = Instant::now() + Duration::from_millis(millis);
        while Instant::now() < end {
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
            thread::sleep(Duration::from_millis(2));
        }
    };

    daemon.borrow_mut().show(None, None, None);
    pump(75);

    entry.set_text("uni");
    pump(40);
    assert!(daemon.borrow().showing_search_results);
    assert_eq!(
        daemon.borrow().search.stack.visible_child_name().as_deref(),
        Some("preview")
    );

    let (row_idx, apps_rect, pinned_rect) = {
        let st = daemon.borrow();
        let idx = st
            .displayed_rows
            .iter()
            .position(|row| {
                row.as_ref()
                    .is_some_and(|item| item.id == "unity-hub.desktop")
            })
            .expect("Unity Hub search row") as i32;
        let (apps_rect, pinned_rect) = st.pane_rects();
        (idx, apps_rect, pinned_rect)
    };
    let start_x = f64::from(apps_rect.x) + 40.0;
    let start_y = f64::from(apps_rect.y) + 60.0;
    let cancel_x = f64::from(apps_rect.x) + 70.0;
    let cancel_y = f64::from(apps_rect.y) + 90.0;

    // Dragging a matching app reveals Pinned, and releasing back over Apps keeps search active.
    {
        let mut st = daemon.borrow_mut();
        assert!(st.begin_app_list_pointer_press(row_idx, start_x, start_y));
        assert!(st.handle_app_list_pointer_motion(cancel_x, cancel_y));
        assert_eq!(
            st.search.stack.visible_child_name().as_deref(),
            Some("pinned")
        );
        assert!(st.finish_app_list_pointer_release(cancel_x, cancel_y));
        assert!(st.showing_search_results);
        assert_eq!(st.search_entry.text(), "uni");
        assert_eq!(
            st.search.stack.visible_child_name().as_deref(),
            Some("preview")
        );
        assert!(!is_pinned(&st.config.pinned_items, "unity-hub.desktop"));
    }

    // Dropping the matching app onto Pinned pins it and resets search back to browse mode.
    let drop_x = f64::from(pinned_rect.x) + (f64::from(pinned_rect.width) * 0.5).max(80.0);
    let drop_y = f64::from(pinned_rect.y) + (f64::from(pinned_rect.height) * 0.5).max(80.0);
    {
        let mut st = daemon.borrow_mut();
        assert!(st.begin_app_list_pointer_press(row_idx, start_x, start_y));
        assert!(st.handle_app_list_pointer_motion(drop_x, drop_y));
        assert_eq!(
            st.search.stack.visible_child_name().as_deref(),
            Some("pinned")
        );
    }
    pump(20);
    let (pinned_drop_x, pinned_drop_y) = {
        let (_, rect) = daemon.borrow().pane_rects();
        (
            f64::from(rect.x) + f64::from(rect.width) * 0.5,
            f64::from(rect.y) + f64::from(rect.height) * 0.5,
        )
    };
    {
        let mut st = daemon.borrow_mut();
        assert!(st.handle_app_list_pointer_motion(pinned_drop_x, pinned_drop_y));
        assert!(st.finish_app_list_pointer_release(pinned_drop_x, pinned_drop_y));
        assert!(is_pinned(&st.config.pinned_items, "unity-hub.desktop"));
        assert!(!st.showing_search_results);
        assert_eq!(st.search_entry.text(), "");
        assert_eq!(
            st.search.stack.visible_child_name().as_deref(),
            Some("pinned")
        );
        assert!(st.search.apps_header.is_visible());
        assert_eq!(
            st.window.focused_widget(),
            Some(st.search_entry.clone().upcast())
        );
        assert!(st
            .displayed_rows
            .iter()
            .flatten()
            .any(|item| item.id == "alpha.desktop"));
        st.hide_immediately();
    }
}
