mod capture;
mod clipboard;
mod editor;
mod search;
mod shortcuts;
use crate::extrude::{apply_extruded_classes, ExtrudeAnimator, ExtrudeSeam, EXTRUDE_OPEN_MS};
use crate::launch::{cancel_pending_focus, launch_item, restart_item, spawn_detached, spawn_item};
use crate::layer_shell::{self, Edge, KeyboardMode};
use crate::pinned_ui::{
    build_context_menu_item, build_context_separator, build_context_submenu_item,
    build_danger_context_menu_item, build_pinned_tile_widget, draw_pinned_grid_overlay,
    AppListDragState, DragGhost, IconCache, PinnedDragState, PinnedTileWidget,
};
use crate::style::{create_provider, reload_provider, AppliedStyleState};
use gtk::cairo::{Operator, RectangleInt, Region};
use gtk::gdk::keys::constants as keys;
use gtk::gdk::{
    Cursor, Display, EventButton, EventMask, EventType, Gravity, ModifierType, Monitor, Rectangle,
    Screen, ScrollDirection,
};
use gtk::gio::prelude::{FileExt, FileMonitorExt};
use gtk::gio::{Cancellable, File as GioFile, FileMonitor, FileMonitorEvent, FileMonitorFlags};
use gtk::glib::{self, WeakRef};
use gtk::pango::{EllipsizeMode, WrapMode};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, EventBox, Fixed, IconTheme, Image, Label, ListBox, ListBoxRow,
    Menu, MenuItem, Orientation, Overlay, PolicyType, ReliefStyle, ScrolledWindow, SearchEntry,
    SelectionMode, SeparatorMenuItem, ToggleButton, Widget, Window, WindowType,
};
use kanso_launcher_core::config::{
    load_launcher_config, save_launcher_config, AppGroupingMode, LauncherConfig, PinnedAppEntry,
    PinnedTileSize,
};
use kanso_launcher_core::desktop::{fingerprint_app_dirs, resolve_desktop_action};
use kanso_launcher_core::display::DisplayMode;
use kanso_launcher_core::ipc::{send_sibling_hide, IpcRequest, IpcResponse, LAUNCH_UNHANDLED};
use kanso_launcher_core::model::{ItemKind, LaunchAction, LauncherItem};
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
use kanso_launcher_core::relocation::ShortcutTracker;
use kanso_launcher_core::taskbar::{
    load_taskbar_hints, resolve_anchor_geometry, AnchorGeometry, ExtrudedSurfaceState, SurfaceRect,
};
use kanso_ui::{self as ui, category, focus, Action, Segmented, Toggle};
use search::SearchPane;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet, VecDeque};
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

/// Number of `app_list` rows built synchronously at startup (fills the visible
/// viewport with margin; remaining off-screen rows append on idle).
const STARTUP_VISIBLE_ROWS: usize = 16;

/// Off-screen `app_list` rows appended per idle tick after startup.
const STARTUP_ROW_BATCH_SIZE: usize = 4;

enum PendingAppRow {
    SectionHeader {
        title: String,
        is_first: bool,
    },
    CategoryHeader {
        title: String,
        icon_name: String,
        count: usize,
        is_first: bool,
    },
    App(Box<LauncherItem>),
}

struct LauncherBootstrap {
    paths: KansoLauncherPaths,
    config: LauncherConfig,
    anchor: AnchorGeometry,
    index: LauncherIndex,
    config_fingerprint: u64,
    style_fingerprint: u64,
    apps_fingerprint: u64,
    pinned_metrics: PinnedBoardMetrics,
}

fn warm_svg_loader() {
    use gtk::gdk_pixbuf::{prelude::PixbufLoaderExt, PixbufLoader};
    if let Ok(loader) = PixbufLoader::with_mime_type("image/svg+xml") {
        let _ = loader.write(br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#);
        let _ = loader.close();
    }
}

fn load_bootstrap(paths: KansoLauncherPaths, warm_svg: bool) -> LauncherBootstrap {
    let mut config = load_launcher_config(&paths);
    let hints = load_taskbar_hints(&paths);
    let anchor = resolve_anchor_geometry(&config, &hints);
    let app_dirs = paths.application_dirs();
    let config_fingerprint = paths.config_fingerprint();
    let style_fingerprint = paths.style_fingerprint();
    let apps_fingerprint = fingerprint_app_dirs(&app_dirs);
    let index = LauncherIndex::build(&app_dirs, &config);
    let pinned_metrics = PinnedBoardMetrics::for_launcher(&config);
    seed_default_pins_if_needed(&mut config, &index, pinned_metrics);
    if warm_svg {
        warm_svg_loader();
    }
    LauncherBootstrap {
        paths,
        config,
        anchor,
        index,
        config_fingerprint,
        style_fingerprint,
        apps_fingerprint,
        pinned_metrics,
    }
}

/// Pre-measures `Label` widgets grouped by CSS font weight so Cairo's shared
/// FreeType `FT_Face` for variable fonts (e.g. `Google Sans`) does not thrash
/// `FT_Set_Var_Design_Coordinates` on every alternating title/subtitle row.
fn premeasure_labels_by_weight(roots: &[Widget]) {
    let mut weight_500 = Vec::new();
    let mut weight_400 = Vec::new();
    let mut other = Vec::new();

    fn collect(
        w: &Widget,
        w500: &mut Vec<Widget>,
        w400: &mut Vec<Widget>,
        other: &mut Vec<Widget>,
    ) {
        if w.is::<Label>() {
            let ctx = w.style_context();
            if ctx.has_class("kanso-body-medium") {
                w500.push(w.clone());
            } else if ctx.has_class("kanso-caption") || ctx.has_class("kanso-micro") {
                w400.push(w.clone());
            } else {
                other.push(w.clone());
            }
        } else if let Some(container) = w.downcast_ref::<gtk::Container>() {
            for child in container.children() {
                collect(&child, w500, w400, other);
            }
        }
    }

    for root in roots {
        collect(root, &mut weight_500, &mut weight_400, &mut other);
    }
    for w in &weight_500 {
        let _ = w.preferred_size();
    }
    for w in &weight_400 {
        let _ = w.preferred_size();
    }
    for w in &other {
        let _ = w.preferred_size();
    }
}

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
    /// Off-screen `app_list` rows deferred from cold startup so the first frame renders immediately.
    pending_app_rows: VecDeque<PendingAppRow>,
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
    shortcut_listeners: Option<shortcuts::ShortcutListeners>,
    shortcut_tracker: ShortcutTracker,
    shortcut_monitors: BTreeMap<PathBuf, FileMonitor>,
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
    provider: kanso_ui::foundation::LiveStyle,
    backdrop: Window,
    window: Window,
    editor: WeakRef<Window>,
    root_overlay: Overlay,
    drag_overlay_fixed: Fixed,
    frame: GtkBox,
    bevel_overlay: GtkBox,
    search_entry: SearchEntry,
    search: SearchPane,
    action_rail: GtkBox,
    clips: clipboard::ClipboardPane,
    settings_btn: Button,
    power_btn: ToggleButton,
    suppress_power_toggle: Cell<bool>,
    power_menu: Menu,
    context_menu: Menu,
    popup_menu_open: Rc<Cell<bool>>,
    menu_opener: RefCell<Option<WeakRef<Widget>>>,
    menu_opened_with_kb_focus: Cell<bool>,
    apps_pane: GtkBox,
    unpin_banner: GtkBox,
    grouping_seg: Segmented,
    app_list: ListBox,
    app_scroll: ScrolledWindow,
    empty_clear_btn: Option<Button>,
    app_list_cursor: Cell<Option<&'static str>>,
    pinned_pane: GtkBox,
    grid_toggle: Toggle,
    suppress_grid_toggle: Cell<bool>,
    pinned_scroll: ScrolledWindow,
    pinned_event_box: EventBox,
    pinned_fixed: Fixed,
    focused_pinned_id: Option<String>,
    pinned_cursor: Cell<Option<&'static str>>,
}

impl LauncherDaemon {
    #[cfg(test)]
    fn new(paths: KansoLauncherPaths) -> Rc<RefCell<Self>> {
        Self::from_bootstrap(load_bootstrap(paths, false))
    }

