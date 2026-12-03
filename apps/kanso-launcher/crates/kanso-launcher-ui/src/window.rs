use crate::launch::{launch_item, spawn_detached};
use crate::layer_shell::{self, Edge, KeyboardMode};
use crate::style::{create_provider, reload_provider};
use gtk::cairo::Operator;
use gtk::gdk::keys::constants as keys;
use gtk::gdk::{Display, EventMask, Monitor, Screen};
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::pango::EllipsizeMode;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, CssProvider, IconLookupFlags, IconTheme, Image, Label, ListBox,
    ListBoxRow, Orientation, PolicyType, Popover, PopoverConstraint, PositionType, ReliefStyle,
    ScrolledWindow, SearchEntry, SelectionMode, Separator, Window, WindowType,
};
use kanso_launcher_core::category::{CategoryDescriptor, CategoryId};
use kanso_launcher_core::config::{load_launcher_config, LauncherConfig};
use kanso_launcher_core::desktop::fingerprint_app_dirs;
use kanso_launcher_core::ipc::{IpcRequest, IpcResponse};
use kanso_launcher_core::model::LauncherItem;
use kanso_launcher_core::paths::KansoLauncherPaths;
use kanso_launcher_core::power::{
    default_power_actions, resolve_power_command, settings_command, PowerActionDescriptor,
};
use kanso_launcher_core::provider::LauncherIndex;
use kanso_launcher_core::taskbar::{load_taskbar_hints, resolve_anchor_geometry, AnchorGeometry};
use std::cell::RefCell;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Suppresses immediate re-open when clicking the taskbar Start button triggers
/// focus-out slightly before `sfwbar` sends `kanso-launcher toggle`.
const FOCUS_OUT_TOGGLE_DEBOUNCE: Duration = Duration::from_millis(220);

struct LauncherDaemon {
    paths: KansoLauncherPaths,
    config: LauncherConfig,
    anchor: AnchorGeometry,
    index: LauncherIndex,
    apps_fingerprint: u64,
    active_category: CategoryId,
    /// Maps each `app_list` row index 1:1 (`None` for section headers / empty state).
    displayed_rows: Vec<Option<LauncherItem>>,
    visible: bool,
    last_focus_auto_hide: Option<Instant>,
    rebuilding_categories: bool,

    provider: CssProvider,
    backdrop: Window,
    window: Window,
    frame: GtkBox,
    search_entry: SearchEntry,
    sidebar_box: GtkBox,
    action_rail: GtkBox,
    settings_btn: Button,
    power_btn: Button,
    power_popover: Popover,
    category_list: ListBox,
    app_list: ListBox,
    app_scroll: ScrolledWindow,
}

