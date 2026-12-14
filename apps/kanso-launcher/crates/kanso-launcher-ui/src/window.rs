use crate::extrude::{apply_extruded_classes, ExtrudeAnimator, ExtrudeSeam, EXTRUDE_OPEN_MS};
use crate::launch::{launch_item, restart_item, spawn_detached};
use crate::layer_shell::{self, Edge, KeyboardMode};
use crate::pinned_ui::{
    build_context_menu_item, build_context_separator, build_pinned_tile_widget,
    draw_pinned_grid_overlay, AppListDragState, IconCache, PinnedDragState, PinnedTileWidget,
};
use crate::style::{create_provider, reload_provider, AppliedStyleState};
use gtk::cairo::{Operator, RectangleInt, Region};
use gtk::gdk::keys::constants as keys;
use gtk::gdk::{
    Display, EventButton, EventMask, Gravity, ModifierType, Monitor, Rectangle, Screen,
    ScrollDirection,
};
use gtk::gio::prelude::{FileExt, FileMonitorExt};
use gtk::gio::{Cancellable, File as GioFile, FileMonitor, FileMonitorEvent, FileMonitorFlags};
use gtk::glib;
use gtk::pango::EllipsizeMode;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, CssProvider, EventBox, Fixed, IconTheme, Image, Label, ListBox,
    ListBoxRow, Menu, MenuItem, Orientation, Overlay, PolicyType, ReliefStyle, ScrolledWindow,
    SearchEntry, SelectionMode, SeparatorMenuItem, Widget, Window, WindowType,
};
use kanso_launcher_core::config::{
    load_launcher_config, save_launcher_config, AppGroupingMode, LauncherConfig, PinnedAppEntry,
    PinnedTileSize,
};
use kanso_launcher_core::desktop::{fingerprint_app_dirs, resolve_desktop_action};
use kanso_launcher_core::ipc::{send_sibling_hide, IpcRequest, IpcResponse, LAUNCH_UNHANDLED};
use kanso_launcher_core::model::LauncherItem;
use kanso_launcher_core::paths::KansoLauncherPaths;
use kanso_launcher_core::pinned::{
    apply_drag_scroll_delta, apply_free_move, apply_grid_drop, classify_drop_zone,
    drag_edge_scroll_velocity, dragged_app_tile_size, is_pinned, pin_app,
    pin_or_move_entry_at_free, pin_or_move_entry_at_grid, pinned_drag_origin_id, resize_pinned_app,
    resolve_app_list_drop_action, resolve_external_grid_drop, resolve_grid_drop,
    resolve_installed_pins, resolve_right_click_action, seed_default_pins_if_needed,
    snap_all_to_grid, sync_free_from_grid, unpin_app, AppListDropAction, CrossPaneDropZone,
    DragGestureState, GridDropPlan, PaneRect, PinnedBoardMetrics, PinnedHoverTooltipState,
    RightClickAction, DRAG_EDGE_SCROLL_ZONE_PX,
};
use kanso_launcher_core::popup::{
    resolve_popup_placement, PopupMenuAnchor, PopupPlacementPreference, POPUP_EDGE_INSET_PX,
};
use kanso_launcher_core::power::{
    default_power_actions, resolve_power_command, settings_command, PowerActionDescriptor,
};
use kanso_launcher_core::provider::LauncherIndex;
use kanso_launcher_core::taskbar::{
    load_taskbar_hints, resolve_anchor_geometry, AnchorGeometry, ExtrudedSurfaceState, SurfaceRect,
};
use kanso_ui::category;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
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

/// Pointer travel in pixels before a left-click on a pinned tile becomes a drag.
const DRAG_THRESHOLD_PX: f64 = 6.0;
/// Frame interval for smooth edge auto-scrolling while dragging a pinned tile.
const DRAG_AUTO_SCROLL_TICK: Duration = Duration::from_millis(16);

#[derive(Debug, Clone, Copy, Default)]
struct WatchFlags {
    config: bool,
    style: bool,
    apps: bool,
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
    active_grouping: AppGroupingMode,
    /// Maps each `app_list` row index 1:1 (`None` for section headers / empty state).
    displayed_rows: Vec<Option<LauncherItem>>,
    /// Maps category titles (lowercased) to row index when viewing `Categories` grouping.
    category_header_rows: Vec<(String, usize)>,
    visible: bool,
    last_focus_auto_hide: Option<Instant>,
    suppress_search_changed: bool,
    showing_search_results: bool,
    apps_dirty: bool,
    pinned_dirty: bool,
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
    extrude_anim: Rc<ExtrudeAnimator>,
    last_extruded_state: Option<ExtrudedSurfaceState>,
    last_backdrop_input_shape: Option<(i32, i32, SurfaceRect)>,

    // Pinned board & cross-pane drag state
    pinned_metrics: PinnedBoardMetrics,
    pinned_canvas_height: i32,
    pinned_tiles: Vec<PinnedTileWidget>,
    pinned_hover: PinnedHoverTooltipState,
    pinned_drag: Option<PinnedDragState>,
    app_list_drag: Option<AppListDragState>,
    suppress_app_row_activation: bool,
    suppress_cancelled_app_list_release: bool,
    pinned_drag_scroll_source: Option<glib::SourceId>,
    pinned_drag_scroll_last_tick: Option<Instant>,

    // GTK widgets
    provider: CssProvider,
    backdrop: Window,
    window: Window,
    root_overlay: Overlay,
    drag_overlay_fixed: Fixed,
    frame: GtkBox,
    bevel_overlay: GtkBox,
    search_entry: SearchEntry,
    action_rail: GtkBox,
    settings_btn: Button,
    power_btn: Button,
    power_menu: Menu,
    context_menu: Menu,
    popup_menu_open: Rc<Cell<bool>>,
    apps_pane: GtkBox,
    btn_group_az: Button,
    btn_group_cat: Button,
    app_list: ListBox,
    app_scroll: ScrolledWindow,
    pinned_pane: GtkBox,
    btn_grid_toggle: Button,
    pinned_scroll: ScrolledWindow,
    pinned_event_box: EventBox,
    pinned_fixed: Fixed,
}

impl LauncherDaemon {
    fn new(paths: KansoLauncherPaths) -> Rc<RefCell<Self>> {
        let mut config = load_launcher_config(&paths);
        let hints = load_taskbar_hints(&paths);
        let anchor = resolve_anchor_geometry(&config, &hints);
        let app_dirs = paths.application_dirs();
        let config_fingerprint = paths.config_fingerprint();
        let style_fingerprint = paths.style_fingerprint();
        let apps_fingerprint = fingerprint_app_dirs(&app_dirs);
        let index = LauncherIndex::build(&app_dirs, &config);
        let icon_cache = IconCache::new(config.icon_size_px);

        let pinned_metrics = PinnedBoardMetrics::for_launcher(&config);
        seed_default_pins_if_needed(&mut config, &index, pinned_metrics);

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
        window.add_events(EventMask::BUTTON_PRESS_MASK);
        window.style_context().add_class("kanso-launcher-window");
        apply_rgba_visual(&window);
        window.set_size_request(config.width_px, config.height_px);

        if layer_supported {
            layer_shell::init_for_window(&window);
            layer_shell::set_namespace(&window, "kanso-launcher");
            layer_shell::apply_anchor_geometry(&window, &anchor);
            layer_shell::set_keyboard_mode(&window, KeyboardMode::Exclusive);
        }

        // Vertical launcher shell: top search bar + 3-band Windows 10 Start body
        // ([Utility Rail] | [All Apps Column] | [Pinned Apps Board]).
        let frame = GtkBox::new(Orientation::Vertical, 0);
        frame.style_context().add_class("kanso-launcher-frame");
        frame.set_size_request(config.width_px, config.height_px);
        let extrude_anim = ExtrudeAnimator::attach(&window, &frame);
        extrude_anim.set_anchor_geometry(&anchor);

        // Top search bar (always focused on open so the user can type immediately)
        let search_bar = GtkBox::new(Orientation::Horizontal, 0);
        search_bar.style_context().add_class("kanso-search-bar");

        let search_entry = SearchEntry::new();
        search_entry.set_placeholder_text(Some("Search apps..."));
        search_entry.set_hexpand(true);
        search_entry.style_context().add_class("kanso-search-entry");
        search_bar.pack_start(&search_entry, true, true, 0);
        frame.pack_start(&search_bar, false, false, 0);

        let body = GtkBox::new(Orientation::Horizontal, 0);
        body.set_hexpand(true);
        body.set_vexpand(true);

        // 1. Far-left utility rail: bottom-aligned Settings + Power controls
        let action_rail = GtkBox::new(Orientation::Vertical, 6);
        action_rail.style_context().add_class("kanso-action-rail");
        action_rail.set_hexpand(false);
        action_rail.set_vexpand(true);
        action_rail.set_size_request(config.action_rail_width_px, -1);

        let settings_btn = build_rail_button("emblem-system-symbolic", "Kanso Settings");
        let power_btn = build_rail_button("system-shutdown-symbolic", "Power");

        action_rail.pack_end(&power_btn, false, false, 0);
        action_rail.pack_end(&settings_btn, false, false, 0);

        // Native Wayland xdg_popup GtkMenus so Wayfire applies full Acrylic Kawase blur + noise
        // directly behind the menus (blurring the launcher contents underneath).
        let power_menu = Menu::new();
        power_menu.set_reserve_toggle_size(false);
        power_menu.style_context().add_class("kanso-power-menu");
        power_menu.set_attach_widget(Some(&power_btn));

        let context_menu = Menu::new();
        context_menu.set_reserve_toggle_size(false);
        context_menu.style_context().add_class("kanso-context-menu");
        context_menu.set_attach_widget(Some(&window));

        let popup_menu_open = Rc::new(Cell::new(false));

        // 2. Left column: All Apps list with compact A–Z / Categories icon switcher above
        let apps_pane = GtkBox::new(Orientation::Vertical, 0);
        apps_pane.style_context().add_class("kanso-apps-pane");
        apps_pane.set_hexpand(false);
        apps_pane.set_vexpand(true);
        apps_pane.set_size_request(config.sidebar_width_px, -1);

        let apps_header = GtkBox::new(Orientation::Horizontal, 6);
        apps_header.style_context().add_class("kanso-pane-header");
        apps_header.set_hexpand(true);

        let apps_title = category::group("All apps");
        apps_title.set_valign(Align::Center);
        apps_title.set_hexpand(true);

        let switch_group = GtkBox::new(Orientation::Horizontal, 2);
        switch_group
            .style_context()
            .add_class("kanso-icon-switch-group");
        switch_group.set_halign(Align::End);
        switch_group.set_valign(Align::Center);

        let btn_group_az = build_header_icon_button("view-list-symbolic");
        let btn_group_cat = build_header_icon_button("folder-symbolic");
        switch_group.pack_start(&btn_group_az, false, false, 0);
        switch_group.pack_start(&btn_group_cat, false, false, 0);

        apps_header.pack_start(&apps_title, true, true, 0);
        apps_header.pack_end(&switch_group, false, false, 0);
        apps_pane.pack_start(&apps_header, false, false, 0);

        let app_scroll = launcher_scroll(false);

        let app_list = ListBox::new();
        app_list.set_selection_mode(SelectionMode::Single);
        app_list.set_activate_on_single_click(true);
        app_list.style_context().add_class("kanso-app-list");
        app_list.add_events(
            EventMask::BUTTON_PRESS_MASK
                | EventMask::BUTTON_RELEASE_MASK
                | EventMask::POINTER_MOTION_MASK
                | EventMask::SCROLL_MASK
                | EventMask::SMOOTH_SCROLL_MASK,
        );
        app_scroll.add(&app_list);
        apps_pane.pack_start(&app_scroll, true, true, 0);

        // 3. Right column: Pinned Apps board with Grid toggle at the top
        let pinned_pane = GtkBox::new(Orientation::Vertical, 0);
        pinned_pane.style_context().add_class("kanso-pinned-pane");
        pinned_pane.set_hexpand(true);
        pinned_pane.set_vexpand(true);

        let pinned_header = GtkBox::new(Orientation::Horizontal, 6);
        pinned_header.style_context().add_class("kanso-pane-header");
        pinned_header
            .style_context()
            .add_class("kanso-pinned-header");
        pinned_header.set_hexpand(true);

        let pinned_title = category::group("Pinned");
        pinned_title.set_valign(Align::Center);
        pinned_title.set_hexpand(true);

        let btn_grid_toggle = build_grid_toggle_button();
        pinned_header.pack_start(&pinned_title, true, true, 0);
        pinned_header.pack_end(&btn_grid_toggle, false, false, 0);
        pinned_pane.pack_start(&pinned_header, false, false, 0);

        let pinned_scroll = launcher_scroll(true);

        let pinned_event_box = EventBox::new();
        pinned_event_box.set_visible_window(false);
        pinned_event_box.set_above_child(false);
        pinned_event_box.set_has_tooltip(false);
        pinned_event_box.add_events(
            EventMask::BUTTON_PRESS_MASK
                | EventMask::BUTTON_RELEASE_MASK
                | EventMask::POINTER_MOTION_MASK
                | EventMask::LEAVE_NOTIFY_MASK
                | EventMask::SCROLL_MASK
                | EventMask::SMOOTH_SCROLL_MASK,
        );

        let pinned_fixed = Fixed::new();
        pinned_fixed
            .style_context()
            .add_class("kanso-pinned-canvas");
        pinned_fixed.set_hexpand(true);
        pinned_fixed.set_vexpand(true);
        pinned_event_box.add(&pinned_fixed);
        pinned_scroll.add(&pinned_event_box);
        pinned_pane.pack_start(&pinned_scroll, true, true, 0);

        body.pack_start(&action_rail, false, true, 0);
        body.pack_start(&apps_pane, false, true, 0);
        body.pack_start(&pinned_pane, true, true, 0);
        frame.pack_start(&body, true, true, 0);

        let root_overlay = Overlay::new();
        root_overlay.add(&frame);

        // Pass-through bevel overlay renders the dynamic 2px inset glass bevel strictly
        // inside the frame's outline border and above child surfaces (e.g., `.kanso-action-rail`
        // and scrolled list/pinned panes) so the bottom bevel stays uniformly crisp.
        let bevel_overlay = GtkBox::new(Orientation::Vertical, 0);
        bevel_overlay.set_hexpand(true);
        bevel_overlay.set_vexpand(true);
        bevel_overlay.set_halign(Align::Fill);
        bevel_overlay.set_valign(Align::Fill);
        bevel_overlay
            .style_context()
            .add_class("kanso-launcher-bevel-overlay");
        apply_extruded_classes(
            frame.upcast_ref(),
            bevel_overlay.upcast_ref(),
            &window,
            &anchor,
        );
        root_overlay.add_overlay(&bevel_overlay);
        root_overlay.set_overlay_pass_through(&bevel_overlay, true);

        let drag_overlay_fixed = Fixed::new();
        drag_overlay_fixed.set_hexpand(true);
        drag_overlay_fixed.set_vexpand(true);
        drag_overlay_fixed
            .style_context()
            .add_class("kanso-drag-overlay");
        root_overlay.add_overlay(&drag_overlay_fixed);
        root_overlay.set_overlay_pass_through(&drag_overlay_fixed, true);

        window.add(&root_overlay);

        let initial_grouping = config.default_grouping;
        let initial_canvas_h = (config.height_px - 96).max(240);

        let daemon = Rc::new(RefCell::new(Self {
            self_weak: Weak::new(),
            paths,
            config,
            anchor,
            index,
            config_fingerprint,
            style_fingerprint,
            apps_fingerprint,
            active_grouping: initial_grouping,
            displayed_rows: Vec::new(),
            category_header_rows: Vec::new(),
            visible: false,
            last_focus_auto_hide: None,
            suppress_search_changed: false,
            showing_search_results: false,
            apps_dirty: false,
            pinned_dirty: false,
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
            extrude_anim,
            last_extruded_state: None,
            last_backdrop_input_shape: None,
            pinned_metrics,
            pinned_canvas_height: initial_canvas_h,
            pinned_tiles: Vec::new(),
            pinned_hover: PinnedHoverTooltipState::new(),
            pinned_drag: None,
            app_list_drag: None,
            suppress_app_row_activation: false,
            suppress_cancelled_app_list_release: false,
            pinned_drag_scroll_source: None,
            pinned_drag_scroll_last_tick: None,
            provider,
            backdrop,
            window,
            root_overlay,
            drag_overlay_fixed,
            frame,
            bevel_overlay,
            search_entry,
            action_rail,
            settings_btn,
            power_btn,
            power_menu,
            context_menu,
            popup_menu_open,
            apps_pane,
            btn_group_az,
            btn_group_cat,
            app_list,
            app_scroll,
            pinned_pane,
            btn_grid_toggle,
            pinned_scroll,
            pinned_event_box,
            pinned_fixed,
        }));

        daemon.borrow_mut().self_weak = Rc::downgrade(&daemon);

        Self::populate_power_menu(&daemon);
        Self::connect_signals(&daemon);
        Self::attach_missing_monitors(&daemon);

        {
            let mut state = daemon.borrow_mut();
            state.sync_grouping_buttons();
            state.sync_grid_toggle_button();
            state.populate_app_list(initial_grouping);
            state.rebuild_pinned_board();
            // Pre-show child widgets and measure preferred layout once at startup so
            // even the very first `show()` skips recursive `show_all()`, CSS matching,
            // and initial Pango font layout warm-up.
            state.root_overlay.show_all();
            let _ = state.frame.preferred_size();
        }

        daemon
    }