    fn from_bootstrap(bootstrap: LauncherBootstrap) -> Rc<RefCell<Self>> {
        let LauncherBootstrap {
            paths,
            config,
            anchor,
            index,
            config_fingerprint,
            style_fingerprint,
            apps_fingerprint,
            pinned_metrics,
        } = bootstrap;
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
        backdrop.add_events(EventMask::BUTTON_PRESS_MASK | EventMask::BUTTON_RELEASE_MASK);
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
        kanso_ui::foundation::bind_window(&window);
        window.set_title("Kanso Launcher");
        window.set_decorated(false);
        window.set_resizable(false);
        window.set_skip_taskbar_hint(true);
        window.set_skip_pager_hint(true);
        window.set_app_paintable(true);
        window.add_events(EventMask::BUTTON_PRESS_MASK | EventMask::BUTTON_RELEASE_MASK);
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

        let search_entry = kanso_ui::styled(SearchEntry::new(), "ku-entry kanso-body");
        search_entry.set_placeholder_text(Some("Search apps, settings and more…"));
        search_entry.set_hexpand(true);
        search_entry.style_context().add_class("kanso-search-entry");
        if let Some(a) = search_entry.accessible() {
            a.set_name("Search apps, settings and more");
        }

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

        let settings_btn = build_settings_rail_button();
        let power_btn = build_power_rail_button();

        action_rail.pack_end(&power_btn, false, false, 0);
        action_rail.pack_end(&settings_btn, false, false, 0);

        // Native Wayland xdg_popup GtkMenus so Wayfire applies full Acrylic Kawase blur + noise
        // directly behind the menus (blurring the launcher contents underneath).
        let power_menu = kanso_ui::context_menu();
        power_menu.style_context().add_class("kanso-power-menu");
        power_menu.set_attach_widget(Some(&power_btn));

        let context_menu = kanso_ui::context_menu();
        context_menu.style_context().add_class("kanso-context-menu");
        context_menu.set_attach_widget(Some(&window));

        let popup_menu_open = Rc::new(Cell::new(false));

        // 2. Left column: All Apps list with compact A–Z / Categories segmented switcher above
        let apps_pane = GtkBox::new(Orientation::Vertical, 0);
        apps_pane.style_context().add_class("kanso-apps-pane");
        apps_pane.set_hexpand(false);
        apps_pane.set_vexpand(true);
        apps_pane.set_size_request(config.sidebar_width_px, -1);

        let apps_header = GtkBox::new(Orientation::Horizontal, 8);
        apps_header.style_context().add_class("kanso-pane-header");
        apps_header.set_hexpand(true);

        let apps_title = category::group("All apps");
        apps_title.set_valign(Align::Center);
        apps_title.set_hexpand(true);

        let grouping_seg = Segmented::icon_only(
            &[
                ("view-list-symbolic", "A–Z"),
                ("folder-symbolic", "Categories"),
            ],
            usize::from(config.default_grouping == AppGroupingMode::Categories),
        )
        .compact();
        grouping_seg.widget().set_halign(Align::End);
        grouping_seg.widget().set_valign(Align::Center);

        apps_header.pack_start(&apps_title, true, true, 0);
        apps_header.pack_end(grouping_seg.widget(), false, false, 0);
        apps_pane.pack_start(&apps_header, false, false, 0);

        let app_scroll = launcher_scroll(false);

        let app_list = ListBox::new();
        app_list.set_selection_mode(SelectionMode::Browse);
        app_list.set_activate_on_single_click(true);
        app_list.style_context().add_class("ku-choices");
        app_list.style_context().add_class("kanso-app-list");
        app_list.add_events(
            EventMask::BUTTON_PRESS_MASK
                | EventMask::BUTTON_RELEASE_MASK
                | EventMask::POINTER_MOTION_MASK
                | EventMask::LEAVE_NOTIFY_MASK
                | EventMask::SCROLL_MASK
                | EventMask::SMOOTH_SCROLL_MASK,
        );
        app_scroll.add(&app_list);

        let apps_overlay = Overlay::new();
        apps_overlay.set_hexpand(true);
        apps_overlay.set_vexpand(true);
        apps_overlay.add(&app_scroll);

        let unpin_banner = GtkBox::new(Orientation::Horizontal, 8);
        unpin_banner.style_context().add_class("kanso-unpin-banner");
        unpin_banner.set_halign(Align::Center);
        unpin_banner.set_valign(Align::End);
        unpin_banner.set_no_show_all(true);
        let unpin_icon = ui::icon("list-remove-symbolic");
        unpin_icon.set_pixel_size(15);
        let unpin_lbl = ui::label("Release to unpin", "kanso-body-medium");
        unpin_banner.pack_start(&unpin_icon, false, false, 0);
        unpin_banner.pack_start(&unpin_lbl, false, false, 0);
        apps_overlay.add_overlay(&unpin_banner);
        apps_overlay.set_overlay_pass_through(&unpin_banner, true);

        apps_pane.pack_start(&apps_overlay, true, true, 0);

        // 3. Right column: Pinned Apps board with Grid toggle at the top
        let pinned_pane = GtkBox::new(Orientation::Vertical, 0);
        pinned_pane.style_context().add_class("kanso-pinned-pane");
        pinned_pane.set_hexpand(true);
        pinned_pane.set_vexpand(true);

        let pinned_header = GtkBox::new(Orientation::Horizontal, 8);
        pinned_header.style_context().add_class("kanso-pane-header");
        pinned_header
            .style_context()
            .add_class("kanso-pinned-header");
        pinned_header.set_hexpand(true);

        let pinned_title = category::group("Pinned");
        pinned_title.set_valign(Align::Center);
        pinned_title.set_hexpand(true);

        let grid_toggle = build_grid_toggle(config.pinned_grid_enabled);
        pinned_header.pack_start(&pinned_title, true, true, 0);
        pinned_header.pack_end(grid_toggle.widget(), false, false, 0);
        pinned_pane.pack_start(&pinned_header, false, false, 0);

        let pinned_scroll = launcher_scroll(true);

        let pinned_event_box = EventBox::new();
        pinned_event_box.set_visible_window(false);
        pinned_event_box.set_above_child(false);
        pinned_event_box.set_has_tooltip(false);
        pinned_event_box.set_can_focus(true);
        pinned_event_box
            .style_context()
            .add_class("kanso-pinned-board-host");
        if let Some(a) = pinned_event_box.accessible() {
            a.set_name("Pinned apps");
            a.set_description(
                "Use arrow keys to browse pinned apps, Enter to open, Alt+Arrows to move, Delete to unpin",
            );
        }
        pinned_event_box.add_events(
            EventMask::BUTTON_PRESS_MASK
                | EventMask::BUTTON_RELEASE_MASK
                | EventMask::POINTER_MOTION_MASK
                | EventMask::LEAVE_NOTIFY_MASK
                | EventMask::FOCUS_CHANGE_MASK
                | EventMask::KEY_PRESS_MASK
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
        let apps = GtkBox::new(Orientation::Horizontal, 0);
        apps.pack_start(&apps_pane, false, true, 0);
        let search = SearchPane::new(&paths, &pinned_pane, apps_header);
        apps.pack_start(&search.stack, true, true, 0);
        let clips = clipboard::ClipboardPane::new(&apps, &search_entry);
        action_rail.pack_end(&clips.rail_control(), false, false, 0);
        search_bar.pack_start(&clips.fields, true, true, 0);
        body.pack_start(&clips.pages, true, true, 0);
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
            pending_app_rows: VecDeque::new(),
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
            shortcut_listeners: None,
            shortcut_tracker: ShortcutTracker::default(),
            shortcut_monitors: BTreeMap::new(),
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
            editor: WeakRef::new(),
            root_overlay,
            drag_overlay_fixed,
            frame,
            bevel_overlay,
            search_entry,
            search,
            action_rail,
            clips,
            settings_btn,
            power_btn,
            suppress_power_toggle: Cell::new(false),
            power_menu,
            context_menu,
            popup_menu_open,
            menu_opener: RefCell::new(None),
            menu_opened_with_kb_focus: Cell::new(false),
            apps_pane,
            unpin_banner,
            grouping_seg,
            app_list,
            app_scroll,
            empty_clear_btn: None,
            app_list_cursor: Cell::new(None),
            pinned_pane,
            grid_toggle,
            suppress_grid_toggle: Cell::new(false),
            pinned_scroll,
            pinned_event_box,
            pinned_fixed,
            focused_pinned_id: None,
            pinned_cursor: Cell::new(None),
        }));

        daemon.borrow_mut().self_weak = Rc::downgrade(&daemon);

        Self::populate_power_menu(&daemon);
        Self::connect_signals(&daemon);
        daemon.borrow().connect_executable_drop();
        Self::attach_missing_monitors(&daemon);
        daemon.borrow_mut().refresh_shortcuts();

        {
            let mut state = daemon.borrow_mut();
            state.sync_grouping_buttons();
            state.sync_grid_toggle_button();
            state.icon_cache.defer_startup_icons();
            state.rebuild_pinned_board();
            state.populate_app_list_with_limit(initial_grouping, Some(STARTUP_VISIBLE_ROWS));
            state.root_overlay.show_all();
        }

        // Finish off-screen rows, warm layout once if still hidden, and decode icons
        // at idle priority so input, IPC and frame callbacks never stall at login.
        let weak = Rc::downgrade(&daemon);
        let mut warmed_idle = false;
        glib::idle_add_local(move || {
            let Some(daemon) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if let Ok(mut state) = daemon.try_borrow_mut() {
                if state.append_pending_app_rows(STARTUP_ROW_BATCH_SIZE) {
                    return glib::ControlFlow::Continue;
                }
                if !warmed_idle {
                    warmed_idle = true;
                    state.load_search_sources();
                    if !state.visible {
                        let _ = state.frame.preferred_size();
                    }
                    return glib::ControlFlow::Continue;
                }
                if !state.icon_cache.load_next_icon() {
                    return glib::ControlFlow::Break;
                }
            }
            glib::ControlFlow::Continue
        });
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

    fn set_power_btn_active(&self, active: bool) {
        if self.power_btn.is_active() != active {
            let prev = self.suppress_power_toggle.replace(true);
            self.power_btn.set_active(active);
            self.suppress_power_toggle.set(prev);
        }
    }

    fn set_menu_opener(&self, opener: Option<&Widget>) {
        self.menu_opened_with_kb_focus
            .set(self.window.gets_focus_visible());
        *self.menu_opener.borrow_mut() = opener.map(ObjectExt::downgrade);
    }

    fn restore_focus_after_menu(&self) {
        let opener = self
            .menu_opener
            .borrow_mut()
            .take()
            .and_then(|w| w.upgrade());
        let had_kb = self.menu_opened_with_kb_focus.replace(false);
        let restored = opener.is_some_and(|w| {
            if w.is_visible() && w.is_sensitive() && w.can_focus() {
                if let Some(entry) = w.downcast_ref::<SearchEntry>() {
                    entry.grab_focus_without_selecting();
                } else {
                    w.grab_focus();
                }
                true
            } else {
                false
            }
        });
        if !restored {
            self.focus_search_without_selecting();
        }
        if had_kb {
            self.window.set_focus_visible(true);
        }
    }

    fn close_popup_menus(&self) {
        if self.context_menu.is_visible() {
            self.context_menu.popdown();
        }
        if self.power_menu.is_visible() {
            self.power_menu.popdown();
        }
        self.popup_menu_open.set(false);
        self.set_power_btn_active(false);
    }

    fn connect_signals(daemon: &Rc<RefCell<Self>>) {
        let d = daemon.borrow();

        // Clicking outside on the transparent backdrop closes the launcher cleanly
        // (unless a right-click is cancelling an active drag).
        {
            let daemon_ref = Rc::clone(daemon);
            d.backdrop.connect_button_press_event(move |_, ev| {
                if ev.event_type() != EventType::ButtonPress {
                    return glib::Propagation::Stop;
                }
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
        {
            let daemon_ref = Rc::clone(daemon);
            d.backdrop.connect_button_release_event(move |_, ev| {
                if ev.button() == 1 {
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        if state.has_active_drag() {
                            state.cancel_all_drags();
                        }
                    }
                }
                glib::Propagation::Proceed
            });
        }

        // Right-clicking anywhere inside the launcher during an active drag cancels
        // the drag without opening any context menu.
        {
            let daemon_ref = Rc::clone(daemon);
            d.window.connect_button_press_event(move |_, ev| {
                if ev.event_type() == EventType::ButtonPress && ev.button() == 3 {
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

        // Fallback cleanup if a button-1 release reaches the toplevel without its
        // drag-origin widget consuming it, or if GTK/Wayland breaks the pointer grab
        // or unmaps the window mid-drag.
        {
            let daemon_ref = Rc::clone(daemon);
            d.window.connect_button_release_event(move |_, ev| {
                if ev.button() == 1 {
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        if state.has_active_drag() {
                            state.cancel_all_drags();
                        }
                    }
                }
                glib::Propagation::Proceed
            });
        }
        {
            let daemon_ref = Rc::clone(daemon);
            d.window.connect_grab_broken_event(move |_, _| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if state.has_active_drag() {
                        let had_app_list_drag = state.app_list_drag.is_some();
                        state.cancel_all_drags();
                        if had_app_list_drag {
                            state.suppress_cancelled_app_list_release = true;
                        }
                    }
                }
                glib::Propagation::Proceed
            });
        }
        {
            let daemon_ref = Rc::clone(daemon);
            d.window.connect_unmap(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.cancel_all_drags();
                    state.clear_all_cursors();
                }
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
            d.search_entry.connect_changed(move |entry| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if state.suppress_search_changed {
                        return;
                    }
                    let query = entry.text().to_string();
                    state.apply_search_query(&query);
                }
            });
        }

        {
            let weak = Rc::downgrade(daemon);
            d.app_list.connect_row_selected(move |_, _| {
                if let Some(daemon) = weak.upgrade() {
                    if let Ok(state) = daemon.try_borrow() {
                        state.update_preview();
                    }
                }
            });
        }

        // Enter invokes the selected result's primary action.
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
                    Self::activate_result(&daemon_ref, item);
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
                if ev.event_type() != EventType::ButtonPress {
                    return glib::Propagation::Stop;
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

        // Grouping switcher: compact icon-only Segmented (A–Z | Categories)
        // Left click / arrows switch active grouping; right-click or Menu opens default-grouping menu.
        {
            let daemon_ref = Rc::clone(daemon);
            d.grouping_seg.connect_changed(move |index| {
                let mode = if index == 1 {
                    AppGroupingMode::Categories
                } else {
                    AppGroupingMode::Alphabetical
                };
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.clear_search_entry_silently();
                    state.set_active_grouping(mode);
                }
            });
        }
        for (idx, mode) in [
            (0usize, AppGroupingMode::Alphabetical),
            (1usize, AppGroupingMode::Categories),
        ] {
            let btn = &d.grouping_seg.buttons()[idx];
            btn.add_events(EventMask::BUTTON_PRESS_MASK);
            {
                let daemon_ref = Rc::clone(daemon);
                btn.connect_button_press_event(move |btn, ev| {
                    if ev.button() == 3 {
                        if ev.event_type() != EventType::ButtonPress {
                            return glib::Propagation::Stop;
                        }
                        let button1_held = ev.state().contains(ModifierType::BUTTON1_MASK);
                        if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                            if state.cancel_drag_for_right_click(button1_held) {
                                return glib::Propagation::Stop;
                            }
                        }
                        Self::show_grouping_context_menu(
                            &daemon_ref,
                            btn.upcast_ref::<Widget>(),
                            mode,
                        );
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                });
            }
            {
                let daemon_ref = Rc::clone(daemon);
                btn.connect_popup_menu(move |btn| {
                    Self::show_grouping_context_menu(&daemon_ref, btn.upcast_ref::<Widget>(), mode);
                    true
                });
            }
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
                    Self::activate_result(&daemon_ref, item);
                }
            });
        }

        // App list pointer press:
        // - Left button arms a potential drag-to-pin gesture (short click still launches via row_activated).
        // - Right button opens the Pin/Unpin + Open context menu.
        {
            let daemon_ref = Rc::clone(daemon);
            d.app_list.connect_button_press_event(move |list, ev| {
                if ev.event_type() != EventType::ButtonPress {
                    if ev.button() == 1 || ev.button() == 3 {
                        return glib::Propagation::Stop;
                    }
                    return glib::Propagation::Proceed;
                }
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
                    if let Ok(state) = daemon_ref.try_borrow() {
                        state.set_menu_opener(Some(row.upcast_ref::<Widget>()));
                    }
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

        // Keyboard context menu invocation (Menu / Shift+F10) on the focused or selected app row.
        {
            let daemon_ref = Rc::clone(daemon);
            d.app_list.connect_popup_menu(move |list| {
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
                let target = {
                    let Ok(state) = daemon_ref.try_borrow() else {
                        return false;
                    };
                    let row = state
                        .window
                        .focused_widget()
                        .and_then(|w| w.downcast::<ListBoxRow>().ok())
                        .filter(|r| r.parent().as_ref() == Some(list.upcast_ref::<Widget>()))
                        .or_else(|| list.selected_row());
                    row.and_then(|r| {
                        let idx = r.index();
                        if idx < 0 {
                            return None;
                        }
                        state
                            .displayed_rows
                            .get(idx as usize)
                            .and_then(|entry| entry.clone())
                            .map(|item| (r, item))
                    })
                };
                if let Some((row, item)) = target {
                    if let Ok(state) = daemon_ref.try_borrow() {
                        state.set_menu_opener(Some(row.upcast_ref::<Widget>()));
                    }
                    let alloc = row.allocation();
                    Self::show_app_row_context_menu(
                        &daemon_ref,
                        row.upcast_ref::<Widget>(),
                        f64::from(alloc.width()) / 2.0,
                        f64::from(alloc.height()),
                        item,
                    );
                    return true;
                }
                false
            });
        }

        // App list pointer motion: pointer cursor over selectable rows & drag-to-pin motion.
        {
            let daemon_ref = Rc::clone(daemon);
            d.app_list.connect_motion_notify_event(move |list, ev| {
                let Ok(mut state) = daemon_ref.try_borrow_mut() else {
                    return glib::Propagation::Proceed;
                };
                if state.app_list_drag.is_some()
                    && (!state.visible || !ev.state().contains(ModifierType::BUTTON1_MASK))
                {
                    state.cancel_app_list_drag();
                }
                let (x, y) = ev.position();
                if state.app_list_drag.is_none() {
                    let over_item = list.row_at_y(y as i32).is_some_and(|row| {
                        let idx = row.index();
                        idx >= 0
                            && state
                                .displayed_rows
                                .get(idx as usize)
                                .is_some_and(Option::is_some)
                    });
                    state.set_app_list_cursor(
                        ev.window().as_ref(),
                        if over_item { Some("pointer") } else { None },
                    );
                    return glib::Propagation::Proceed;
                }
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
                    state.set_app_list_cursor(ev.window().as_ref(), Some("grabbing"));
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }

        // Reset app list pointer cursor when leaving the list while not dragging.
        {
            let daemon_ref = Rc::clone(daemon);
            d.app_list.connect_leave_notify_event(move |_, ev| {
                if let Ok(state) = daemon_ref.try_borrow() {
                    if !state.app_list_drag.as_ref().is_some_and(|d| d.dragging) {
                        state.set_app_list_cursor(ev.window().as_ref(), None);
                    }
                }
                glib::Propagation::Proceed
            });
        }
        {
            let daemon_ref = Rc::clone(daemon);
            d.app_list.connect_grab_broken_event(move |_, _| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if state.has_active_drag() {
                        let had_app_list_drag = state.app_list_drag.is_some();
                        state.cancel_all_drags();
                        if had_app_list_drag {
                            state.suppress_cancelled_app_list_release = true;
                        }
                    }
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
                if state.app_list_drag.is_some()
                    && (!state.visible || !ev.state().contains(ModifierType::BUTTON1_MASK))
                {
                    state.cancel_app_list_drag();
                    return glib::Propagation::Proceed;
                }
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
            d.grid_toggle.connect_toggled(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if state.suppress_grid_toggle.get() {
                        return;
                    }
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
                    if ev.event_type() != EventType::ButtonPress {
                        if ev.button() == 1 || ev.button() == 3 {
                            return glib::Propagation::Stop;
                        }
                        return glib::Propagation::Proceed;
                    }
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
                            if let Ok(state) = daemon_ref.try_borrow() {
                                state.set_menu_opener(Some(evbox.upcast_ref::<Widget>()));
                            }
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
                            if let Ok(state) = daemon_ref.try_borrow() {
                                state.set_menu_opener(Some(evbox.upcast_ref::<Widget>()));
                            }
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
                        if state.pinned_drag.is_some()
                            && (!state.visible || !ev.state().contains(ModifierType::BUTTON1_MASK))
                        {
                            state.cancel_pinned_drag();
                        }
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
                        let dragging = state.handle_pinned_pointer_motion(x, y, win_x, win_y);
                        let desired_cursor =
                            if dragging && state.pinned_drag.as_ref().is_some_and(|d| d.dragging) {
                                Some("grabbing")
                            } else if !dragging
                                && state.visible
                                && !state.popup_menu_open.get()
                                && !state.app_list_drag.as_ref().is_some_and(|d| d.dragging)
                                && state.hit_test_pinned_tile(x, y).is_some()
                            {
                                Some("pointer")
                            } else {
                                None
                            };
                        state.set_pinned_cursor(ev.window().as_ref(), desired_cursor);
                        if dragging {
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
                        Self::activate_result(&daemon_ref, item);
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                });
        }

        // Clear tile hover highlight, cursor, and tooltips when cursor leaves the pinned canvas.
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_event_box.connect_leave_notify_event(move |_, ev| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if state.pinned_drag.is_none() {
                        state.clear_pinned_hover();
                        state.dismiss_pinned_tooltip();
                        state.set_pinned_cursor(ev.window().as_ref(), None);
                    }
                }
                glib::Propagation::Proceed
            });
        }
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_event_box.connect_grab_broken_event(move |_, _| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if state.has_active_drag() {
                        state.cancel_all_drags();
                    }
                }
                glib::Propagation::Proceed
            });
        }

        // Pinned board keyboard focus, arrow navigation, launch, keyboard reorder, and context menu.
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_event_box.connect_focus_in_event(move |_, _| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.ensure_focused_pinned_tile();
                    state.sync_pinned_keyboard_focus_visuals();
                    state.scroll_focused_pinned_tile_into_view();
                }
                glib::Propagation::Proceed
            });
        }
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_event_box.connect_focus_out_event(move |_, _| {
                if let Ok(state) = daemon_ref.try_borrow() {
                    state.clear_pinned_keyboard_focus_visuals();
                }
                glib::Propagation::Proceed
            });
        }
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_event_box
                .connect_key_press_event(move |evbox, ev| {
                    let key = ev.keyval();
                    let mods = ev.state() & gtk::accelerator_get_default_mod_mask();
                    let rtl = evbox.direction() == gtk::TextDirection::Rtl;

                    if mods == ModifierType::MOD1_MASK {
                        let (dx, dy) = match key {
                            k if k == keys::Left || k == keys::KP_Left => {
                                (if rtl { 1 } else { -1 }, 0)
                            }
                            k if k == keys::Right || k == keys::KP_Right => {
                                (if rtl { -1 } else { 1 }, 0)
                            }
                            k if k == keys::Up || k == keys::KP_Up => (0, -1),
                            k if k == keys::Down || k == keys::KP_Down => (0, 1),
                            _ => return glib::Propagation::Proceed,
                        };
                        if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                            if state.move_focused_pinned_tile_by_keyboard(dx, dy) {
                                return glib::Propagation::Stop;
                            }
                        }
                        return glib::Propagation::Proceed;
                    }

                    if !mods.is_empty() {
                        return glib::Propagation::Proceed;
                    }

                    match key {
                        k if k == keys::Left || k == keys::KP_Left => {
                            if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                                state.navigate_pinned_tiles(if rtl { 1 } else { -1 }, 0);
                            }
                            return glib::Propagation::Stop;
                        }
                        k if k == keys::Right || k == keys::KP_Right => {
                            if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                                state.navigate_pinned_tiles(if rtl { -1 } else { 1 }, 0);
                            }
                            return glib::Propagation::Stop;
                        }
                        k if k == keys::Up || k == keys::KP_Up => {
                            if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                                state.navigate_pinned_tiles(0, -1);
                            }
                            return glib::Propagation::Stop;
                        }
                        k if k == keys::Down || k == keys::KP_Down => {
                            if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                                state.navigate_pinned_tiles(0, 1);
                            }
                            return glib::Propagation::Stop;
                        }
                        k if k == keys::Home || k == keys::KP_Home => {
                            if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                                state.focus_boundary_pinned_tile(false);
                            }
                            return glib::Propagation::Stop;
                        }
                        k if k == keys::End || k == keys::KP_End => {
                            if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                                state.focus_boundary_pinned_tile(true);
                            }
                            return glib::Propagation::Stop;
                        }
                        k if k == keys::Return || k == keys::KP_Enter || k == keys::space => {
                            let target = daemon_ref
                                .try_borrow()
                                .ok()
                                .and_then(|s| s.focused_pinned_tile().map(|t| t.item.clone()));
                            if let Some(item) = target {
                                Self::activate_result(&daemon_ref, item);
                                return glib::Propagation::Stop;
                            }
                        }
                        k if k == keys::Delete || k == keys::BackSpace => {
                            if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                                if state.unpin_focused_pinned_tile() {
                                    return glib::Propagation::Stop;
                                }
                            }
                        }
                        _ => {}
                    }
                    glib::Propagation::Proceed
                });
        }
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_event_box.connect_popup_menu(move |evbox| {
                let target = {
                    let Ok(mut state) = daemon_ref.try_borrow_mut() else {
                        return false;
                    };
                    if state.has_active_drag() {
                        state.cancel_all_drags();
                        return true;
                    }
                    state.ensure_focused_pinned_tile();
                    state.set_menu_opener(Some(evbox.upcast_ref::<Widget>()));
                    state.focused_pinned_tile().map(|t| {
                        (
                            t.desktop_id.clone(),
                            t.item.clone(),
                            t.size,
                            f64::from(t.x + t.side_px / 2),
                            f64::from(t.y + t.side_px),
                        )
                    })
                };
                if let Some((desktop_id, item, size, x, y)) = target {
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
                        16.0,
                        16.0,
                    );
                }
                true
            });
        }

        // Guard static button tooltips so GTK3/Wayland never replays a stale button
        // tooltip from a previous open until fresh pointer motion lands on that button.
        d.wire_clips();
        Self::wire_button_tooltip_guards(daemon, d.clips.button.button().upcast_ref::<Button>());
        Self::wire_button_tooltip_guards(daemon, &d.settings_btn);
        Self::wire_button_tooltip_guards(daemon, d.power_btn.upcast_ref::<Button>());
        for seg_btn in d.grouping_seg.buttons() {
            Self::wire_button_tooltip_guards(daemon, seg_btn.upcast_ref::<Button>());
        }
        Self::wire_button_tooltip_guards(daemon, d.grid_toggle.button().upcast_ref::<Button>());

        // Scroll wheel / touchpad scroll while dragging a pinned tile scrolls the board
        // and keeps the dragged tile anchored under the cursor.
        {
            let daemon_ref = Rc::clone(daemon);
            d.pinned_event_box.connect_scroll_event(move |_, ev| {
                let Ok(mut state) = daemon_ref.try_borrow_mut() else {
                    return glib::Propagation::Proceed;
                };
                if state.pinned_drag.is_some()
                    && (!state.visible || !ev.state().contains(ModifierType::BUTTON1_MASK))
                {
                    state.cancel_pinned_drag();
                    return glib::Propagation::Proceed;
                }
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

        // Use the same activation policy as the Settings tile when indexed.
        {
            let daemon_ref = Rc::clone(daemon);
            d.settings_btn.connect_clicked(move |_| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    state.close_popup_menus();
                    state.hide(false);
                }
                let settings = daemon_ref.try_borrow().ok().and_then(|state| {
                    state
                        .index
                        .items
                        .iter()
                        .find(|item| item.id == "kanso-settings.desktop")
                        .cloned()
                });
                let result = match settings {
                    Some(item) => launch_item(&item),
                    None => spawn_detached(&settings_command(), None),
                };
                if let Err(err) = result {
                    eprintln!("[kanso-launcher] {err}");
                }
            });
        }

        // Left utility rail: Power button toggles the Acrylic power context menu.
        {
            let daemon_ref = Rc::clone(daemon);
            d.power_btn.connect_toggled(move |btn| {
                if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                    if state.suppress_power_toggle.get() {
                        return;
                    }
                    state.cancel_all_drags();
                    state.dismiss_all_tooltips();
                }
                if let Ok(state) = daemon_ref.try_borrow() {
                    if state.context_menu.is_visible() {
                        state.context_menu.popdown();
                    }
                    if btn.is_active() {
                        if !state.power_menu.is_visible() {
                            state.popup_power_menu();
                        }
                    } else if state.power_menu.is_visible() {
                        state.power_menu.popdown();
                    }
                }
            });
        }

        // Sync active button styling and restore keyboard focus to opener when power menu closes.
        {
            let daemon_ref = Rc::clone(daemon);
            d.power_menu.connect_deactivate(move |_| {
                let daemon_idle = Rc::clone(&daemon_ref);
                glib::idle_add_local_once(move || {
                    if let Ok(state) = daemon_idle.try_borrow() {
                        state.set_power_btn_active(false);
                        state
                            .popup_menu_open
                            .set(state.power_menu.is_visible() || state.context_menu.is_visible());
                        if state.visible && !state.popup_menu_open.get() {
                            state.restore_focus_after_menu();
                        }
                    }
                });
            });
        }

        // Restore focus to the menu opener when a context menu closes while launcher stays visible.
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
                            state.restore_focus_after_menu();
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
                        state.search.invalidate_icons();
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
        // - Esc dismisses innermost interaction first: popup menu -> active drag -> search query -> launcher.
        // - Up/Down while in search bar navigate the app list without leaving search focus.
        // - Tab / Shift+Tab traverse all interactive launcher regions with one stop per collection.
        {
            let daemon_ref = Rc::clone(daemon);
            d.window.connect_key_press_event(move |_, ev| {
                let key = ev.keyval();
                if let Ok(mut s) = daemon_ref.try_borrow_mut() {
                    if s.clips.active()
                        && !s.context_menu.is_visible()
                        && !s.power_menu.is_visible()
                    {
                        return s.clip_key(key);
                    }
                }
                if key == keys::Escape {
                    let had_search = daemon_ref
                        .try_borrow()
                        .is_ok_and(|s| !s.search_entry.text().is_empty());
                    if let Ok(mut state) = daemon_ref.try_borrow_mut() {
                        if state.context_menu.is_visible() || state.power_menu.is_visible() {
                            state.close_popup_menus();
                            return glib::Propagation::Stop;
                        }
                        if state.has_active_drag() {
                            let had_app_list_drag = state.app_list_drag.is_some();
                            state.cancel_all_drags();
                            if had_app_list_drag {
                                state.suppress_cancelled_app_list_release = true;
                            }
                            return glib::Propagation::Stop;
                        }
                        if !had_search {
                            state.hide(false);
                            return glib::Propagation::Stop;
                        }
                    }
                    if had_search {
                        let entry = daemon_ref.try_borrow().ok().map(|s| s.search_entry.clone());
                        if let Some(entry) = entry {
                            entry.set_text("");
                            entry.grab_focus();
                        }
                        return glib::Propagation::Stop;
                    }
                    return glib::Propagation::Stop;
                }

                let Ok(state) = daemon_ref.try_borrow() else {
                    return glib::Propagation::Proceed;
                };
                if state.context_menu.is_visible() || state.power_menu.is_visible() {
                    return glib::Propagation::Proceed;
                }

                if state.showing_search_results
                    && matches!(key, keys::Return | keys::KP_Enter)
                    && ev.state().contains(ModifierType::CONTROL_MASK)
                {
                    let secondary = state.search.secondary.borrow().clone();
                    drop(state);
                    if let Some(b) = secondary {
                        b.emit_clicked();
                    }
                    return glib::Propagation::Stop;
                }
                let focus_in_search = state.search_entry.has_focus();

                if focus_in_search {
                    if key == keys::Down || key == keys::KP_Down {
                        state.move_app_selection(1);
                        return glib::Propagation::Stop;
                    }
                    if key == keys::Up || key == keys::KP_Up {
                        state.move_app_selection(-1);
                        return glib::Propagation::Stop;
                    }
                }

                let mods = ev.state() & gtk::accelerator_get_default_mod_mask();
                if matches!(key, keys::Tab | keys::ISO_Left_Tab | keys::KP_Tab)
                    && (mods - ModifierType::SHIFT_MASK).is_empty()
                {
                    let backward =
                        key == keys::ISO_Left_Tab || mods.contains(ModifierType::SHIFT_MASK);
                    state.advance_keyboard_focus(backward);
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
        self.set_menu_opener(Some(self.power_btn.upcast_ref::<Widget>()));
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
            self.set_power_btn_active(true);
        } else {
            self.set_power_btn_active(false);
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
            state.cancel_all_drags();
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
            state.set_menu_opener(Some(state.search_entry.upcast_ref::<Widget>()));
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
        if let Ok(state) = daemon.try_borrow() {
            state.set_menu_opener(Some(btn));
        }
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

    fn xwayland_menu_item(daemon: &Rc<RefCell<Self>>, item: &LauncherItem) -> Option<MenuItem> {
        let LaunchAction::ExecCommand { display, .. } = &item.action else {
            return None;
        };
        if *display == DisplayMode::Managed {
            return None;
        }
        let enabled = *display == DisplayMode::Xwayland;
        let toggle = build_context_menu_item(
            if enabled {
                "object-select-symbolic"
            } else {
                "video-display-symbolic"
            },
            "Use XWayland",
            enabled,
        );
        toggle.set_tooltip_text(Some(
            "Try X11 if this app fails to hide in the tray. Quit and reopen the app to apply.",
        ));
        let daemon = Rc::downgrade(daemon);
        let id = item.id.clone();
        let title = item.title.clone();
        toggle.connect_activate(move |_| {
            let Some(daemon) = daemon.upgrade() else {
                return;
            };
            let Ok(mut state) = daemon.try_borrow_mut() else {
                return;
            };
            state.close_popup_menus();
            let mut config = state.config.clone();
            if enabled {
                config.xwayland_apps.remove(&id);
            } else {
                config.xwayland_apps.insert(id.clone());
            }
            if let Err(err) = save_launcher_config(&state.paths, &config) {
                eprintln!("[kanso-launcher] failed to save display preference: {err}");
                crate::launch::notify_failure(&title, "Could not save the XWayland preference.");
                return;
            }
            state.apply_disk_sync(true, false, false, false, false);
            state.rebuild_dirty_views_if_visible();
        });
        Some(toggle)
    }

    fn more_menu_item(daemon: &Rc<RefCell<Self>>, item: &LauncherItem) -> MenuItem {
        let mut items = vec![Self::edit_menu_item(daemon, item, false)];
        items.extend(Self::xwayland_menu_item(daemon, item));
        if item.desktop_path.is_none() {
            items.push(Self::edit_menu_item(daemon, item, true));
        }
        build_context_submenu_item("view-more-symbolic", "More", items)
    }

    fn show_app_row_context_menu(
        daemon: &Rc<RefCell<Self>>,
        source: &Widget,
        local_x: f64,
        local_y: f64,
        item: LauncherItem,
    ) {
        if item.kind != ItemKind::Application {
            return;
        }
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
                Self::activate_result(&daemon_ref, item_clone.clone());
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
                    if let Ok(current) = state.current_app(&item_clone) {
                        restart_item(current.clone());
                    }
                }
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

        let mut menu_items = vec![
            open_item,
            restart_menu_item,
            build_context_separator().upcast(),
            pin_item,
        ];
        menu_items.push(Self::more_menu_item(daemon, &item));

        // Uninstall option for Kanso-integrated AppImages and Flatpaks
        if let Some(appimage_id) = appimage_id {
            let uninstall_item =
                build_danger_context_menu_item("edit-delete-symbolic", "Uninstall AppImage");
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
                build_danger_context_menu_item("edit-delete-symbolic", "Uninstall Flatpak");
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
                Self::activate_result(&daemon_ref, item_clone.clone());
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
                    if let Ok(current) = state.current_app(&item_clone) {
                        restart_item(current.clone());
                    }
                }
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

        let mut menu_items = vec![
            open_item,
            restart_menu_item,
            build_context_separator().upcast(),
            big_item,
            small_item,
            build_context_separator().upcast(),
            unpin_item,
        ];
        menu_items.push(Self::more_menu_item(daemon, &item));

        if let Some(appimage_id) = appimage_id {
            let uninstall_item =
                build_danger_context_menu_item("edit-delete-symbolic", "Uninstall AppImage");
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
                build_danger_context_menu_item("edit-delete-symbolic", "Uninstall Flatpak");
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
        let buttons = [
            Some(&self.settings_btn),
            Some(self.power_btn.upcast_ref::<Button>()),
            self.grouping_seg
                .buttons()
                .first()
                .map(|b| b.upcast_ref::<Button>()),
            self.grouping_seg
                .buttons()
                .get(1)
                .map(|b| b.upcast_ref::<Button>()),
            Some(self.grid_toggle.button().upcast_ref::<Button>()),
        ];
        for btn in buttons.into_iter().flatten() {
            if btn.has_tooltip() {
                btn.set_has_tooltip(false);
            }
        }
        self.window.trigger_tooltip_query();
    }

    fn sync_grouping_buttons(&self) {
        let is_cat = self.active_grouping == AppGroupingMode::Categories;
        let default_az = self.config.default_grouping == AppGroupingMode::Alphabetical;

        self.grouping_seg.set_active_quiet(usize::from(is_cat));

        if let Some(btn_az) = self.grouping_seg.buttons().first() {
            let tip = if default_az {
                "A–Z (Default) — right-click for options"
            } else {
                "A–Z — right-click to set as default"
            };
            update_button_tooltip_text(btn_az.upcast_ref::<Button>(), tip);
            if let Some(a) = btn_az.accessible() {
                a.set_description(if default_az { "Default grouping" } else { "" });
            }
        }
        if let Some(btn_cat) = self.grouping_seg.buttons().get(1) {
            let tip = if !default_az {
                "Categories (Default) — right-click for options"
            } else {
                "Categories — right-click to set as default"
            };
            update_button_tooltip_text(btn_cat.upcast_ref::<Button>(), tip);
            if let Some(a) = btn_cat.accessible() {
                a.set_description(if !default_az { "Default grouping" } else { "" });
            }
        }
    }

    fn sync_grid_toggle_button(&self) {
        let enabled = self.config.pinned_grid_enabled;
        if self.grid_toggle.is_active() != enabled {
            let prev = self.suppress_grid_toggle.replace(true);
            self.grid_toggle.set_active(enabled);
            self.suppress_grid_toggle.set(prev);
        }
        update_button_tooltip_text(
            self.grid_toggle.button().upcast_ref::<Button>(),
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
            self.update_preview();
        }
    }

    fn unpin_app_and_save(&mut self, desktop_id: &str) {
        self.cancel_all_drags();
        if unpin_app(&mut self.config, desktop_id) {
            self.save_config_and_sync_fingerprint();
            self.rebuild_pinned_board();
            self.update_preview();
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
        self.clear_drag_overlay();
        self.clear_all_cursors();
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
            let had_focus = self.pinned_event_box.has_focus();
            self.focused_pinned_id = None;
            self.pinned_event_box.set_can_focus(false);
            self.pinned_canvas_height = min_h;
            self.pinned_fixed.set_size_request(canvas_w, min_h);
            let empty = ui::label(
                "Drag or right-click any app to pin it here.",
                "kanso-body ku-muted kanso-pinned-empty",
            );
            empty.set_line_wrap(true);
            empty.set_line_wrap_mode(WrapMode::WordChar);
            empty.set_size_request((canvas_w - 24).max(120), -1);
            empty.set_justify(gtk::Justification::Center);
            empty.set_halign(Align::Center);
            empty.set_xalign(0.5);
            self.pinned_fixed.put(&empty, 12, (min_h / 2 - 24).max(24));
            self.pinned_fixed.show_all();
            self.pinned_fixed.queue_draw();
            if had_focus {
                self.focus_app_list_or_search();
            }
            return;
        }

        self.pinned_event_box.set_can_focus(true);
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

        if let Some(ref focused_id) = self.focused_pinned_id {
            if !self
                .pinned_tiles
                .iter()
                .any(|t| t.desktop_id.eq_ignore_ascii_case(focused_id))
            {
                self.focused_pinned_id = None;
            }
        }
        if self.pinned_event_box.has_focus() {
            self.ensure_focused_pinned_tile();
            self.sync_pinned_keyboard_focus_visuals();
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

    fn clear_drag_overlay(&self) {
        let children = self.drag_overlay_fixed.children();
        if !children.is_empty() {
            for child in children {
                self.drag_overlay_fixed.remove(&child);
            }
            self.drag_overlay_fixed.queue_draw();
            self.window.queue_draw();
        }
    }

    fn spawn_drag_ghost(
        &mut self,
        item: &LauncherItem,
        size: PinnedTileSize,
        win_x: f64,
        win_y: f64,
        offset_x: f64,
        offset_y: f64,
    ) -> DragGhost {
        self.clear_drag_overlay();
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
        DragGhost::new(ghost)
    }

    fn move_drag_ghost(
        &self,
        ghost: &DragGhost,
        size: PinnedTileSize,
        win_x: f64,
        win_y: f64,
        offset_x: f64,
        offset_y: f64,
    ) {
        let (gx, gy) = self.clamp_ghost_pos(size, win_x, win_y, offset_x, offset_y);
        self.drag_overlay_fixed.move_(ghost.widget(), gx, gy);
    }

    fn remove_drag_ghost(&self, ghost: Option<DragGhost>) {
        drop(ghost);
        if !self.has_active_drag() {
            self.clear_drag_overlay();
        }
    }

    fn set_widget_cursor(
        cache: &Cell<Option<&'static str>>,
        gdk_window: Option<&gtk::gdk::Window>,
        name: Option<&'static str>,
    ) {
        if cache.get() == name {
            return;
        }
        cache.set(name);
        if let Some(win) = gdk_window {
            let cursor = name.and_then(|n| Cursor::from_name(&win.display(), n));
            win.set_cursor(cursor.as_ref());
        }
    }

    fn set_app_list_cursor(
        &self,
        gdk_window: Option<&gtk::gdk::Window>,
        name: Option<&'static str>,
    ) {
        let fallback = self.app_list.window();
        Self::set_widget_cursor(
            &self.app_list_cursor,
            gdk_window.or(fallback.as_ref()),
            name,
        );
    }

    fn set_pinned_cursor(&self, gdk_window: Option<&gtk::gdk::Window>, name: Option<&'static str>) {
        let fallback = self.pinned_event_box.window();
        Self::set_widget_cursor(&self.pinned_cursor, gdk_window.or(fallback.as_ref()), name);
    }

    fn clear_all_cursors(&self) {
        self.set_app_list_cursor(None, None);
        self.set_pinned_cursor(None, None);
    }

    fn clear_drag_zone_classes(&self) {
        self.apps_pane.style_context().remove_class("unpin-target");
        self.unpin_banner.hide();
        self.pinned_pane.style_context().remove_class("drop-target");
    }

    fn clear_app_list_drag_origin(&self, row_index: i32) {
        if let Some(row) = self.app_list.row_at_index(row_index) {
            row.style_context().remove_class("drag-origin");
        }
    }

    fn clear_all_app_list_drag_origins(&self) {
        for child in self.app_list.children() {
            child.style_context().remove_class("drag-origin");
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
        self.cancel_all_drags();
        if !self.visible {
            return false;
        }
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
        if over_unpin {
            self.unpin_banner.show_all();
        } else {
            self.unpin_banner.hide();
        }
        if let Some(ref ghost) = drag.ghost_widget {
            set_css_class(ghost.widget(), "unpin-ready", over_unpin);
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
        self.clear_all_cursors();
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
        self.clear_all_cursors();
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
        self.cancel_all_drags();
        self.suppress_cancelled_app_list_release = false;
        self.suppress_app_row_activation = false;
        if !self.visible {
            return false;
        }
        let Some(Some(item)) = self.displayed_rows.get(row_index as usize).cloned() else {
            return false;
        };
        if item.kind != ItemKind::Application {
            return false;
        }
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
            if self.showing_search_results {
                self.search.stack.set_visible_child_name("pinned");
            }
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
        self.clear_all_cursors();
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
                if self.showing_search_results {
                    self.clear_search_entry_silently();
                    self.populate_app_list(self.active_grouping);
                    self.focus_search();
                } else if !self.search_entry.text().is_empty() {
                    self.clear_search_entry_silently();
                }
                return true;
            }
        }

        // Returning an already-pinned app back to the All Apps list (or outside)
        // never unpins it — simply restore its pinned origin copy and layout.
        if self.showing_search_results {
            self.search.stack.set_visible_child_name("preview");
        }
        self.reposition_pinned_tiles();
        true
    }

    fn cancel_app_list_drag(&mut self) {
        self.stop_pinned_drag_scroll_timer();
        let Some(drag) = self.app_list_drag.take() else {
            return;
        };
        if self.showing_search_results && drag.dragging {
            self.search.stack.set_visible_child_name("preview");
        }
        self.remove_drag_ghost(drag.ghost_widget);
        self.clear_all_cursors();
        self.clear_app_list_drag_origin(drag.row_index);
        self.clear_pinned_drag_origins();
        self.clear_drag_zone_classes();
        self.clear_pinned_swap_targets();
        if drag.dragging {
            self.reposition_pinned_tiles();
        }
    }

    fn cancel_all_drags(&mut self) {
        let had_drag = self.has_active_drag();
        let had_overlay = !self.drag_overlay_fixed.children().is_empty();
        self.cancel_pinned_drag();
        self.cancel_app_list_drag();
        if had_drag || had_overlay {
            self.clear_drag_overlay();
            self.clear_drag_zone_classes();
            self.clear_pinned_swap_targets();
            self.clear_pinned_drag_origins();
            self.clear_all_app_list_drag_origins();
            self.clear_all_cursors();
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
            if self.search.reload(&self.paths, force_reload) {
                self.apps_dirty = true;
                self.load_search_sources();
            }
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
                if new_config.custom_categories != self.config.custom_categories
                    || new_config.xwayland_apps != self.config.xwayland_apps
                    || new_config.app_overrides != self.config.app_overrides
                    || new_config.shortcuts != self.config.shortcuts
                {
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
            config_requires_reindex |= self.refresh_shortcuts();
        }

        if check_style || anchor_css_changed {
            let style_fp = self.paths.style_fingerprint();
            if force_reload || anchor_css_changed || style_fp != self.style_fingerprint {
                self.style_fingerprint = style_fp;
                if reload_provider(&self.provider, &mut self.style_state, &self.anchor) {
                    self.icon_cache.invalidate(self.config.icon_size_px);
                    self.search.invalidate_icons();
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
        self.cancel_all_drags();
        self.clear_all_cursors();
        self.suppress_cancelled_app_list_release = false;
        self.suppress_app_row_activation = false;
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
        self.clear_all_cursors();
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
        cancel_pending_focus();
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

        self.cancel_all_drags();
        self.clear_all_cursors();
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
        self.clip_mode(mode == Some("clipboard"));
        self.load_search_sources();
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
            let anim_on = self
                .window
                .settings()
                .is_none_or(|s| s.is_gtk_enable_animations());
            let fire = move || {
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
            };
            if anim_on {
                let delay = Duration::from_millis(EXTRUDE_OPEN_MS + 15);
                glib::timeout_add_local_once(delay, fire);
            } else {
                glib::idle_add_local_once(fire);
            }
        } else {
            let entry = if self.clips.active() {
                self.clips.entry.clone()
            } else {
                self.search_entry.clone()
            };
            entry.grab_focus();
            let win = self.window.clone();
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
        self.clear_all_cursors();
        self.suppress_cancelled_app_list_release = false;
        self.suppress_app_row_activation = false;
        self.close_popup_menus();
        self.dismiss_all_tooltips();
        self.visible = false;
        self.search.dismiss();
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

        let anim_on = self
            .window
            .settings()
            .is_none_or(|s| s.is_gtk_enable_animations());
        if anim_on && self.window.is_visible() && self.window.is_mapped() {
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
        self.populate_app_list_with_limit(grouping, None);
    }

    fn populate_app_list_with_limit(
        &mut self,
        grouping: AppGroupingMode,
        initial_limit: Option<usize>,
    ) {
        self.cancel_app_list_drag();
        self.suppress_cancelled_app_list_release = false;
        self.active_grouping = grouping;
        if self.showing_search_results {
            self.app_scroll
                .set_policy(PolicyType::Never, PolicyType::Always);
            self.showing_search_results = false;
        }
        self.search.browse();
        self.apps_dirty = false;
        self.pending_app_rows.clear();
        self.displayed_rows.clear();
        self.category_header_rows.clear();
        self.empty_clear_btn = None;

        for child in self.app_list.children() {
            self.app_list.remove(&child);
        }

        let sections = self.index.sections_for_grouping(grouping);

        if sections.is_empty() {
            self.add_empty_row("No applications found.");
        } else {
            let mut planned = VecDeque::new();
            for (sec_idx, section) in sections.into_iter().enumerate() {
                if let Some(icon_name) = section.icon_name {
                    planned.push_back(PendingAppRow::CategoryHeader {
                        title: section.title,
                        icon_name,
                        count: section.items.len(),
                        is_first: sec_idx == 0,
                    });
                } else {
                    planned.push_back(PendingAppRow::SectionHeader {
                        title: section.title,
                        is_first: sec_idx == 0,
                    });
                }
                for item in section.items {
                    planned.push_back(PendingAppRow::App(Box::new(item)));
                }
            }
            let immediate = initial_limit.unwrap_or(planned.len()).min(planned.len());
            let icon_theme = IconTheme::default();
            for _ in 0..immediate {
                if let Some(pending) = planned.pop_front() {
                    self.push_pending_app_row(pending, icon_theme.as_ref());
                }
            }
            self.pending_app_rows = planned;
        }

        self.app_list.show_all();
        premeasure_labels_by_weight(&[self.app_list.clone().upcast()]);
        self.app_scroll.vadjustment().set_value(0.0);

        if let Some(first) = self.first_selectable_app_row() {
            self.app_list.select_row(Some(&first));
        }
    }

    fn push_pending_app_row(
        &mut self,
        pending: PendingAppRow,
        icon_theme: Option<&IconTheme>,
    ) -> ListBoxRow {
        let show_descriptions = self.config.show_descriptions;
        let row_idx = self.displayed_rows.len();
        let row = match pending {
            PendingAppRow::CategoryHeader {
                title,
                icon_name,
                count,
                is_first,
            } => {
                self.category_header_rows
                    .push((title.to_ascii_lowercase(), row_idx));
                self.displayed_rows.push(None);
                build_category_section_header_row(&title, &icon_name, count, is_first)
            }
            PendingAppRow::SectionHeader { title, is_first } => {
                self.displayed_rows.push(None);
                build_section_header_row(&title, is_first)
            }
            PendingAppRow::App(item) => {
                let row = build_app_row(&item, icon_theme, &mut self.icon_cache, show_descriptions);
                self.displayed_rows.push(Some(*item));
                row
            }
        };
        self.app_list.add(&row);
        row
    }

    fn append_pending_app_rows(&mut self, max_count: usize) -> bool {
        if self.pending_app_rows.is_empty() {
            return false;
        }
        let icon_theme = IconTheme::default();
        let mut added = Vec::with_capacity(max_count.min(self.pending_app_rows.len()));
        for _ in 0..max_count {
            let Some(pending) = self.pending_app_rows.pop_front() else {
                break;
            };
            let row = self.push_pending_app_row(pending, icon_theme.as_ref());
            row.show_all();
            added.push(row.upcast::<Widget>());
        }
        if !added.is_empty() {
            premeasure_labels_by_weight(&added);
            if self.app_list.selected_row().is_none() {
                if let Some(first) = self.first_selectable_app_row() {
                    self.app_list.select_row(Some(&first));
                }
            }
        }
        !self.pending_app_rows.is_empty()
    }

    fn flush_pending_app_rows(&mut self) {
        let count = self.pending_app_rows.len();
        if count > 0 {
            self.append_pending_app_rows(count);
        }
    }

    fn scroll_to_category_header(&mut self, requested_key: &str) {
        self.flush_pending_app_rows();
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

    fn add_empty_row(&mut self, msg: &str) {
        let empty = ui::label(msg, "kanso-body ku-muted kanso-empty-state");
        empty.set_line_wrap(true);
        empty.set_line_wrap_mode(WrapMode::WordChar);
        empty.set_justify(gtk::Justification::Center);
        empty.set_halign(Align::Center);
        empty.set_xalign(0.5);
        let row = ListBoxRow::new();
        row.style_context().add_class("kanso-empty-row");
        row.set_selectable(false);
        row.set_activatable(false);
        row.set_can_focus(false);
        row.add(&empty);
        self.app_list.add(&row);
        self.displayed_rows.push(None);
    }

    fn add_empty_search_row(&mut self, hint: &str) {
        let container = GtkBox::new(Orientation::Vertical, ui::GAP);
        container.style_context().add_class("kanso-empty-state");
        container.set_halign(Align::Center);

        let message = ui::label(hint, "kanso-body ku-muted");
        message.set_line_wrap(true);
        message.set_line_wrap_mode(WrapMode::WordChar);
        message.set_justify(gtk::Justification::Center);
        message.set_halign(Align::Center);
        message.set_xalign(0.5);
        message.set_max_width_chars(24);

        let clear_btn = ui::button("Clear search", Action::Quiet);
        clear_btn.style_context().add_class("ku-compact");
        clear_btn.set_halign(Align::Center);
        let entry = self.search_entry.clone();
        clear_btn.connect_clicked(move |_| {
            entry.set_text("");
            entry.grab_focus();
        });

        container.pack_start(&message, false, false, 0);
        container.pack_start(&clear_btn, false, false, 0);

        let row = ListBoxRow::new();
        row.style_context().add_class("kanso-empty-row");
        row.set_selectable(false);
        row.set_activatable(false);
        row.set_can_focus(false);
        row.add(&container);
        self.app_list.add(&row);
        self.displayed_rows.push(None);
        self.empty_clear_btn = Some(clear_btn);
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

    fn focus_app_list(&self) -> bool {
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
            true
        } else {
            false
        }
    }

    fn focus_app_list_or_search(&self) {
        if !self.focus_app_list() {
            if let Some(ref btn) = self.empty_clear_btn {
                if btn.is_visible() && btn.is_sensitive() {
                    btn.grab_focus();
                    return;
                }
            }
            self.focus_search();
        }
    }

    fn keyboard_focus_stops(&self) -> Vec<Widget> {
        let mut stops: Vec<Widget> = Vec::with_capacity(7);
        stops.push(self.search_entry.clone().upcast());
        if !self.showing_search_results {
            if let Some(seg_btn) = self.grouping_seg.buttons().get(self.grouping_seg.active()) {
                stops.push(seg_btn.clone().upcast());
            }
        }
        if let Some(row) = self
            .app_list
            .selected_row()
            .filter(|r| {
                let idx = r.index();
                idx >= 0
                    && self
                        .displayed_rows
                        .get(idx as usize)
                        .is_some_and(Option::is_some)
            })
            .or_else(|| self.first_selectable_app_row())
        {
            stops.push(row.upcast());
        } else if let Some(ref clear_btn) = self.empty_clear_btn {
            if clear_btn.is_visible() && clear_btn.is_sensitive() {
                stops.push(clear_btn.clone().upcast());
            }
        }
        if self.showing_search_results {
            stops.extend(self.search.buttons());
        } else {
            stops.push(self.grid_toggle.button().clone().upcast());
            if !self.pinned_tiles.is_empty() && self.pinned_event_box.can_focus() {
                stops.push(self.pinned_event_box.clone().upcast());
            }
        }
        stops.push(self.clips.button.button().clone().upcast());
        stops.push(self.settings_btn.clone().upcast());
        stops.push(self.power_btn.clone().upcast());
        stops
    }

    fn advance_keyboard_focus(&self, backward: bool) {
        let stops = self.keyboard_focus_stops();
        if stops.is_empty() {
            return;
        }
        let current = self.window.focused_widget();
        let current_idx = current.as_ref().and_then(|focused| {
            stops.iter().position(|stop| {
                if stop == focused {
                    return true;
                }
                // Treat any row inside app_list or any button inside grouping_seg as its group stop.
                if stop.is::<ListBoxRow>() && focused.is::<ListBoxRow>() {
                    return focused.parent().as_ref() == Some(self.app_list.upcast_ref::<Widget>());
                }
                if self
                    .grouping_seg
                    .buttons()
                    .iter()
                    .any(|b| b.upcast_ref::<Widget>() == stop)
                {
                    return self
                        .grouping_seg
                        .buttons()
                        .iter()
                        .any(|b| b.upcast_ref::<Widget>() == focused);
                }
                false
            })
        });

        let next_idx = match current_idx {
            Some(i) if backward => (i + stops.len() - 1) % stops.len(),
            Some(i) => (i + 1) % stops.len(),
            None if backward => stops.len() - 1,
            None => 0,
        };
        let target = &stops[next_idx];
        if let Some(row) = target.downcast_ref::<ListBoxRow>() {
            self.app_list.select_row(Some(row));
        }
        target.grab_focus();
        self.window.set_focus_visible(true);
    }

    fn ordered_pinned_tile_indices(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..self.pinned_tiles.len()).collect();
        indices.sort_by_key(|&i| (self.pinned_tiles[i].y, self.pinned_tiles[i].x));
        indices
    }

    fn focused_pinned_tile(&self) -> Option<&PinnedTileWidget> {
        let id = self.focused_pinned_id.as_deref()?;
        self.pinned_tiles
            .iter()
            .find(|t| t.desktop_id.eq_ignore_ascii_case(id))
    }

    fn ensure_focused_pinned_tile(&mut self) {
        if self.focused_pinned_tile().is_some() {
            return;
        }
        let ordered = self.ordered_pinned_tile_indices();
        self.focused_pinned_id = ordered
            .first()
            .map(|&i| self.pinned_tiles[i].desktop_id.clone());
    }

    fn sync_pinned_keyboard_focus_visuals(&self) {
        let active_id = if self.pinned_event_box.has_focus() {
            self.focused_pinned_id.as_deref()
        } else {
            None
        };
        for tile in &self.pinned_tiles {
            let focused = active_id.is_some_and(|id| tile.desktop_id.eq_ignore_ascii_case(id));
            set_css_class(&tile.widget, "kb-focused", focused);
        }
        if let Some(a) = self.pinned_event_box.accessible() {
            if let Some(tile) = active_id.and_then(|id| {
                self.pinned_tiles
                    .iter()
                    .find(|t| t.desktop_id.eq_ignore_ascii_case(id))
            }) {
                a.set_name(&format!("Pinned app: {}", tile.item.title));
            } else {
                a.set_name("Pinned apps");
            }
        }
        self.pinned_fixed.queue_draw();
    }

    fn clear_pinned_keyboard_focus_visuals(&self) {
        for tile in &self.pinned_tiles {
            tile.widget.style_context().remove_class("kb-focused");
        }
        self.pinned_fixed.queue_draw();
    }

    fn scroll_focused_pinned_tile_into_view(&self) {
        let Some(tile) = self.focused_pinned_tile() else {
            return;
        };
        let adj = self.pinned_scroll.vadjustment();
        let top = f64::from(tile.y);
        let bottom = f64::from(tile.y + tile.side_px);
        let view_top = adj.value();
        let view_bottom = view_top + adj.page_size();
        if top < view_top {
            adj.set_value((top - f64::from(self.pinned_metrics.padding_px)).max(0.0));
        } else if bottom > view_bottom && adj.page_size() > 1.0 {
            adj.set_value(
                (bottom + f64::from(self.pinned_metrics.padding_px) - adj.page_size()).max(0.0),
            );
        }
    }

    fn navigate_pinned_tiles(&mut self, dx: i32, dy: i32) {
        self.ensure_focused_pinned_tile();
        let Some(current) = self.focused_pinned_tile() else {
            return;
        };
        let cur_id = current.desktop_id.clone();
        let cx = f64::from(current.x) + f64::from(current.side_px) * 0.5;
        let cy = f64::from(current.y) + f64::from(current.side_px) * 0.5;

        let mut best: Option<(f64, String)> = None;
        for tile in &self.pinned_tiles {
            if tile.desktop_id.eq_ignore_ascii_case(&cur_id) {
                continue;
            }
            let tx = f64::from(tile.x) + f64::from(tile.side_px) * 0.5;
            let ty = f64::from(tile.y) + f64::from(tile.side_px) * 0.5;
            let vx = tx - cx;
            let vy = ty - cy;
            let (primary, ortho) = if dx != 0 {
                (vx * f64::from(dx), vy.abs())
            } else {
                (vy * f64::from(dy), vx.abs())
            };
            if primary <= 4.0 {
                continue;
            }
            // Prefer aligned tiles along the requested axis while still finding diagonal neighbors.
            let score = primary + ortho * 2.5;
            if best.as_ref().is_none_or(|(b, _)| score < *b) {
                best = Some((score, tile.desktop_id.clone()));
            }
        }

        if let Some((_, next_id)) = best {
            self.focused_pinned_id = Some(next_id);
            self.sync_pinned_keyboard_focus_visuals();
            self.scroll_focused_pinned_tile_into_view();
        }
    }

    fn focus_boundary_pinned_tile(&mut self, to_end: bool) {
        let ordered = self.ordered_pinned_tile_indices();
        let target = if to_end {
            ordered.last()
        } else {
            ordered.first()
        };
        if let Some(&idx) = target {
            self.focused_pinned_id = Some(self.pinned_tiles[idx].desktop_id.clone());
            self.sync_pinned_keyboard_focus_visuals();
            self.scroll_focused_pinned_tile_into_view();
        }
    }

    fn move_focused_pinned_tile_by_keyboard(&mut self, dx: i32, dy: i32) -> bool {
        self.ensure_focused_pinned_tile();
        let Some(desktop_id) = self.focused_pinned_id.clone() else {
            return false;
        };
        self.pinned_metrics = PinnedBoardMetrics::for_launcher(&self.config);
        let mut visible = self.visible_pinned_entries();
        let Some(entry) = visible
            .iter()
            .find(|e| e.desktop_id.eq_ignore_ascii_case(&desktop_id))
            .cloned()
        else {
            return false;
        };

        let moved = if self.config.pinned_grid_enabled {
            let max_col = (self.pinned_metrics.columns - entry.size.cell_span()).max(0);
            let target_col = (entry.grid_col + dx).clamp(0, max_col);
            let target_row = (entry.grid_row + dy).max(0);
            if target_col == entry.grid_col && target_row == entry.grid_row {
                return false;
            }
            apply_grid_drop(
                &mut visible,
                &desktop_id,
                target_col,
                target_row,
                self.pinned_metrics,
            )
        } else {
            let step = 16;
            let next_x = entry.free_x + dx * step;
            let next_y = entry.free_y + dy * step;
            apply_free_move(
                &mut visible,
                &desktop_id,
                next_x,
                next_y,
                self.pinned_metrics,
            )
        };

        if moved {
            self.apply_visible_pins_back(visible);
            self.config.pinned_initialized = true;
            self.save_config_and_sync_fingerprint();
            self.reposition_pinned_tiles();
            self.sync_pinned_keyboard_focus_visuals();
            self.scroll_focused_pinned_tile_into_view();
        }
        moved
    }

    fn unpin_focused_pinned_tile(&mut self) -> bool {
        self.ensure_focused_pinned_tile();
        let Some(desktop_id) = self.focused_pinned_id.clone() else {
            return false;
        };
        let ordered = self.ordered_pinned_tile_indices();
        let current_pos = ordered.iter().position(|&i| {
            self.pinned_tiles[i]
                .desktop_id
                .eq_ignore_ascii_case(&desktop_id)
        });
        let next_focus = current_pos.and_then(|pos| {
            ordered
                .get(pos + 1)
                .or_else(|| pos.checked_sub(1).and_then(|p| ordered.get(p)))
                .map(|&i| self.pinned_tiles[i].desktop_id.clone())
        });
        self.focused_pinned_id = next_focus;
        self.unpin_app_and_save(&desktop_id);
        if self.pinned_tiles.is_empty() {
            self.focus_app_list_or_search();
        } else {
            self.pinned_event_box.grab_focus();
            self.sync_pinned_keyboard_focus_visuals();
            self.scroll_focused_pinned_tile_into_view();
        }
        true
    }

    fn open_files(&mut self, id: &str, files: Vec<String>) -> Result<(), String> {
        if files.is_empty()
            || files
                .iter()
                .any(|f| !std::path::Path::new(f).is_absolute() || f.contains('\0'))
        {
            return Err("Expected absolute file paths.".into());
        }
        let item = self
            .index
            .items
            .iter()
            .find(|i| i.id == id && i.desktop_path.is_none())
            .cloned()
            .ok_or("Unknown executable shortcut.")?;
        let mut app = self.current_app(&item)?.clone();
        if !self
            .config
            .shortcuts
            .get(id)
            .is_some_and(|s| s.published.is_some() && !s.mime_types.is_empty())
        {
            return Err("This shortcut does not accept files.".into());
        }
        let LaunchAction::ExecCommand { argv, .. } = &mut app.action else {
            return Err("Expected an executable shortcut.".into());
        };
        argv.extend(files);
        // Focusing a running window would discard the documents.
        spawn_item(&app)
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
            IpcRequest::AddExecutable { path } => {
                message = self.review_executable(path).err();
            }
            IpcRequest::RegisterHandler { .. } => {
                // The socket loop supplies the deferred reply channel for this command.
                message = Some("Registration requires a reply channel.".into());
            }
            IpcRequest::OpenFiles { desktop_id, files } => {
                message = self.open_files(&desktop_id, files).err();
            }
            IpcRequest::Launch { desktop_id, action } => {
                let item = self
                    .index
                    .items
                    .iter()
                    .find(|item| item.id == desktop_id)
                    .cloned();
                let result = item.as_ref().and_then(|item| match action {
                    Some(action) => {
                        resolve_desktop_action(item, &action).map(|app| spawn_item(&app))
                    }
                    None => Some(self.current_app(item).and_then(launch_item)),
                });
                if matches!(result, Some(Ok(()))) && self.search.engine.config.history {
                    self.search.engine.usage.record(&self.paths, &desktop_id);
                }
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
                self.apply_disk_sync(true, false, false, false, false);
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

    // Overlap config/desktop-entry indexing and SVG loader warm-up with GTK + Wayland init.
    let bootstrap_paths = paths.clone();
    let bootstrap_handle = thread::spawn(move || load_bootstrap(bootstrap_paths, true));

    gtk::init().map_err(|e| format!("failed to initialize GTK3: {e}"))?;

    let bootstrap = bootstrap_handle
        .join()
        .unwrap_or_else(|_| load_bootstrap(paths, false));
    let daemon = LauncherDaemon::from_bootstrap(bootstrap);
    LauncherDaemon::watch_clips(&daemon);
    daemon.borrow().listen_for_shortcut_moves();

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
                if let IpcRequest::RegisterHandler { path, mime } = req {
                    let result =
                        daemon_for_loop
                            .borrow_mut()
                            .register_handler(path, mime, reply_tx.clone());
                    if let Err(err) = result {
                        let _ = reply_tx.send(editor::registration_reply(Err(err)));
                    }
                    continue;
                }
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
            let deferred = matches!(req, IpcRequest::RegisterHandler { .. });
            if tx.send((req, reply_tx)).is_err() {
                break;
            }
            let _ = wake_tx.write(&[1u8]);

            if deferred {
                // Keep accepting ordinary IPC while the user reviews the executable.
                std::thread::spawn(move || {
                    if let Ok(resp) = reply_rx.recv() {
                        if let Ok(payload) = serde_json::to_string(&resp) {
                            let _ = writeln!(stream, "{payload}");
                        }
                    }
                });
            } else if let Ok(resp) = reply_rx.recv_timeout(Duration::from_secs(3)) {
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
    scroll.set_can_focus(false);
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

fn build_settings_rail_button() -> Button {
    let (btn, icon) = ui::icon_button_with_image("emblem-system-symbolic", "Kanso Settings");
    icon.set_pixel_size(18);
    btn.set_relief(ReliefStyle::None);
    btn.set_halign(Align::Center);
    btn.set_valign(Align::Center);
    btn
}

fn build_power_rail_button() -> ToggleButton {
    let btn = ui::action_button(ToggleButton::new(), Action::Quiet);
    btn.style_context().add_class("ku-icon");
    btn.set_relief(ReliefStyle::None);
    btn.set_always_show_image(true);
    let icon = ui::icon("system-shutdown-symbolic");
    icon.set_pixel_size(18);
    btn.set_image(Some(&icon));
    btn.set_tooltip_text(Some("Power"));
    if let Some(a) = btn.accessible() {
        a.set_name("Power");
    }
    btn.set_halign(Align::Center);
    btn.set_valign(Align::Center);
    btn
}

fn build_grid_toggle(initial_enabled: bool) -> Toggle {
    let toggle = Toggle::with_icon("view-grid-symbolic", "Grid", initial_enabled).compact();
    if let Some(a) = toggle.button().accessible() {
        a.set_name("Snap to grid");
    }
    toggle
}

fn build_power_menu_item(action: &PowerActionDescriptor) -> MenuItem {
    let item = MenuItem::new();
    item.set_halign(Align::Fill);
    item.style_context().add_class("kanso-power-item");
    if action.destructive {
        item.style_context().add_class("kanso-power-item-danger");
    }

    let hbox = GtkBox::new(Orientation::Horizontal, 8);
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

    let hbox = GtkBox::new(Orientation::Horizontal, ui::GAP);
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
    focus::side_mark(&row);
    if let Some(a) = row.accessible() {
        a.set_name(&item.title);
        if let Some(sub) = item.subtitle.as_deref().filter(|s| !s.trim().is_empty()) {
            a.set_description(sub);
        }
    }

    let hbox = GtkBox::new(Orientation::Horizontal, ui::GAP);
    hbox.set_valign(Align::Center);

    let image = icon_cache.image_for(item.icon.as_deref(), icon_theme);
    image.style_context().add_class("kanso-app-icon");
    hbox.pack_start(&image, false, false, 0);

    let text_box = GtkBox::new(Orientation::Vertical, 2);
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
            let subtitle = ui::label(sub, "kanso-caption ku-muted");
            subtitle.set_halign(Align::Fill);
            subtitle.set_hexpand(true);
            subtitle.set_max_width_chars(1);
            subtitle.set_ellipsize(EllipsizeMode::End);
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
    kanso_ui::foundation::assert_isolated_session();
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

#[test]
#[ignore = "requires a GTK display"]
fn launcher_shared_controls_keyboard_escape_and_pinned_navigation() {
    use gtk::gdk;
    use gtk::glib::translate::ToGlibPtr;
    kanso_ui::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let settings = gtk::Settings::default().unwrap();
    settings.set_gtk_enable_animations(false);

    let tmp = tempfile::TempDir::new().unwrap();
    let apps_dir = tmp.path().join(".local/share/applications");
    fs::create_dir_all(&apps_dir).unwrap();
    fs::write(
        apps_dir.join("alpha.desktop"),
        "[Desktop Entry]\nType=Application\nName=Alpha Browser\nComment=Fast web browsing\nExec=true\nIcon=applications-internet\nCategories=Network;\n",
    )
    .unwrap();
    fs::write(
        apps_dir.join("beta.desktop"),
        "[Desktop Entry]\nType=Application\nName=Beta Files\nComment=Browse local folders\nExec=true\nIcon=system-file-manager\nCategories=System;\n",
    )
    .unwrap();

    let paths = KansoLauncherPaths::new(Some(tmp.path().to_path_buf()));
    // This test uses its own home. Keep the isolated runner's theme and
    // shared popup rules even when the host has an older release installed.
    let theme =
        std::path::PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()).join("kanso");
    fs::create_dir_all(paths.kanso_config_dir()).unwrap();
    for name in [
        "tokens-dark.css",
        "tokens-light.css",
        "theme-state",
        "extruded.css",
        "geometry.css",
    ] {
        fs::copy(theme.join(name), paths.kanso_config_dir().join(name)).unwrap();
    }
    let mut cfg = LauncherConfig {
        pinned_initialized: true,
        ..LauncherConfig::default()
    };
    cfg.pinned_items = vec![
        PinnedAppEntry {
            desktop_id: "alpha.desktop".to_string(),
            size: PinnedTileSize::Big,
            grid_col: 0,
            grid_row: 0,
            free_x: 12,
            free_y: 14,
        },
        PinnedAppEntry {
            desktop_id: "beta.desktop".to_string(),
            size: PinnedTileSize::Big,
            grid_col: 2,
            grid_row: 0,
            free_x: 128,
            free_y: 14,
        },
    ];
    save_launcher_config(&paths, &cfg).unwrap();

    let daemon = LauncherDaemon::new(paths);
    let flush = || {
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
    };

    daemon.borrow_mut().show(None, None, None);
    flush();

    {
        let st = daemon.borrow();
        assert!(st.visible);
        for menu in [&st.context_menu, &st.power_menu] {
            let style = menu.style_context();
            let color = |property: &str| {
                style
                    .style_property_for_state(property, gtk::StateFlags::NORMAL)
                    .get::<gdk::RGBA>()
                    .unwrap()
            };
            // Exercise both theme defaults and the user's full opacity range.
            for (base, expected) in [(0.0, 0.0), (0.5, 0.70), (0.92, 0.952), (1.0, 1.0)] {
                let palette = gtk::CssProvider::new();
                let css = format!("@define-color kanso_bg_popover rgba(28, 28, 28, {base});");
                palette.load_from_data(css.as_bytes()).unwrap();
                style.add_provider(&palette, gtk::STYLE_PROVIDER_PRIORITY_USER + 2);
                let actual = color("background-color").alpha();
                assert!(
                    (actual - expected).abs() < 1e-6,
                    "base {base}, got {actual}"
                );
                style.remove_provider(&palette);
            }
            // Settings can mirror window outlines, set a separate shell color or hide them.
            for outline in ["@kanso_outline", "rgba(64, 128, 192, 0.6)", "transparent"] {
                let palette = gtk::CssProvider::new();
                let css = format!("@define-color kanso_shell_outline {outline};");
                palette.load_from_data(css.as_bytes()).unwrap();
                style.add_provider(&palette, gtk::STYLE_PROVIDER_PRIORITY_USER + 2);
                let expected = style.lookup_color("kanso_shell_outline").unwrap();
                for edge in ["top", "right", "bottom", "left"] {
                    assert_eq!(color(&format!("border-{edge}-color")), expected);
                }
                style.remove_provider(&palette);
            }
        }
        assert!(st.settings_btn.style_context().has_class("ku-button"));
        assert!(st.settings_btn.style_context().has_class("ku-quiet"));
        assert!(st.settings_btn.style_context().has_class("ku-icon"));
        assert!(st.power_btn.style_context().has_class("ku-button"));
        assert!(st.power_btn.style_context().has_class("ku-quiet"));
        assert!(st.power_btn.style_context().has_class("ku-icon"));
        assert!(st
            .grouping_seg
            .widget()
            .style_context()
            .has_class("ku-segmented"));
        assert!(st
            .grouping_seg
            .widget()
            .style_context()
            .has_class("ku-icon-only"));
        assert!(st
            .grouping_seg
            .widget()
            .style_context()
            .has_class("ku-compact"));
        assert!(st
            .grid_toggle
            .widget()
            .style_context()
            .has_class("ku-toggle"));
        assert!(st
            .grid_toggle
            .widget()
            .style_context()
            .has_class("ku-compact"));
        assert!(st
            .grid_toggle
            .button()
            .style_context()
            .has_class("ku-button"));
        assert!(st
            .grid_toggle
            .button()
            .style_context()
            .has_class("ku-compact"));
        assert!(st.grid_toggle.is_active());
        assert!(st.app_list.style_context().has_class("ku-choices"));
        assert_eq!(
            st.search_entry
                .accessible()
                .and_then(|a| a.accessible_name())
                .as_deref(),
            Some("Search apps, settings and more")
        );
        // Compact icon-only switcher stays compact beside "All apps" even at 15pt.
        assert!(
            st.apps_pane.preferred_width().0 <= st.config.sidebar_width_px,
            "apps pane min width {} exceeded sidebar {}",
            st.apps_pane.preferred_width().0,
            st.config.sidebar_width_px
        );
        // Selectable app row carries side_mark, accessible name, and caption description.
        let first_row = st.first_selectable_app_row().expect("selectable app row");
        assert!(first_row.style_context().has_class("ku-side-mark"));
        assert!(first_row
            .accessible()
            .and_then(|a| a.accessible_name())
            .is_some());
        let tile = &st.pinned_tiles[0];
        let tile_labels: Vec<Label> = tile
            .widget
            .children()
            .into_iter()
            .filter_map(|w| w.downcast::<Label>().ok())
            .collect();
        assert_eq!(tile_labels.len(), 1);
        assert!(tile_labels[0].style_context().has_class("kanso-caption"));
    }

    // Grouping segmented switches cleanly between A-Z and Categories.
    {
        let seg = daemon.borrow().grouping_seg.clone();
        seg.select(1);
        flush();
        assert_eq!(daemon.borrow().active_grouping, AppGroupingMode::Categories);
        seg.select(0);
        flush();
        assert_eq!(
            daemon.borrow().active_grouping,
            AppGroupingMode::Alphabetical
        );
    }

    let menu_label = |w: &Widget| -> Option<String> {
        let mi = w.downcast_ref::<MenuItem>()?;
        let child = mi.child()?;
        let hbox = child.downcast_ref::<GtkBox>()?;
        hbox.children()
            .into_iter()
            .find_map(|c| c.downcast::<Label>().ok().map(|l| l.text().to_string()))
    };

    // Use XWayland lives under More on both app rows and pinned tiles, updates both views, and persists.
    for enabled in [true, false] {
        let item = {
            let st = daemon.borrow();
            if enabled {
                st.displayed_rows
                    .iter()
                    .flatten()
                    .find(|i| i.id == "alpha.desktop")
                    .unwrap()
                    .clone()
            } else {
                st.pinned_tiles
                    .iter()
                    .find(|t| t.desktop_id == "alpha.desktop")
                    .unwrap()
                    .item
                    .clone()
            }
        };
        let more = LauncherDaemon::more_menu_item(&daemon, &item);
        let submenu = more
            .submenu()
            .and_then(|s| s.downcast::<Menu>().ok())
            .expect("More item should attach a submenu");
        assert!(!submenu.must_reserve_toggle_size());
        assert!(submenu.style_context().has_class("kanso-context-menu"));
        let children = submenu.children();
        assert_eq!(children.len(), 2);
        assert_eq!(menu_label(&children[0]).as_deref(), Some("Edit…"));
        assert_eq!(menu_label(&children[1]).as_deref(), Some("Use XWayland"));
        let toggle = children[1].clone().downcast::<MenuItem>().unwrap();
        assert_eq!(toggle.style_context().has_class("active"), !enabled);
        toggle.activate();
        flush();
        let st = daemon.borrow();
        let saved = load_launcher_config(&st.paths);
        assert_eq!(saved.xwayland_apps.contains("alpha.desktop"), enabled);
        assert_eq!(saved.pinned_items, cfg.pinned_items);
        for app in st
            .index
            .items
            .iter()
            .chain(st.displayed_rows.iter().flatten())
            .chain(st.pinned_tiles.iter().map(|t| &t.item))
        {
            assert_eq!(
                matches!(
                    app.action,
                    LaunchAction::ExecCommand {
                        display: DisplayMode::Xwayland,
                        ..
                    }
                ),
                enabled && app.id == "alpha.desktop"
            );
        }
    }

    // Managed entries still offer editing but never offer Use XWayland.
    {
        let mut managed = daemon
            .borrow()
            .displayed_rows
            .iter()
            .flatten()
            .find(|i| i.id == "alpha.desktop")
            .unwrap()
            .clone();
        if let LaunchAction::ExecCommand { display, .. } = &mut managed.action {
            *display = DisplayMode::Managed;
        }
        let more = LauncherDaemon::more_menu_item(&daemon, &managed);
        let submenu = more.submenu().unwrap().downcast::<Menu>().unwrap();
        assert_eq!(
            submenu
                .children()
                .iter()
                .map(menu_label)
                .collect::<Vec<_>>(),
            [Some("Edit…".into())]
        );
    }

    // Verify show_app_row_context_menu and show_pinned_tile_context_menu place More
    // in the top-level menu with Use XWayland inside its submenu (not at top level).
    {
        let item = daemon
            .borrow()
            .displayed_rows
            .iter()
            .flatten()
            .find(|i| i.id == "alpha.desktop")
            .unwrap()
            .clone();
        let source = daemon.borrow().window.clone().upcast::<Widget>();
        LauncherDaemon::show_app_row_context_menu(&daemon, &source, 16.0, 16.0, item.clone());
        flush();
        // GTK must allocate space outside the menu for the decoration's shadow.
        let menu = daemon.borrow().context_menu.clone();
        let popup = menu.toplevel().unwrap();
        let frame = menu.allocation();
        assert!(frame.x() > 0 && frame.y() > 0);
        assert!(frame.x() + frame.width() < popup.allocated_width());
        assert!(frame.y() + frame.height() < popup.allocated_height());
        let lower_margin = popup.allocated_height() - frame.y() - frame.height();
        assert!(
            lower_margin >= 18 && lower_margin > frame.y(),
            "allow room for the 18px shadow below the menu"
        );
        let app_children = menu.children();
        let app_labels: Vec<Option<String>> = app_children.iter().map(menu_label).collect();
        assert!(!app_labels
            .iter()
            .any(|l| l.as_deref() == Some("Use XWayland")));
        let app_more = app_children
            .iter()
            .find(|w| menu_label(w).as_deref() == Some("More"))
            .and_then(|w| w.downcast_ref::<MenuItem>())
            .and_then(|mi| mi.submenu())
            .and_then(|s| s.downcast::<Menu>().ok())
            .expect("app row context menu should have More submenu");
        assert!(app_more
            .children()
            .iter()
            .any(|w| menu_label(w).as_deref() == Some("Edit…")));
        assert!(app_more
            .children()
            .iter()
            .any(|w| menu_label(w).as_deref() == Some("Use XWayland")));
        daemon.borrow().close_popup_menus();
        flush();

        LauncherDaemon::show_pinned_tile_context_menu(
            &daemon,
            &source,
            16.0,
            16.0,
            item.id.clone(),
            item,
            PinnedTileSize::Big,
        );
        let tile_children = daemon.borrow().context_menu.children();
        let tile_labels: Vec<Option<String>> = tile_children.iter().map(menu_label).collect();
        assert!(!tile_labels
            .iter()
            .any(|l| l.as_deref() == Some("Use XWayland")));
        let tile_more = tile_children
            .iter()
            .find(|w| menu_label(w).as_deref() == Some("More"))
            .and_then(|w| w.downcast_ref::<MenuItem>())
            .and_then(|mi| mi.submenu())
            .and_then(|s| s.downcast::<Menu>().ok())
            .expect("pinned tile context menu should have More submenu");
        assert!(tile_more
            .children()
            .iter()
            .any(|w| menu_label(w).as_deref() == Some("Edit…")));
        assert!(tile_more
            .children()
            .iter()
            .any(|w| menu_label(w).as_deref() == Some("Use XWayland")));
        daemon.borrow().close_popup_menus();
        flush();
    }

    // Grid toggle flips pinned_grid_enabled cleanly.
    {
        let grid_btn = daemon.borrow().grid_toggle.button().clone();
        grid_btn.set_active(false);
        flush();
        assert!(!daemon.borrow().config.pinned_grid_enabled);
        grid_btn.set_active(true);
        flush();
        assert!(daemon.borrow().config.pinned_grid_enabled);
    }

    // Full Tab cycle visits all 7 interactive regions and reveals keyboard focus.
    {
        let st = daemon.borrow();
        st.focus_search();
        flush();
        let stops = st.keyboard_focus_stops();
        assert_eq!(stops.len(), 8);
        for expected in stops.iter().skip(1) {
            st.advance_keyboard_focus(false);
            flush();
            assert_eq!(st.window.focused_widget().as_ref(), Some(expected));
            assert!(st.window.style_context().has_class("keyboard-focus"));
        }
        st.advance_keyboard_focus(false);
        flush();
        assert_eq!(
            st.window.focused_widget().as_ref(),
            Some(st.search_entry.upcast_ref::<Widget>())
        );
    }

    // Clipboard uses the grouping switch's face but can toggle back to apps.
    {
        let toggle = daemon.borrow().clips.button.clone();
        let strip = toggle.widget();
        let well = strip.parent().unwrap();
        for class in ["ku-segmented", "ku-compact", "ku-icon-only"] {
            assert!(well.style_context().has_class(class));
        }
        assert!(strip.style_context().has_class("ku-segmented-strip"));
        assert_eq!(well.preferred_width().0, 36);
        assert_eq!(well.preferred_height().0, 36);
        for active in [true, false] {
            toggle.button().emit_clicked();
            flush();
            assert_eq!(daemon.borrow().clips.active(), active);
            assert_eq!(strip.style_context().has_class("ku-segment-face"), active);
        }
    }

    // Empty search renders wrapped explanation and Clear search recovery button.
    {
        let entry = daemon.borrow().search_entry.clone();
        entry.set_text("zzzz-no-such-app");
        flush();
        let clear_btn = daemon
            .borrow()
            .empty_clear_btn
            .clone()
            .expect("empty search must provide a Clear search button");
        clear_btn.emit_clicked();
        flush();
        assert_eq!(entry.text(), "");
        assert!(daemon.borrow().empty_clear_btn.is_none());
        assert!(daemon.borrow().first_selectable_app_row().is_some());
    }

    // Escape clears search first before hiding the launcher on the next Escape.
    {
        let (window, entry) = {
            let st = daemon.borrow();
            (st.window.clone(), st.search_entry.clone())
        };
        entry.set_text("alpha");
        flush();
        assert!(daemon.borrow().visible);
        let send_escape = |win: &Window| {
            let target = win.window().unwrap();
            let keyboard = target.display().default_seat().unwrap().keyboard();
            let keymap = gdk::Keymap::for_display(&target.display()).unwrap();
            let mut event = gdk::Event::new(EventType::KeyPress);
            event.set_device(keyboard.as_ref());
            let k = event.downcast_mut::<gdk::EventKey>().unwrap().as_mut();
            k.window = target.to_glib_full();
            k.keyval = *keys::Escape;
            k.hardware_keycode = keymap.entries_for_keyval(*keys::Escape)[0].keycode() as u16;
            k.state = ModifierType::empty().bits();
            gtk::main_do_event(&mut event);
            flush();
        };
        send_escape(&window);
        assert_eq!(entry.text(), "");
        assert!(
            daemon.borrow().visible,
            "first Escape should clear search without hiding launcher"
        );
        send_escape(&window);
        assert!(
            !daemon.borrow().visible,
            "second Escape should hide launcher immediately when animations are off"
        );
        assert!(!window.is_visible());
    }

    // Reopen and verify pinned board keyboard navigation, Alt+Arrow move, and Delete unpin recovery.
    daemon.borrow_mut().show(None, None, None);
    flush();
    {
        let mut st = daemon.borrow_mut();
        st.pinned_event_box.grab_focus();
        st.ensure_focused_pinned_tile();
        st.sync_pinned_keyboard_focus_visuals();
        assert_eq!(st.focused_pinned_id.as_deref(), Some("alpha.desktop"));
        st.navigate_pinned_tiles(1, 0);
        assert_eq!(st.focused_pinned_id.as_deref(), Some("beta.desktop"));
        assert!(st.move_focused_pinned_tile_by_keyboard(1, 0));
        let moved_col = st
            .config
            .pinned_items
            .iter()
            .find(|e| e.desktop_id == "beta.desktop")
            .unwrap()
            .grid_col;
        assert_eq!(moved_col, 3);
        assert!(st.unpin_focused_pinned_tile());
        assert_eq!(st.pinned_tiles.len(), 1);
        assert_eq!(st.focused_pinned_id.as_deref(), Some("alpha.desktop"));
        assert!(st.unpin_focused_pinned_tile());
        assert!(st.pinned_tiles.is_empty());
        assert!(!st.pinned_event_box.can_focus());
        st.hide_immediately();
    }
}

#[test]
#[ignore = "requires a GTK display"]
fn pinned_and_app_list_drag_ghosts_never_orphan_or_stick() {
    use gtk::gdk;
    use gtk::glib::translate::ToGlibPtr;
    kanso_ui::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let settings = gtk::Settings::default().unwrap();
    settings.set_gtk_enable_animations(false);

    let tmp = tempfile::TempDir::new().unwrap();
    let apps_dir = tmp.path().join(".local/share/applications");
    fs::create_dir_all(&apps_dir).unwrap();
    fs::write(
        apps_dir.join("alpha.desktop"),
        "[Desktop Entry]\nType=Application\nName=Alpha Browser\nExec=true\nIcon=applications-internet\nCategories=Network;\n",
    )
    .unwrap();
    fs::write(
        apps_dir.join("beta.desktop"),
        "[Desktop Entry]\nType=Application\nName=Beta Files\nExec=true\nIcon=system-file-manager\nCategories=System;\n",
    )
    .unwrap();

    let paths = KansoLauncherPaths::new(Some(tmp.path().to_path_buf()));
    let mut cfg = LauncherConfig {
        pinned_initialized: true,
        ..LauncherConfig::default()
    };
    cfg.pinned_items = vec![
        PinnedAppEntry {
            desktop_id: "alpha.desktop".to_string(),
            size: PinnedTileSize::Small,
            grid_col: 0,
            grid_row: 0,
            free_x: 12,
            free_y: 14,
        },
        PinnedAppEntry {
            desktop_id: "beta.desktop".to_string(),
            size: PinnedTileSize::Small,
            grid_col: 1,
            grid_row: 0,
            free_x: 70,
            free_y: 14,
        },
    ];
    save_launcher_config(&paths, &cfg).unwrap();

    let daemon = LauncherDaemon::new(paths);
    let flush = || {
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
    };

    daemon.borrow_mut().show(None, None, None);
    flush();

    let tile_center = {
        let st = daemon.borrow();
        let tile = &st.pinned_tiles[0];
        (
            f64::from(tile.x) + f64::from(tile.side_px) * 0.5,
            f64::from(tile.y) + f64::from(tile.side_px) * 0.5,
        )
    };

    let send_button = |widget: &Widget,
                       event_type: EventType,
                       button: u32,
                       x: f64,
                       y: f64,
                       state: ModifierType| {
        let target = widget.window().expect("mapped widget GdkWindow");
        let pointer = target.display().default_seat().unwrap().pointer();
        let mut event = gdk::Event::new(event_type);
        event.set_device(pointer.as_ref());
        let b = event.downcast_mut::<gdk::EventButton>().unwrap().as_mut();
        b.window = target.to_glib_full();
        b.button = button;
        b.x = x;
        b.y = y;
        b.state = state.bits();
        let _ = widget.event(&event);
        flush();
    };

    let send_motion = |widget: &Widget, x: f64, y: f64, state: ModifierType| {
        let target = widget.window().expect("mapped widget GdkWindow");
        let pointer = target.display().default_seat().unwrap().pointer();
        let mut event = gdk::Event::new(EventType::MotionNotify);
        event.set_device(pointer.as_ref());
        let m = event.downcast_mut::<gdk::EventMotion>().unwrap().as_mut();
        m.window = target.to_glib_full();
        m.x = x;
        m.y = y;
        m.state = state.bits();
        let _ = widget.event(&event);
        flush();
    };

    let send_grab_broken = |widget: &Widget| {
        let target = widget.window().expect("mapped widget GdkWindow");
        let pointer = target.display().default_seat().unwrap().pointer();
        let mut event = gdk::Event::new(EventType::GrabBroken);
        event.set_device(pointer.as_ref());
        let g = event
            .downcast_mut::<gdk::EventGrabBroken>()
            .unwrap()
            .as_mut();
        g.window = target.to_glib_full();
        g.keyboard = 0;
        g.implicit = 1;
        g.grab_window = std::ptr::null_mut();
        let _ = widget.event(&event);
        flush();
    };

    let pinned_widget: Widget = daemon.borrow().pinned_event_box.clone().upcast();
    let app_list_widget: Widget = daemon.borrow().app_list.clone().upcast();

    // 1. Overwriting an active pinned drag via a second press must never leak its ghost.
    {
        let mut st = daemon.borrow_mut();
        assert!(st.begin_pinned_pointer_press(
            tile_center.0,
            tile_center.1,
            tile_center.0 + 320.0,
            tile_center.1 + 80.0
        ));
        assert!(st.handle_pinned_pointer_motion(
            tile_center.0 + 18.0,
            tile_center.1 + 12.0,
            tile_center.0 + 338.0,
            tile_center.1 + 92.0
        ));
        assert_eq!(st.drag_overlay_fixed.children().len(), 1);
        assert!(st.pinned_tiles[0]
            .widget
            .style_context()
            .has_class("drag-origin"));

        // Second press on the tile cancels the previous drag and removes its ghost.
        assert!(st.begin_pinned_pointer_press(
            tile_center.0,
            tile_center.1,
            tile_center.0 + 320.0,
            tile_center.1 + 80.0
        ));
        assert!(st.drag_overlay_fixed.children().is_empty());
        assert!(!st.pinned_tiles[0]
            .widget
            .style_context()
            .has_class("drag-origin"));

        // Start dragging again, then press empty board space -> previous ghost still cleared.
        assert!(st.handle_pinned_pointer_motion(
            tile_center.0 + 18.0,
            tile_center.1 + 12.0,
            tile_center.0 + 338.0,
            tile_center.1 + 92.0
        ));
        assert_eq!(st.drag_overlay_fixed.children().len(), 1);
        assert!(!st.begin_pinned_pointer_press(320.0, 320.0, 640.0, 400.0));
        assert!(st.pinned_drag.is_none());
        assert!(st.drag_overlay_fixed.children().is_empty());
    }

    // 2. Direct Drop of PinnedDragState (RAII DragGhost) detaches the ghost automatically.
    {
        let mut st = daemon.borrow_mut();
        assert!(st.begin_pinned_pointer_press(
            tile_center.0,
            tile_center.1,
            tile_center.0 + 320.0,
            tile_center.1 + 80.0
        ));
        assert!(st.handle_pinned_pointer_motion(
            tile_center.0 + 16.0,
            tile_center.1 - 14.0,
            tile_center.0 + 336.0,
            tile_center.1 + 66.0
        ));
        assert_eq!(st.drag_overlay_fixed.children().len(), 1);
        drop(st.pinned_drag.take());
        assert!(st.drag_overlay_fixed.children().is_empty());
        st.clear_pinned_drag_origins();
    }

    // 3. Synthetic GDK_2BUTTON_PRESS arriving after drag motion must not reset or orphan the ghost.
    send_button(
        &pinned_widget,
        EventType::ButtonPress,
        1,
        tile_center.0,
        tile_center.1,
        ModifierType::empty(),
    );
    send_motion(
        &pinned_widget,
        tile_center.0 + 16.0,
        tile_center.1 - 14.0,
        ModifierType::BUTTON1_MASK,
    );
    assert_eq!(daemon.borrow().drag_overlay_fixed.children().len(), 1);
    assert!(daemon
        .borrow()
        .pinned_drag
        .as_ref()
        .is_some_and(|d| d.dragging));

    send_button(
        &pinned_widget,
        EventType::DoubleButtonPress,
        1,
        tile_center.0,
        tile_center.1,
        ModifierType::BUTTON1_MASK,
    );
    assert_eq!(
        daemon.borrow().drag_overlay_fixed.children().len(),
        1,
        "DoubleButtonPress must not orphan or duplicate the active drag ghost"
    );
    assert!(daemon
        .borrow()
        .pinned_drag
        .as_ref()
        .is_some_and(|d| d.dragging));

    send_button(
        &pinned_widget,
        EventType::ButtonRelease,
        1,
        tile_center.0 + 16.0,
        tile_center.1 - 14.0,
        ModifierType::BUTTON1_MASK,
    );
    assert!(daemon.borrow().pinned_drag.is_none());
    assert!(daemon.borrow().drag_overlay_fixed.children().is_empty());
    assert!(!daemon.borrow().pinned_tiles[0]
        .widget
        .style_context()
        .has_class("drag-origin"));

    // 4. Pointer motion with BUTTON1_MASK released cancels a stale pinned drag cleanly.
    send_button(
        &pinned_widget,
        EventType::ButtonPress,
        1,
        tile_center.0,
        tile_center.1,
        ModifierType::empty(),
    );
    send_motion(
        &pinned_widget,
        tile_center.0 + 18.0,
        tile_center.1 + 14.0,
        ModifierType::BUTTON1_MASK,
    );
    assert_eq!(daemon.borrow().drag_overlay_fixed.children().len(), 1);
    send_motion(
        &pinned_widget,
        tile_center.0 + 24.0,
        tile_center.1 + 18.0,
        ModifierType::empty(),
    );
    assert!(daemon.borrow().pinned_drag.is_none());
    assert!(daemon.borrow().drag_overlay_fixed.children().is_empty());

    // 5. grab-broken-event cancels an active pinned drag and removes its ghost.
    send_button(
        &pinned_widget,
        EventType::ButtonPress,
        1,
        tile_center.0,
        tile_center.1,
        ModifierType::empty(),
    );
    send_motion(
        &pinned_widget,
        tile_center.0 + 18.0,
        tile_center.1 + 14.0,
        ModifierType::BUTTON1_MASK,
    );
    assert_eq!(daemon.borrow().drag_overlay_fixed.children().len(), 1);
    send_grab_broken(&pinned_widget);
    assert!(daemon.borrow().pinned_drag.is_none());
    assert!(daemon.borrow().drag_overlay_fixed.children().is_empty());

    // 6. Stale app-list drag also cancels cleanly on motion without BUTTON1_MASK.
    let first_row_y = {
        let st = daemon.borrow();
        let row = st.first_selectable_app_row().expect("selectable app row");
        let alloc = row.allocation();
        f64::from(alloc.y()) + f64::from(alloc.height()) * 0.5
    };
    send_button(
        &app_list_widget,
        EventType::ButtonPress,
        1,
        32.0,
        first_row_y,
        ModifierType::empty(),
    );
    send_motion(
        &app_list_widget,
        52.0,
        first_row_y + 12.0,
        ModifierType::BUTTON1_MASK,
    );
    assert_eq!(daemon.borrow().drag_overlay_fixed.children().len(), 1);
    send_motion(
        &app_list_widget,
        60.0,
        first_row_y + 16.0,
        ModifierType::empty(),
    );
    assert!(daemon.borrow().app_list_drag.is_none());
    assert!(daemon.borrow().drag_overlay_fixed.children().is_empty());

    // 7. Hidden launcher refuses drags, and hide/show sweep any stray overlay child.
    {
        let mut st = daemon.borrow_mut();
        let stray = GtkBox::new(Orientation::Vertical, 0);
        st.drag_overlay_fixed.put(&stray, 20, 20);
        stray.show();
        assert_eq!(st.drag_overlay_fixed.children().len(), 1);
        st.hide(false);
        assert!(st.drag_overlay_fixed.children().is_empty());
        assert!(!st.begin_pinned_pointer_press(
            tile_center.0,
            tile_center.1,
            tile_center.0 + 320.0,
            tile_center.1 + 80.0
        ));
        let stray2 = GtkBox::new(Orientation::Vertical, 0);
        st.drag_overlay_fixed.put(&stray2, 30, 30);
        stray2.show();
        st.show(None, None, None);
        assert!(st.drag_overlay_fixed.children().is_empty());
        st.hide_immediately();
    }
}

#[test]
#[ignore = "requires a GTK display"]
fn startup_app_list_defers_offscreen_rows_and_flushes_cleanly() {
    kanso_ui::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let apps_dir = tmp.path().join(".local/share/applications");
    fs::create_dir_all(&apps_dir).unwrap();
    for i in 0..24 {
        let name = format!("Sample App {:02}", i);
        fs::write(
            apps_dir.join(format!("sample-{i:02}.desktop")),
            format!(
                "[Desktop Entry]\nType=Application\nName={name}\nComment=Sample description {i}\nExec=/bin/true\nIcon=application-x-executable\nCategories=Utility;\n"
            ),
        )
        .unwrap();
    }
    let paths = KansoLauncherPaths::new(Some(tmp.path().to_path_buf()));
    let theme =
        std::path::PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()).join("kanso");
    fs::create_dir_all(paths.kanso_config_dir()).unwrap();
    for name in [
        "tokens-dark.css",
        "tokens-light.css",
        "theme-state",
        "extruded.css",
        "geometry.css",
    ] {
        fs::copy(theme.join(name), paths.kanso_config_dir().join(name)).unwrap();
    }

    let daemon = LauncherDaemon::new(paths);
    let (initial_rows, pending_rows, total_apps) = {
        let st = daemon.borrow();
        (
            st.app_list.children().len(),
            st.pending_app_rows.len(),
            st.index.items.len(),
        )
    };
    assert_eq!(initial_rows, STARTUP_VISIBLE_ROWS);
    assert!(pending_rows > 0, "off-screen rows should defer at startup");
    assert_eq!(
        daemon.borrow().displayed_rows.len(),
        initial_rows,
        "displayed_rows must stay 1:1 with app_list children"
    );
    assert!(
        daemon.borrow().app_list.selected_row().is_some(),
        "first selectable row must be ready before idle completes"
    );

    // Draining a single batch advances both widgets and displayed_rows cleanly.
    assert!(daemon
        .borrow_mut()
        .append_pending_app_rows(STARTUP_ROW_BATCH_SIZE));
    assert_eq!(
        daemon.borrow().app_list.children().len(),
        initial_rows + STARTUP_ROW_BATCH_SIZE
    );
    assert_eq!(
        daemon.borrow().displayed_rows.len(),
        initial_rows + STARTUP_ROW_BATCH_SIZE
    );

    // Flushing drains all remaining rows and leaves every indexed app present.
    daemon.borrow_mut().flush_pending_app_rows();
    {
        let st = daemon.borrow();
        assert!(st.pending_app_rows.is_empty());
        assert_eq!(st.app_list.children().len(), st.displayed_rows.len());
        let app_rows = st.displayed_rows.iter().flatten().count();
        assert!(app_rows >= total_apps);
    }

    // Starting a search discards any queued rows cleanly.
    {
        let mut st = daemon.borrow_mut();
        st.populate_app_list_with_limit(AppGroupingMode::Alphabetical, Some(4));
        assert!(!st.pending_app_rows.is_empty());
        st.apply_search_query("Sample App 20");
        assert!(st.pending_app_rows.is_empty());
        assert!(
            st.displayed_rows
                .iter()
                .flatten()
                .any(|item| item.title == "Sample App 20"),
            "search must still find apps that were deferred from initial list"
        );
    }
}