impl LauncherDaemon {
    fn new(paths: KansoLauncherPaths) -> Rc<RefCell<Self>> {
        let config = load_launcher_config(&paths);
        let hints = load_taskbar_hints(&paths);
        let anchor = resolve_anchor_geometry(&config, &hints);
        let app_dirs = paths.application_dirs();
        let apps_fingerprint = fingerprint_app_dirs(&app_dirs);
        let index = LauncherIndex::build(&app_dirs, &config);

        let provider = create_provider(&paths, &anchor);
        let layer_supported = layer_shell::is_supported();

        // Transparent backdrop window covering the usable desktop area (exclusive_zone=0
        // leaves the taskbar itself clickable) for crisp click-outside-to-dismiss.
        let backdrop = Window::new(WindowType::Toplevel);
        backdrop.set_title("kanso-launcher-backdrop");
        backdrop.set_decorated(false);
        backdrop.set_resizable(false);
        backdrop.set_skip_taskbar_hint(true);
        backdrop.set_skip_pager_hint(true);
        backdrop.set_accept_focus(false);
        backdrop.set_app_paintable(true);
        backdrop
            .style_context()
            .add_class("kanso-launcher-backdrop");
        apply_rgba_visual(&backdrop);
        backdrop.add_events(EventMask::BUTTON_PRESS_MASK);
        backdrop.connect_draw(|_, cr| {
            cr.set_operator(Operator::Source);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            let _ = cr.paint();
            glib::Propagation::Stop
        });

        if layer_supported {
            layer_shell::init_for_window(&backdrop);
            layer_shell::set_namespace(&backdrop, "kanso-launcher-backdrop");
            layer_shell::set_layer(&backdrop, layer_shell::surface_layer_to_layer(anchor.layer));
            layer_shell::set_exclusive_zone(&backdrop, 0);
            layer_shell::set_keyboard_mode(&backdrop, KeyboardMode::None);
            layer_shell::set_anchor(&backdrop, Edge::Left, true);
            layer_shell::set_anchor(&backdrop, Edge::Right, true);
            layer_shell::set_anchor(&backdrop, Edge::Top, true);
            layer_shell::set_anchor(&backdrop, Edge::Bottom, true);
        }

        // Main Start Menu layer-shell surface.
        let window = Window::new(WindowType::Toplevel);
        window.set_title("Kanso Launcher");
        window.set_decorated(false);
        window.set_resizable(false);
        window.set_skip_taskbar_hint(true);
        window.set_skip_pager_hint(true);
        window.set_app_paintable(true);
        window.style_context().add_class("kanso-launcher-window");
        apply_rgba_visual(&window);
        window.connect_draw(|_, cr| {
            cr.save().ok();
            cr.set_operator(Operator::Source);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            let _ = cr.paint();
            cr.restore().ok();
            glib::Propagation::Proceed
        });
        window.set_size_request(config.width_px, config.height_px);

        if layer_supported {
            layer_shell::init_for_window(&window);
            layer_shell::set_namespace(&window, "kanso-launcher");
            layer_shell::apply_anchor_geometry(&window, &anchor);
            layer_shell::set_keyboard_mode(&window, KeyboardMode::Exclusive);
        }

        // Vertical launcher shell: top search section + two-pane body (Categories | Apps).
        // Future footer (power/user controls) slots cleanly at the bottom of `frame`.
        let frame = GtkBox::new(Orientation::Vertical, 0);
        frame.style_context().add_class("kanso-launcher-frame");
        frame.set_size_request(config.width_px, config.height_px);

        // Top search bar (always focused on open so the user can type immediately)
        let search_bar = GtkBox::new(Orientation::Horizontal, 0);
        search_bar.style_context().add_class("kanso-search-bar");

        let search_entry = SearchEntry::new();
        search_entry.set_placeholder_text(Some("Search apps..."));
        search_entry.set_hexpand(true);
        search_entry.style_context().add_class("kanso-search-entry");
        search_bar.pack_start(&search_entry, true, true, 0);
        frame.pack_start(&search_bar, false, false, 0);

        // Main two-pane body below the search bar
        let body = GtkBox::new(Orientation::Horizontal, 0);
        body.set_hexpand(true);
        body.set_vexpand(true);

        // Left pane: Categories (explicit hexpand=false prevents child label expansion
        // from bubbling up and stealing width from the right apps column).
        let sidebar_box = GtkBox::new(Orientation::Vertical, 0);
        sidebar_box
            .style_context()
            .add_class("kanso-launcher-sidebar");
        sidebar_box.set_hexpand(false);
        sidebar_box.set_size_request(config.sidebar_width_px, -1);

        let cat_scroll = ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        cat_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        cat_scroll.set_overlay_scrolling(false);
        cat_scroll.set_hexpand(false);
        cat_scroll.set_vexpand(true);
        cat_scroll.style_context().add_class("kanso-scroll");

        let category_list = ListBox::new();
        category_list.set_selection_mode(SelectionMode::Single);
        category_list.set_activate_on_single_click(false);
        category_list
            .style_context()
            .add_class("kanso-category-list");
        cat_scroll.add(&category_list);
        sidebar_box.pack_start(&cat_scroll, true, true, 0);

        // Right pane: Apps vertical list
        let content_box = GtkBox::new(Orientation::Vertical, 0);
        content_box.set_hexpand(true);
        content_box.set_vexpand(true);
        content_box
            .style_context()
            .add_class("kanso-launcher-content");

        let app_scroll = ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        app_scroll.set_policy(PolicyType::Never, PolicyType::Always);
        app_scroll.set_overlay_scrolling(false);
        app_scroll.set_hexpand(true);
        app_scroll.set_vexpand(true);
        app_scroll.style_context().add_class("kanso-scroll");

        let app_list = ListBox::new();
        app_list.set_selection_mode(SelectionMode::Single);
        app_list.set_activate_on_single_click(true);
        app_list.style_context().add_class("kanso-app-list");
        app_scroll.add(&app_list);
        content_box.pack_start(&app_scroll, true, true, 0);

        // Left utility rail: bottom-aligned Settings + Power controls (Windows 10 rail style)
        let action_rail = GtkBox::new(Orientation::Vertical, 6);
        action_rail.style_context().add_class("kanso-action-rail");
        action_rail.set_hexpand(false);
        action_rail.set_vexpand(true);
        action_rail.set_size_request(config.action_rail_width_px, -1);

        let settings_btn = build_rail_button("emblem-system-symbolic", "Kanso Settings");
        let power_btn = build_rail_button("system-shutdown-symbolic", "Power");

        action_rail.pack_end(&power_btn, false, false, 0);
        action_rail.pack_end(&settings_btn, false, false, 0);

        let power_popover = Popover::new(Some(&power_btn));
        power_popover.set_position(PositionType::Right);
        power_popover.set_constrain_to(PopoverConstraint::Window);
        power_popover.set_modal(true);
        power_popover
            .style_context()
            .add_class("kanso-power-popover");

        body.pack_start(&action_rail, false, true, 0);
        body.pack_start(&sidebar_box, false, true, 0);
        body.pack_start(&content_box, true, true, 0);
        frame.pack_start(&body, true, true, 0);
        window.add(&frame);

        let daemon = Rc::new(RefCell::new(Self {
            paths,
            config,
            anchor,
            index,
            apps_fingerprint,
            active_category: CategoryId::All,
            displayed_rows: Vec::new(),
            visible: false,
            last_focus_auto_hide: None,
            rebuilding_categories: false,
            provider,
            backdrop,
            window,
            frame,
            search_entry,
            sidebar_box,
            action_rail,
            settings_btn,
            power_btn,
            power_popover,
            category_list,
            app_list,
            app_scroll,
        }));

        Self::populate_power_menu(&daemon);
        Self::connect_signals(&daemon);
        daemon.borrow_mut().populate_categories(&CategoryId::All);

        daemon
    }