    fn populate_power_menu(daemon: &Rc<RefCell<Self>>) {
        let power_menu = daemon.borrow().power_menu.clone();

        for action in default_power_actions() {
            if action.separator_before {
                let sep = SeparatorMenuItem::new();
                sep.style_context().add_class("kanso-power-sep");
                power_menu.append(&sep);
            }

            let item = build_power_menu_item(&action);
            let daemon_ref = Rc::clone(daemon);
            let verb = action.kind.verb().to_string();
            item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.hide(false);
                }
                if let Some(argv) = resolve_power_command(&verb) {
                    if let Err(err) = spawn_detached(&argv, None) {
                        eprintln!("[kanso-launcher] {err}");
                    }
                }
            });
            power_menu.append(&item);
        }

        power_menu.show_all();
    }

    fn close_popup_menus(&self) {
        if self.context_menu.is_visible() {
            self.context_menu.popdown();
        }
        if self.power_menu.is_visible() {
            self.power_menu.popdown();
        }
        self.popup_menu_open.set(false);
        self.power_btn.style_context().remove_class("active");
    }

    fn connect_signals(daemon: &Rc<RefCell<Self>>) {
        let d = daemon.borrow();

        // Clicking outside on the transparent backdrop closes the launcher cleanly
        // (unless a right-click is cancelling an active drag).
        {
            let daemon_ref = Rc::clone(daemon);
            d.backdrop.connect_button_press_event(move |_, ev| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if ev.button() == 3 {
                        let button1_held = ev.state().contains(ModifierType::BUTTON1_MASK);
                        if state.cancel_drag_for_right_click(button1_held) {
                            return glib::Propagation::Stop;
                        }
                    }
                    let (px, py) = ev.position();
                    if let Some((_, _, cutout)) = state.last_backdrop_input_shape {
                        if cutout.contains_point(px, py) {
                            return glib::Propagation::Stop;
                        }
                    }
                    state.hide(false);
                }
                glib::Propagation::Stop
            });
        }

        // Right-clicking anywhere inside the launcher during an active drag cancels
        // the drag without opening any context menu.
        {
            let daemon_ref = Rc::clone(daemon);
            d.window.connect_button_press_event(move |_, ev| {
                if ev.button() == 3 {
                    let button1_held = ev.state().contains(ModifierType::BUTTON1_MASK);
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        if state.cancel_drag_for_right_click(button1_held) {
                            return glib::Propagation::Stop;
                        }
                    }
                }
                glib::Propagation::Proceed
            });
        }

        // Keep a launcher-shaped hole punched out of the backdrop's Wayland input
        // region so the full-screen backdrop can never steal hover or click events
        // meant for the launcher, regardless of intra-layer stacking order.
        {
            let daemon_ref = Rc::clone(daemon);
            d.backdrop.connect_map(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.update_backdrop_input_region(true);
                }
            });
        }
        {
            let daemon_ref = Rc::clone(daemon);
            d.backdrop.connect_size_allocate(move |_, _| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.update_backdrop_input_region(false);
                }
            });
        }
        {
            let daemon_ref = Rc::clone(daemon);
            d.window.connect_size_allocate(move |_, _| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.update_backdrop_input_region(false);
                }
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
        // Ignore focus-out while one of our own xdg_popup GtkMenus holds the Wayland grab.
        {
            let daemon_ref = Rc::clone(daemon);
            d.window.connect_focus_out_event(move |_, _| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if state.visible && !state.popup_menu_open.get() {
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

        // Right-clicking or invoking the context menu in the search bar opens a bounded
        // Acrylic context menu inside the launcher instead of GTK3's unconstrained entry popup.
        {
            let daemon_ref = Rc::clone(daemon);
            d.search_entry.connect_button_press_event(move |entry, ev| {
                if ev.button() != 3 {
                    return glib::Propagation::Proceed;
                }
                let button1_held = ev.state().contains(ModifierType::BUTTON1_MASK);
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if state.cancel_drag_for_right_click(button1_held) {
                        return glib::Propagation::Stop;
                    }
                }
                entry.grab_focus_without_selecting();
                let coords = daemon_ref.try_borrow().ok().and_then(|state| {
                    event_coords_in_window(ev, &state.window).or_else(|| {
                        let (x, y) = ev.position();
                        entry.translate_coordinates(
                            &state.window,
                            x.round() as i32,
                            y.round() as i32,
                        )
                    })
                });
                if let Some((win_x, win_y)) = coords {
                    Self::show_search_entry_context_menu(&daemon_ref, win_x, win_y);
                }
                glib::Propagation::Stop
            });
        }
        {
            let daemon_ref = Rc::clone(daemon);
            d.search_entry.connect_popup_menu(move |entry| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if state.has_active_drag() {
                        let had_app_list_drag = state.app_list_drag.is_some();
                        state.cancel_all_drags();
                        if had_app_list_drag {
                            state.suppress_cancelled_app_list_release = true;
                        }
                        return true;
                    }
                }
                entry.grab_focus_without_selecting();
                let alloc = entry.allocation();
                let coords = daemon_ref.try_borrow().ok().and_then(|state| {
                    entry.translate_coordinates(&state.window, alloc.width() / 2, alloc.height())
                });
                if let Some((win_x, win_y)) = coords {
                    Self::show_search_entry_context_menu(&daemon_ref, win_x, win_y);
                }
                true
            });
        }

        // Grouping switcher: A–Z button (left click switches, right click opens default-grouping menu)
        {
            let daemon_ref = Rc::clone(daemon);
            d.btn_group_az.connect_clicked(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.clear_search_entry_silently();
                    state.set_active_grouping(AppGroupingMode::Alphabetical);
                }
            });
        }
        {
            let daemon_ref = Rc::clone(daemon);
            d.btn_group_az.connect_button_press_event(move |btn, ev| {
                if ev.button() == 3 {
                    let button1_held = ev.state().contains(ModifierType::BUTTON1_MASK);
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        if state.cancel_drag_for_right_click(button1_held) {
                            return glib::Propagation::Stop;
                        }
                    }
                    Self::show_grouping_context_menu(
                        &daemon_ref,
                        btn.upcast_ref::<Widget>(),
                        AppGroupingMode::Alphabetical,
                    );
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }

        // Grouping switcher: Categories button (left click switches, right click opens default-grouping menu)
        {
            let daemon_ref = Rc::clone(daemon);
            d.btn_group_cat.connect_clicked(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.clear_search_entry_silently();
                    state.set_active_grouping(AppGroupingMode::Categories);
                }
            });
        }
        {
            let daemon_ref = Rc::clone(daemon);
            d.btn_group_cat.connect_button_press_event(move |btn, ev| {
                if ev.button() == 3 {
                    let button1_held = ev.state().contains(ModifierType::BUTTON1_MASK);
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        if state.cancel_drag_for_right_click(button1_held) {
                            return glib::Propagation::Stop;
                        }
                    }
                    Self::show_grouping_context_menu(
                        &daemon_ref,
                        btn.upcast_ref::<Widget>(),
                        AppGroupingMode::Categories,
                    );
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }

        // Clicking or pressing Enter/Space on an app row launches it detached and hides the menu.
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
                    if state.suppress_app_row_activation
                        || state.app_list_drag.as_ref().is_some_and(|d| d.dragging)
                    {
                        return;
                    }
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

        // App list pointer press:
        // - Left button arms a potential drag-to-pin gesture (short click still launches via row_activated).
        // - Right button opens the Pin/Unpin + Open context menu.
        {
            let daemon_ref = Rc::clone(daemon);
            d.app_list.connect_button_press_event(move |list, ev| {
                let (x, y) = ev.position();
                if ev.button() == 1 {
                    let Some(row) = list.row_at_y(y as i32) else {
                        return glib::Propagation::Proceed;
                    };
                    let idx = row.index();
                    if idx >= 0 {
                        if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                            let (win_x, win_y) = event_coords_in_window_f64(
                                ev.window().as_ref(),
                                (x, y),
                                &state.window,
                            )
                            .or_else(|| {
                                list.translate_coordinates(
                                    &state.window,
                                    x.round() as i32,
                                    y.round() as i32,
                                )
                                .map(|(wx, wy)| (f64::from(wx), f64::from(wy)))
                            })
                            .unwrap_or((x, y));
                            state.begin_app_list_pointer_press(idx, win_x, win_y);
                        }
                    }
                    return glib::Propagation::Proceed;
                }
                if ev.button() != 3 {
                    return glib::Propagation::Proceed;
                }
                let button1_held = ev.state().contains(ModifierType::BUTTON1_MASK);
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if state.cancel_drag_for_right_click(button1_held) {
                        return glib::Propagation::Stop;
                    }
                }
                let Some(row) = list.row_at_y(y as i32) else {
                    return glib::Propagation::Stop;
                };
                let idx = row.index();
                if idx < 0 {
                    return glib::Propagation::Stop;
                }
                let item = {
                    let Ok(state) = daemon_ref.try_borrow() else {
                        return glib::Propagation::Stop;
                    };
                    state
                        .displayed_rows
                        .get(idx as usize)
                        .and_then(|entry| entry.clone())
                };
                if let Some(item) = item {
                    list.select_row(Some(&row));
                    Self::show_app_row_context_menu(
                        &daemon_ref,
                        list.upcast_ref::<Widget>(),
                        x,
                        y,
                        item,
                    );
                }
                glib::Propagation::Stop
            });
        }

        // App list pointer motion: smoothly drag an app across into the Pinned board.
        {
            let daemon_ref = Rc::clone(daemon);
            d.app_list.connect_motion_notify_event(move |list, ev| {
                let Ok(mut state) = daemon_ref.try_borrow_mut() else {
                    return glib::Propagation::Proceed;
                };
                if state.app_list_drag.is_none() {
                    return glib::Propagation::Proceed;
                }
                let (x, y) = ev.position();
                let (win_x, win_y) =
                    event_coords_in_window_f64(ev.window().as_ref(), (x, y), &state.window)
                        .or_else(|| {
                            list.translate_coordinates(
                                &state.window,
                                x.round() as i32,
                                y.round() as i32,
                            )
                            .map(|(wx, wy)| (f64::from(wx), f64::from(wy)))
                        })
                        .unwrap_or((x, y));
                if state.handle_app_list_pointer_motion(win_x, win_y) {
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }

        // App list pointer release: commit drag-to-pin if dragged, otherwise allow click activation.
        {
            let daemon_ref = Rc::clone(daemon);
            d.app_list.connect_button_release_event(move |list, ev| {
                if ev.button() != 1 {
                    return glib::Propagation::Proceed;
                }
                let handled_drag = {
                    let Ok(mut state) = daemon_ref.try_borrow_mut() else {
                        return glib::Propagation::Proceed;
                    };
                    if state.app_list_drag.is_none() {
                        if state.suppress_cancelled_app_list_release {
                            state.suppress_cancelled_app_list_release = false;
                            state.suppress_app_row_activation = true;
                            true
                        } else {
                            return glib::Propagation::Proceed;
                        }
                    } else {
                        let (x, y) = ev.position();
                        let (win_x, win_y) =
                            event_coords_in_window_f64(ev.window().as_ref(), (x, y), &state.window)
                                .or_else(|| {
                                    list.translate_coordinates(
                                        &state.window,
                                        x.round() as i32,
                                        y.round() as i32,
                                    )
                                    .map(|(wx, wy)| (f64::from(wx), f64::from(wy)))
                                })
                                .unwrap_or((x, y));
                        let was_drag = state.finish_app_list_pointer_release(win_x, win_y);
                        if was_drag {
                            state.suppress_app_row_activation = true;
                        }
                        was_drag
                    }
                };
                if handled_drag {
                    let daemon_idle = Rc::clone(&daemon_ref);
                    glib::idle_add_local_once(move || {
                        if let Ok(mut state) = daemon_idle.try_borrow_mut() {
                            state.suppress_app_row_activation = false;
                        }
                    });
                }
                glib::Propagation::Proceed
            });
        }

        // Scroll wheel / touchpad scroll while dragging from the app list over the pinned board.
        {
            let daemon_ref = Rc::clone(daemon);
            d.app_list.connect_scroll_event(move |_, ev| {
                let Ok(mut state) = daemon_ref.try_borrow_mut() else {
                    return glib::Propagation::Proceed;
                };
                if !state.app_list_drag.as_ref().is_some_and(|d| d.dragging) {
                    return glib::Propagation::Proceed;
                }
                let step = state
                    .pinned_scroll
                    .vadjustment()
                    .step_increment()
                    .max(f64::from(state.pinned_metrics.pitch_px()));
                let delta_y = match ev.direction() {
                    ScrollDirection::Up => -step,
                    ScrollDirection::Down => step,
                    ScrollDirection::Smooth => ev.delta().1 * step,
                    _ => 0.0,
                };
                if delta_y.abs() > f64::EPSILON {
                    state.handle_app_list_drag_scroll_wheel(delta_y);
                }
                glib::Propagation::Stop
            });
        }

        // Pinned pane top toggle: enable / disable grid snapping.
        {
            let daemon_ref = Rc::clone(daemon);
            d.btn_grid_toggle.connect_clicked(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.toggle_pinned_grid();
                }
            });
        }

        // Pinned canvas Cairo overlay: subtle grid guides + live drop preview while dragging.
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_fixed.connect_draw(move |fixed, cr| {
                if let Ok(state) = daemon_ref.try_borrow() {
                    if state.config.pinned_grid_enabled {
                        let active_overlay = state
                            .pinned_drag
                            .as_ref()
                            .filter(|d| d.dragging && !d.over_unpin_zone)
                            .map(|d| (d.size, d.preview_plan.as_ref()))
                            .or_else(|| {
                                state
                                    .app_list_drag
                                    .as_ref()
                                    .filter(|d| d.dragging && d.over_pinned)
                                    .map(|d| (d.size, d.preview_plan.as_ref()))
                            });
                        if let Some((drag_size, preview_plan)) = active_overlay {
                            let h = fixed.allocated_height().max(state.pinned_canvas_height);
                            draw_pinned_grid_overlay(
                                cr,
                                &fixed.style_context(),
                                state.pinned_metrics,
                                h,
                                drag_size,
                                preview_plan,
                            );
                        }
                    }
                }
                glib::Propagation::Proceed
            });
        }

        // Pinned canvas tooltips (only allowed for live hovered tile while visible and not dragging).
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_event_box
                .connect_query_tooltip(move |_, x, y, keyboard, tooltip| {
                    let Ok(state) = daemon_ref.try_borrow() else {
                        return false;
                    };
                    let dragging = state.pinned_drag.as_ref().is_some_and(|d| d.dragging)
                        || state.app_list_drag.as_ref().is_some_and(|d| d.dragging);
                    let Some(tile) = state.hit_test_pinned_tile(f64::from(x), f64::from(y)) else {
                        return false;
                    };
                    if !state.pinned_hover.should_show_tooltip(
                        state.visible && !state.popup_menu_open.get(),
                        dragging,
                        keyboard,
                        Some(&tile.desktop_id),
                    ) {
                        return false;
                    }
                    tooltip.set_tip_area(&Rectangle::new(
                        tile.x,
                        tile.y,
                        tile.side_px,
                        tile.side_px,
                    ));
                    tooltip.set_text(Some(&tile.tooltip_text()));
                    true
                });
        }

        // Pinned canvas pointer press (left click/drag start, right click context menu).
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_event_box
                .connect_button_press_event(move |evbox, ev| {
                    let (x, y) = ev.position();
                    if ev.button() == 1 {
                        if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                            state.dismiss_pinned_tooltip();
                            let (win_x, win_y) = event_coords_in_window_f64(
                                ev.window().as_ref(),
                                (x, y),
                                &state.window,
                            )
                            .or_else(|| {
                                evbox
                                    .translate_coordinates(
                                        &state.window,
                                        x.round() as i32,
                                        y.round() as i32,
                                    )
                                    .map(|(wx, wy)| (f64::from(wx), f64::from(wy)))
                            })
                            .unwrap_or((x, y));
                            if state.begin_pinned_pointer_press(x, y, win_x, win_y) {
                                return glib::Propagation::Stop;
                            }
                        }
                        return glib::Propagation::Proceed;
                    }
                    if ev.button() == 3 {
                        let button1_held = ev.state().contains(ModifierType::BUTTON1_MASK);
                        let hit_tile = {
                            let Ok(mut state) = daemon_ref.try_borrow_mut() else {
                                return glib::Propagation::Stop;
                            };
                            state.dismiss_pinned_tooltip();
                            if state.cancel_drag_for_right_click(button1_held) {
                                return glib::Propagation::Stop;
                            }
                            state
                                .hit_test_pinned_tile(x, y)
                                .map(|t| (t.desktop_id.clone(), t.item.clone(), t.size))
                        };
                        if let Some((desktop_id, item, size)) = hit_tile {
                            Self::show_pinned_tile_context_menu(
                                &daemon_ref,
                                evbox.upcast_ref::<Widget>(),
                                x,
                                y,
                                desktop_id,
                                item,
                                size,
                            );
                        } else {
                            Self::show_pinned_board_context_menu(
                                &daemon_ref,
                                evbox.upcast_ref::<Widget>(),
                                x,
                                y,
                            );
                        }
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                });
        }

        // Pinned canvas pointer motion (hover highlight + smooth live dragging / cross-pane unpin).
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_event_box
                .connect_motion_notify_event(move |evbox, ev| {
                    let (x, y) = ev.position();
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        let (win_x, win_y) =
                            event_coords_in_window_f64(ev.window().as_ref(), (x, y), &state.window)
                                .or_else(|| {
                                    evbox
                                        .translate_coordinates(
                                            &state.window,
                                            x.round() as i32,
                                            y.round() as i32,
                                        )
                                        .map(|(wx, wy)| (f64::from(wx), f64::from(wy)))
                                })
                                .unwrap_or((x, y));
                        if state.handle_pinned_pointer_motion(x, y, win_x, win_y) {
                            return glib::Propagation::Stop;
                        }
                    }
                    glib::Propagation::Proceed
                });
        }

        // Pinned canvas pointer release (click -> launch app; drag -> commit placement or unpin).
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_event_box
                .connect_button_release_event(move |evbox, ev| {
                    if ev.button() != 1 {
                        return glib::Propagation::Proceed;
                    }
                    let launch_target = {
                        let Ok(mut state) = daemon_ref.try_borrow_mut() else {
                            return glib::Propagation::Proceed;
                        };
                        let (x, y) = ev.position();
                        let (win_x, win_y) =
                            event_coords_in_window_f64(ev.window().as_ref(), (x, y), &state.window)
                                .or_else(|| {
                                    evbox
                                        .translate_coordinates(
                                            &state.window,
                                            x.round() as i32,
                                            y.round() as i32,
                                        )
                                        .map(|(wx, wy)| (f64::from(wx), f64::from(wy)))
                                })
                                .unwrap_or((x, y));
                        state.finish_pinned_pointer_release(win_x, win_y)
                    };
                    if let Some(item) = launch_target {
                        if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                            state.hide(false);
                        }
                        if let Err(err) = launch_item(&item) {
                            eprintln!("[kanso-launcher] {err}");
                        }
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                });
        }

        // Clear tile hover highlight and disarm tooltips when cursor leaves the pinned canvas.
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_event_box.connect_leave_notify_event(move |_, _| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if state.pinned_drag.is_none() {
                        state.clear_pinned_hover();
                        state.dismiss_pinned_tooltip();
                    }
                }
                glib::Propagation::Proceed
            });
        }

        // Guard static button tooltips so GTK3/Wayland never replays a stale button
        // tooltip from a previous open until fresh pointer motion lands on that button.
        for btn in [
            &d.settings_btn,
            &d.power_btn,
            &d.btn_group_az,
            &d.btn_group_cat,
            &d.btn_grid_toggle,
        ] {
            Self::wire_button_tooltip_guards(daemon, btn);
        }

        // Scroll wheel / touchpad scroll while dragging a pinned tile scrolls the board
        // and keeps the dragged tile anchored under the cursor.
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_event_box.connect_scroll_event(move |_, ev| {
                let Ok(mut state) = daemon_ref.try_borrow_mut() else {
                    return glib::Propagation::Proceed;
                };
                if state.pinned_drag.is_none() {
                    return glib::Propagation::Proceed;
                }
                let step = state
                    .pinned_scroll
                    .vadjustment()
                    .step_increment()
                    .max(f64::from(state.pinned_metrics.pitch_px()));
                let delta_y = match ev.direction() {
                    ScrollDirection::Up => -step,
                    ScrollDirection::Down => step,
                    ScrollDirection::Smooth => ev.delta().1 * step,
                    _ => 0.0,
                };
                if delta_y.abs() > f64::EPSILON {
                    let (px, py) = ev.position();
                    state.handle_pinned_drag_scroll_wheel(px, py, delta_y);
                }
                glib::Propagation::Stop
            });
        }

        // Left utility rail: Settings button launches Kanso Settings detached.
        {
            let daemon_ref = Rc::clone(daemon);
            d.settings_btn.connect_clicked(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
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
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.dismiss_all_tooltips();
                }
                if let Ok(state) = daemon_ref.try_borrow() {
                    if state.context_menu.is_visible() {
                        state.context_menu.popdown();
                    }
                    if state.power_menu.is_visible() {
                        state.power_menu.popdown();
                    } else {
                        state.popup_power_menu();
                    }
                }
            });
        }

        // Sync active button styling and return keyboard focus when power menu closes.
        {
            let daemon_ref = Rc::clone(daemon);
            d.power_menu.connect_deactivate(move |_| {
                let daemon_idle = Rc::clone(&daemon_ref);
                glib::idle_add_local_once(move || {
                    if let Ok(state) = daemon_idle.try_borrow() {
                        state.power_btn.style_context().remove_class("active");
                        state
                            .popup_menu_open
                            .set(state.power_menu.is_visible() || state.context_menu.is_visible());
                        if state.visible && !state.popup_menu_open.get() {
                            state.focus_search_without_selecting();
                        }
                    }
                });
            });
        }

        // Return focus smoothly to search when a context menu closes while launcher stays visible.
        {
            let daemon_ref = Rc::clone(daemon);
            d.context_menu.connect_deactivate(move |_| {
                let daemon_idle = Rc::clone(&daemon_ref);
                glib::idle_add_local_once(move || {
                    if let Ok(state) = daemon_idle.try_borrow() {
                        state
                            .popup_menu_open
                            .set(state.power_menu.is_visible() || state.context_menu.is_visible());
                        if state.visible && !state.popup_menu_open.get() {
                            state.focus_search_without_selecting();
                        }
                    }
                });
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
                        state.pinned_dirty = true;
                        if !state.visible {
                            state.rebuild_dirty_views_while_hidden();
                        }
                    }
                }
            });
        }

        // Keyboard navigation:
        // - Esc closes open context/power popover first, cancels active drag, otherwise hides launcher.
        // - Up/Down while in search bar navigate the app list without leaving search focus.
        // - Tab cycles between Search and All Apps list.
        {
            let daemon_ref = Rc::clone(daemon);
            d.window.connect_key_press_event(move |_, ev| {
                let key = ev.keyval();
                if key == keys::Escape {
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        if state.context_menu.is_visible() || state.power_menu.is_visible() {
                            state.close_popup_menus();
                        } else if state.has_active_drag() {
                            let had_app_list_drag = state.app_list_drag.is_some();
                            state.cancel_all_drags();
                            if had_app_list_drag {
                                state.suppress_cancelled_app_list_release = true;
                            }
                        } else {
                            state.hide(false);
                        }
                    }
                    return glib::Propagation::Stop;
                }

                let Ok(state) = daemon_ref.try_borrow() else {
                    return glib::Propagation::Proceed;
                };
                if state.context_menu.is_visible() || state.power_menu.is_visible() {
                    return glib::Propagation::Proceed;
                }

                let focus_in_search = state.search_entry.has_focus();

                if focus_in_search {
                    if key == keys::Down {
                        state.move_app_selection(1);
                        return glib::Propagation::Stop;
                    }
                    if key == keys::Up {
                        state.move_app_selection(-1);
                        return glib::Propagation::Stop;
                    }
                }

                if key == keys::Tab || key == keys::ISO_Left_Tab {
                    if focus_in_search {
                        state.focus_app_list();
                    } else {
                        state.focus_search();
                    }
                    return glib::Propagation::Stop;
                }

                glib::Propagation::Proceed
            });
        }
    }

    fn current_window_dimensions(&self) -> (i32, i32) {
        let win_w = if self.window.allocated_width() > 1 {
            self.window.allocated_width()
        } else {
            self.config.width_px
        };
        let win_h = if self.window.allocated_height() > 1 {
            self.window.allocated_height()
        } else {
            self.config.height_px
        };
        (win_w.max(1), win_h.max(1))
    }

    fn popup_menu_bounded(
        &self,
        menu: &Menu,
        win_x: i32,
        win_y: i32,
        pref: PopupPlacementPreference,
    ) -> bool {
        let Some(gdk_win) = self.window.window() else {
            return false;
        };
        let (win_w, win_h) = self.current_window_dimensions();
        let (menu_w, menu_h) = measure_menu_natural_size(menu);
        let placement = resolve_popup_placement(
            (win_x, win_y),
            (menu_w, menu_h),
            (win_w, win_h),
            POPUP_EDGE_INSET_PX,
            pref,
        );
        let rect_x = placement.anchor_x.clamp(0, (win_w - 1).max(0));
        let rect_y = placement.anchor_y.clamp(0, (win_h - 1).max(0));
        self.popup_menu_open.set(true);
        menu.popup_at_rect(
            &gdk_win,
            &Rectangle::new(rect_x, rect_y, 1, 1),
            Gravity::NorthWest,
            popup_anchor_to_gravity(placement.menu_anchor),
            None,
        );
        true
    }

    fn popup_power_menu(&self) {
        let alloc = self.power_btn.allocation();
        let (win_x, win_y) = self
            .power_btn
            .translate_coordinates(&self.window, alloc.width(), alloc.height())
            .unwrap_or((self.config.action_rail_width_px, self.config.height_px));
        if self.popup_menu_bounded(
            &self.power_menu,
            win_x,
            win_y,
            PopupPlacementPreference::POWER_MENU,
        ) {
            self.power_btn.style_context().add_class("active");
        }
    }

    fn popup_context_menu(
        daemon: &Rc<RefCell<Self>>,
        source: &Widget,
        local_x: f64,
        local_y: f64,
        items: Vec<MenuItem>,
    ) {
        let (win_x, win_y) = {
            let Ok(state) = daemon.try_borrow() else {
                return;
            };
            source
                .translate_coordinates(
                    &state.window,
                    local_x.round() as i32,
                    local_y.round() as i32,
                )
                .unwrap_or((local_x.round() as i32, local_y.round() as i32))
        };
        Self::popup_context_menu_at_window_pos(daemon, win_x, win_y, items);
    }

    fn popup_context_menu_at_window_pos(
        daemon: &Rc<RefCell<Self>>,
        win_x: i32,
        win_y: i32,
        items: Vec<MenuItem>,
    ) {
        if let Ok(mut state) = daemon.try_borrow_mut() {
            state.dismiss_all_tooltips();
        }
        let Ok(state) = daemon.try_borrow() else {
            return;
        };
        if state.power_menu.is_visible() {
            state.power_menu.popdown();
        }
        if state.context_menu.is_visible() {
            state.context_menu.popdown();
        }
        for child in state.context_menu.children() {
            state.context_menu.remove(&child);
        }
        for item in items {
            state.context_menu.append(&item);
        }
        state.context_menu.show_all();
        state.context_menu.queue_resize();
        if let Some(toplevel) = state
            .context_menu
            .toplevel()
            .and_then(|w| w.downcast::<Window>().ok())
        {
            toplevel.resize(1, 1);
        }

        state.popup_menu_bounded(
            &state.context_menu,
            win_x,
            win_y,
            PopupPlacementPreference::CONTEXT_MENU,
        );
    }

    fn show_search_entry_context_menu(daemon: &Rc<RefCell<Self>>, win_x: i32, win_y: i32) {
        let (has_selection, has_text, entry) = {
            let Ok(state) = daemon.try_borrow() else {
                return;
            };
            (
                state.search_entry.selection_bounds().is_some(),
                !state.search_entry.text().is_empty(),
                state.search_entry.clone(),
            )
        };

        let cut_item = build_context_menu_item("edit-cut-symbolic", "Cut", false);
        cut_item.set_sensitive(has_selection);
        {
            let daemon_ref = Rc::clone(daemon);
            let entry_ref = entry.clone();
            cut_item.connect_activate(move |_| {
                entry_ref.cut_clipboard();
                if let Ok(state) = daemon_ref.try_borrow() {
                    state.close_popup_menus();
                }
            });
        }

        let copy_item = build_context_menu_item("edit-copy-symbolic", "Copy", false);
        copy_item.set_sensitive(has_selection);
        {
            let daemon_ref = Rc::clone(daemon);
            let entry_ref = entry.clone();
            copy_item.connect_activate(move |_| {
                entry_ref.copy_clipboard();
                if let Ok(state) = daemon_ref.try_borrow() {
                    state.close_popup_menus();
                }
            });
        }

        let paste_item = build_context_menu_item("edit-paste-symbolic", "Paste", false);
        {
            let daemon_ref = Rc::clone(daemon);
            let entry_ref = entry.clone();
            paste_item.connect_activate(move |_| {
                entry_ref.grab_focus_without_selecting();
                entry_ref.paste_clipboard();
                if let Ok(state) = daemon_ref.try_borrow() {
                    state.close_popup_menus();
                }
            });
        }

        let select_all_item =
            build_context_menu_item("edit-select-all-symbolic", "Select All", false);
        select_all_item.set_sensitive(has_text);
        {
            let daemon_ref = Rc::clone(daemon);
            let entry_ref = entry.clone();
            select_all_item.connect_activate(move |_| {
                if let Ok(state) = daemon_ref.try_borrow() {
                    state.close_popup_menus();
                }
                entry_ref.grab_focus_without_selecting();
                entry_ref.select_region(0, -1);
            });
        }

        let clear_item = build_context_menu_item("edit-clear-symbolic", "Clear", false);
        clear_item.set_sensitive(has_text);
        {
            let daemon_ref = Rc::clone(daemon);
            let entry_ref = entry.clone();
            clear_item.connect_activate(move |_| {
                if let Ok(state) = daemon_ref.try_borrow() {
                    state.close_popup_menus();
                }
                entry_ref.set_text("");
                entry_ref.grab_focus_without_selecting();
            });
        }

        Self::popup_context_menu_at_window_pos(
            daemon,
            win_x,
            win_y,
            vec![
                cut_item,
                copy_item,
                paste_item,
                build_context_separator().upcast(),
                select_all_item,
                clear_item,
            ],
        );
    }

    fn show_grouping_context_menu(
        daemon: &Rc<RefCell<Self>>,
        btn: &Widget,
        target_mode: AppGroupingMode,
    ) {
        let is_default = daemon
            .try_borrow()
            .is_ok_and(|s| s.config.default_grouping == target_mode);

        let mode_name = match target_mode {
            AppGroupingMode::Alphabetical => "A–Z",
            AppGroupingMode::Categories => "Categories",
        };

        let item_default = if is_default {
            build_context_menu_item(
                "object-select-symbolic",
                &format!("{mode_name} is default"),
                true,
            )
        } else {
            build_context_menu_item(
                "starred-symbolic",
                &format!("Set {mode_name} as default"),
                false,
            )
        };

        let daemon_ref = Rc::clone(daemon);
        item_default.connect_activate(move |_| {
            if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                state.close_popup_menus();
                state.set_default_grouping(target_mode);
            }
        });

        let alloc = btn.allocation();
        Self::popup_context_menu(
            daemon,
            btn,
            f64::from(alloc.width()) / 2.0,
            f64::from(alloc.height()),
            vec![item_default],
        );
    }

    fn show_app_row_context_menu(
        daemon: &Rc<RefCell<Self>>,
        source: &Widget,
        local_x: f64,
        local_y: f64,
        item: LauncherItem,
    ) {
        let currently_pinned = daemon
            .try_borrow()
            .is_ok_and(|s| is_pinned(&s.config.pinned_items, &item.id));

        let appimage_id = item.appimage_id.clone();
        let flatpak_id = item.flatpak_id.clone();

        // Open
        let open_item = build_context_menu_item("system-run-symbolic", "Open", false);
        {
            let daemon_ref = Rc::clone(daemon);
            let item_clone = item.clone();
            open_item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.hide(false);
                }
                if let Err(err) = launch_item(&item_clone) {
                    eprintln!("[kanso-launcher] {err}");
                }
            });
        }

        // Restart
        let restart_menu_item = build_context_menu_item("view-refresh-symbolic", "Restart", false);
        {
            let daemon_ref = Rc::clone(daemon);
            let item_clone = item.clone();
            restart_menu_item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.hide(false);
                }
                restart_item(item_clone.clone());
            });
        }

        // Pin / Unpin
        let pin_item = if currently_pinned {
            build_context_menu_item("list-remove-symbolic", "Unpin from Start", false)
        } else {
            build_context_menu_item("view-pin-symbolic", "Pin to Start", false)
        };
        {
            let daemon_ref = Rc::clone(daemon);
            let desktop_id = item.id.clone();
            pin_item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    if currently_pinned {
                        state.unpin_app_and_save(&desktop_id);
                    } else {
                        state.pin_app_and_save(&desktop_id);
                    }
                }
            });
        }

        let mut menu_items: Vec<MenuItem> = vec![
            open_item,
            restart_menu_item,
            build_context_separator().upcast(),
            pin_item,
        ];

        // Uninstall option for Kanso-integrated AppImages and Flatpaks
        if let Some(appimage_id) = appimage_id {
            let uninstall_item =
                build_context_menu_item("edit-delete-symbolic", "Uninstall AppImage", false);
            let daemon_ref = Rc::clone(daemon);
            uninstall_item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.hide(false);
                }
                let argv = vec![
                    "kanso-appimage".to_string(),
                    "uninstall".to_string(),
                    "--gui".to_string(),
                    appimage_id.clone(),
                ];
                if let Err(err) = spawn_detached(&argv, None) {
                    eprintln!("[kanso-launcher] {err}");
                }
            });
            menu_items.push(build_context_separator().upcast());
            menu_items.push(uninstall_item);
        } else if let Some(flatpak_id) = flatpak_id {
            let uninstall_item =
                build_context_menu_item("edit-delete-symbolic", "Uninstall Flatpak", false);
            let daemon_ref = Rc::clone(daemon);
            uninstall_item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.hide(false);
                }
                let argv = vec![
                    "kanso-flatpak".to_string(),
                    "uninstall".to_string(),
                    "--gui".to_string(),
                    flatpak_id.clone(),
                ];
                if let Err(err) = spawn_detached(&argv, None) {
                    eprintln!("[kanso-launcher] {err}");
                }
            });
            menu_items.push(build_context_separator().upcast());
            menu_items.push(uninstall_item);
        }

        Self::popup_context_menu(daemon, source, local_x, local_y, menu_items);
    }

    fn show_pinned_tile_context_menu(
        daemon: &Rc<RefCell<Self>>,
        source: &Widget,
        local_x: f64,
        local_y: f64,
        desktop_id: String,
        item: LauncherItem,
        current_size: PinnedTileSize,
    ) {
        let appimage_id = item.appimage_id.clone();
        let flatpak_id = item.flatpak_id.clone();

        // Open
        let open_item = build_context_menu_item("system-run-symbolic", "Open", false);
        {
            let daemon_ref = Rc::clone(daemon);
            let item_clone = item.clone();
            open_item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.hide(false);
                }
                if let Err(err) = launch_item(&item_clone) {
                    eprintln!("[kanso-launcher] {err}");
                }
            });
        }

        // Restart
        let restart_menu_item = build_context_menu_item("view-refresh-symbolic", "Restart", false);
        {
            let daemon_ref = Rc::clone(daemon);
            let item_clone = item.clone();
            restart_menu_item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.hide(false);
                }
                restart_item(item_clone.clone());
            });
        }

        // Size: Big (2x, with label)
        let is_big = current_size == PinnedTileSize::Big;
        let big_item = build_context_menu_item(
            if is_big {
                "object-select-symbolic"
            } else {
                "zoom-in-symbolic"
            },
            "Big tile",
            is_big,
        );
        {
            let daemon_ref = Rc::clone(daemon);
            let id = desktop_id.clone();
            big_item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.resize_pinned_and_save(&id, PinnedTileSize::Big);
                }
            });
        }

        // Size: Small (icon only)
        let is_small = current_size == PinnedTileSize::Small;
        let small_item = build_context_menu_item(
            if is_small {
                "object-select-symbolic"
            } else {
                "zoom-out-symbolic"
            },
            "Small icon",
            is_small,
        );
        {
            let daemon_ref = Rc::clone(daemon);
            let id = desktop_id.clone();
            small_item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.resize_pinned_and_save(&id, PinnedTileSize::Small);
                }
            });
        }

        // Unpin
        let unpin_item = build_context_menu_item("list-remove-symbolic", "Unpin from Start", false);
        {
            let daemon_ref = Rc::clone(daemon);
            unpin_item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.unpin_app_and_save(&desktop_id);
                }
            });
        }

        let mut menu_items: Vec<MenuItem> = vec![
            open_item,
            restart_menu_item,
            build_context_separator().upcast(),
            big_item,
            small_item,
            build_context_separator().upcast(),
            unpin_item,
        ];

        if let Some(appimage_id) = appimage_id {
            let uninstall_item =
                build_context_menu_item("edit-delete-symbolic", "Uninstall AppImage", false);
            let daemon_ref = Rc::clone(daemon);
            uninstall_item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.hide(false);
                }
                let argv = vec![
                    "kanso-appimage".to_string(),
                    "uninstall".to_string(),
                    "--gui".to_string(),
                    appimage_id.clone(),
                ];
                if let Err(err) = spawn_detached(&argv, None) {
                    eprintln!("[kanso-launcher] {err}");
                }
            });
            menu_items.push(build_context_separator().upcast());
            menu_items.push(uninstall_item);
        } else if let Some(flatpak_id) = flatpak_id {
            let uninstall_item =
                build_context_menu_item("edit-delete-symbolic", "Uninstall Flatpak", false);
            let daemon_ref = Rc::clone(daemon);
            uninstall_item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.hide(false);
                }
                let argv = vec![
                    "kanso-flatpak".to_string(),
                    "uninstall".to_string(),
                    "--gui".to_string(),
                    flatpak_id.clone(),
                ];
                if let Err(err) = spawn_detached(&argv, None) {
                    eprintln!("[kanso-launcher] {err}");
                }
            });
            menu_items.push(build_context_separator().upcast());
            menu_items.push(uninstall_item);
        }

        Self::popup_context_menu(daemon, source, local_x, local_y, menu_items);
    }

    fn show_pinned_board_context_menu(
        daemon: &Rc<RefCell<Self>>,
        source: &Widget,
        local_x: f64,
        local_y: f64,
    ) {
        let grid_enabled = daemon
            .try_borrow()
            .is_ok_and(|s| s.config.pinned_grid_enabled);

        let toggle_item = build_context_menu_item(
            if grid_enabled {
                "object-select-symbolic"
            } else {
                "view-grid-symbolic"
            },
            "Snap to grid",
            grid_enabled,
        );
        {
            let daemon_ref = Rc::clone(daemon);
            toggle_item.connect_activate(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.toggle_pinned_grid();
                }
            });
        }

        Self::popup_context_menu(daemon, source, local_x, local_y, vec![toggle_item]);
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

    fn save_config_and_sync_fingerprint(&mut self) {
        if let Err(err) = save_launcher_config(&self.paths, &self.config) {
            eprintln!("[kanso-launcher] failed to save launcher.json: {err}");
        } else {
            self.config_fingerprint = self.paths.config_fingerprint();
        }
    }

    fn set_active_grouping(&mut self, mode: AppGroupingMode) {
        if self.active_grouping != mode || self.showing_search_results || self.apps_dirty {
            self.active_grouping = mode;
            self.sync_grouping_buttons();
            self.populate_app_list(mode);
        } else {
            self.sync_grouping_buttons();
        }
    }

    fn set_default_grouping(&mut self, mode: AppGroupingMode) {
        let changed = self.config.default_grouping != mode;
        self.config.default_grouping = mode;
        if changed {
            self.save_config_and_sync_fingerprint();
        }
        self.clear_search_entry_silently();
        self.set_active_grouping(mode);
    }

    fn wire_button_tooltip_guards(daemon: &Rc<RefCell<Self>>, btn: &Button) {
        btn.add_events(
            EventMask::POINTER_MOTION_MASK
                | EventMask::LEAVE_NOTIFY_MASK
                | EventMask::BUTTON_PRESS_MASK,
        );
        btn.set_has_tooltip(false);

        let daemon_ref = Rc::clone(daemon);
        btn.connect_motion_notify_event(move |b, _| {
            if let Ok(state) = daemon_ref.try_borrow() {
                if state.visible
                    && !state.popup_menu_open.get()
                    && !b.has_tooltip()
                    && b.tooltip_text().is_some()
                {
                    b.set_has_tooltip(true);
                }
            }
            glib::Propagation::Proceed
        });
        btn.connect_leave_notify_event(|b, _| {
            if b.has_tooltip() {
                b.set_has_tooltip(false);
            }
            glib::Propagation::Proceed
        });
        btn.connect_button_press_event(|b, _| {
            if b.has_tooltip() {
                b.set_has_tooltip(false);
            }
            glib::Propagation::Proceed
        });
    }

    fn dismiss_pinned_tooltip(&mut self) {
        self.pinned_hover.reset();
        if self.pinned_event_box.has_tooltip() {
            self.pinned_event_box.set_has_tooltip(false);
        }
        self.window.trigger_tooltip_query();
    }

    fn dismiss_all_tooltips(&mut self) {
        self.pinned_hover.reset();
        self.clear_pinned_hover();
        if self.pinned_event_box.has_tooltip() {
            self.pinned_event_box.set_has_tooltip(false);
        }
        for btn in [
            &self.settings_btn,
            &self.power_btn,
            &self.btn_group_az,
            &self.btn_group_cat,
            &self.btn_grid_toggle,
        ] {
            if btn.has_tooltip() {
                btn.set_has_tooltip(false);
            }
        }
        self.window.trigger_tooltip_query();
    }

    fn sync_grouping_buttons(&self) {
        let is_az = self.active_grouping == AppGroupingMode::Alphabetical;
        let default_az = self.config.default_grouping == AppGroupingMode::Alphabetical;

        set_css_class(&self.btn_group_az, "active", is_az);
        set_css_class(&self.btn_group_cat, "active", !is_az);

        update_button_tooltip_text(
            &self.btn_group_az,
            if default_az {
                "A–Z (Default) — right-click for options"
            } else {
                "A–Z — right-click to set as default"
            },
        );
        update_button_tooltip_text(
            &self.btn_group_cat,
            if !default_az {
                "Categories (Default) — right-click for options"
            } else {
                "Categories — right-click to set as default"
            },
        );
    }

    fn sync_grid_toggle_button(&self) {
        let enabled = self.config.pinned_grid_enabled;
        set_css_class(&self.btn_grid_toggle, "active", enabled);
        update_button_tooltip_text(
            &self.btn_grid_toggle,
            if enabled {
                "Grid snap on — click to disable for free placement"
            } else {
                "Grid snap off (free placement) — click to enable grid"
            },
        );
    }

    fn visible_pinned_entries(&self) -> Vec<PinnedAppEntry> {
        resolve_installed_pins(&self.config.pinned_items, &self.index)
            .into_iter()
            .map(|(entry, _)| entry.clone())
            .collect()
    }

    fn apply_visible_pins_back(&mut self, updated: Vec<PinnedAppEntry>) {
        let mut combined: Vec<PinnedAppEntry> = self
            .config
            .pinned_items
            .iter()
            .filter(|e| self.index.find_item_by_id(&e.desktop_id).is_none())
            .cloned()
            .collect();
        combined.extend(updated);
        self.config.pinned_items = combined;
    }

    fn toggle_pinned_grid(&mut self) {
        self.cancel_all_drags();
        self.pinned_metrics = PinnedBoardMetrics::for_launcher(&self.config);
        let mut visible = self.visible_pinned_entries();
        if self.config.pinned_grid_enabled {
            sync_free_from_grid(&mut visible, self.pinned_metrics);
            self.config.pinned_grid_enabled = false;
        } else {
            snap_all_to_grid(&mut visible, self.pinned_metrics);
            self.config.pinned_grid_enabled = true;
        }
        self.apply_visible_pins_back(visible);
        self.config.pinned_initialized = true;
        self.save_config_and_sync_fingerprint();
        self.sync_grid_toggle_button();
        self.reposition_pinned_tiles();
    }

    fn pin_app_and_save(&mut self, desktop_id: &str) {
        self.pinned_metrics = PinnedBoardMetrics::for_launcher(&self.config);
        if pin_app(&mut self.config, desktop_id, self.pinned_metrics) {
            self.save_config_and_sync_fingerprint();
            self.rebuild_pinned_board();
        }
    }

    fn unpin_app_and_save(&mut self, desktop_id: &str) {
        self.cancel_all_drags();
        if unpin_app(&mut self.config, desktop_id) {
            self.save_config_and_sync_fingerprint();
            self.rebuild_pinned_board();
        }
    }

    fn resize_pinned_and_save(&mut self, desktop_id: &str, new_size: PinnedTileSize) {
        self.cancel_all_drags();
        self.pinned_metrics = PinnedBoardMetrics::for_launcher(&self.config);
        if resize_pinned_app(&mut self.config, desktop_id, new_size, self.pinned_metrics) {
            self.save_config_and_sync_fingerprint();
            self.rebuild_pinned_board();
        }
    }

    fn min_pinned_canvas_height(&self) -> i32 {
        let alloc_h = self.pinned_scroll.allocated_height();
        let fallback_h = (self.config.height_px - 96).max(240);
        if alloc_h > 100 {
            alloc_h
        } else {
            fallback_h
        }
    }

    fn rebuild_pinned_board(&mut self) {
        self.stop_pinned_drag_scroll_timer();
        if let Some(drag) = self.pinned_drag.take() {
            self.remove_drag_ghost(drag.ghost_widget);
        }
        if let Some(drag) = self.app_list_drag.take() {
            self.remove_drag_ghost(drag.ghost_widget);
            self.clear_app_list_drag_origin(drag.row_index);
        }
        self.clear_drag_zone_classes();
        self.dismiss_pinned_tooltip();
        self.pinned_dirty = false;
        self.pinned_tiles.clear();
        self.pinned_metrics = PinnedBoardMetrics::for_launcher(&self.config);

        for child in self.pinned_fixed.children() {
            self.pinned_fixed.remove(&child);
        }

        let icon_theme = IconTheme::default();
        let resolved: Vec<_> = resolve_installed_pins(&self.config.pinned_items, &self.index)
            .into_iter()
            .map(|(entry, item)| (entry.clone(), item.clone()))
            .collect();

        let min_h = self.min_pinned_canvas_height();
        let canvas_w = self.pinned_metrics.canvas_width_px;

        if resolved.is_empty() {
            self.pinned_canvas_height = min_h;
            self.pinned_fixed.set_size_request(canvas_w, min_h);
            let empty = Label::new(Some("Drag or right-click any app to pin it here"));
            empty.style_context().add_class("kanso-caption");
            empty.style_context().add_class("kanso-pinned-empty");
            empty.set_size_request(canvas_w - 24, -1);
            empty.set_justify(gtk::Justification::Center);
            empty.set_halign(Align::Center);
            self.pinned_fixed.put(&empty, 12, (min_h / 2 - 20).max(24));
            self.pinned_fixed.show_all();
            self.pinned_fixed.queue_draw();
            return;
        }

        let entries_only: Vec<_> = resolved.iter().map(|(e, _)| e.clone()).collect();
        let canvas_h = self.pinned_metrics.required_canvas_height(
            &entries_only,
            self.config.pinned_grid_enabled,
            min_h,
            0,
        );
        self.pinned_canvas_height = canvas_h;
        self.pinned_fixed.set_size_request(canvas_w, canvas_h);

        for (entry, item) in resolved {
            let (x, y, side, _) = self
                .pinned_metrics
                .entry_rect_px(&entry, self.config.pinned_grid_enabled);
            let widget = build_pinned_tile_widget(
                &item,
                entry.size,
                self.pinned_metrics,
                icon_theme.as_ref(),
                &mut self.icon_cache,
            );
            self.pinned_fixed.put(&widget, x, y);
            self.pinned_tiles.push(PinnedTileWidget {
                desktop_id: entry.desktop_id,
                item,
                size: entry.size,
                widget,
                x,
                y,
                side_px: side,
            });
        }

        self.pinned_fixed.show_all();
        self.pinned_fixed.queue_draw();
    }

    fn reposition_pinned_tiles(&mut self) {
        self.pinned_metrics = PinnedBoardMetrics::for_launcher(&self.config);
        let visible = self.visible_pinned_entries();
        let min_h = self.min_pinned_canvas_height();
        let canvas_h = self.pinned_metrics.required_canvas_height(
            &visible,
            self.config.pinned_grid_enabled,
            min_h,
            0,
        );
        self.pinned_canvas_height = canvas_h;
        self.pinned_fixed
            .set_size_request(self.pinned_metrics.canvas_width_px, canvas_h);

        for tile in &mut self.pinned_tiles {
            if let Some(entry) = visible
                .iter()
                .find(|e| e.desktop_id.eq_ignore_ascii_case(&tile.desktop_id))
            {
                let (x, y, side, _) = self
                    .pinned_metrics
                    .entry_rect_px(entry, self.config.pinned_grid_enabled);
                tile.x = x;
                tile.y = y;
                tile.side_px = side;
                self.pinned_fixed.move_(&tile.widget, x, y);
            }
        }
        self.pinned_fixed.queue_draw();
    }

    fn hit_test_pinned_tile(&self, px: f64, py: f64) -> Option<&PinnedTileWidget> {
        self.pinned_tiles
            .iter()
            .rev()
            .find(|t| t.contains_point(px, py))
    }

    fn clear_pinned_hover(&self) {
        for tile in &self.pinned_tiles {
            tile.widget.style_context().remove_class("hovered");
        }
    }

    fn clear_pinned_swap_targets(&self) {
        for tile in &self.pinned_tiles {
            tile.widget.style_context().remove_class("swap-target");
        }
    }

    fn pinned_viewport_height(&self) -> f64 {
        let page = self.pinned_scroll.vadjustment().page_size();
        if page > 1.0 {
            page
        } else {
            f64::from(self.min_pinned_canvas_height())
        }
    }

    fn stop_pinned_drag_scroll_timer(&mut self) {
        if let Some(source) = self.pinned_drag_scroll_source.take() {
            source.remove();
        }
        self.pinned_drag_scroll_last_tick = None;
    }

    fn ensure_pinned_drag_scroll_timer(&mut self) {
        if self.pinned_drag_scroll_source.is_some() {
            return;
        }
        self.pinned_drag_scroll_last_tick = Some(Instant::now());
        let daemon_weak = self.self_weak.clone();
        self.pinned_drag_scroll_source =
            Some(glib::timeout_add_local(DRAG_AUTO_SCROLL_TICK, move || {
                let Some(daemon_ref) = daemon_weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let Ok(mut state) = daemon_ref.try_borrow_mut() else {
                    return glib::ControlFlow::Continue;
                };
                if !state.tick_pinned_drag_edge_scroll() {
                    state.pinned_drag_scroll_source = None;
                    state.pinned_drag_scroll_last_tick = None;
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            }));
    }

    fn has_active_drag(&self) -> bool {
        self.pinned_drag.is_some() || self.app_list_drag.is_some()
    }

    fn drag_gesture_states(&self) -> (DragGestureState, DragGestureState) {
        let pinned = match self.pinned_drag.as_ref() {
            None => DragGestureState::Idle,
            Some(d) if d.dragging => DragGestureState::Dragging,
            Some(_) => DragGestureState::Armed,
        };
        let app_list = match self.app_list_drag.as_ref() {
            None => DragGestureState::Idle,
            Some(d) if d.dragging => DragGestureState::Dragging,
            Some(_) => DragGestureState::Armed,
        };
        (pinned, app_list)
    }

    /// Handles a right-click relative to any in-progress or armed drag gesture.
    /// Returns `true` when an active drag was cancelled so the caller suppresses
    /// opening any context menu.
    fn cancel_drag_for_right_click(&mut self, primary_button_held: bool) -> bool {
        let (pinned_state, app_list_state) = self.drag_gesture_states();
        match resolve_right_click_action(pinned_state, app_list_state, primary_button_held) {
            RightClickAction::CancelDragOnly => {
                let had_app_list_drag = self.app_list_drag.is_some();
                self.cancel_all_drags();
                if had_app_list_drag {
                    self.suppress_cancelled_app_list_release = true;
                }
                true
            }
            RightClickAction::OpenContextMenu => {
                if self.has_active_drag() {
                    self.cancel_all_drags();
                }
                false
            }
        }
    }

    fn set_pinned_tile_drag_origin(&self, desktop_id: &str, active: bool) {
        if let Some(tile) = self
            .pinned_tiles
            .iter()
            .find(|t| t.desktop_id.eq_ignore_ascii_case(desktop_id))
        {
            set_css_class(&tile.widget, "drag-origin", active);
        }
    }

    fn clear_pinned_drag_origins(&self) {
        for tile in &self.pinned_tiles {
            tile.widget.style_context().remove_class("drag-origin");
        }
    }

    fn widget_rect_in_window<W: WidgetExt>(&self, widget: &W) -> PaneRect {
        let alloc = widget.allocation();
        let (x, y) = widget
            .translate_coordinates(&self.window, 0, 0)
            .unwrap_or((alloc.x(), alloc.y()));
        PaneRect {
            x,
            y,
            width: alloc.width().max(0),
            height: alloc.height().max(0),
        }
    }

    fn pane_rects(&self) -> (PaneRect, PaneRect) {
        (
            self.widget_rect_in_window(&self.apps_pane),
            self.widget_rect_in_window(&self.pinned_pane),
        )
    }

    fn pinned_scroll_origin_in_window(&self) -> (f64, f64) {
        let rect = self.widget_rect_in_window(&self.pinned_scroll);
        (f64::from(rect.x), f64::from(rect.y))
    }

    fn clamp_ghost_pos(
        &self,
        size: PinnedTileSize,
        win_x: f64,
        win_y: f64,
        offset_x: f64,
        offset_y: f64,
    ) -> (i32, i32) {
        let (win_w, win_h) = self.current_window_dimensions();
        let side = self.pinned_metrics.tile_size_px(size);
        let max_x = (win_w - side).max(0);
        let max_y = (win_h - side).max(0);
        let gx = (win_x - offset_x).round() as i32;
        let gy = (win_y - offset_y).round() as i32;
        (gx.clamp(0, max_x), gy.clamp(0, max_y))
    }

    fn spawn_drag_ghost(
        &mut self,
        item: &LauncherItem,
        size: PinnedTileSize,
        win_x: f64,
        win_y: f64,
        offset_x: f64,
        offset_y: f64,
    ) -> GtkBox {
        let icon_theme = IconTheme::default();
        let ghost = build_pinned_tile_widget(
            item,
            size,
            self.pinned_metrics,
            icon_theme.as_ref(),
            &mut self.icon_cache,
        );
        ghost.style_context().add_class("dragging");
        let (gx, gy) = self.clamp_ghost_pos(size, win_x, win_y, offset_x, offset_y);
        self.drag_overlay_fixed.put(&ghost, gx, gy);
        ghost.show_all();
        ghost
    }

    fn move_drag_ghost(
        &self,
        ghost: &GtkBox,
        size: PinnedTileSize,
        win_x: f64,
        win_y: f64,
        offset_x: f64,
        offset_y: f64,
    ) {
        let (gx, gy) = self.clamp_ghost_pos(size, win_x, win_y, offset_x, offset_y);
        self.drag_overlay_fixed.move_(ghost, gx, gy);
    }

    fn remove_drag_ghost(&self, ghost: Option<GtkBox>) {
        if let Some(widget) = ghost {
            self.drag_overlay_fixed.remove(&widget);
        }
    }

    fn clear_drag_zone_classes(&self) {
        self.apps_pane.style_context().remove_class("unpin-target");
        self.pinned_pane.style_context().remove_class("drop-target");
    }

    fn clear_app_list_drag_origin(&self, row_index: i32) {
        if let Some(row) = self.app_list.row_at_index(row_index) {
            row.style_context().remove_class("drag-origin");
        }
    }

    fn tick_pinned_drag_edge_scroll(&mut self) -> bool {
        if !self.visible {
            return false;
        }
        let view_y = if let Some(ref drag) = self.pinned_drag {
            if !drag.dragging || drag.over_unpin_zone {
                return false;
            }
            drag.last_view_y
        } else if let Some(ref drag) = self.app_list_drag {
            if !drag.dragging || !drag.over_pinned {
                return false;
            }
            drag.last_pinned_view_y
        } else {
            return false;
        };

        let now = Instant::now();
        let dt = self
            .pinned_drag_scroll_last_tick
            .map(|prev| now.saturating_duration_since(prev).as_secs_f64())
            .unwrap_or(DRAG_AUTO_SCROLL_TICK.as_secs_f64())
            .clamp(0.0, 0.05);
        self.pinned_drag_scroll_last_tick = Some(now);

        let vp_h = self.pinned_viewport_height();
        let velocity = drag_edge_scroll_velocity(view_y, vp_h, DRAG_EDGE_SCROLL_ZONE_PX);
        if velocity.abs() <= f64::EPSILON {
            return false;
        }

        let delta_y = velocity * dt;
        if self.pinned_drag.is_some() {
            self.apply_pinned_drag_scroll(delta_y);
        } else if self.app_list_drag.is_some() {
            self.apply_app_list_drag_scroll(delta_y);
        }
        true
    }

    fn apply_pinned_drag_scroll(&mut self, delta_y: f64) {
        let Some(mut drag) = self.pinned_drag.take() else {
            return;
        };
        if drag.over_unpin_zone {
            self.pinned_drag = Some(drag);
            return;
        }
        let vadj = self.pinned_scroll.vadjustment();
        let current_scroll = vadj.value();
        let vp_h = self.pinned_viewport_height();
        let (new_scroll, new_canvas_h) = apply_drag_scroll_delta(
            current_scroll,
            delta_y,
            vp_h,
            self.pinned_canvas_height,
            drag.max_canvas_height,
        );

        if new_canvas_h > self.pinned_canvas_height {
            self.pinned_canvas_height = new_canvas_h;
            self.pinned_fixed
                .set_size_request(self.pinned_metrics.canvas_width_px, new_canvas_h);
            if vadj.upper() < f64::from(new_canvas_h) {
                vadj.set_upper(f64::from(new_canvas_h));
            }
        }

        if (new_scroll - current_scroll).abs() > 1e-4 {
            vadj.set_value(new_scroll);
            let px = drag.last_view_x;
            let py = drag.last_view_y + new_scroll;
            let win_x = drag.last_win_x;
            let win_y = drag.last_win_y;
            self.update_pinned_drag_at_pos(&mut drag, px, py, win_x, win_y);
        }

        self.pinned_drag = Some(drag);
    }

    fn apply_app_list_drag_scroll(&mut self, delta_y: f64) {
        let Some(mut drag) = self.app_list_drag.take() else {
            return;
        };
        if !drag.over_pinned {
            self.app_list_drag = Some(drag);
            return;
        }
        let vadj = self.pinned_scroll.vadjustment();
        let current_scroll = vadj.value();
        let vp_h = self.pinned_viewport_height();
        let (new_scroll, new_canvas_h) = apply_drag_scroll_delta(
            current_scroll,
            delta_y,
            vp_h,
            self.pinned_canvas_height,
            drag.max_canvas_height,
        );

        if new_canvas_h > self.pinned_canvas_height {
            self.pinned_canvas_height = new_canvas_h;
            self.pinned_fixed
                .set_size_request(self.pinned_metrics.canvas_width_px, new_canvas_h);
            if vadj.upper() < f64::from(new_canvas_h) {
                vadj.set_upper(f64::from(new_canvas_h));
            }
        }

        if (new_scroll - current_scroll).abs() > 1e-4 {
            vadj.set_value(new_scroll);
            let win_x = drag.last_win_x;
            let win_y = drag.last_win_y;
            self.update_app_list_drag_preview(&mut drag, win_x, win_y);
        }

        self.app_list_drag = Some(drag);
    }

    fn handle_pinned_drag_scroll_wheel(&mut self, px: f64, py: f64, delta_y: f64) {
        let scroll_y = self.pinned_scroll.vadjustment().value();
        if let Some(ref mut drag) = self.pinned_drag {
            if drag.over_unpin_zone {
                return;
            }
            drag.last_view_x = px;
            drag.last_view_y = py - scroll_y;
        } else {
            return;
        }
        self.apply_pinned_drag_scroll(delta_y);
        self.sync_pinned_drag_edge_scroll_timer();
    }

    fn handle_app_list_drag_scroll_wheel(&mut self, delta_y: f64) {
        if !self
            .app_list_drag
            .as_ref()
            .is_some_and(|d| d.dragging && d.over_pinned)
        {
            return;
        }
        self.apply_app_list_drag_scroll(delta_y);
        self.sync_pinned_drag_edge_scroll_timer();
    }

    fn sync_pinned_drag_edge_scroll_timer(&mut self) {
        let vp_h = self.pinned_viewport_height();
        let should_scroll = self.pinned_drag.as_ref().is_some_and(|drag| {
            drag.dragging
                && !drag.over_unpin_zone
                && drag_edge_scroll_velocity(drag.last_view_y, vp_h, DRAG_EDGE_SCROLL_ZONE_PX).abs()
                    > f64::EPSILON
        }) || self.app_list_drag.as_ref().is_some_and(|drag| {
            drag.dragging
                && drag.over_pinned
                && drag_edge_scroll_velocity(
                    drag.last_pinned_view_y,
                    vp_h,
                    DRAG_EDGE_SCROLL_ZONE_PX,
                )
                .abs()
                    > f64::EPSILON
        });
        if should_scroll {
            self.ensure_pinned_drag_scroll_timer();
        } else {
            self.stop_pinned_drag_scroll_timer();
        }
    }

    fn begin_pinned_pointer_press(&mut self, px: f64, py: f64, win_x: f64, win_y: f64) -> bool {
        self.cancel_app_list_drag();
        let Some(tile) = self.hit_test_pinned_tile(px, py) else {
            return false;
        };
        let scroll_y = self.pinned_scroll.vadjustment().value();
        let extra_h =
            (self.pinned_viewport_height().ceil() as i32).max(self.pinned_metrics.pitch_px() * 6);
        let max_canvas_height = self.pinned_canvas_height + extra_h;
        let drag = PinnedDragState {
            desktop_id: tile.desktop_id.clone(),
            item: tile.item.clone(),
            size: tile.size,
            press_x: px,
            press_y: py,
            orig_x: tile.x,
            orig_y: tile.y,
            offset_x: px - f64::from(tile.x),
            offset_y: py - f64::from(tile.y),
            current_x: tile.x,
            current_y: tile.y,
            last_view_x: px,
            last_view_y: py - scroll_y,
            last_win_x: win_x,
            last_win_y: win_y,
            max_canvas_height,
            dragging: false,
            over_unpin_zone: false,
            preview_plan: None,
            ghost_widget: None,
        };
        self.pinned_drag = Some(drag);
        true
    }

    fn update_pinned_drag_at_pos(
        &mut self,
        drag: &mut PinnedDragState,
        px: f64,
        py: f64,
        win_x: f64,
        win_y: f64,
    ) -> bool {
        if !drag.dragging {
            let dist = ((px - drag.press_x).powi(2) + (py - drag.press_y).powi(2)).sqrt();
            if dist < DRAG_THRESHOLD_PX {
                return false;
            }
            drag.dragging = true;
            self.clear_pinned_hover();
            self.dismiss_pinned_tooltip();
            self.set_pinned_tile_drag_origin(&drag.desktop_id, true);
            let ghost = self.spawn_drag_ghost(
                &drag.item,
                drag.size,
                win_x,
                win_y,
                drag.offset_x,
                drag.offset_y,
            );
            drag.ghost_widget = Some(ghost);
        }

        if let Some(ref ghost) = drag.ghost_widget {
            self.move_drag_ghost(ghost, drag.size, win_x, win_y, drag.offset_x, drag.offset_y);
        }

        let (apps_rect, pinned_rect) = self.pane_rects();
        let over_unpin =
            classify_drop_zone(win_x, win_y, apps_rect, pinned_rect) == CrossPaneDropZone::AppsList;
        drag.over_unpin_zone = over_unpin;
        set_css_class(&self.apps_pane, "unpin-target", over_unpin);
        if let Some(ref ghost) = drag.ghost_widget {
            set_css_class(ghost, "unpin-ready", over_unpin);
        }

        if over_unpin {
            drag.preview_plan = None;
            self.clear_pinned_swap_targets();
            self.pinned_fixed.queue_draw();
            return true;
        }

        let raw_x = (px - drag.offset_x).round() as i32;
        let raw_y = (py - drag.offset_y).round() as i32;
        let side_px = self.pinned_metrics.tile_size_px(drag.size);
        let max_y = (drag.max_canvas_height - side_px - self.pinned_metrics.padding_px).max(4);
        let (cx, cy_unbounded) = self.pinned_metrics.clamp_free_pos(raw_x, raw_y, drag.size);
        let cy = cy_unbounded.min(max_y);
        drag.current_x = cx;
        drag.current_y = cy;

        let needed_h =
            (cy + side_px + self.pinned_metrics.pitch_px() + self.pinned_metrics.padding_px)
                .min(drag.max_canvas_height)
                .max(self.pinned_canvas_height);
        if needed_h > self.pinned_canvas_height {
            self.pinned_canvas_height = needed_h;
            self.pinned_fixed
                .set_size_request(self.pinned_metrics.canvas_width_px, needed_h);
        }

        if self.config.pinned_grid_enabled {
            let visible = self.visible_pinned_entries();
            let (target_col, target_row) =
                self.pinned_metrics.px_to_grid_nearest(cx, cy, drag.size);
            let plan = resolve_grid_drop(
                &visible,
                &drag.desktop_id,
                target_col,
                target_row,
                self.pinned_metrics.columns,
            );
            let swap_id = match plan {
                Some(GridDropPlan::Swap {
                    ref swap_with_id, ..
                }) => Some(swap_with_id.as_str()),
                _ => None,
            };
            for tile in &self.pinned_tiles {
                let is_swap = swap_id.is_some_and(|id| tile.desktop_id.eq_ignore_ascii_case(id));
                set_css_class(&tile.widget, "swap-target", is_swap);
            }
            drag.preview_plan = plan;
        } else {
            drag.preview_plan = None;
            self.clear_pinned_swap_targets();
        }

        self.pinned_fixed.queue_draw();
        true
    }

    fn handle_pinned_pointer_motion(&mut self, px: f64, py: f64, win_x: f64, win_y: f64) -> bool {
        let Some(mut drag) = self.pinned_drag.take() else {
            if !self.visible || self.popup_menu_open.get() {
                self.clear_pinned_hover();
                self.dismiss_pinned_tooltip();
                return false;
            }
            if self.app_list_drag.as_ref().is_some_and(|d| d.dragging) {
                self.clear_pinned_hover();
                self.dismiss_pinned_tooltip();
                return false;
            }
            // Hover feedback when not dragging.
            let hit_id = self
                .hit_test_pinned_tile(px, py)
                .map(|t| t.desktop_id.clone());
            for tile in &self.pinned_tiles {
                let hovered = hit_id
                    .as_deref()
                    .is_some_and(|id| tile.desktop_id.eq_ignore_ascii_case(id));
                set_css_class(&tile.widget, "hovered", hovered);
            }
            let enable_tooltip =
                self.pinned_hover
                    .on_pointer_motion(self.visible, false, hit_id.as_deref());
            if self.pinned_event_box.has_tooltip() != enable_tooltip {
                self.pinned_event_box.set_has_tooltip(enable_tooltip);
            }
            return false;
        };

        let scroll_y = self.pinned_scroll.vadjustment().value();
        drag.last_view_x = px;
        drag.last_view_y = py - scroll_y;
        drag.last_win_x = win_x;
        drag.last_win_y = win_y;

        self.update_pinned_drag_at_pos(&mut drag, px, py, win_x, win_y);
        self.pinned_drag = Some(drag);
        self.sync_pinned_drag_edge_scroll_timer();
        true
    }

    fn finish_pinned_pointer_release(&mut self, win_x: f64, win_y: f64) -> Option<LauncherItem> {
        self.stop_pinned_drag_scroll_timer();
        let drag = self.pinned_drag.take()?;
        self.remove_drag_ghost(drag.ghost_widget);
        self.clear_drag_zone_classes();
        self.clear_pinned_swap_targets();
        self.clear_pinned_drag_origins();
        if let Some(tile) = self
            .pinned_tiles
            .iter()
            .find(|t| t.desktop_id.eq_ignore_ascii_case(&drag.desktop_id))
        {
            tile.widget.style_context().remove_class("dragging");
        }

        if !drag.dragging {
            return self
                .pinned_tiles
                .iter()
                .find(|t| t.desktop_id.eq_ignore_ascii_case(&drag.desktop_id))
                .map(|t| t.item.clone());
        }

        let (apps_rect, pinned_rect) = self.pane_rects();
        let release_over_unpin =
            classify_drop_zone(win_x, win_y, apps_rect, pinned_rect) == CrossPaneDropZone::AppsList;
        if drag.over_unpin_zone || release_over_unpin {
            self.unpin_app_and_save(&drag.desktop_id);
            return None;
        }

        let mut visible = self.visible_pinned_entries();
        if self.config.pinned_grid_enabled {
            let (target_col, target_row) =
                self.pinned_metrics
                    .px_to_grid_nearest(drag.current_x, drag.current_y, drag.size);
            apply_grid_drop(
                &mut visible,
                &drag.desktop_id,
                target_col,
                target_row,
                self.pinned_metrics,
            );
        } else {
            apply_free_move(
                &mut visible,
                &drag.desktop_id,
                drag.current_x,
                drag.current_y,
                self.pinned_metrics,
            );
            self.raise_pinned_tile(&drag.desktop_id);
        }
        self.apply_visible_pins_back(visible);
        self.config.pinned_initialized = true;
        self.save_config_and_sync_fingerprint();
        self.reposition_pinned_tiles();
        None
    }

    fn raise_pinned_tile(&mut self, desktop_id: &str) {
        if let Some(pos) = self
            .pinned_tiles
            .iter()
            .position(|t| t.desktop_id.eq_ignore_ascii_case(desktop_id))
        {
            let tile = self.pinned_tiles.remove(pos);
            self.pinned_fixed.remove(&tile.widget);
            self.pinned_fixed.put(&tile.widget, tile.x, tile.y);
            tile.widget.show_all();
            self.pinned_tiles.push(tile);
        }
    }

    fn cancel_pinned_drag(&mut self) {
        self.stop_pinned_drag_scroll_timer();
        let Some(drag) = self.pinned_drag.take() else {
            return;
        };
        self.remove_drag_ghost(drag.ghost_widget);
        self.clear_drag_zone_classes();
        self.clear_pinned_swap_targets();
        self.clear_pinned_drag_origins();
        if let Some(tile) = self
            .pinned_tiles
            .iter_mut()
            .find(|t| t.desktop_id.eq_ignore_ascii_case(&drag.desktop_id))
        {
            tile.widget.style_context().remove_class("dragging");
            tile.x = drag.orig_x;
            tile.y = drag.orig_y;
            self.pinned_fixed
                .move_(&tile.widget, drag.orig_x, drag.orig_y);
        }
        self.reposition_pinned_tiles();
    }

    fn begin_app_list_pointer_press(&mut self, row_index: i32, win_x: f64, win_y: f64) -> bool {
        self.cancel_pinned_drag();
        self.cancel_app_list_drag();
        self.suppress_cancelled_app_list_release = false;
        self.suppress_app_row_activation = false;
        let Some(Some(item)) = self.displayed_rows.get(row_index as usize).cloned() else {
            return false;
        };
        let visible = self.visible_pinned_entries();
        let size = dragged_app_tile_size(&visible, &item.id);
        let extra_h =
            (self.pinned_viewport_height().ceil() as i32).max(self.pinned_metrics.pitch_px() * 6);
        let max_canvas_height = self.pinned_canvas_height + extra_h;
        self.app_list_drag = Some(AppListDragState {
            item,
            row_index,
            size,
            press_win_x: win_x,
            press_win_y: win_y,
            last_win_x: win_x,
            last_win_y: win_y,
            last_pinned_view_x: 0.0,
            last_pinned_view_y: 0.0,
            target_x: 0,
            target_y: 0,
            max_canvas_height,
            dragging: false,
            over_pinned: false,
            preview_plan: None,
            ghost_widget: None,
        });
        true
    }

    fn update_app_list_drag_preview(
        &mut self,
        drag: &mut AppListDragState,
        win_x: f64,
        win_y: f64,
    ) {
        let side = self.pinned_metrics.tile_size_px(drag.size);
        let half = f64::from(side) / 2.0;
        if let Some(ref ghost) = drag.ghost_widget {
            self.move_drag_ghost(ghost, drag.size, win_x, win_y, half, half);
        }

        let (apps_rect, pinned_rect) = self.pane_rects();
        let drop_zone = classify_drop_zone(win_x, win_y, apps_rect, pinned_rect);
        let over_pinned = resolve_app_list_drop_action(drop_zone) == AppListDropAction::PinOrMove;
        drag.over_pinned = over_pinned;
        set_css_class(&self.pinned_pane, "drop-target", over_pinned);

        if !over_pinned {
            drag.preview_plan = None;
            self.clear_pinned_swap_targets();
            self.pinned_fixed.queue_draw();
            return;
        }

        let (vp_x, vp_y) = self.pinned_scroll_origin_in_window();
        let scroll_y = self.pinned_scroll.vadjustment().value();
        let view_x = win_x - vp_x;
        let view_y = win_y - vp_y;
        drag.last_pinned_view_x = view_x;
        drag.last_pinned_view_y = view_y;

        let raw_x = (view_x - half).round() as i32;
        let raw_y = (view_y + scroll_y - half).round() as i32;
        let max_y = (drag.max_canvas_height - side - self.pinned_metrics.padding_px).max(4);
        let (cx, cy_unbounded) = self.pinned_metrics.clamp_free_pos(raw_x, raw_y, drag.size);
        let cy = cy_unbounded.min(max_y);
        drag.target_x = cx;
        drag.target_y = cy;

        let needed_h =
            (cy + side + self.pinned_metrics.pitch_px() + self.pinned_metrics.padding_px)
                .min(drag.max_canvas_height)
                .max(self.pinned_canvas_height);
        if needed_h > self.pinned_canvas_height {
            self.pinned_canvas_height = needed_h;
            self.pinned_fixed
                .set_size_request(self.pinned_metrics.canvas_width_px, needed_h);
        }

        if self.config.pinned_grid_enabled {
            let visible = self.visible_pinned_entries();
            let (target_col, target_row) =
                self.pinned_metrics.px_to_grid_nearest(cx, cy, drag.size);
            let plan = resolve_external_grid_drop(
                &visible,
                &drag.item.id,
                target_col,
                target_row,
                self.pinned_metrics.columns,
            );
            let swap_id = match plan {
                GridDropPlan::Swap {
                    ref swap_with_id, ..
                } => Some(swap_with_id.as_str()),
                _ => None,
            };
            for tile in &self.pinned_tiles {
                let is_swap = swap_id.is_some_and(|id| tile.desktop_id.eq_ignore_ascii_case(id));
                set_css_class(&tile.widget, "swap-target", is_swap);
            }
            drag.preview_plan = Some(plan);
        } else {
            drag.preview_plan = None;
            self.clear_pinned_swap_targets();
        }

        self.pinned_fixed.queue_draw();
    }

    fn handle_app_list_pointer_motion(&mut self, win_x: f64, win_y: f64) -> bool {
        let Some(mut drag) = self.app_list_drag.take() else {
            return false;
        };

        drag.last_win_x = win_x;
        drag.last_win_y = win_y;

        if !drag.dragging {
            let dist =
                ((win_x - drag.press_win_x).powi(2) + (win_y - drag.press_win_y).powi(2)).sqrt();
            if dist < DRAG_THRESHOLD_PX {
                self.app_list_drag = Some(drag);
                return false;
            }
            drag.dragging = true;
            self.clear_pinned_hover();
            self.dismiss_pinned_tooltip();
            if let Some(row) = self.app_list.row_at_index(drag.row_index) {
                row.style_context().add_class("drag-origin");
            }
            let visible = self.visible_pinned_entries();
            if let Some(pinned_id) = pinned_drag_origin_id(&visible, &drag.item.id) {
                self.set_pinned_tile_drag_origin(pinned_id, true);
            }
            let side = self.pinned_metrics.tile_size_px(drag.size);
            let half = f64::from(side) / 2.0;
            let ghost = self.spawn_drag_ghost(&drag.item, drag.size, win_x, win_y, half, half);
            drag.ghost_widget = Some(ghost);
        }

        self.update_app_list_drag_preview(&mut drag, win_x, win_y);
        self.app_list_drag = Some(drag);
        self.sync_pinned_drag_edge_scroll_timer();
        true
    }

    fn finish_app_list_pointer_release(&mut self, win_x: f64, win_y: f64) -> bool {
        self.stop_pinned_drag_scroll_timer();
        let Some(mut drag) = self.app_list_drag.take() else {
            return false;
        };

        if drag.dragging {
            self.update_app_list_drag_preview(&mut drag, win_x, win_y);
        }

        self.remove_drag_ghost(drag.ghost_widget);
        self.clear_app_list_drag_origin(drag.row_index);
        self.clear_pinned_drag_origins();
        self.clear_drag_zone_classes();
        self.clear_pinned_swap_targets();

        if !drag.dragging {
            return false;
        }

        let (apps_rect, pinned_rect) = self.pane_rects();
        let drop_action =
            resolve_app_list_drop_action(classify_drop_zone(win_x, win_y, apps_rect, pinned_rect));
        if drag.over_pinned && drop_action == AppListDropAction::PinOrMove {
            self.pinned_metrics = PinnedBoardMetrics::for_launcher(&self.config);
            let mut visible = self.visible_pinned_entries();
            let updated = if self.config.pinned_grid_enabled {
                let (target_col, target_row) =
                    self.pinned_metrics
                        .px_to_grid_nearest(drag.target_x, drag.target_y, drag.size);
                pin_or_move_entry_at_grid(
                    &mut visible,
                    &drag.item.id,
                    target_col,
                    target_row,
                    self.pinned_metrics,
                )
            } else {
                pin_or_move_entry_at_free(
                    &mut visible,
                    &drag.item.id,
                    drag.target_x,
                    drag.target_y,
                    self.pinned_metrics,
                )
            };
            if updated {
                self.apply_visible_pins_back(visible);
                self.config.pinned_initialized = true;
                self.save_config_and_sync_fingerprint();
                self.rebuild_pinned_board();
                return true;
            }
        }

        // Returning an already-pinned app back to the All Apps list (or outside)
        // never unpins it — simply restore its pinned origin copy and layout.
        self.reposition_pinned_tiles();
        true
    }

    fn cancel_app_list_drag(&mut self) {
        self.stop_pinned_drag_scroll_timer();
        let Some(drag) = self.app_list_drag.take() else {
            return;
        };
        self.remove_drag_ghost(drag.ghost_widget);
        self.clear_app_list_drag_origin(drag.row_index);
        self.clear_pinned_drag_origins();
        self.clear_drag_zone_classes();
        self.clear_pinned_swap_targets();
        if drag.dragging {
            self.reposition_pinned_tiles();
        }
    }

    fn cancel_all_drags(&mut self) {
        self.cancel_pinned_drag();
        self.cancel_app_list_drag();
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
                let default_grouping = state.config.default_grouping;
                state.ensure_view_ready(default_grouping);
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
                let mut new_config = load_launcher_config(&self.paths);
                let hints = load_taskbar_hints(&self.paths);
                let new_anchor = resolve_anchor_geometry(&new_config, &hints);
                let new_metrics = PinnedBoardMetrics::for_launcher(&new_config);
                seed_default_pins_if_needed(&mut new_config, &self.index, new_metrics);

                let geom_changed = new_config.width_px != self.config.width_px
                    || new_config.height_px != self.config.height_px
                    || new_config.sidebar_width_px != self.config.sidebar_width_px
                    || new_config.action_rail_width_px != self.config.action_rail_width_px;

                if new_config.width_px != self.config.width_px
                    || new_config.height_px != self.config.height_px
                {
                    self.window
                        .set_size_request(new_config.width_px, new_config.height_px);
                    self.frame
                        .set_size_request(new_config.width_px, new_config.height_px);
                }
                if new_config.sidebar_width_px != self.config.sidebar_width_px {
                    self.apps_pane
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
                        || new_anchor.bevel_side != self.anchor.bevel_side
                    {
                        anchor_css_changed = true;
                    }
                }

                if new_config.icon_size_px != self.config.icon_size_px {
                    self.icon_cache.invalidate(new_config.icon_size_px);
                    self.apps_dirty = true;
                    self.pinned_dirty = true;
                }
                if new_config.show_descriptions != self.config.show_descriptions {
                    self.apps_dirty = true;
                }
                if new_config.custom_categories != self.config.custom_categories {
                    config_requires_reindex = true;
                }
                if geom_changed
                    || new_config.pinned_grid_enabled != self.config.pinned_grid_enabled
                    || new_config.pinned_items != self.config.pinned_items
                {
                    self.pinned_dirty = true;
                }
                if new_config.default_grouping != self.config.default_grouping && !self.visible {
                    self.active_grouping = new_config.default_grouping;
                    self.apps_dirty = true;
                }

                self.config = new_config;
                self.anchor = new_anchor;
                self.pinned_metrics = new_metrics;
                self.extrude_anim.set_anchor_geometry(&self.anchor);
                apply_extruded_classes(
                    self.frame.upcast_ref(),
                    self.bevel_overlay.upcast_ref(),
                    &self.window,
                    &self.anchor,
                );
                self.sync_grouping_buttons();
                self.sync_grid_toggle_button();
                self.update_backdrop_input_region(false);
                if self.visible {
                    self.publish_extruded_state(true);
                }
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
                    self.pinned_dirty = true;
                }
            }
        }

        if check_apps || config_requires_reindex {
            let app_dirs = self.paths.application_dirs();
            let fp = fingerprint_app_dirs(&app_dirs);
            if force_reindex || config_requires_reindex || fp != self.apps_fingerprint {
                self.apps_fingerprint = fp;
                self.index = LauncherIndex::build(&app_dirs, &self.config);
                seed_default_pins_if_needed(&mut self.config, &self.index, self.pinned_metrics);
                self.apps_dirty = true;
                self.pinned_dirty = true;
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

    fn ensure_view_ready(&mut self, target_grouping: AppGroupingMode) {
        if self.pinned_dirty {
            self.rebuild_pinned_board();
        } else {
            let padj = self.pinned_scroll.vadjustment();
            if padj.value().abs() > f64::EPSILON {
                padj.set_value(0.0);
            }
        }

        if self.apps_dirty || self.showing_search_results || self.active_grouping != target_grouping
        {
            self.active_grouping = target_grouping;
            self.sync_grouping_buttons();
            self.populate_app_list(target_grouping);
            return;
        }

        // Fast path: widget tree is already warm on `target_grouping` — avoid touching
        // any rows or icons; only ensure scroll is at top and the first item is selected.
        self.sync_grouping_buttons();
        self.sync_grid_toggle_button();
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
        if !self.apps_dirty && !self.pinned_dirty {
            return;
        }
        let default_grouping = self.config.default_grouping;
        self.ensure_view_ready(default_grouping);
    }

    fn rebuild_dirty_views_if_visible(&mut self) {
        if self.pinned_dirty {
            self.rebuild_pinned_board();
        }
        if self.apps_dirty {
            let active = self.active_grouping;
            let query = self.search_entry.text().to_string();
            self.populate_app_list(active);
            if !query.trim().is_empty() {
                self.apply_search_query(&query);
            }
        }
    }

    fn publish_extruded_state(&mut self, visible: bool) {
        let extruded = visible && self.anchor.is_extruded();
        let (start, end) = if extruded {
            let w = self.window.allocated_width().max(self.config.width_px);
            let h = self.window.allocated_height().max(self.config.height_px);
            self.anchor.bar_gap_span(w, h).unwrap_or((0, 0))
        } else {
            (0, 0)
        };
        let state = ExtrudedSurfaceState {
            visible,
            extruded: extruded && end - start > 2,
            output: self.last_output.clone(),
            edge: self.anchor.edge,
            start,
            end,
        };
        if self.last_extruded_state.as_ref() == Some(&state) {
            return;
        }
        self.last_extruded_state = Some(state.clone());

        if let Ok(json_line) = serde_json::to_string(&state) {
            let path = self.paths.extruded_state_file_path();
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, format!("{json_line}\n")).is_ok() {
                let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
                let _ = fs::rename(&tmp, &path);
            }
        }
    }

    fn finish_hide(&mut self) {
        self.dismiss_all_tooltips();
        self.extrude_anim.cancel();
        self.publish_extruded_state(false);
        self.window.hide();
        self.backdrop.hide();
        self.last_backdrop_input_shape = None;
        self.schedule_post_hide_reset();
    }

    fn hide_immediately(&mut self) {
        self.cancel_all_drags();
        self.suppress_cancelled_app_list_release = false;
        self.suppress_app_row_activation = false;
        self.close_popup_menus();
        self.dismiss_all_tooltips();
        self.visible = false;
        self.last_focus_auto_hide = None;
        self.cancel_post_hide_reset();
        self.cancel_debounced_refresh();
        if layer_shell::is_supported() {
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::None);
        }
        self.extrude_anim.cancel();
        self.publish_extruded_state(false);
        self.window.hide();
        self.backdrop.hide();
        self.last_backdrop_input_shape = None;
    }

    fn update_backdrop_input_region(&mut self, force: bool) {
        let backdrop_w = self.backdrop.allocated_width();
        let backdrop_h = self.backdrop.allocated_height();
        let win_w = self.window.allocated_width().max(self.config.width_px);
        let win_h = self.window.allocated_height().max(self.config.height_px);
        let Some(cutout) = self
            .anchor
            .backdrop_cutout_rect(backdrop_w, backdrop_h, win_w, win_h)
        else {
            return;
        };

        let key = (backdrop_w, backdrop_h, cutout);
        if !force && self.last_backdrop_input_shape == Some(key) {
            return;
        }

        let region = Region::create_rectangle(&RectangleInt::new(0, 0, backdrop_w, backdrop_h));
        let _ = region.subtract_rectangle(&RectangleInt::new(
            cutout.x,
            cutout.y,
            cutout.width,
            cutout.height,
        ));
        self.backdrop.input_shape_combine_region(Some(&region));
        self.last_backdrop_input_shape = Some(key);
        if self.backdrop.is_mapped() {
            self.backdrop.queue_draw();
        }
    }

    fn show(&mut self, output: Option<&str>, requested_category: Option<&str>, mode: Option<&str>) {
        // Mutual exclusion: dismiss sibling Kanso taskbar/shell popups if open.
        send_sibling_hide(&self.paths.volume_socket_path());
        send_sibling_hide(&self.paths.notifications_socket_path());
        send_sibling_hide(&self.paths.calendar_socket_path());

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

        self.close_popup_menus();
        self.suppress_cancelled_app_list_release = false;
        self.suppress_app_row_activation = false;

        self.clear_search_entry_silently();

        let requested_cat = requested_category
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
        let target_grouping = if requested_cat.is_some() {
            AppGroupingMode::Categories
        } else {
            self.config.default_grouping
        };
        self.ensure_view_ready(target_grouping);

        if let Some(cat_key) = requested_cat {
            self.scroll_to_category_header(cat_key);
        }

        self.dismiss_all_tooltips();
        self.visible = true;
        self.last_focus_auto_hide = None;

        self.backdrop.show();
        self.update_backdrop_input_region(true);
        self.publish_extruded_state(true);
        self.extrude_anim.open(ExtrudeSeam::from(self.anchor.edge));
        self.window.show();
        self.window.present();

        let open_power = mode.is_some_and(|m| m.eq_ignore_ascii_case("power"));
        if open_power {
            let daemon_weak = self.self_weak.clone();
            let delay = Duration::from_millis(EXTRUDE_OPEN_MS + 15);
            glib::timeout_add_local_once(delay, move || {
                if let Some(daemon_ref) = daemon_weak.upgrade() {
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        if state.visible && state.window.is_visible() {
                            state.dismiss_all_tooltips();
                        }
                    }
                    if let Ok(state) = daemon_ref.try_borrow() {
                        if state.visible && state.window.is_visible() {
                            state.popup_power_menu();
                        }
                    }
                }
            });
        } else {
            self.focus_search();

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
        self.cancel_all_drags();
        self.suppress_cancelled_app_list_release = false;
        self.suppress_app_row_activation = false;
        self.close_popup_menus();
        self.dismiss_all_tooltips();
        self.visible = false;
        if from_focus_out {
            self.last_focus_auto_hide = Some(Instant::now());
        } else {
            self.last_focus_auto_hide = None;
        }

        self.backdrop.hide();
        self.last_backdrop_input_shape = None;
        if layer_shell::is_supported() {
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::None);
        }

        if self.window.is_visible() && self.window.is_mapped() {
            let daemon_weak = self.self_weak.clone();
            self.extrude_anim
                .close(ExtrudeSeam::from(self.anchor.edge), move |opened| {
                    if !opened {
                        if let Some(daemon_ref) = daemon_weak.upgrade() {
                            if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                                if !state.visible {
                                    state.finish_hide();
                                }
                            }
                        }
                    }
                });
        } else {
            self.finish_hide();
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

    fn populate_app_list(&mut self, grouping: AppGroupingMode) {
        self.cancel_app_list_drag();
        self.suppress_cancelled_app_list_release = false;
        self.active_grouping = grouping;
        self.showing_search_results = false;
        self.apps_dirty = false;
        self.displayed_rows.clear();
        self.category_header_rows.clear();

        for child in self.app_list.children() {
            self.app_list.remove(&child);
        }

        let icon_theme = IconTheme::default();
        let show_descriptions = self.config.show_descriptions;
        let sections = self.index.sections_for_grouping(grouping);

        if sections.is_empty() {
            self.add_empty_row("No applications found.");
        } else {
            for (sec_idx, section) in sections.into_iter().enumerate() {
                let row_idx = self.displayed_rows.len();
                let header_row = if let Some(ref icon_name) = section.icon_name {
                    self.category_header_rows
                        .push((section.title.to_ascii_lowercase(), row_idx));
                    build_category_section_header_row(
                        &section.title,
                        icon_name,
                        section.items.len(),
                        sec_idx == 0,
                    )
                } else {
                    build_section_header_row(&section.title, sec_idx == 0)
                };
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

        self.app_list.show_all();
        self.app_scroll.vadjustment().set_value(0.0);

        if let Some(first) = self.first_selectable_app_row() {
            self.app_list.select_row(Some(&first));
        }
    }

    fn scroll_to_category_header(&self, requested_key: &str) {
        let needle = requested_key.trim().to_ascii_lowercase();
        let Some(&(_, row_idx)) = self
            .category_header_rows
            .iter()
            .find(|(title, _)| *title == needle || title.contains(&needle))
        else {
            return;
        };
        if let Some(row) = self.app_list.row_at_index(row_idx as i32) {
            self.scroll_row_into_view(&row);
        }
    }

    fn apply_search_query(&mut self, raw_query: &str) {
        self.cancel_app_list_drag();
        self.suppress_cancelled_app_list_release = false;
        let trimmed = raw_query.trim();
        if trimmed.is_empty() {
            if self.showing_search_results {
                let active = self.active_grouping;
                self.populate_app_list(active);
            }
            return;
        }

        self.showing_search_results = true;
        self.displayed_rows.clear();
        self.category_header_rows.clear();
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

    fn focus_search_without_selecting(&self) {
        self.search_entry.grab_focus_without_selecting();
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

    fn handle_ipc(&mut self, req: IpcRequest) -> (IpcResponse, bool) {
        let mut should_quit = false;
        let mut message = None;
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
            IpcRequest::Launch { desktop_id, action } => {
                let item = self.index.items.iter().find(|item| item.id == desktop_id);
                let result = item.and_then(|item| match action {
                    Some(action) => {
                        resolve_desktop_action(item, &action).map(|app| launch_item(&app))
                    }
                    None => Some(launch_item(item)),
                });
                message = result.unwrap_or_else(|| Err(LAUNCH_UNHANDLED.into())).err();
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
            ok: message.is_none(),
            visible: self.visible,
            app_count: Some(self.index.items.len()),
            category_count: Some(self.index.categories.len()),
            message,
        };
        (resp, should_quit)
    }
}

pub fn run_daemon(paths: KansoLauncherPaths, show_on_start: bool) -> Result<(), String> {
    let sock_path = paths.socket_path();

    // If an active daemon is already listening on this socket, exit cleanly (or show it).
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

    let (_socket_guard, listener) = kanso_ipc::bind(&sock_path)
        .map_err(|e| format!("failed to bind IPC socket {}: {e}", sock_path.display()))?;

    gtk::init().map_err(|e| format!("failed to initialize GTK3: {e}"))?;

    let daemon = LauncherDaemon::new(paths);

    if show_on_start {
        daemon.borrow_mut().show(None, None, None);
    }

    let (mut wake_rx, mut wake_tx) =
        UnixStream::pair().map_err(|e| format!("failed to create IPC wake socket pair: {e}"))?;
    wake_rx
        .set_nonblocking(true)
        .map_err(|e| format!("failed to configure IPC wake receiver: {e}"))?;
    wake_tx
        .set_nonblocking(true)
        .map_err(|e| format!("failed to configure IPC wake sender: {e}"))?;

    let (tx, rx) = mpsc::channel::<(IpcRequest, mpsc::Sender<IpcResponse>)>();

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
    Ok(())
}

fn popup_anchor_to_gravity(anchor: PopupMenuAnchor) -> Gravity {
    match anchor {
        PopupMenuAnchor::NorthWest => Gravity::NorthWest,
        PopupMenuAnchor::NorthEast => Gravity::NorthEast,
        PopupMenuAnchor::SouthWest => Gravity::SouthWest,
        PopupMenuAnchor::SouthEast => Gravity::SouthEast,
    }
}

/// Measures a `GtkMenu`'s full natural size before `popup_at_rect` without mapping its
/// toplevel popup window (`GtkMenu::show_all()` only shows child `MenuItem`s, so the
/// menu itself must be marked visible briefly for `preferred_size()` to return non-zero).
fn measure_menu_natural_size(menu: &Menu) -> (i32, i32) {
    let was_visible = menu.is_visible();
    if !was_visible {
        menu.show();
    }
    let (min, nat) = menu.preferred_size();
    if !was_visible {
        menu.hide();
    }
    (
        nat.width.max(min.width).max(1),
        nat.height.max(min.height).max(1),
    )
}

/// Translates subpixel event coordinates from their originating `GdkWindow` (including
/// internal subwindows such as `GtkEntry`'s text area or scrolled `GtkViewport` children)
/// directly into `target` window coordinates.
fn event_coords_in_window_f64(
    event_window: Option<&gtk::gdk::Window>,
    pos: (f64, f64),
    target: &Window,
) -> Option<(f64, f64)> {
    let target_gdk = target.window()?;
    let (mut x, mut y) = pos;
    let mut cur = event_window?.clone();
    while cur != target_gdk {
        (x, y) = cur.coords_to_parent(x, y);
        cur = cur.parent()?;
    }
    Some((x, y))
}

/// Translates a `GdkEventButton`'s coordinates from its originating `GdkWindow` (including
/// internal subwindows such as `GtkEntry`'s text area) directly into `target` coordinates.
fn event_coords_in_window(ev: &EventButton, target: &Window) -> Option<(i32, i32)> {
    let (x, y) = event_coords_in_window_f64(ev.window().as_ref(), ev.position(), target)?;
    Some((x.round() as i32, y.round() as i32))
}

fn launcher_scroll(expand: bool) -> ScrolledWindow {
    let scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroll.set_policy(PolicyType::Never, PolicyType::Always);
    scroll.set_propagate_natural_width(false);
    scroll.set_propagate_natural_height(false);
    scroll.set_hexpand(expand);
    scroll.set_vexpand(true);
    scroll.style_context().add_class("kanso-scroll");
    kanso_ui::style_scroll(&scroll);
    scroll
}

fn set_css_class<W: WidgetExt>(widget: &W, class: &str, enabled: bool) {
    let ctx = widget.style_context();
    if enabled {
        ctx.add_class(class);
    } else {
        ctx.remove_class(class);
    }
}

/// Updates a button's stored tooltip text only when it actually changed, preserving its
/// armed (`has-tooltip`) state so routine sync calls on `show()` never trigger a spurious
/// display-wide `gtk_tooltip_trigger_tooltip_query` against stale pointer coordinates.
fn update_button_tooltip_text(btn: &Button, text: &str) {
    if btn.tooltip_text().as_deref() != Some(text) {
        let was_armed = btn.has_tooltip();
        btn.set_tooltip_text(Some(text));
        if !was_armed {
            btn.set_has_tooltip(false);
        }
    }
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

fn build_header_icon_button(icon_name: &str) -> Button {
    let btn = Button::new();
    btn.set_relief(ReliefStyle::None);
    btn.set_can_focus(false);
    btn.style_context().add_class("kanso-header-icon-btn");
    btn.add_events(EventMask::BUTTON_PRESS_MASK);

    let icon = Image::from_icon_name(Some(icon_name), gtk::IconSize::Menu);
    icon.set_pixel_size(14);
    btn.add(&icon);
    btn
}

fn build_grid_toggle_button() -> Button {
    let btn = Button::new();
    btn.set_relief(ReliefStyle::None);
    btn.set_can_focus(false);
    btn.style_context().add_class("kanso-micro-strong");
    btn.style_context().add_class("kanso-grid-toggle-btn");

    let hbox = GtkBox::new(Orientation::Horizontal, 5);
    let icon = Image::from_icon_name(Some("view-grid-symbolic"), gtk::IconSize::Menu);
    icon.set_pixel_size(14);
    let label = Label::new(Some("Grid"));
    hbox.pack_start(&icon, false, false, 0);
    hbox.pack_start(&label, false, false, 0);
    btn.add(&hbox);
    btn
}

fn build_power_menu_item(action: &PowerActionDescriptor) -> MenuItem {
    let item = MenuItem::new();
    item.set_halign(Align::Fill);
    item.style_context().add_class("kanso-power-item");
    if action.destructive {
        item.style_context().add_class("kanso-power-item-danger");
    }

    let hbox = GtkBox::new(Orientation::Horizontal, 0);
    hbox.set_halign(Align::Fill);
    let icon = Image::from_icon_name(Some(action.icon_name), gtk::IconSize::Menu);
    icon.set_pixel_size(16);
    icon.set_halign(Align::Start);
    icon.style_context().add_class("kanso-power-item-icon");

    let label = Label::new(Some(action.label));
    label.set_halign(Align::Start);
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.style_context().add_class("kanso-body-medium");
    label.style_context().add_class("kanso-power-item-label");

    hbox.pack_start(&icon, false, false, 0);
    hbox.pack_start(&label, true, true, 0);
    item.add(&hbox);
    item
}

fn build_category_section_header_row(
    title: &str,
    icon_name: &str,
    count: usize,
    is_first: bool,
) -> ListBoxRow {
    let row = ListBoxRow::new();
    row.set_selectable(false);
    row.set_activatable(false);
    row.set_can_focus(false);
    row.style_context().add_class("kanso-category-section-row");
    if is_first {
        row.style_context().add_class("kanso-section-header-first");
    }

    let hbox = GtkBox::new(Orientation::Horizontal, 4);
    hbox.set_valign(Align::Center);

    let icon = Image::from_icon_name(Some(icon_name), gtk::IconSize::Menu);
    icon.set_pixel_size(18);
    icon.style_context().add_class("kanso-category-icon");

    let label = category::heading(title);
    label.style_context().add_class("kanso-category-label");

    let count_label = Label::new(Some(&count.to_string()));
    count_label.set_halign(Align::End);
    count_label.style_context().add_class("kanso-micro");
    count_label
        .style_context()
        .add_class("kanso-category-count");

    hbox.pack_start(&icon, false, false, 0);
    hbox.pack_start(&label, true, true, 0);
    hbox.pack_end(&count_label, false, false, 0);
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

    row.add(&category::group(title));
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
    title.set_halign(Align::Fill);
    title.set_xalign(0.0);
    title.set_hexpand(true);
    title.set_max_width_chars(1);
    title.set_ellipsize(EllipsizeMode::End);
    title.style_context().add_class("kanso-body-medium");
    title.style_context().add_class("kanso-app-title");
    text_box.pack_start(&title, false, false, 0);

    if show_descriptions {
        if let Some(sub) = item.subtitle.as_deref() {
            let subtitle = Label::new(Some(sub));
            subtitle.set_halign(Align::Fill);
            subtitle.set_xalign(0.0);
            subtitle.set_hexpand(true);
            subtitle.set_max_width_chars(1);
            subtitle.set_ellipsize(EllipsizeMode::End);
            subtitle.style_context().add_class("kanso-micro");
            subtitle.style_context().add_class("kanso-app-subtitle");
            text_box.pack_start(&subtitle, false, false, 0);
        }
    }

    hbox.pack_start(&text_box, true, true, 0);
    row.add(&hbox);
    row
}

#[test]
#[ignore = "requires a GTK display"]
fn launcher_headings_wrap_and_stay_out_of_app_selection() {
    gtk::init().unwrap();
    use kanso_launcher_core::pinned::SCROLLBAR_TARGET_PX;
    let cfg = LauncherConfig::default();
    let paths = KansoLauncherPaths::new(None);
    let anchor = resolve_anchor_geometry(&cfg, &load_taskbar_hints(&paths));
    let _style = create_provider(&paths, &anchor);
    let apps = launcher_scroll(false);
    let pinned = launcher_scroll(true);
    for scroll in [&apps, &pinned] {
        assert!(!scroll.is_overlay_scrolling());
        assert!(scroll.style_context().has_class("ku-scroll"));
        let bar = scroll.vscrollbar().unwrap();
        assert!(bar.style_context().has_class("ku-scrollbar-drag"));
        for state in [
            gtk::StateFlags::NORMAL,
            gtk::StateFlags::PRELIGHT,
            gtk::StateFlags::ACTIVE,
        ] {
            bar.set_state_flags(state, true);
            assert_eq!(bar.preferred_width().0, SCROLLBAR_TARGET_PX);
        }
    }
    let metrics = PinnedBoardMetrics::for_launcher(&cfg);
    assert_eq!(metrics.columns, 6);
    assert_eq!(
        metrics.canvas_width_px
            + cfg.sidebar_width_px
            + cfg.action_rail_width_px
            + SCROLLBAR_TARGET_PX
            + 4,
        cfg.width_px
    );

    let list = ListBox::new();
    let category = build_category_section_header_row(
        "Music and audio production tools",
        "folder-symbolic",
        123,
        true,
    );
    let divider = build_section_header_row("Recently added", false);
    for row in [&category, &divider] {
        assert!(!row.is_selectable() && !row.is_activatable() && !row.can_focus());
        list.add(row);
    }
    let window = gtk::OffscreenWindow::new();
    window.set_default_size(172, 300);
    window.add(&list);
    window.show_all();
    let line = category.child().and_downcast::<GtkBox>().unwrap();
    let labels: Vec<_> = line
        .children()
        .into_iter()
        .filter_map(|child| child.downcast::<Label>().ok())
        .collect();
    let name = &labels[0];
    let count = &labels[1];
    assert!(name.style_context().has_class("kanso-subtitle"));
    assert_eq!(name.ellipsize(), EllipsizeMode::None);
    assert!(name.layout().unwrap().is_wrapped());
    assert_eq!(count.text(), "123");
    assert!(count.allocated_width() >= count.preferred_width().0);
    assert!(window.size().0 <= 172);
    let group = divider.child().and_downcast::<Label>().unwrap();
    assert!(group.style_context().has_class("kanso-body-medium"));
    assert!(group.style_context().has_class("ku-muted"));
}
