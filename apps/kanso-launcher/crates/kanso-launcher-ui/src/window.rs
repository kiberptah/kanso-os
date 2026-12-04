use crate::launch::{launch_item, spawn_detached};
use crate::layer_shell::{self, Edge, KeyboardMode};
use crate::style::{create_provider, reload_provider, AppliedStyleState};
use gtk::cairo::Operator;
use gtk::gdk::keys::constants as keys;
use gtk::gdk::{Display, EventMask, Monitor, Screen};
use gtk::gdk_pixbuf::Pixbuf;
use gtk::gio::prelude::{FileExt, FileMonitorExt};
use gtk::gio::{Cancellable, File as GioFile, FileMonitor, FileMonitorEvent, FileMonitorFlags};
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
use kanso_launcher_core::taskbar::{
    interpolate_slide_progress, load_taskbar_hints, resolve_anchor_geometry, AnchorGeometry,
    SlideSpec,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Suppresses immediate re-open when clicking the taskbar Start button triggers
/// focus-out slightly before `sfwbar` sends `kanso-launcher toggle`.
const FOCUS_OUT_TOGGLE_DEBOUNCE: Duration = Duration::from_millis(220);

/// Coalesces bursts of filesystem events (e.g., `pacman -S` or `kanso-theme-toggle`)
/// into a single background refresh while keeping the open hot-path disk-free.
const MONITOR_REFRESH_DEBOUNCE: Duration = Duration::from_millis(150);

/// Swift screen-edge slide-in / slide-out animation timings (synced to monitor VSync).
const SLIDE_OPEN_DURATION: Duration = Duration::from_millis(200);
const SLIDE_CLOSE_DURATION: Duration = Duration::from_millis(150);
const SLIDE_MIN_REVERSAL_DURATION: Duration = Duration::from_millis(25);
const SLIDE_WATCHDOG_SLACK: Duration = Duration::from_millis(80);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlidePhase {
    Hidden,
    Opening,
    Open,
    Closing,
}

struct SlideAnimation {
    phase: SlidePhase,
    progress: f64,
    start_progress: f64,
    target_progress: f64,
    started_at: Instant,
    duration: Duration,
    spec: SlideSpec,
    last_applied_margin: Option<(Edge, i32)>,
    tick_id: Option<gtk::TickCallbackId>,
    watchdog_source: Option<glib::SourceId>,
}

impl SlideAnimation {
    fn new(spec: SlideSpec) -> Self {
        Self {
            phase: SlidePhase::Hidden,
            progress: 0.0,
            start_progress: 0.0,
            target_progress: 0.0,
            started_at: Instant::now(),
            duration: SLIDE_OPEN_DURATION,
            spec,
            last_applied_margin: None,
            tick_id: None,
            watchdog_source: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct WatchFlags {
    config: bool,
    style: bool,
    apps: bool,
}

/// In-memory `GdkPixbuf` cache so category switching, live search typing, and
/// background refreshes never re-read or re-rasterize icons from disk unless
/// the icon size or active icon theme changes.
struct IconCache {
    icon_size_px: i32,
    entries: HashMap<String, Option<Pixbuf>>,
    fallback: Option<Option<Pixbuf>>,
}

impl IconCache {
    fn new(icon_size_px: i32) -> Self {
        Self {
            icon_size_px,
            entries: HashMap::new(),
            fallback: None,
        }
    }

    fn invalidate(&mut self, icon_size_px: i32) {
        self.icon_size_px = icon_size_px;
        self.entries.clear();
        self.fallback = None;
    }

    fn image_for(&mut self, icon_spec: Option<&str>, theme: Option<&IconTheme>) -> Image {
        if let Some(spec) = icon_spec.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(cached) = self.entries.get(spec) {
                if let Some(pb) = cached {
                    return Image::from_pixbuf(Some(pb));
                }
            } else {
                let loaded = resolve_app_pixbuf(spec, theme, self.icon_size_px);
                let result = loaded.as_ref().map(|pb| Image::from_pixbuf(Some(pb)));
                self.entries.insert(spec.to_string(), loaded);
                if let Some(img) = result {
                    return img;
                }
            }
        }

        let fallback_pb = self.fallback.get_or_insert_with(|| {
            theme.and_then(|t| {
                t.load_icon(
                    "application-x-executable",
                    self.icon_size_px,
                    IconLookupFlags::FORCE_SIZE,
                )
                .ok()
                .flatten()
            })
        });

        if let Some(pb) = fallback_pb {
            return Image::from_pixbuf(Some(pb));
        }

        let fallback = Image::from_icon_name(Some("application-x-executable"), gtk::IconSize::Dnd);
        fallback.set_pixel_size(self.icon_size_px);
        fallback
    }
}

struct LauncherDaemon {
    self_weak: Weak<RefCell<Self>>,
    paths: KansoLauncherPaths,
    config: LauncherConfig,
    anchor: AnchorGeometry,
    index: LauncherIndex,
    config_fingerprint: u64,
    style_fingerprint: u64,
    apps_fingerprint: u64,
    active_category: CategoryId,
    /// Maps each `app_list` row index 1:1 (`None` for section headers / empty state).
    displayed_rows: Vec<Option<LauncherItem>>,
    visible: bool,
    last_focus_auto_hide: Option<Instant>,
    rebuilding_categories: bool,
    suppress_search_changed: bool,
    showing_search_results: bool,
    categories_dirty: bool,
    apps_dirty: bool,
    pending_config_refresh: bool,
    pending_style_refresh: bool,
    pending_apps_refresh: bool,
    force_reindex_on_refresh: bool,
    last_output: Option<String>,
    icon_cache: IconCache,
    style_state: AppliedStyleState,
    monitors: Vec<FileMonitor>,
    monitored_dirs: HashSet<PathBuf>,
    refresh_debounce_source: Option<glib::SourceId>,
    post_hide_source: Option<glib::SourceId>,
    slide: SlideAnimation,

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
        let config_fingerprint = paths.config_fingerprint();
        let style_fingerprint = paths.style_fingerprint();
        let apps_fingerprint = fingerprint_app_dirs(&app_dirs);
        let index = LauncherIndex::build(&app_dirs, &config);
        let icon_cache = IconCache::new(config.icon_size_px);

        let (provider, style_state) = create_provider(&paths, &anchor);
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

        let default_cat = index.resolve_default_category(None, &config);
        let initial_slide_spec = anchor.slide_spec(config.width_px, config.height_px);

        let daemon = Rc::new(RefCell::new(Self {
            self_weak: Weak::new(),
            paths,
            config,
            anchor,
            index,
            config_fingerprint,
            style_fingerprint,
            apps_fingerprint,
            active_category: default_cat.clone(),
            displayed_rows: Vec::new(),
            visible: false,
            last_focus_auto_hide: None,
            rebuilding_categories: false,
            suppress_search_changed: false,
            showing_search_results: false,
            categories_dirty: false,
            apps_dirty: false,
            pending_config_refresh: false,
            pending_style_refresh: false,
            pending_apps_refresh: false,
            force_reindex_on_refresh: false,
            last_output: None,
            icon_cache,
            style_state,
            monitors: Vec::new(),
            monitored_dirs: HashSet::new(),
            refresh_debounce_source: None,
            post_hide_source: None,
            slide: SlideAnimation::new(initial_slide_spec),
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

        daemon.borrow_mut().self_weak = Rc::downgrade(&daemon);

        Self::populate_power_menu(&daemon);
        Self::connect_signals(&daemon);
        Self::attach_missing_monitors(&daemon);

        {
            let mut state = daemon.borrow_mut();
            state.populate_categories(&default_cat);
            // Pre-show child widgets and measure preferred layout once at startup so
            // even the very first `show()` skips recursive `show_all()`, CSS matching,
            // and initial Pango font layout warm-up.
            state.frame.show_all();
            let _ = state.frame.preferred_size();
        }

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
                    if state.suppress_search_changed {
                        return;
                    }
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
                state.clear_search_entry_silently();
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

        // Left utility rail: Settings button launches Kanso Settings detached.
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

        // Left utility rail: Power button toggles the Acrylic power context menu.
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

        // Invalidate the in-memory Pixbuf cache whenever GTK's active icon theme changes.
        if let Some(icon_theme) = IconTheme::default() {
            let daemon_weak = Rc::downgrade(daemon);
            icon_theme.connect_changed(move |_| {
                if let Some(daemon_ref) = daemon_weak.upgrade() {
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        let size = state.config.icon_size_px;
                        state.icon_cache.invalidate(size);
                        state.apps_dirty = true;
                        if !state.visible {
                            state.rebuild_dirty_views_while_hidden();
                        }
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

    /// Attaches inotify-backed `gio::FileMonitor` watchers to every existing config,
    /// theme, and `.desktop` directory so live changes refresh in the background
    /// instead of blocking `show()`.
    fn attach_missing_monitors(daemon: &Rc<RefCell<Self>>) {
        let dirs_to_watch: BTreeMap<PathBuf, WatchFlags> = {
            let state = daemon.borrow();
            let mut map: BTreeMap<PathBuf, WatchFlags> = BTreeMap::new();
            for dir in state.paths.watched_config_dirs() {
                map.entry(dir).or_default().config = true;
            }
            for dir in state.paths.watched_style_dirs() {
                map.entry(dir).or_default().style = true;
            }
            for dir in state.paths.application_dirs() {
                map.entry(dir).or_default().apps = true;
            }
            map
        };

        let mut new_monitors = Vec::new();
        for (dir, flags) in dirs_to_watch {
            if !dir.is_dir() {
                continue;
            }
            if daemon.borrow().monitored_dirs.contains(&dir) {
                continue;
            }

            let file = GioFile::for_path(&dir);
            let Ok(monitor) = file.monitor_directory(FileMonitorFlags::NONE, Cancellable::NONE)
            else {
                continue;
            };

            let daemon_weak = Rc::downgrade(daemon);
            monitor.connect_changed(move |_, _, _, event| {
                if !is_relevant_monitor_event(event) {
                    return;
                }
                if let Some(daemon_ref) = daemon_weak.upgrade() {
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        state.pending_config_refresh |= flags.config;
                        state.pending_style_refresh |= flags.style;
                        if flags.apps {
                            state.pending_apps_refresh = true;
                            state.force_reindex_on_refresh = true;
                        }
                        state.schedule_debounced_refresh();
                    }
                }
            });

            new_monitors.push((dir, monitor));
        }

        if !new_monitors.is_empty() {
            let mut state = daemon.borrow_mut();
            for (dir, monitor) in new_monitors {
                state.monitored_dirs.insert(dir);
                state.monitors.push(monitor);
            }
        }
    }

    fn schedule_debounced_refresh(&mut self) {
        if let Some(source) = self.refresh_debounce_source.take() {
            source.remove();
        }
        let daemon_weak = self.self_weak.clone();
        self.refresh_debounce_source = Some(glib::timeout_add_local_once(
            MONITOR_REFRESH_DEBOUNCE,
            move || {
                if let Some(daemon_ref) = daemon_weak.upgrade() {
                    let Ok(mut state) = daemon_ref.try_borrow_mut() else {
                        return;
                    };
                    state.refresh_debounce_source = None;
                    state.flush_pending_refreshes();
                    if state.visible {
                        state.rebuild_dirty_views_if_visible();
                    } else {
                        state.rebuild_dirty_views_while_hidden();
                    }
                }
            },
        ));
    }

    fn cancel_debounced_refresh(&mut self) {
        if let Some(source) = self.refresh_debounce_source.take() {
            source.remove();
        }
    }

    fn schedule_post_hide_reset(&mut self) {
        if let Some(source) = self.post_hide_source.take() {
            source.remove();
        }
        let daemon_weak = self.self_weak.clone();
        self.post_hide_source = Some(glib::idle_add_local_once(move || {
            let Some(daemon_ref) = daemon_weak.upgrade() else {
                return;
            };
            {
                let Ok(mut state) = daemon_ref.try_borrow_mut() else {
                    return;
                };
                state.post_hide_source = None;
                if state.visible {
                    return;
                }
                state.sync_from_disk(false);
                state.clear_search_entry_silently();
                let default_cat = state.index.resolve_default_category(None, &state.config);
                state.ensure_view_ready(&default_cat);
            }
            Self::attach_missing_monitors(&daemon_ref);
        }));
    }

    fn cancel_post_hide_reset(&mut self) {
        if let Some(source) = self.post_hide_source.take() {
            source.remove();
        }
    }

    /// Flushes only the subsystems flagged dirty by `gio::FileMonitor`.
    /// When no watched files changed (the common case), performs zero syscalls.
    fn flush_pending_refreshes(&mut self) {
        if !self.pending_config_refresh
            && !self.pending_style_refresh
            && !self.pending_apps_refresh
            && !self.force_reindex_on_refresh
        {
            return;
        }
        self.cancel_debounced_refresh();

        let check_config = self.pending_config_refresh;
        let check_style = self.pending_style_refresh;
        let check_apps = self.pending_apps_refresh || self.force_reindex_on_refresh;
        let force_reindex = self.force_reindex_on_refresh;

        self.pending_config_refresh = false;
        self.pending_style_refresh = false;
        self.pending_apps_refresh = false;
        self.force_reindex_on_refresh = false;

        self.apply_disk_sync(check_config, check_style, check_apps, force_reindex, false);
    }

    /// Checks all config/style/app fingerprints against disk and reloads only what
    /// changed. Used for explicit `reload`, background monitor flushes, and post-hide
    /// housekeeping (never on the fast `show()` path).
    fn sync_from_disk(&mut self, force: bool) {
        self.cancel_debounced_refresh();
        let force_reindex = force || self.force_reindex_on_refresh;
        self.pending_config_refresh = false;
        self.pending_style_refresh = false;
        self.pending_apps_refresh = false;
        self.force_reindex_on_refresh = false;

        self.apply_disk_sync(true, true, true, force_reindex, force);
    }

    fn apply_disk_sync(
        &mut self,
        check_config: bool,
        check_style: bool,
        check_apps: bool,
        force_reindex: bool,
        force_reload: bool,
    ) {
        let mut anchor_css_changed = false;
        let mut config_requires_reindex = false;

        if check_config {
            let cfg_fp = self.paths.config_fingerprint();
            if force_reload || cfg_fp != self.config_fingerprint {
                self.config_fingerprint = cfg_fp;
                let new_config = load_launcher_config(&self.paths);
                let hints = load_taskbar_hints(&self.paths);
                let new_anchor = resolve_anchor_geometry(&new_config, &hints);

                if new_config.width_px != self.config.width_px
                    || new_config.height_px != self.config.height_px
                {
                    self.window
                        .set_size_request(new_config.width_px, new_config.height_px);
                    self.frame
                        .set_size_request(new_config.width_px, new_config.height_px);
                }
                if new_config.sidebar_width_px != self.config.sidebar_width_px {
                    self.sidebar_box
                        .set_size_request(new_config.sidebar_width_px, -1);
                }
                if new_config.action_rail_width_px != self.config.action_rail_width_px {
                    self.action_rail
                        .set_size_request(new_config.action_rail_width_px, -1);
                }

                if new_anchor != self.anchor {
                    if layer_shell::is_supported() {
                        layer_shell::set_layer(
                            &self.backdrop,
                            layer_shell::surface_layer_to_layer(new_anchor.layer),
                        );
                        layer_shell::apply_anchor_geometry(&self.window, &new_anchor);
                    }
                    if new_anchor.corner_radii != self.anchor.corner_radii
                        || new_anchor.border_widths != self.anchor.border_widths
                    {
                        anchor_css_changed = true;
                    }
                }

                if new_config.icon_size_px != self.config.icon_size_px {
                    self.icon_cache.invalidate(new_config.icon_size_px);
                    self.apps_dirty = true;
                }
                if new_config.show_descriptions != self.config.show_descriptions {
                    self.apps_dirty = true;
                }
                if new_config.custom_categories != self.config.custom_categories {
                    config_requires_reindex = true;
                }

                self.config = new_config;
                self.anchor = new_anchor;
                self.slide.spec = self
                    .anchor
                    .slide_spec(self.config.width_px, self.config.height_px);
                self.slide.last_applied_margin = None;
            }
        }

        if check_style || anchor_css_changed {
            let style_fp = self.paths.style_fingerprint();
            if force_reload || anchor_css_changed || style_fp != self.style_fingerprint {
                self.style_fingerprint = style_fp;
                let outcome = reload_provider(
                    &self.provider,
                    &mut self.style_state,
                    &self.paths,
                    &self.anchor,
                );
                if outcome.icon_theme_changed {
                    self.icon_cache.invalidate(self.config.icon_size_px);
                    self.apps_dirty = true;
                }
            }
        }

        if check_apps || config_requires_reindex {
            let app_dirs = self.paths.application_dirs();
            let fp = fingerprint_app_dirs(&app_dirs);
            if force_reindex || config_requires_reindex || fp != self.apps_fingerprint {
                self.apps_fingerprint = fp;
                self.index = LauncherIndex::build(&app_dirs, &self.config);
                self.categories_dirty = true;
                self.apps_dirty = true;
            }
        }
    }

    fn clear_search_entry_silently(&mut self) {
        if !self.search_entry.text().is_empty() {
            self.suppress_search_changed = true;
            self.search_entry.set_text("");
            self.suppress_search_changed = false;
        }
    }

    fn select_category_sidebar_row(&mut self, category: &CategoryId) {
        self.rebuilding_categories = true;
        if let Some(idx) = self
            .index
            .categories
            .iter()
            .position(|cat| &cat.id == category)
        {
            if let Some(row) = self.category_list.row_at_index(idx as i32) {
                if self.category_list.selected_row().as_ref() != Some(&row) {
                    self.category_list.select_row(Some(&row));
                }
            }
        }
        self.rebuilding_categories = false;
    }

    fn ensure_view_ready(&mut self, target_cat: &CategoryId) {
        if self.categories_dirty {
            self.populate_categories(target_cat);
            return;
        }

        if self.apps_dirty || self.showing_search_results || &self.active_category != target_cat {
            self.select_category_sidebar_row(target_cat);
            self.select_category(target_cat);
            return;
        }

        // Fast path: widget tree is already warm on `target_cat` — avoid touching
        // any rows or icons; only ensure scroll is at top and the first item is selected.
        let adj = self.app_scroll.vadjustment();
        if adj.value().abs() > f64::EPSILON {
            adj.set_value(0.0);
        }
        if let Some(first) = self.first_selectable_app_row() {
            if self.app_list.selected_row().as_ref() != Some(&first) {
                self.app_list.select_row(Some(&first));
            }
        }
    }

    fn rebuild_dirty_views_while_hidden(&mut self) {
        if !self.categories_dirty && !self.apps_dirty {
            return;
        }
        let default_cat = self.index.resolve_default_category(None, &self.config);
        self.ensure_view_ready(&default_cat);
    }

    fn rebuild_dirty_views_if_visible(&mut self) {
        if !self.categories_dirty && !self.apps_dirty {
            return;
        }
        let active = self.active_category.clone();
        let query = self.search_entry.text().to_string();
        if self.categories_dirty {
            self.populate_categories(&active);
        } else if self.apps_dirty {
            self.select_category(&active);
        }
        if !query.trim().is_empty() {
            self.apply_search_query(&query);
        }
    }

    fn cancel_slide_animation(&mut self) {
        if let Some(tick_id) = self.slide.tick_id.take() {
            tick_id.remove();
        }
        if let Some(watchdog) = self.slide.watchdog_source.take() {
            watchdog.remove();
        }
    }

    fn apply_slide_margin(&mut self, edge: Edge, margin: i32) {
        if self.slide.last_applied_margin != Some((edge, margin)) {
            layer_shell::set_margin(&self.window, edge, margin);
            self.slide.last_applied_margin = Some((edge, margin));
        }
    }

    fn finish_slide(&mut self) {
        self.cancel_slide_animation();
        match self.slide.phase {
            SlidePhase::Opening => {
                self.slide.phase = SlidePhase::Open;
                self.slide.progress = 1.0;
                let edge = layer_shell::slide_direction_to_edge(self.slide.spec.direction);
                self.apply_slide_margin(edge, self.slide.spec.resting_margin_px);
            }
            SlidePhase::Closing => {
                self.slide.phase = SlidePhase::Hidden;
                self.slide.progress = 0.0;
                self.slide.last_applied_margin = None;
                self.window.hide();
                if layer_shell::is_supported() {
                    layer_shell::apply_anchor_geometry(&self.window, &self.anchor);
                }
                self.schedule_post_hide_reset();
            }
            SlidePhase::Open | SlidePhase::Hidden => {}
        }
    }

    fn step_slide_animation(&mut self) -> glib::ControlFlow {
        if !matches!(self.slide.phase, SlidePhase::Opening | SlidePhase::Closing) {
            self.slide.tick_id = None;
            if let Some(watchdog) = self.slide.watchdog_source.take() {
                watchdog.remove();
            }
            return glib::ControlFlow::Break;
        }

        let elapsed = self.slide.started_at.elapsed().as_secs_f64();
        let dur = self.slide.duration.as_secs_f64().max(0.001);
        let t = (elapsed / dur).clamp(0.0, 1.0);
        let progress =
            interpolate_slide_progress(self.slide.start_progress, self.slide.target_progress, t);
        self.slide.progress = progress;

        let edge = layer_shell::slide_direction_to_edge(self.slide.spec.direction);
        let margin = self.slide.spec.margin_for_progress(progress);
        self.apply_slide_margin(edge, margin);

        if t >= 1.0 {
            // Returning `Break` removes the tick callback automatically; clear `tick_id`
            // first so `finish_slide()` does not remove it twice.
            self.slide.tick_id = None;
            self.finish_slide();
            return glib::ControlFlow::Break;
        }

        glib::ControlFlow::Continue
    }

    fn start_slide_animation(&mut self, opening: bool) {
        self.cancel_slide_animation();

        let spec = self
            .anchor
            .slide_spec(self.config.width_px, self.config.height_px);
        let start_progress = self.slide.progress.clamp(0.0, 1.0);
        let target_progress = if opening { 1.0 } else { 0.0 };
        let base_dur = if opening {
            SLIDE_OPEN_DURATION
        } else {
            SLIDE_CLOSE_DURATION
        };
        let fraction = (target_progress - start_progress).abs().clamp(0.0, 1.0);
        let duration = Duration::from_secs_f64(
            (base_dur.as_secs_f64() * fraction).max(SLIDE_MIN_REVERSAL_DURATION.as_secs_f64()),
        );

        self.slide.spec = spec;
        self.slide.phase = if opening {
            SlidePhase::Opening
        } else {
            SlidePhase::Closing
        };
        self.slide.start_progress = start_progress;
        self.slide.target_progress = target_progress;
        self.slide.started_at = Instant::now();
        self.slide.duration = duration;

        let daemon_weak = self.self_weak.clone();
        let tick_id = self.window.add_tick_callback(move |_, _| {
            if let Some(daemon_ref) = daemon_weak.upgrade() {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    return state.step_slide_animation();
                }
            }
            glib::ControlFlow::Break
        });
        self.slide.tick_id = Some(tick_id);

        // Safety watchdog: guarantees the slide finishes cleanly even if the
        // compositor pauses `wl_surface.frame` delivery (e.g. DPMS / output switch).
        let daemon_weak_wd = self.self_weak.clone();
        self.slide.watchdog_source = Some(glib::timeout_add_local_once(
            duration + SLIDE_WATCHDOG_SLACK,
            move || {
                if let Some(daemon_ref) = daemon_weak_wd.upgrade() {
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        state.slide.watchdog_source = None;
                        if matches!(state.slide.phase, SlidePhase::Opening | SlidePhase::Closing) {
                            state.finish_slide();
                        }
                    }
                }
            },
        ));
    }

    fn hide_immediately(&mut self) {
        if self.power_popover.is_visible() {
            self.power_popover.popdown();
        }
        self.power_btn.style_context().remove_class("active");
        self.visible = false;
        self.last_focus_auto_hide = None;
        self.cancel_slide_animation();
        self.cancel_post_hide_reset();
        self.cancel_debounced_refresh();
        self.slide.phase = SlidePhase::Hidden;
        self.slide.progress = 0.0;
        self.slide.last_applied_margin = None;
        self.window.hide();
        self.backdrop.hide();
    }

    fn show(&mut self, output: Option<&str>, requested_category: Option<&str>, mode: Option<&str>) {
        self.cancel_post_hide_reset();
        self.flush_pending_refreshes();

        let layer_supported = layer_shell::is_supported();
        if layer_supported {
            let requested_output = output.map(str::to_owned);
            if requested_output != self.last_output {
                let monitor = output.and_then(find_monitor_by_name);
                layer_shell::set_monitor(&self.backdrop, monitor.as_ref());
                layer_shell::set_monitor(&self.window, monitor.as_ref());
                self.last_output = requested_output;
            }
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::Exclusive);
        }

        if self.power_popover.is_visible() {
            self.power_popover.popdown();
        }
        self.power_btn.style_context().remove_class("active");

        self.clear_search_entry_silently();

        let target_cat = self
            .index
            .resolve_default_category(requested_category, &self.config);
        self.ensure_view_ready(&target_cat);

        self.visible = true;
        self.last_focus_auto_hide = None;

        // Map backdrop first, then launcher above it so launcher always sits on top.
        // Child widgets are pre-shown and kept warm across hides, avoiding recursive `show_all()`.
        self.backdrop.show();

        if layer_supported {
            let already_mapped = matches!(
                self.slide.phase,
                SlidePhase::Closing | SlidePhase::Opening | SlidePhase::Open
            );
            if !already_mapped {
                let spec = self
                    .anchor
                    .slide_spec(self.config.width_px, self.config.height_px);
                let edge = layer_shell::slide_direction_to_edge(spec.direction);
                self.slide.spec = spec;
                self.slide.progress = 0.0;
                self.slide.last_applied_margin = None;
                self.apply_slide_margin(edge, spec.initial_mapped_margin_px());
                self.window.show();
            }
            self.window.present();
            self.start_slide_animation(true);
        } else {
            self.slide.phase = SlidePhase::Open;
            self.slide.progress = 1.0;
            self.window.show();
            self.window.present();
        }

        let open_power = mode.is_some_and(|m| m.eq_ignore_ascii_case("power"));
        if open_power {
            let win = self.window.clone();
            let btn = self.power_btn.clone();
            let popover = self.power_popover.clone();
            let delay = if layer_supported {
                SLIDE_OPEN_DURATION + Duration::from_millis(15)
            } else {
                Duration::from_millis(50)
            };
            glib::timeout_add_local_once(delay, move || {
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
        if self.power_popover.is_visible() {
            self.power_popover.popdown();
        }
        self.power_btn.style_context().remove_class("active");
        self.visible = false;
        if from_focus_out {
            self.last_focus_auto_hide = Some(Instant::now());
        } else {
            self.last_focus_auto_hide = None;
        }

        // Release pointer backdrop and exclusive keyboard immediately so desktop
        // interaction resumes with zero delay while the launcher slides out.
        self.backdrop.hide();
        if layer_shell::is_supported()
            && matches!(self.slide.phase, SlidePhase::Open | SlidePhase::Opening)
        {
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::None);
            self.start_slide_animation(false);
        } else {
            self.cancel_slide_animation();
            self.slide.phase = SlidePhase::Hidden;
            self.slide.progress = 0.0;
            self.slide.last_applied_margin = None;
            self.window.hide();
            self.schedule_post_hide_reset();
        }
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
        self.categories_dirty = false;

        self.select_category(selected);
    }

    fn select_category(&mut self, category: &CategoryId) {
        self.active_category = category.clone();
        self.showing_search_results = false;
        self.apps_dirty = false;
        self.displayed_rows.clear();

        for child in self.app_list.children() {
            self.app_list.remove(&child);
        }

        let icon_theme = IconTheme::default();
        let show_descriptions = self.config.show_descriptions;

        if matches!(category, CategoryId::All) {
            let sections = self.index.all_apps_sections();
            if sections.is_empty() {
                self.add_empty_row("No applications in this category.");
            } else {
                for (sec_idx, section) in sections.into_iter().enumerate() {
                    let header_row = build_section_header_row(&section.title, sec_idx == 0);
                    self.app_list.add(&header_row);
                    self.displayed_rows.push(None);

                    for item in section.items {
                        let row = build_app_row(
                            &item,
                            icon_theme.as_ref(),
                            &mut self.icon_cache,
                            show_descriptions,
                        );
                        self.app_list.add(&row);
                        self.displayed_rows.push(Some(item));
                    }
                }
            }
        } else {
            let items: Vec<LauncherItem> = self
                .index
                .items_for_category(category)
                .into_iter()
                .cloned()
                .collect();
            if items.is_empty() {
                self.add_empty_row("No applications in this category.");
            } else {
                for item in items {
                    let row = build_app_row(
                        &item,
                        icon_theme.as_ref(),
                        &mut self.icon_cache,
                        show_descriptions,
                    );
                    self.app_list.add(&row);
                    self.displayed_rows.push(Some(item));
                }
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
            if self.showing_search_results {
                let active = self.active_category.clone();
                self.select_category(&active);
            }
            return;
        }

        self.showing_search_results = true;
        self.displayed_rows.clear();
        for child in self.app_list.children() {
            self.app_list.remove(&child);
        }

        let matches = self.index.search(trimmed);
        let icon_theme = IconTheme::default();
        let show_descriptions = self.config.show_descriptions;
        if matches.is_empty() {
            self.add_empty_row("No matching applications.");
        } else {
            for item in matches {
                let row = build_app_row(
                    &item,
                    icon_theme.as_ref(),
                    &mut self.icon_cache,
                    show_descriptions,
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
                self.sync_from_disk(true);
                if self.visible {
                    self.rebuild_dirty_views_if_visible();
                } else {
                    self.rebuild_dirty_views_while_hidden();
                }
            }
            IpcRequest::Status => {}
            IpcRequest::Quit => {
                self.hide_immediately();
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

    let daemon = LauncherDaemon::new(paths);

    if show_on_start {
        daemon.borrow_mut().show(None, None, None);
    }

    // Event-driven IPC bridge: the accept thread parses incoming socket messages
    // without blocking the UI thread, then signals a non-blocking wake socket pair
    // attached directly to the GLib main loop for instant (~microsecond) dispatch.
    let (mut wake_rx, mut wake_tx) =
        UnixStream::pair().map_err(|e| format!("failed to create IPC wake socket pair: {e}"))?;
    wake_rx
        .set_nonblocking(true)
        .map_err(|e| format!("failed to configure IPC wake receiver: {e}"))?;
    wake_tx
        .set_nonblocking(true)
        .map_err(|e| format!("failed to configure IPC wake sender: {e}"))?;

    let (tx, rx) = mpsc::channel::<(IpcRequest, mpsc::Sender<IpcResponse>)>();

    let sock_for_cleanup = sock_path.clone();
    let daemon_for_loop = Rc::clone(&daemon);
    let wake_fd = wake_rx.as_raw_fd();
    glib::unix_fd_add_local(
        wake_fd,
        glib::IOCondition::IN | glib::IOCondition::HUP | glib::IOCondition::ERR,
        move |_, cond| {
            let mut buf = [0u8; 64];
            loop {
                match wake_rx.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => continue,
                }
            }

            let mut need_monitor_check = false;
            while let Ok((req, reply_tx)) = rx.try_recv() {
                if matches!(req, IpcRequest::Reload) {
                    need_monitor_check = true;
                }
                let (resp, should_quit) = daemon_for_loop.borrow_mut().handle_ipc(req);
                let _ = reply_tx.send(resp);
                if should_quit {
                    let _ = fs::remove_file(&sock_for_cleanup);
                    gtk::main_quit();
                    return glib::ControlFlow::Break;
                }
            }
            if need_monitor_check {
                LauncherDaemon::attach_missing_monitors(&daemon_for_loop);
            }

            if cond.intersects(glib::IOCondition::HUP | glib::IOCondition::ERR) {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        },
    );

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
            let _ = wake_tx.write(&[1u8]);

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

fn is_relevant_monitor_event(event: FileMonitorEvent) -> bool {
    matches!(
        event,
        FileMonitorEvent::Changed
            | FileMonitorEvent::ChangesDoneHint
            | FileMonitorEvent::Created
            | FileMonitorEvent::Deleted
            | FileMonitorEvent::Moved
            | FileMonitorEvent::MovedIn
            | FileMonitorEvent::MovedOut
            | FileMonitorEvent::Renamed
    )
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
    icon_cache: &mut IconCache,
    show_descriptions: bool,
) -> ListBoxRow {
    let row = ListBoxRow::new();
    row.style_context().add_class("kanso-app-row");

    let hbox = GtkBox::new(Orientation::Horizontal, 4);
    hbox.set_valign(Align::Center);

    let image = icon_cache.image_for(item.icon.as_deref(), icon_theme);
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

fn resolve_app_pixbuf(spec: &str, theme: Option<&IconTheme>, size: i32) -> Option<Pixbuf> {
    let p = Path::new(spec);
    if p.is_absolute() && p.is_file() {
        if let Ok(pb) = Pixbuf::from_file_at_scale(p, size, size, true) {
            return Some(pb);
        }
    }

    if let Some(theme) = theme {
        if let Ok(Some(pb)) = theme.load_icon(spec, size, IconLookupFlags::FORCE_SIZE) {
            return Some(pb);
        }
        // Some desktop entries include a file extension on an icon theme name (e.g. foo.png).
        if let Some(stem) = Path::new(spec).file_stem().and_then(|s| s.to_str()) {
            if stem != spec {
                if let Ok(Some(pb)) = theme.load_icon(stem, size, IconLookupFlags::FORCE_SIZE) {
                    return Some(pb);
                }
            }
        }
    }

    None
}