    fn populate_power_menu(daemon: &Rc<RefCell<Self>>) {
        let menu_box = GtkBox::new(Orientation::Vertical, 2);
        menu_box.style_context().add_class("kanso-power-menu");

        for action in default_power_actions() {
            if action.separator_before {
                let sep = Separator::new(Orientation::Horizontal);
                sep.style_context().add_class("kanso-power-sep");
                menu_box.pack_start(&sep, false, false, 0);
            }

            let btn = build_power_menu_button(&action);
            let daemon_ref = Rc::clone(daemon);
            let verb = action.kind.verb().to_string();
            btn.connect_clicked(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.power_popover.popdown();
                    state.hide(false);
                }
                if let Some(argv) = resolve_power_command(&verb) {
                    if let Err(err) = spawn_detached(&argv, None) {
                        eprintln!("[kanso-launcher] {err}");
                    }
                }
            });
            menu_box.pack_start(&btn, false, false, 0);
        }

        menu_box.show_all();
        daemon.borrow().power_popover.add(&menu_box);
    }

    fn connect_signals(daemon: &Rc<RefCell<Self>>) {
        let d = daemon.borrow();

        // Clicking outside on the transparent backdrop closes the launcher cleanly.
        {
            let daemon_ref = Rc::clone(daemon);
            d.backdrop.connect_button_press_event(move |_, _| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.hide(false);
                }
                glib::Propagation::Stop
            });
        }

        // Prevent close button / WM delete from destroying the resident daemon window.
        {
            let daemon_ref = Rc::clone(daemon);
            d.window.connect_delete_event(move |_, _| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.hide(false);
                }
                glib::Propagation::Stop
            });
        }

        // Secondary dismissal when another window steals focus (e.g., clicking a taskbar app).
        {
            let daemon_ref = Rc::clone(daemon);
            d.window.connect_focus_out_event(move |_, _| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if state.visible {
                        state.hide(true);
                    }
                }
                glib::Propagation::Proceed
            });
        }

        // Live search filtering as the user types in the search bar.
        {
            let daemon_ref = Rc::clone(daemon);
            d.search_entry.connect_search_changed(move |entry| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    let query = entry.text().to_string();
                    state.apply_search_query(&query);
                }
            });
        }

        // Pressing Enter in the search bar immediately launches the selected app.
        {
            let daemon_ref = Rc::clone(daemon);
            d.search_entry.connect_activate(move |_| {
                let item = {
                    let Ok(state) = daemon_ref.try_borrow() else {
                        return;
                    };
                    state.selected_app_item()
                };
                if let Some(item) = item {
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        state.hide(false);
                    }
                    if let Err(err) = launch_item(&item) {
                        eprintln!("[kanso-launcher] {err}");
                    }
                }
            });
        }

        // Category selection immediately clears any active search and shows that category.
        {
            let daemon_ref = Rc::clone(daemon);
            d.category_list.connect_row_selected(move |_, row| {
                let Some(row) = row else {
                    return;
                };
                let idx = row.index();
                if idx < 0 {
                    return;
                }
                let Ok(mut state) = daemon_ref.try_borrow_mut() else {
                    return;
                };
                if state.rebuilding_categories {
                    return;
                }
                if !state.search_entry.text().is_empty() {
                    state.search_entry.set_text("");
                }
                if let Some(cat) = state.index.categories.get(idx as usize).cloned() {
                    state.select_category(&cat.id);
                }
            });
        }

        // Pressing Enter on a category jumps focus directly into the apps list.
        {
            let daemon_ref = Rc::clone(daemon);
            d.category_list.connect_row_activated(move |_, _| {
                if let Ok(state) = daemon_ref.try_borrow() {
                    state.focus_app_list();
                }
            });
        }

        // Clicking or pressing Enter/Space on an app launches it detached and hides the menu.
        {
            let daemon_ref = Rc::clone(daemon);
            d.app_list.connect_row_activated(move |_, row| {
                let idx = row.index();
                if idx < 0 {
                    return;
                }
                let item = {
                    let Ok(state) = daemon_ref.try_borrow() else {
                        return;
                    };
                    state
                        .displayed_rows
                        .get(idx as usize)
                        .and_then(|entry| entry.clone())
                };
                if let Some(item) = item {
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        state.hide(false);
                    }
                    if let Err(err) = launch_item(&item) {
                        eprintln!("[kanso-launcher] {err}");
                    }
                }
            });
        }

        // Right utility rail: Settings button launches Kanso Settings detached.
        {
            let daemon_ref = Rc::clone(daemon);
            d.settings_btn.connect_clicked(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.power_popover.popdown();
                    state.hide(false);
                }
                let argv = settings_command();
                if let Err(err) = spawn_detached(&argv, None) {
                    eprintln!("[kanso-launcher] {err}");
                }
            });
        }

        // Right utility rail: Power button toggles the Acrylic power context menu.
        {
            let daemon_ref = Rc::clone(daemon);
            d.power_btn.connect_clicked(move |_| {
                if let Ok(state) = daemon_ref.try_borrow() {
                    if state.power_popover.is_visible() {
                        state.power_popover.popdown();
                    } else {
                        state.power_btn.style_context().add_class("active");
                        state.power_popover.popup();
                    }
                }
            });
        }

        // Sync active button styling and return keyboard focus when power menu closes.
        {
            let daemon_ref = Rc::clone(daemon);
            d.power_popover.connect_closed(move |_| {
                if let Ok(state) = daemon_ref.try_borrow() {
                    state.power_btn.style_context().remove_class("active");
                    if state.visible {
                        state.focus_search();
                    }
                }
            });
        }

        // Keyboard navigation:
        // - Esc closes open power popover first, otherwise closes the launcher.
        // - Up/Down while in search bar navigate the app list without leaving search focus.
        // - Tab cycles Search -> Categories -> Apps -> Search.
        // - Left/Right switch between Categories and Apps when not typing in search.
        {
            let daemon_ref = Rc::clone(daemon);
            d.window.connect_key_press_event(move |_, ev| {
                let key = ev.keyval();
                if key == keys::Escape {
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        if state.power_popover.is_visible() {
                            state.power_popover.popdown();
                        } else {
                            state.hide(false);
                        }
                    }
                    return glib::Propagation::Stop;
                }

                let Ok(state) = daemon_ref.try_borrow() else {
                    return glib::Propagation::Proceed;
                };
                let focus_in_search = state.search_entry.has_focus();
                let focus_in_categories = state
                    .window
                    .focused_widget()
                    .is_some_and(|w| w.is_ancestor(&state.category_list));

                if focus_in_search {
                    if key == keys::Down {
                        state.move_app_selection(1);
                        return glib::Propagation::Stop;
                    }
                    if key == keys::Up {
                        state.move_app_selection(-1);
                        return glib::Propagation::Stop;
                    }
                } else {
                    if key == keys::Left && !focus_in_categories {
                        state.focus_category_list();
                        return glib::Propagation::Stop;
                    }
                    if key == keys::Right && focus_in_categories {
                        state.focus_app_list();
                        return glib::Propagation::Stop;
                    }
                }

                if key == keys::Tab || key == keys::ISO_Left_Tab {
                    let backwards = key == keys::ISO_Left_Tab;
                    if focus_in_search {
                        if backwards {
                            state.focus_app_list();
                        } else {
                            state.focus_category_list();
                        }
                    } else if focus_in_categories {
                        if backwards {
                            state.focus_search();
                        } else {
                            state.focus_app_list();
                        }
                    } else if backwards {
                        state.focus_category_list();
                    } else {
                        state.focus_search();
                    }
                    return glib::Propagation::Stop;
                }

                glib::Propagation::Proceed
            });
        }
    }

    fn reload_all(&mut self, force_reindex: bool) {
        self.config = load_launcher_config(&self.paths);
        let hints = load_taskbar_hints(&self.paths);
        self.anchor = resolve_anchor_geometry(&self.config, &hints);

        self.window
            .set_size_request(self.config.width_px, self.config.height_px);
        self.frame
            .set_size_request(self.config.width_px, self.config.height_px);
        self.sidebar_box
            .set_size_request(self.config.sidebar_width_px, -1);
        self.action_rail
            .set_size_request(self.config.action_rail_width_px, -1);

        if layer_shell::is_supported() {
            layer_shell::set_layer(
                &self.backdrop,
                layer_shell::surface_layer_to_layer(self.anchor.layer),
            );
            layer_shell::apply_anchor_geometry(&self.window, &self.anchor);
        }

        reload_provider(&self.provider, &self.paths, &self.anchor);

        let app_dirs = self.paths.application_dirs();
        let fp = fingerprint_app_dirs(&app_dirs);
        if force_reindex || fp != self.apps_fingerprint {
            self.apps_fingerprint = fp;
            self.index = LauncherIndex::build(&app_dirs, &self.config);
        }
    }

    fn show(&mut self, output: Option<&str>, requested_category: Option<&str>, mode: Option<&str>) {
        self.reload_all(false);

        if layer_shell::is_supported() {
            let monitor = output.and_then(find_monitor_by_name);
            layer_shell::set_monitor(&self.backdrop, monitor.as_ref());
            layer_shell::set_monitor(&self.window, monitor.as_ref());
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::Exclusive);
        }

        self.power_popover.popdown();
        self.power_btn.style_context().remove_class("active");

        if !self.search_entry.text().is_empty() {
            self.search_entry.set_text("");
        }

        let target_cat = self
            .index
            .resolve_default_category(requested_category, &self.config);
        self.populate_categories(&target_cat);

        self.visible = true;
        self.last_focus_auto_hide = None;

        // Map backdrop first, then launcher above it so launcher always sits on top.
        self.backdrop.show_all();
        self.window.show_all();
        self.window.present();

        let open_power = mode.is_some_and(|m| m.eq_ignore_ascii_case("power"));
        if open_power {
            let win = self.window.clone();
            let btn = self.power_btn.clone();
            let popover = self.power_popover.clone();
            glib::timeout_add_local_once(Duration::from_millis(50), move || {
                if win.is_visible() {
                    btn.style_context().add_class("active");
                    popover.popup();
                }
            });
        } else {
            self.focus_search();

            // Re-assert focus on the next idle tick after Wayland surface map so typing starts immediately.
            let win = self.window.clone();
            let entry = self.search_entry.clone();
            glib::idle_add_local_once(move || {
                if win.is_visible() {
                    entry.grab_focus();
                }
            });
        }
    }

    fn hide(&mut self, from_focus_out: bool) {
        if !self.visible {
            return;
        }
        self.power_popover.popdown();
        self.power_btn.style_context().remove_class("active");
        self.visible = false;
        if from_focus_out {
            self.last_focus_auto_hide = Some(Instant::now());
        } else {
            self.last_focus_auto_hide = None;
        }
        self.window.hide();
        self.backdrop.hide();
    }

    fn toggle(
        &mut self,
        output: Option<&str>,
        requested_category: Option<&str>,
        mode: Option<&str>,
    ) {
        if self.visible {
            self.hide(false);
            return;
        }
        if let Some(ts) = self.last_focus_auto_hide {
            if ts.elapsed() <= FOCUS_OUT_TOGGLE_DEBOUNCE {
                self.last_focus_auto_hide = None;
                return;
            }
        }
        self.show(output, requested_category, mode);
    }

    fn populate_categories(&mut self, selected: &CategoryId) {
        self.rebuilding_categories = true;
        for child in self.category_list.children() {
            self.category_list.remove(&child);
        }

        let mut selected_row: Option<ListBoxRow> = None;
        for cat in &self.index.categories {
            let row = build_category_row(cat);
            self.category_list.add(&row);
            if &cat.id == selected {
                selected_row = Some(row);
            }
        }
        self.category_list.show_all();

        let target = selected_row.or_else(|| self.category_list.row_at_index(0));
        if let Some(ref row) = target {
            self.category_list.select_row(Some(row));
        }
        self.rebuilding_categories = false;

        self.select_category(selected);
    }

    fn select_category(&mut self, category: &CategoryId) {
        self.active_category = category.clone();
        self.displayed_rows.clear();

        let items = self.index.items_for_category(category);

        for child in self.app_list.children() {
            self.app_list.remove(&child);
        }

        let icon_theme = IconTheme::default();
        if items.is_empty() {
            self.add_empty_row("No applications in this category.");
        } else if matches!(category, CategoryId::All) {
            let sections = self.index.all_apps_sections();
            for (sec_idx, section) in sections.into_iter().enumerate() {
                let header_row = build_section_header_row(&section.title, sec_idx == 0);
                self.app_list.add(&header_row);
                self.displayed_rows.push(None);

                for item in section.items {
                    let row = build_app_row(
                        &item,
                        icon_theme.as_ref(),
                        self.config.icon_size_px,
                        self.config.show_descriptions,
                    );
                    self.app_list.add(&row);
                    self.displayed_rows.push(Some(item));
                }
            }
        } else {
            for item in items {
                let row = build_app_row(
                    item,
                    icon_theme.as_ref(),
                    self.config.icon_size_px,
                    self.config.show_descriptions,
                );
                self.app_list.add(&row);
                self.displayed_rows.push(Some(item.clone()));
            }
        }

        self.app_list.show_all();
        self.app_scroll.vadjustment().set_value(0.0);

        if let Some(first) = self.first_selectable_app_row() {
            self.app_list.select_row(Some(&first));
        }
    }

    fn apply_search_query(&mut self, raw_query: &str) {
        let trimmed = raw_query.trim();
        if trimmed.is_empty() {
            let active = self.active_category.clone();
            self.select_category(&active);
            return;
        }

        self.displayed_rows.clear();
        for child in self.app_list.children() {
            self.app_list.remove(&child);
        }

        let matches = self.index.search(trimmed);
        let icon_theme = IconTheme::default();
        if matches.is_empty() {
            self.add_empty_row("No matching applications.");
        } else {
            for item in matches {
                let row = build_app_row(
                    &item,
                    icon_theme.as_ref(),
                    self.config.icon_size_px,
                    self.config.show_descriptions,
                );
                self.app_list.add(&row);
                self.displayed_rows.push(Some(item));
            }
        }

        self.app_list.show_all();
        self.app_scroll.vadjustment().set_value(0.0);

        if let Some(first) = self.first_selectable_app_row() {
            self.app_list.select_row(Some(&first));
        }
    }

    fn add_empty_row(&mut self, msg: &str) {
        let empty = Label::new(Some(msg));
        empty.style_context().add_class("kanso-empty-state");
        empty.set_halign(Align::Center);
        let row = ListBoxRow::new();
        row.set_selectable(false);
        row.set_activatable(false);
        row.set_can_focus(false);
        row.add(&empty);
        self.app_list.add(&row);
        self.displayed_rows.push(None);
    }

    fn first_selectable_app_row(&self) -> Option<ListBoxRow> {
        let idx = self
            .displayed_rows
            .iter()
            .position(|entry| entry.is_some())?;
        self.app_list.row_at_index(idx as i32)
    }

    fn selected_app_item(&self) -> Option<LauncherItem> {
        if let Some(row) = self.app_list.selected_row() {
            let idx = row.index();
            if idx >= 0 {
                if let Some(Some(item)) = self.displayed_rows.get(idx as usize) {
                    return Some(item.clone());
                }
            }
        }
        self.displayed_rows.iter().flatten().next().cloned()
    }

    fn move_app_selection(&self, delta: i32) {
        let selectable: Vec<usize> = self
            .displayed_rows
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.as_ref().map(|_| i))
            .collect();
        if selectable.is_empty() {
            return;
        }

        let current_row_idx = self
            .app_list
            .selected_row()
            .map(|r| r.index())
            .filter(|&i| i >= 0)
            .map(|i| i as usize);

        let next_pos =
            match current_row_idx.and_then(|cur| selectable.iter().position(|&i| i == cur)) {
                Some(pos) => {
                    if delta >= 0 {
                        (pos + 1).min(selectable.len() - 1)
                    } else {
                        pos.saturating_sub(1)
                    }
                }
                None => 0,
            };

        let target_idx = selectable[next_pos];
        if let Some(row) = self.app_list.row_at_index(target_idx as i32) {
            self.app_list.select_row(Some(&row));
            self.scroll_row_into_view(&row);
        }
    }

    fn scroll_row_into_view(&self, row: &ListBoxRow) {
        let adj = self.app_scroll.vadjustment();
        let alloc = row.allocation();
        let row_top = f64::from(alloc.y());
        let row_bottom = row_top + f64::from(alloc.height());
        let view_top = adj.value();
        let view_bottom = view_top + adj.page_size();
        if row_top < view_top {
            adj.set_value(row_top);
        } else if row_bottom > view_bottom {
            adj.set_value((row_bottom - adj.page_size()).max(0.0));
        }
    }

    fn focus_search(&self) {
        self.search_entry.grab_focus();
    }

    fn focus_app_list(&self) {
        let target = self
            .app_list
            .selected_row()
            .filter(|r| {
                let idx = r.index();
                idx >= 0
                    && self
                        .displayed_rows
                        .get(idx as usize)
                        .is_some_and(|e| e.is_some())
            })
            .or_else(|| self.first_selectable_app_row());
        if let Some(row) = target {
            self.app_list.select_row(Some(&row));
            row.grab_focus();
        }
    }

    fn focus_category_list(&self) {
        let target = self
            .category_list
            .selected_row()
            .or_else(|| self.category_list.row_at_index(0));
        if let Some(row) = target {
            self.category_list.select_row(Some(&row));
            row.grab_focus();
        }
    }

    fn handle_ipc(&mut self, req: IpcRequest) -> (IpcResponse, bool) {
        let mut should_quit = false;
        match req {
            IpcRequest::Toggle {
                output,
                category,
                mode,
            } => {
                self.toggle(output.as_deref(), category.as_deref(), mode.as_deref());
            }
            IpcRequest::Show {
                output,
                category,
                mode,
            } => {
                self.show(output.as_deref(), category.as_deref(), mode.as_deref());
            }
            IpcRequest::Hide => {
                self.hide(false);
            }
            IpcRequest::Reload => {
                self.reload_all(true);
                let active = self.active_category.clone();
                self.populate_categories(&active);
            }
            IpcRequest::Status => {}
            IpcRequest::Quit => {
                self.hide(false);
                should_quit = true;
            }
        }

        let resp = IpcResponse {
            ok: true,
            visible: self.visible,
            app_count: Some(self.index.items.len()),
            category_count: Some(self.index.categories.len()),
            message: None,
        };
        (resp, should_quit)
    }
}

pub fn run_daemon(paths: KansoLauncherPaths, show_on_start: bool) -> Result<(), String> {
    let sock_path = paths.socket_path();

    // If an active daemon is already listening on this socket, exit cleanly (or show it).
    if sock_path.exists() {
        if kanso_launcher_core::ipc::send_request(&sock_path, &IpcRequest::Status).is_ok() {
            if show_on_start {
                let _ = kanso_launcher_core::ipc::send_request(
                    &sock_path,
                    &IpcRequest::Show {
                        output: None,
                        category: None,
                        mode: None,
                    },
                );
            }
            return Ok(());
        }
        let _ = fs::remove_file(&sock_path);
    }

    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create socket dir {}: {e}", parent.display()))?;
    }

    let listener = UnixListener::bind(&sock_path)
        .map_err(|e| format!("failed to bind IPC socket {}: {e}", sock_path.display()))?;
    let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));

    gtk::init().map_err(|e| format!("failed to initialize GTK3: {e}"))?;

    let daemon = LauncherDaemon::new(paths.clone());

    if show_on_start {
        daemon.borrow_mut().show(None, None, None);
    }

    // Channel between the IPC accept thread and the GTK main loop.
    let (tx, rx) = mpsc::channel::<(IpcRequest, mpsc::Sender<IpcResponse>)>();

    let sock_for_cleanup = sock_path.clone();
    let daemon_for_loop = Rc::clone(&daemon);
    glib::timeout_add_local(Duration::from_millis(12), move || {
        while let Ok((req, reply_tx)) = rx.try_recv() {
            let (resp, should_quit) = daemon_for_loop.borrow_mut().handle_ipc(req);
            let _ = reply_tx.send(resp);
            if should_quit {
                let _ = fs::remove_file(&sock_for_cleanup);
                gtk::main_quit();
                return glib::ControlFlow::Break;
            }
        }
        glib::ControlFlow::Continue
    });

    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

            let mut line = String::new();
            let read_ok = {
                let Ok(clone) = stream.try_clone() else {
                    continue;
                };
                let mut reader = BufReader::new(clone);
                reader.read_line(&mut line).is_ok()
            };
            if !read_ok || line.trim().is_empty() {
                continue;
            }

            let req: IpcRequest = match serde_json::from_str(line.trim()) {
                Ok(r) => r,
                Err(err) => {
                    let resp = IpcResponse {
                        ok: false,
                        visible: false,
                        app_count: None,
                        category_count: None,
                        message: Some(format!("invalid request: {err}")),
                    };
                    if let Ok(payload) = serde_json::to_string(&resp) {
                        let _ = writeln!(stream, "{payload}");
                    }
                    continue;
                }
            };

            let (reply_tx, reply_rx) = mpsc::channel();
            if tx.send((req, reply_tx)).is_err() {
                break;
            }
            if let Ok(resp) = reply_rx.recv_timeout(Duration::from_secs(3)) {
                if let Ok(payload) = serde_json::to_string(&resp) {
                    let _ = writeln!(stream, "{payload}");
                    let _ = stream.flush();
                }
            }
        }
    });

    gtk::main();
    let _ = fs::remove_file(&sock_path);
    Ok(())
}

fn apply_rgba_visual(window: &Window) {
    if let Some(screen) = Screen::default() {
        if let Some(visual) = screen.rgba_visual() {
            window.set_visual(Some(&visual));
        }
    }
}

fn find_monitor_by_name(name: &str) -> Option<Monitor> {
    let display = Display::default()?;
    let n = display.n_monitors();
    for i in 0..n {
        if let Some(mon) = display.monitor(i) {
            if mon
                .model()
                .is_some_and(|m| m.as_str().eq_ignore_ascii_case(name))
            {
                return Some(mon);
            }
        }
    }
    None
}

fn build_rail_button(icon_name: &str, tooltip: &str) -> Button {
    let btn = Button::new();
    btn.set_relief(ReliefStyle::None);
    btn.set_tooltip_text(Some(tooltip));
    btn.set_halign(Align::Center);
    btn.set_valign(Align::Center);
    btn.style_context().add_class("kanso-rail-btn");

    let icon = Image::from_icon_name(Some(icon_name), gtk::IconSize::LargeToolbar);
    icon.set_pixel_size(18);
    btn.add(&icon);
    btn
}

fn build_power_menu_button(action: &PowerActionDescriptor) -> Button {
    let btn = Button::new();
    btn.set_relief(ReliefStyle::None);
    btn.style_context().add_class("kanso-power-item");
    if action.destructive {
        btn.style_context().add_class("kanso-power-item-danger");
    }

    let hbox = GtkBox::new(Orientation::Horizontal, 0);
    let icon = Image::from_icon_name(Some(action.icon_name), gtk::IconSize::Menu);
    icon.set_pixel_size(16);
    icon.style_context().add_class("kanso-power-item-icon");

    let label = Label::new(Some(action.label));
    label.set_halign(Align::Start);
    label.set_hexpand(true);
    label.style_context().add_class("kanso-power-item-label");

    hbox.pack_start(&icon, false, false, 0);
    hbox.pack_start(&label, true, true, 0);
    btn.add(&hbox);
    btn
}

fn build_category_row(cat: &CategoryDescriptor) -> ListBoxRow {
    let row = ListBoxRow::new();
    let hbox = GtkBox::new(Orientation::Horizontal, 6);

    let icon = Image::from_icon_name(Some(&cat.icon_name), gtk::IconSize::Menu);
    icon.set_pixel_size(18);
    icon.style_context().add_class("kanso-category-icon");

    let label = Label::new(Some(&cat.label));
    label.set_halign(Align::Start);
    label.set_hexpand(true);
    label.set_ellipsize(EllipsizeMode::End);
    label.style_context().add_class("title-4");
    label.style_context().add_class("kanso-category-label");

    let count = Label::new(Some(&cat.count.to_string()));
    count.set_halign(Align::End);
    count.style_context().add_class("kanso-category-count");

    hbox.pack_start(&icon, false, false, 0);
    hbox.pack_start(&label, true, true, 0);
    hbox.pack_end(&count, false, false, 0);
    row.add(&hbox);
    row
}

fn build_section_header_row(title: &str, is_first: bool) -> ListBoxRow {
    let row = ListBoxRow::new();
    row.set_selectable(false);
    row.set_activatable(false);
    row.set_can_focus(false);
    row.style_context().add_class("kanso-section-header-row");
    if is_first {
        row.style_context().add_class("kanso-section-header-first");
    }

    let label = Label::new(Some(title));
    label.set_halign(Align::Start);
    label
        .style_context()
        .add_class("kanso-section-header-label");
    row.add(&label);
    row
}

fn build_app_row(
    item: &LauncherItem,
    icon_theme: Option<&IconTheme>,
    icon_size_px: i32,
    show_descriptions: bool,
) -> ListBoxRow {
    let row = ListBoxRow::new();
    row.style_context().add_class("kanso-app-row");

    let hbox = GtkBox::new(Orientation::Horizontal, 4);
    hbox.set_valign(Align::Center);

    let image = load_app_icon(item.icon.as_deref(), icon_theme, icon_size_px);
    image.style_context().add_class("kanso-app-icon");
    hbox.pack_start(&image, false, false, 0);

    let text_box = GtkBox::new(Orientation::Vertical, 1);
    text_box.set_hexpand(true);
    text_box.set_valign(Align::Center);

    let title = Label::new(Some(&item.title));
    title.set_halign(Align::Start);
    title.set_ellipsize(EllipsizeMode::End);
    title.style_context().add_class("kanso-app-title");
    text_box.pack_start(&title, false, false, 0);

    if show_descriptions {
        if let Some(sub) = item.subtitle.as_deref() {
            let subtitle = Label::new(Some(sub));
            subtitle.set_halign(Align::Start);
            subtitle.set_ellipsize(EllipsizeMode::End);
            subtitle.style_context().add_class("kanso-app-subtitle");
            text_box.pack_start(&subtitle, false, false, 0);
        }
    }

    hbox.pack_start(&text_box, true, true, 0);
    row.add(&hbox);
    row
}

fn load_app_icon(icon_spec: Option<&str>, theme: Option<&IconTheme>, size: i32) -> Image {
    if let Some(spec) = icon_spec.filter(|s| !s.trim().is_empty()) {
        let p = Path::new(spec);
        if p.is_absolute() && p.is_file() {
            if let Ok(pb) = Pixbuf::from_file_at_scale(p, size, size, true) {
                return Image::from_pixbuf(Some(&pb));
            }
        }

        if let Some(theme) = theme {
            if let Ok(Some(pb)) = theme.load_icon(spec, size, IconLookupFlags::FORCE_SIZE) {
                return Image::from_pixbuf(Some(&pb));
            }
            // Some desktop entries include a file extension on an icon theme name (e.g. foo.png).
            if let Some(stem) = Path::new(spec).file_stem().and_then(|s| s.to_str()) {
                if stem != spec {
                    if let Ok(Some(pb)) = theme.load_icon(stem, size, IconLookupFlags::FORCE_SIZE) {
                        return Image::from_pixbuf(Some(&pb));
                    }
                }
            }
        }
    }

    if let Some(theme) = theme {
        if let Ok(Some(pb)) = theme.load_icon(
            "application-x-executable",
            size,
            IconLookupFlags::FORCE_SIZE,
        ) {
            return Image::from_pixbuf(Some(&pb));
        }
    }

    let fallback = Image::from_icon_name(Some("application-x-executable"), gtk::IconSize::Dnd);
    fallback.set_pixel_size(size);
    fallback
}
