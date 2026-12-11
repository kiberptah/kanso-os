//! Native Acrylic GTK3 / `gtk-layer-shell` Screen & Window Share Picker overlay
//! for `xdg-desktop-portal-wlr`.
//!
//! - Runs as a centered `Layer::Overlay` surface with a fullscreen transparent backdrop so it
//!   never appears in the `sfwbar` taskbar or `Alt+Tab` switcher and closes automatically on
//!   click-outside or focus change.
//! - Uses a close-only 36px Kanso top header (no minimize or maximize buttons) inside an Acrylic
//!   rounded glass frame (`@kanso_bg_popover`, `@kanso_shell_outline`, `@kanso_top_bevel`).
//! - Locks outer dialog width and body viewport height once at open via `PickerSessionLayout`
//!   and a homogeneous crossfade `Gtk::Stack` so switching between Screens and Windows tabs or
//!   filtering windows never resizes or shifts the picker.

use crate::capture;
use crate::layer_shell::{self, Edge, KeyboardMode, Layer};
use crate::style::install_css;
use gtk::cairo::{self, Operator};
use gtk::gdk::keys::constants as keys;
use gtk::gdk::{Display, EventMask, EventType, ModifierType};
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib::{self, Propagation};
use gtk::pango::{self, EllipsizeMode};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DrawingArea, Entry, EntryIconPosition, EventBox, Grid,
    IconLookupFlags, IconSize, IconTheme, Image, Label, Orientation, PolicyType, ReliefStyle,
    ScrolledWindow, Stack, StackTransitionType, Window, WindowPosition, WindowType,
};
use kanso_share_picker_core::icon::DesktopAppIndex;
use kanso_share_picker_core::layout::{
    compute_arrangement_rects, compute_session_layout, hit_test_arrangement,
    screen_capture_interval_ms, window_capture_interval_ms, ArrangementRect, PickerSessionLayout,
    TabGridMetrics,
};
use kanso_share_picker_core::paths::{KansoSharePickerPaths, ThemeMode};
use kanso_share_picker_core::protocol::{
    GridNav, MonitorSource, ParsedSources, PickerState, SourceTab, WindowSource,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

struct FrameRegistry {
    areas: RefCell<HashMap<usize, DrawingArea>>,
}

extern "C" fn on_wayland_frame_ready(source_id: u64, user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let reg = unsafe { &*(user_data as *const FrameRegistry) };
    if let Ok(areas) = reg.areas.try_borrow() {
        if let Some(area) = areas.get(&(source_id as usize)) {
            area.queue_draw();
        }
    }
}

struct CardHandle {
    source_id: usize,
    card_box: GtkBox,
    preview_area: DrawingArea,
    selected_flag: Rc<Cell<bool>>,
}

#[derive(Default)]
struct IconCache {
    entries: HashMap<(String, i32), Option<Pixbuf>>,
    fallbacks: HashMap<i32, Option<Pixbuf>>,
}

impl IconCache {
    fn pixbuf_for_app(
        &mut self,
        app_id: &str,
        index: &DesktopAppIndex,
        theme: Option<&IconTheme>,
        size: i32,
    ) -> Option<Pixbuf> {
        let key = (app_id.trim().to_ascii_lowercase(), size);
        if let Some(cached) = self.entries.get(&key) {
            if let Some(pb) = cached {
                return Some(pb.clone());
            }
            return self.fallback(theme, size);
        }

        let candidates = index.icon_candidates(app_id);
        let loaded = load_icon_from_candidates(&candidates, theme, size);
        let result = loaded.clone();
        self.entries.insert(key, loaded);
        result.or_else(|| self.fallback(theme, size))
    }

    fn fallback(&mut self, theme: Option<&IconTheme>, size: i32) -> Option<Pixbuf> {
        if let Some(cached) = self.fallbacks.get(&size) {
            return cached.clone();
        }
        let loaded = load_icon_from_candidates(
            &[
                "applications-other-symbolic".to_string(),
                "application-x-executable".to_string(),
            ],
            theme,
            size,
        );
        self.fallbacks.insert(size, loaded.clone());
        loaded
    }
}

fn load_icon_from_candidates(
    candidates: &[String],
    theme: Option<&IconTheme>,
    size: i32,
) -> Option<Pixbuf> {
    for spec in candidates {
        let p = Path::new(spec);
        if p.is_absolute() && p.is_file() {
            if let Ok(pb) = Pixbuf::from_file_at_scale(p, size, size, true) {
                return Some(pb);
            }
        }
        if let Some(t) = theme {
            if let Ok(Some(pb)) = t.load_icon(spec, size, IconLookupFlags::FORCE_SIZE) {
                return Some(pb);
            }
        }
    }
    None
}

struct PickerUi {
    self_weak: Weak<RefCell<Self>>,
    state: PickerState,
    layout: PickerSessionLayout,
    theme_mode: ThemeMode,
    display_refresh_mhz: i32,
    app_index: DesktopAppIndex,
    icon_cache: IconCache,
    frame_registry: Rc<FrameRegistry>,
    opened_at: Instant,
    had_focus: Cell<bool>,
    closing: Cell<bool>,

    backdrop: Window,
    window: Window,
    header_icon: Image,
    subtitle_label: Label,
    screens_tab_btn: Option<Button>,
    windows_tab_btn: Option<Button>,
    stack: Stack,
    arrangement_area: DrawingArea,
    screens_grid: Grid,
    screens_cards: Vec<CardHandle>,
    search_entry: Entry,
    search_revealed: bool,
    windows_grid: Grid,
    windows_cards: Vec<CardHandle>,
    footer_status: Label,
    share_btn: Button,

    confirmed_line: Rc<RefCell<Option<String>>>,
}

/// Runs the native Acrylic `gtk-layer-shell` share picker overlay.
/// When `demo_live` is `true`, populates sources directly from live Wayfire outputs & toplevels.
/// Returns `Ok(Some(verbatim_line))` when confirmed, or `Ok(None)` when cancelled.
pub fn run_picker(
    paths: &KansoSharePickerPaths,
    initial_sources: Option<ParsedSources>,
    demo_live: bool,
) -> Result<Option<String>, String> {
    glib::set_prgname(Some("kanso-share-picker"));
    glib::set_application_name("Kanso Share Picker");
    gtk::init().map_err(|e| format!("failed to initialize GTK3 display: {e}"))?;

    let _provider = install_css(paths);
    let theme_mode = paths.read_theme_mode();
    let app_index = DesktopAppIndex::build(&paths.application_dirs());

    let frame_registry = Rc::new(FrameRegistry {
        areas: RefCell::new(HashMap::new()),
    });
    let registry_ptr = Rc::into_raw(Rc::clone(&frame_registry)) as *mut c_void;
    let wl_ready = capture::init(on_wayland_frame_ready, registry_ptr);

    let live_outputs = if wl_ready {
        capture::list_outputs()
    } else {
        Vec::new()
    };
    let live_toplevels = if wl_ready {
        capture::list_toplevels()
    } else {
        Vec::new()
    };

    let mut sources = if demo_live {
        ParsedSources::from_live_wayland(&live_outputs, &live_toplevels)
    } else {
        let mut s = initial_sources.unwrap_or_default();
        if wl_ready {
            s.enrich_monitors(&live_outputs);
            s.enrich_windows(&live_toplevels);
        }
        s
    };

    for win in &mut sources.windows {
        if win.app_name.is_empty() && !win.app_id.is_empty() {
            if let Some(name) = app_index.resolve_display_name(&win.app_id) {
                win.app_name = name;
            }
        }
    }

    if sources.is_empty() {
        if wl_ready {
            capture::shutdown();
        }
        unsafe {
            let _ = Rc::from_raw(registry_ptr as *const FrameRegistry);
        }
        return Ok(None);
    }

    let (monitor_w, monitor_h) = active_monitor_workarea();
    let display_refresh_mhz = live_outputs
        .iter()
        .map(|o| o.refresh_mhz)
        .max()
        .filter(|&mhz| mhz >= 1000)
        .unwrap_or(60_000);
    let confirmed_line: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    let ui = PickerUi::new(
        sources,
        theme_mode,
        monitor_w,
        monitor_h,
        display_refresh_mhz,
        app_index,
        Rc::clone(&frame_registry),
        Rc::clone(&confirmed_line),
    );

    let (backdrop, window, share_btn) = {
        let mut guard = ui.borrow_mut();
        guard.populate_all_pages(&ui);
        guard.sync_chrome_for_active_tab();
        guard.sync_search_visibility();
        (
            guard.backdrop.clone(),
            guard.window.clone(),
            guard.share_btn.clone(),
        )
    };

    backdrop.show();
    window.show_all();
    {
        let guard = ui.borrow();
        guard.sync_search_visibility();
        guard.update_backdrop_cutout();
    }
    window.present();
    share_btn.grab_focus();
    ui.borrow().start_active_tab_captures();

    gtk::main();

    if wl_ready {
        capture::shutdown();
    }
    unsafe {
        let _ = Rc::from_raw(registry_ptr as *const FrameRegistry);
    }

    let result = confirmed_line.borrow().clone();
    Ok(result)
}

impl PickerUi {
    #[allow(clippy::too_many_arguments)]
    fn new(
        sources: ParsedSources,
        theme_mode: ThemeMode,
        monitor_w: i32,
        monitor_h: i32,
        display_refresh_mhz: i32,
        app_index: DesktopAppIndex,
        frame_registry: Rc<FrameRegistry>,
        confirmed_line: Rc<RefCell<Option<String>>>,
    ) -> Rc<RefCell<Self>> {
        let state = PickerState::new(sources);
        let layout = compute_session_layout(
            state.sources.monitors.len(),
            state.sources.windows.len(),
            monitor_w,
            monitor_h,
        );
        let layer_supported = layer_shell::is_supported();

        // Fullscreen transparent backdrop so clicking anywhere outside closes cleanly.
        let backdrop = Window::new(WindowType::Toplevel);
        backdrop.set_title("kanso-share-picker-backdrop");
        backdrop.set_decorated(false);
        backdrop.set_resizable(false);
        backdrop.set_skip_taskbar_hint(true);
        backdrop.set_skip_pager_hint(true);
        backdrop.set_accept_focus(false);
        backdrop.set_app_paintable(true);
        backdrop.style_context().add_class("kanso-share-backdrop");
        apply_rgba_visual(&backdrop);
        backdrop.add_events(EventMask::BUTTON_PRESS_MASK);
        backdrop.connect_draw(|_, cr| {
            cr.set_operator(Operator::Source);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            let _ = cr.paint();
            Propagation::Stop
        });

        if layer_supported {
            layer_shell::init_for_window(&backdrop);
            layer_shell::set_namespace(&backdrop, "kanso-share-picker-backdrop");
            layer_shell::set_layer(&backdrop, Layer::Overlay);
            layer_shell::set_exclusive_zone(&backdrop, 0);
            layer_shell::set_keyboard_mode(&backdrop, KeyboardMode::None);
            layer_shell::set_anchor(&backdrop, Edge::Left, true);
            layer_shell::set_anchor(&backdrop, Edge::Right, true);
            layer_shell::set_anchor(&backdrop, Edge::Top, true);
            layer_shell::set_anchor(&backdrop, Edge::Bottom, true);
        }

        // Centered Acrylic overlay window (never shown in taskbar or Alt+Tab).
        let window = Window::new(WindowType::Toplevel);
        window.set_title(state.sources.dialog_title());
        window.set_role("kanso-share-picker");
        window.set_position(WindowPosition::Center);
        window.set_decorated(false);
        window.set_resizable(false);
        window.set_skip_taskbar_hint(true);
        window.set_skip_pager_hint(true);
        window.set_app_paintable(true);
        window.set_icon_name(Some("video-display-symbolic"));
        window.style_context().add_class("kanso-share-window");
        apply_rgba_visual(&window);
        window.add_events(EventMask::KEY_PRESS_MASK | EventMask::FOCUS_CHANGE_MASK);
        window.connect_draw(|_, cr| {
            let _ = cr.save();
            cr.set_operator(Operator::Source);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            let _ = cr.paint();
            let _ = cr.restore();
            Propagation::Proceed
        });

        if layer_supported {
            layer_shell::init_for_window(&window);
            layer_shell::set_namespace(&window, "kanso-share-picker");
            layer_shell::set_layer(&window, Layer::Overlay);
            layer_shell::set_exclusive_zone(&window, 0);
            layer_shell::set_keyboard_mode(&window, KeyboardMode::Exclusive);
            layer_shell::set_anchor(&window, Edge::Left, false);
            layer_shell::set_anchor(&window, Edge::Right, false);
            layer_shell::set_anchor(&window, Edge::Top, false);
            layer_shell::set_anchor(&window, Edge::Bottom, false);
        }

        // Outer rounded Acrylic glass frame with locked width.
        let frame = GtkBox::new(Orientation::Vertical, 0);
        frame.set_size_request(layout.dialog_width, -1);
        frame.style_context().add_class("kanso-share-frame");

        // Close-only 36px top titlebar (zero Minimize / Maximize buttons).
        let titlebar = GtkBox::new(Orientation::Horizontal, 0);
        titlebar.style_context().add_class("kanso-share-titlebar");

        let left_balance = GtkBox::new(Orientation::Horizontal, 0);
        left_balance.set_size_request(48, -1);

        let bar_title = Label::new(Some(state.sources.dialog_title()));
        bar_title.set_halign(Align::Center);
        bar_title.set_valign(Align::Center);
        bar_title.set_hexpand(true);
        bar_title.style_context().add_class("kanso-window-title");
        bar_title
            .style_context()
            .add_class("kanso-share-titlebar-label");

        let close_btn = Button::new();
        close_btn.set_relief(ReliefStyle::None);
        close_btn.set_can_focus(false);
        close_btn.set_tooltip_text(Some("Close"));
        close_btn.style_context().add_class("kanso-share-close-btn");
        let close_icon = Image::from_icon_name(Some("window-close-symbolic"), IconSize::Menu);
        close_icon.set_pixel_size(16);
        close_btn.add(&close_icon);

        titlebar.pack_start(&left_balance, false, false, 0);
        titlebar.pack_start(&bar_title, true, true, 0);
        titlebar.pack_end(&close_btn, false, false, 0);
        frame.pack_start(&titlebar, false, false, 0);

        // Main interior content root.
        let root = GtkBox::new(Orientation::Vertical, 14);
        root.set_margin_top(6);
        root.set_margin_bottom(18);
        root.set_margin_start(22);
        root.set_margin_end(22);
        root.style_context().add_class("kanso-share-root");

        // Header row: icon badge + title/subtitle + optional segmented Screens/Windows tab bar.
        let header = GtkBox::new(Orientation::Horizontal, 14);
        header.set_valign(Align::Center);

        let icon_badge = GtkBox::new(Orientation::Vertical, 0);
        icon_badge.set_valign(Align::Center);
        icon_badge
            .style_context()
            .add_class("kanso-share-icon-badge");
        let header_icon = Image::from_icon_name(
            Some(match state.active_tab {
                SourceTab::Screens => "video-display-symbolic",
                SourceTab::Windows => "preferences-desktop-multitasking-symbolic",
            }),
            IconSize::LargeToolbar,
        );
        header_icon.set_pixel_size(22);
        header_icon
            .style_context()
            .add_class("kanso-share-header-icon");
        icon_badge.pack_start(&header_icon, false, false, 0);

        let title_col = GtkBox::new(Orientation::Vertical, 2);
        title_col.set_hexpand(true);
        title_col.set_valign(Align::Center);

        let title_label = Label::new(Some(state.sources.dialog_title()));
        title_label.set_halign(Align::Start);
        title_label.set_xalign(0.0);
        title_label.style_context().add_class("kanso-title-4");
        title_label.style_context().add_class("kanso-share-title");

        let subtitle_label = Label::new(Some(state.sources.header_subtitle(state.active_tab)));
        subtitle_label.set_halign(Align::Start);
        subtitle_label.set_xalign(0.0);
        subtitle_label.set_ellipsize(EllipsizeMode::End);
        subtitle_label.style_context().add_class("kanso-caption");
        subtitle_label
            .style_context()
            .add_class("kanso-share-subtitle");

        title_col.pack_start(&title_label, false, false, 0);
        title_col.pack_start(&subtitle_label, false, false, 0);

        header.pack_start(&icon_badge, false, false, 0);
        header.pack_start(&title_col, true, true, 0);

        let (screens_tab_btn, windows_tab_btn) = if state.sources.has_both_tabs() {
            let tabs_box = GtkBox::new(Orientation::Horizontal, 4);
            tabs_box.set_valign(Align::Center);
            tabs_box.style_context().add_class("kanso-share-tabs");

            let screens_btn = build_tab_button(
                "video-display-symbolic",
                &format!("Screens ({})", state.sources.monitors.len()),
            );
            let windows_btn = build_tab_button(
                "preferences-desktop-multitasking-symbolic",
                &format!("Windows ({})", state.sources.windows.len()),
            );

            tabs_box.pack_start(&screens_btn, false, false, 0);
            tabs_box.pack_start(&windows_btn, false, false, 0);
            header.pack_end(&tabs_box, false, false, 0);
            (Some(screens_btn), Some(windows_btn))
        } else {
            (None, None)
        };

        root.pack_start(&header, false, false, 0);

        // Fixed-size homogeneous Stack so switching tabs or filtering NEVER resizes the overlay.
        let stack = Stack::new();
        stack.set_homogeneous(true);
        stack.set_transition_type(StackTransitionType::Crossfade);
        stack.set_transition_duration(110);
        stack.set_size_request(layout.inner_width, layout.body_height);
        stack.set_hexpand(true);
        stack.set_vexpand(false);

        // --- Page 1: Screens ---
        let screens_page = GtkBox::new(Orientation::Vertical, 12);
        screens_page.set_hexpand(true);
        screens_page.set_vexpand(true);

        let arrangement_frame = GtkBox::new(Orientation::Vertical, 4);
        arrangement_frame
            .style_context()
            .add_class("kanso-share-arrangement-card");

        let arr_caption = Label::new(Some("Display Arrangement — click a display to select"));
        arr_caption.set_halign(Align::Start);
        arr_caption.set_xalign(0.0);
        arr_caption.style_context().add_class("kanso-micro-strong");
        arr_caption
            .style_context()
            .add_class("kanso-share-arrangement-label");

        let arrangement_area = DrawingArea::new();
        arrangement_area.set_size_request(-1, 84);
        arrangement_area.set_hexpand(true);
        arrangement_area.add_events(
            EventMask::BUTTON_PRESS_MASK
                | EventMask::POINTER_MOTION_MASK
                | EventMask::LEAVE_NOTIFY_MASK,
        );

        arrangement_frame.pack_start(&arr_caption, false, false, 0);
        arrangement_frame.pack_start(&arrangement_area, true, true, 0);
        if layout.screens.show_arrangement_map {
            screens_page.pack_start(&arrangement_frame, false, false, 0);
        }

        let screens_scroll =
            ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        screens_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        screens_scroll.set_overlay_scrolling(true);
        screens_scroll.set_propagate_natural_width(false);
        screens_scroll.set_propagate_natural_height(false);
        screens_scroll.set_hexpand(true);
        screens_scroll.set_vexpand(true);
        screens_scroll
            .style_context()
            .add_class("kanso-share-scroll");

        let screens_grid = Grid::new();
        screens_grid.set_row_spacing(layout.screens.card_spacing as u32);
        screens_grid.set_column_spacing(layout.screens.card_spacing as u32);
        screens_grid.set_halign(Align::Center);
        screens_grid.set_valign(if layout.screens.center_vertically {
            Align::Center
        } else {
            Align::Start
        });
        screens_grid.set_vexpand(true);
        screens_scroll.add(&screens_grid);
        screens_page.pack_start(&screens_scroll, true, true, 0);

        if !state.sources.monitors.is_empty() {
            stack.add_named(&screens_page, "screens");
        }

        // --- Page 2: Windows ---
        let windows_page = GtkBox::new(Orientation::Vertical, 12);
        windows_page.set_hexpand(true);
        windows_page.set_vexpand(true);

        let search_entry = Entry::new();
        search_entry.set_placeholder_text(Some("Filter windows by title or app…"));
        search_entry
            .set_icon_from_icon_name(EntryIconPosition::Primary, Some("system-search-symbolic"));
        search_entry.set_icon_activatable(EntryIconPosition::Primary, false);
        search_entry.set_icon_activatable(EntryIconPosition::Secondary, true);
        search_entry.style_context().add_class("kanso-share-search");
        search_entry.style_context().add_class("kanso-body");
        windows_page.pack_start(&search_entry, false, false, 0);

        let windows_scroll =
            ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        windows_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        windows_scroll.set_overlay_scrolling(true);
        windows_scroll.set_propagate_natural_width(false);
        windows_scroll.set_propagate_natural_height(false);
        windows_scroll.set_hexpand(true);
        windows_scroll.set_vexpand(true);
        windows_scroll
            .style_context()
            .add_class("kanso-share-scroll");

        let windows_grid = Grid::new();
        windows_grid.set_row_spacing(layout.windows.card_spacing as u32);
        windows_grid.set_column_spacing(layout.windows.card_spacing as u32);
        windows_grid.set_halign(Align::Center);
        windows_grid.set_valign(if layout.windows.center_vertically {
            Align::Center
        } else {
            Align::Start
        });
        windows_grid.set_vexpand(true);
        windows_scroll.add(&windows_grid);
        windows_page.pack_start(&windows_scroll, true, true, 0);

        if !state.sources.windows.is_empty() {
            stack.add_named(&windows_page, "windows");
        }

        root.pack_start(&stack, true, true, 0);

        // Bottom action bar: selected source summary + Cancel / Share buttons.
        let footer = GtkBox::new(Orientation::Horizontal, 10);
        footer.set_margin_top(2);

        let footer_status = Label::new(None);
        footer_status.set_halign(Align::Fill);
        footer_status.set_xalign(0.0);
        footer_status.set_hexpand(true);
        footer_status.set_ellipsize(EllipsizeMode::End);
        footer_status.set_max_width_chars(1);
        footer_status.style_context().add_class("kanso-caption");
        footer_status
            .style_context()
            .add_class("kanso-share-footer-status");

        let cancel_btn = Button::with_label("Cancel");
        cancel_btn
            .style_context()
            .add_class("kanso-share-secondary");

        let share_btn = Button::with_label("Share");
        share_btn.set_can_default(true);
        share_btn.style_context().add_class("kanso-share-primary");

        footer.pack_start(&footer_status, true, true, 0);
        footer.pack_end(&share_btn, false, false, 0);
        footer.pack_end(&cancel_btn, false, false, 0);
        root.pack_start(&footer, false, false, 0);

        frame.pack_start(&root, true, true, 0);
        window.add(&frame);

        let arrangement_rects: Rc<RefCell<Vec<ArrangementRect>>> =
            Rc::new(RefCell::new(Vec::new()));
        let arrangement_hovered_id: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));

        let ui = Rc::new(RefCell::new(Self {
            self_weak: Weak::new(),
            state,
            layout,
            theme_mode,
            display_refresh_mhz,
            app_index,
            icon_cache: IconCache::default(),
            frame_registry,
            opened_at: Instant::now(),
            had_focus: Cell::new(false),
            closing: Cell::new(false),
            backdrop: backdrop.clone(),
            window: window.clone(),
            header_icon,
            subtitle_label,
            screens_tab_btn: screens_tab_btn.clone(),
            windows_tab_btn: windows_tab_btn.clone(),
            stack,
            arrangement_area: arrangement_area.clone(),
            screens_grid,
            screens_cards: Vec::new(),
            search_entry: search_entry.clone(),
            search_revealed: false,
            windows_grid,
            windows_cards: Vec::new(),
            footer_status,
            share_btn: share_btn.clone(),
            confirmed_line,
        }));
        ui.borrow_mut().self_weak = Rc::downgrade(&ui);

        // Backdrop click-outside closes immediately, with a centered hole punched out for `window`.
        {
            let ui_weak = Rc::downgrade(&ui);
            backdrop.connect_button_press_event(move |_, _| {
                if let Some(u) = ui_weak.upgrade() {
                    if let Ok(this) = u.try_borrow() {
                        this.close_picker();
                    }
                }
                Propagation::Stop
            });
        }
        {
            let bd = backdrop.clone();
            let win = window.clone();
            backdrop.connect_map(move |_| {
                apply_backdrop_cutout(&bd, &win);
            });
        }
        {
            let bd = backdrop.clone();
            let win = window.clone();
            backdrop.connect_size_allocate(move |_, _| {
                apply_backdrop_cutout(&bd, &win);
            });
        }
        {
            let bd = backdrop.clone();
            let win = window.clone();
            window.connect_size_allocate(move |_, _| {
                apply_backdrop_cutout(&bd, &win);
            });
        }

        // Auto-close on focus change (e.g., Alt+Tab, Super, clicking taskbar or another window).
        {
            let ui_weak = Rc::downgrade(&ui);
            window.connect_focus_in_event(move |_, _| {
                if let Some(u) = ui_weak.upgrade() {
                    if let Ok(this) = u.try_borrow() {
                        this.had_focus.set(true);
                    }
                }
                Propagation::Proceed
            });
        }
        {
            let ui_weak = Rc::downgrade(&ui);
            window.connect_focus_out_event(move |_, _| {
                if let Some(u) = ui_weak.upgrade() {
                    if let Ok(this) = u.try_borrow() {
                        if this.had_focus.get()
                            || this.opened_at.elapsed() >= Duration::from_millis(180)
                        {
                            this.close_picker();
                        }
                    }
                }
                Propagation::Proceed
            });
        }

        // Close button & Cancel / Share buttons
        {
            let ui_weak = Rc::downgrade(&ui);
            close_btn.connect_clicked(move |_| {
                if let Some(u) = ui_weak.upgrade() {
                    u.borrow().close_picker();
                }
            });
        }
        {
            let ui_weak = Rc::downgrade(&ui);
            cancel_btn.connect_clicked(move |_| {
                if let Some(u) = ui_weak.upgrade() {
                    u.borrow().close_picker();
                }
            });
        }
        {
            let ui_weak = Rc::downgrade(&ui);
            share_btn.connect_clicked(move |_| {
                if let Some(u) = ui_weak.upgrade() {
                    u.borrow_mut().confirm_and_close();
                }
            });
        }

        // Wire segmented tab buttons
        if let Some(btn) = screens_tab_btn {
            let ui_weak = Rc::downgrade(&ui);
            btn.connect_clicked(move |_| {
                if let Some(u) = ui_weak.upgrade() {
                    u.borrow_mut().switch_tab(SourceTab::Screens);
                }
            });
        }
        if let Some(btn) = windows_tab_btn {
            let ui_weak = Rc::downgrade(&ui);
            btn.connect_clicked(move |_| {
                if let Some(u) = ui_weak.upgrade() {
                    u.borrow_mut().switch_tab(SourceTab::Windows);
                }
            });
        }

        // Wire search bar
        {
            let ui_weak = Rc::downgrade(&ui);
            search_entry.connect_changed(move |entry| {
                let text = entry.text().to_string();
                if text.is_empty() {
                    entry.set_icon_from_icon_name(EntryIconPosition::Secondary, None);
                } else {
                    entry.set_icon_from_icon_name(
                        EntryIconPosition::Secondary,
                        Some("edit-clear-symbolic"),
                    );
                }
                if let Some(u) = ui_weak.upgrade() {
                    u.borrow_mut().apply_search(&u, text);
                }
            });
        }
        {
            let entry_clone = search_entry.clone();
            search_entry.connect_icon_press(move |_, pos, _| {
                if pos == EntryIconPosition::Secondary {
                    entry_clone.set_text("");
                }
            });
        }

        // Wire multi-monitor arrangement diagram draw, hover, and click/double-click
        {
            let ui_weak = Rc::downgrade(&ui);
            let rects_ref = Rc::clone(&arrangement_rects);
            let hovered_ref = Rc::clone(&arrangement_hovered_id);
            arrangement_area.connect_draw(move |area, cr| {
                let Some(u) = ui_weak.upgrade() else {
                    return Propagation::Proceed;
                };
                let this = u.borrow();
                let w = f64::from(area.allocated_width()).max(1.0);
                let h = f64::from(area.allocated_height()).max(1.0);
                let rects = compute_arrangement_rects(&this.state.sources.monitors, w, h, 6.0);
                *rects_ref.borrow_mut() = rects.clone();
                draw_arrangement_diagram(
                    area,
                    cr,
                    &rects,
                    this.state.selected_monitor_id,
                    hovered_ref.get(),
                    this.theme_mode == ThemeMode::Light,
                );
                Propagation::Stop
            });
        }
        {
            let rects_ref = Rc::clone(&arrangement_rects);
            let hovered_ref = Rc::clone(&arrangement_hovered_id);
            arrangement_area.connect_motion_notify_event(move |area, ev| {
                let (px, py) = ev.position();
                let hit = hit_test_arrangement(&rects_ref.borrow(), px, py);
                if hovered_ref.get() != hit {
                    hovered_ref.set(hit);
                    area.queue_draw();
                }
                Propagation::Proceed
            });
        }
        {
            let hovered_ref = Rc::clone(&arrangement_hovered_id);
            arrangement_area.connect_leave_notify_event(move |area, _| {
                if hovered_ref.get().is_some() {
                    hovered_ref.set(None);
                    area.queue_draw();
                }
                Propagation::Proceed
            });
        }
        {
            let ui_weak = Rc::downgrade(&ui);
            let rects_ref = Rc::clone(&arrangement_rects);
            arrangement_area.connect_button_press_event(move |_, ev| {
                if ev.button() != 1 {
                    return Propagation::Proceed;
                }
                let (px, py) = ev.position();
                let Some(mon_id) = hit_test_arrangement(&rects_ref.borrow(), px, py) else {
                    return Propagation::Proceed;
                };
                if let Some(u) = ui_weak.upgrade() {
                    let mut this = u.borrow_mut();
                    this.select_source(mon_id);
                    if ev.event_type() == EventType::DoubleButtonPress {
                        this.confirm_and_close();
                    }
                }
                Propagation::Stop
            });
        }

        // Wire global keyboard navigation & shortcuts
        {
            let ui_weak = Rc::downgrade(&ui);
            window.connect_key_press_event(move |_, ev| {
                let Some(u) = ui_weak.upgrade() else {
                    return Propagation::Proceed;
                };
                // Drop `borrow_mut()` before mutating `search_entry` text because `set_text`
                // synchronously triggers `connect_changed`, which calls `u.borrow_mut()`.
                let (action, search_entry) = {
                    let mut this = u.borrow_mut();
                    (this.handle_key_press(ev), this.search_entry.clone())
                };
                match action {
                    KeyPressAction::Done(prop) => prop,
                    KeyPressAction::ClearSearch => {
                        search_entry.set_text("");
                        Propagation::Stop
                    }
                    KeyPressAction::FocusSearch => {
                        search_entry.grab_focus();
                        Propagation::Stop
                    }
                    KeyPressAction::SetSearchAndFocus(text) => {
                        search_entry.set_text(&text);
                        search_entry.grab_focus();
                        search_entry.set_position(-1);
                        Propagation::Stop
                    }
                }
            });
        }

        window.connect_destroy(|_| {
            capture::stop_all_captures();
            gtk::main_quit();
        });

        ui
    }

    fn update_backdrop_cutout(&self) {
        apply_backdrop_cutout(&self.backdrop, &self.window);
    }

    fn close_picker(&self) {
        if self.closing.replace(true) {
            return;
        }
        capture::stop_all_captures();
        self.backdrop.hide();
        self.backdrop.close();
        self.window.close();
    }

    fn populate_all_pages(&mut self, ui_rc: &Rc<RefCell<Self>>) {
        self.frame_registry.areas.borrow_mut().clear();
        if !self.state.sources.monitors.is_empty() {
            self.rebuild_screens_grid(ui_rc);
        }
        if !self.state.sources.windows.is_empty() {
            self.rebuild_windows_grid(ui_rc);
        }
    }

    fn sync_chrome_for_active_tab(&self) {
        let icon_name = match self.state.active_tab {
            SourceTab::Screens => "video-display-symbolic",
            SourceTab::Windows => "preferences-desktop-multitasking-symbolic",
        };
        self.header_icon
            .set_from_icon_name(Some(icon_name), IconSize::LargeToolbar);
        self.header_icon.set_pixel_size(22);
        self.subtitle_label
            .set_text(self.state.sources.header_subtitle(self.state.active_tab));

        if let Some(ref btn) = self.screens_tab_btn {
            set_css_class(btn, "active", self.state.active_tab == SourceTab::Screens);
        }
        if let Some(ref btn) = self.windows_tab_btn {
            set_css_class(btn, "active", self.state.active_tab == SourceTab::Windows);
        }

        let page_name = match self.state.active_tab {
            SourceTab::Screens => "screens",
            SourceTab::Windows => "windows",
        };
        self.stack.set_visible_child_name(page_name);
        self.sync_footer_and_buttons();
        self.arrangement_area.queue_draw();
    }

    fn sync_search_visibility(&self) {
        let show_search = self.layout.windows.show_search_bar
            || self.search_revealed
            || !self.state.search_query.is_empty();
        self.search_entry.set_visible(show_search);
    }

    fn switch_tab(&mut self, tab: SourceTab) {
        if self.state.active_tab == tab {
            return;
        }
        self.state.set_tab(tab);
        self.sync_chrome_for_active_tab();
        self.start_active_tab_captures();
    }

    fn apply_search(&mut self, ui_rc: &Rc<RefCell<Self>>, query: String) {
        if self.state.search_query == query {
            return;
        }
        self.state.set_search_query(query);
        self.rebuild_windows_grid(ui_rc);
        if self.state.active_tab == SourceTab::Windows {
            self.start_active_tab_captures();
        }
        self.sync_footer_and_buttons();
    }

    fn start_active_tab_captures(&self) {
        capture::stop_all_captures();
        let scale_factor = self.window.scale_factor().max(1);

        match self.state.active_tab {
            SourceTab::Screens => {
                if !capture::output_capture_available() {
                    return;
                }
                let cap_w = self.layout.screens.preview_width * scale_factor;
                let cap_h = self.layout.screens.preview_height * scale_factor;
                let interval_ms = screen_capture_interval_ms(self.state.sources.monitors.len());
                for mon in &self.state.sources.monitors {
                    capture::start_monitor_capture(
                        mon.id,
                        &mon.connector,
                        cap_w,
                        cap_h,
                        interval_ms,
                    );
                }
            }
            SourceTab::Windows => {
                if !capture::toplevel_capture_available() {
                    return;
                }
                let cap_w = self.layout.windows.preview_width * scale_factor;
                let cap_h = self.layout.windows.preview_height * scale_factor;
                let visible = self.state.visible_window_ids();
                let interval_ms =
                    window_capture_interval_ms(visible.len(), self.display_refresh_mhz);
                for sid in visible {
                    if let Some(win) = self.state.sources.windows.iter().find(|w| w.id == sid) {
                        capture::start_window_capture(
                            win.id,
                            &win.identifier,
                            &win.title,
                            cap_w,
                            cap_h,
                            interval_ms,
                        );
                    }
                }
            }
        }
    }

    fn rebuild_screens_grid(&mut self, ui_rc: &Rc<RefCell<Self>>) {
        for child in self.screens_grid.children() {
            self.screens_grid.remove(&child);
        }
        self.screens_cards.clear();

        let metrics = self.layout.screens;
        let cols = metrics.columns.max(1);
        let selected_id = self.state.selected_monitor_id;
        let multi_monitor = self.state.sources.monitors.len() > 1;
        let is_light = self.theme_mode == ThemeMode::Light;
        let monitors = self.state.sources.monitors.clone();

        for (idx, mon) in monitors.iter().enumerate() {
            let col = (idx % cols) as i32;
            let row = (idx / cols) as i32;
            let is_selected = selected_id == Some(mon.id);
            let handle =
                self.build_monitor_card(ui_rc, mon, metrics, is_selected, multi_monitor, is_light);
            self.frame_registry
                .areas
                .borrow_mut()
                .insert(mon.id, handle.preview_area.clone());
            self.screens_grid.attach(&handle.event_box, col, row, 1, 1);
            self.screens_cards.push(handle.into_card_handle());
        }
        self.screens_grid.show_all();
    }

    fn rebuild_windows_grid(&mut self, ui_rc: &Rc<RefCell<Self>>) {
        for child in self.windows_grid.children() {
            self.windows_grid.remove(&child);
        }
        for old in self.windows_cards.drain(..) {
            self.frame_registry
                .areas
                .borrow_mut()
                .remove(&old.source_id);
        }

        let metrics = self.layout.windows;
        let visible_ids = self.state.visible_window_ids();
        let selected_id = self.state.selected_window_id;
        let cols = metrics.columns.max(1);
        let is_light = self.theme_mode == ThemeMode::Light;
        let icon_theme = IconTheme::default();

        // Keep results neatly anchored at top while actively filtering; center when unfiltered & small.
        let center_v = metrics.center_vertically && self.state.search_query.trim().is_empty();
        self.windows_grid.set_valign(if center_v {
            Align::Center
        } else {
            Align::Start
        });

        if visible_ids.is_empty() {
            let empty_box = GtkBox::new(Orientation::Vertical, 6);
            empty_box.set_hexpand(true);
            empty_box.set_halign(Align::Center);
            empty_box.set_valign(Align::Center);
            empty_box.set_size_request((self.layout.inner_width - 16).max(320), -1);
            empty_box.style_context().add_class("kanso-share-empty-box");

            let lbl = Label::new(Some("No matching windows found"));
            lbl.style_context().add_class("kanso-body-strong");
            lbl.style_context().add_class("kanso-share-card-title");

            let sub = Label::new(Some("Try a different filter or clear the search field."));
            sub.style_context().add_class("kanso-caption");
            sub.style_context().add_class("kanso-share-card-sub");

            empty_box.pack_start(&lbl, false, false, 0);
            empty_box.pack_start(&sub, false, false, 0);
            self.windows_grid.set_valign(Align::Center);
            self.windows_grid.attach(&empty_box, 0, 0, 1, 1);
            self.windows_grid.show_all();
            return;
        }

        for (idx, source_id) in visible_ids.iter().copied().enumerate() {
            let Some(win) = self
                .state
                .sources
                .windows
                .iter()
                .find(|w| w.id == source_id)
                .cloned()
            else {
                continue;
            };
            let col = (idx % cols) as i32;
            let row = (idx / cols) as i32;
            let is_selected = selected_id == Some(source_id);

            let app_pb = self.icon_cache.pixbuf_for_app(
                &win.app_id,
                &self.app_index,
                icon_theme.as_ref(),
                24,
            );
            let placeholder_pb = self.icon_cache.pixbuf_for_app(
                &win.app_id,
                &self.app_index,
                icon_theme.as_ref(),
                48,
            );
            let handle = self.build_window_card(
                ui_rc,
                &win,
                metrics,
                is_selected,
                is_light,
                app_pb,
                placeholder_pb,
            );
            self.frame_registry
                .areas
                .borrow_mut()
                .insert(source_id, handle.preview_area.clone());
            self.windows_grid.attach(&handle.event_box, col, row, 1, 1);
            self.windows_cards.push(handle.into_card_handle());
        }
        self.windows_grid.show_all();
    }

    fn build_monitor_card(
        &self,
        ui_rc: &Rc<RefCell<Self>>,
        mon: &MonitorSource,
        metrics: TabGridMetrics,
        is_selected: bool,
        multi_monitor: bool,
        is_light: bool,
    ) -> BuiltCard {
        let source_id = mon.id;
        let disp_badge = if multi_monitor {
            Some(format!("Display {}", mon.display_number))
        } else {
            None
        };
        let mode_badge = mon.mode_badge();

        let selected_flag = Rc::new(Cell::new(is_selected));
        let hovered_flag = Rc::new(Cell::new(false));

        let preview_area = DrawingArea::new();
        preview_area.set_size_request(metrics.preview_width, metrics.preview_height);
        preview_area.set_halign(Align::Center);
        {
            let sel = Rc::clone(&selected_flag);
            let hov = Rc::clone(&hovered_flag);
            preview_area.connect_draw(move |area, cr| {
                draw_preview_surface(
                    area,
                    cr,
                    source_id,
                    None,
                    disp_badge.as_deref(),
                    mode_badge.as_deref(),
                    sel.get(),
                    hov.get(),
                    is_light,
                    true,
                );
                Propagation::Stop
            });
        }

        let icon = Image::from_icon_name(Some("video-display-symbolic"), IconSize::LargeToolbar);
        icon.set_pixel_size(20);
        icon.style_context()
            .add_class("kanso-share-card-icon-muted");

        self.wrap_card_shell(
            ui_rc,
            source_id,
            metrics.card_width,
            preview_area,
            icon.upcast(),
            &mon.primary_label(),
            &mon.subtitle(),
            selected_flag,
            hovered_flag,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_window_card(
        &self,
        ui_rc: &Rc<RefCell<Self>>,
        win: &WindowSource,
        metrics: TabGridMetrics,
        is_selected: bool,
        is_light: bool,
        app_icon_pb: Option<Pixbuf>,
        placeholder_pb: Option<Pixbuf>,
    ) -> BuiltCard {
        let source_id = win.id;

        let selected_flag = Rc::new(Cell::new(is_selected));
        let hovered_flag = Rc::new(Cell::new(false));

        let preview_area = DrawingArea::new();
        preview_area.set_size_request(metrics.preview_width, metrics.preview_height);
        preview_area.set_halign(Align::Center);
        {
            let sel = Rc::clone(&selected_flag);
            let hov = Rc::clone(&hovered_flag);
            preview_area.connect_draw(move |area, cr| {
                draw_preview_surface(
                    area,
                    cr,
                    source_id,
                    placeholder_pb.as_ref(),
                    None,
                    None,
                    sel.get(),
                    hov.get(),
                    is_light,
                    false,
                );
                Propagation::Stop
            });
        }

        let icon_widget: gtk::Widget = if let Some(pb) = app_icon_pb {
            Image::from_pixbuf(Some(&pb)).upcast()
        } else {
            let img =
                Image::from_icon_name(Some("applications-other-symbolic"), IconSize::LargeToolbar);
            img.set_pixel_size(22);
            img.upcast()
        };

        self.wrap_card_shell(
            ui_rc,
            source_id,
            metrics.card_width,
            preview_area,
            icon_widget,
            win.display_title(),
            &win.subtitle(),
            selected_flag,
            hovered_flag,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn wrap_card_shell(
        &self,
        ui_rc: &Rc<RefCell<Self>>,
        source_id: usize,
        card_width: i32,
        preview_area: DrawingArea,
        icon_widget: gtk::Widget,
        title: &str,
        subtitle: &str,
        selected_flag: Rc<Cell<bool>>,
        hovered_flag: Rc<Cell<bool>>,
    ) -> BuiltCard {
        let event_box = EventBox::new();
        event_box.set_visible_window(false);
        event_box.set_above_child(true);
        event_box.add_events(
            EventMask::BUTTON_PRESS_MASK
                | EventMask::ENTER_NOTIFY_MASK
                | EventMask::LEAVE_NOTIFY_MASK,
        );

        let card_box = GtkBox::new(Orientation::Vertical, 8);
        card_box.set_size_request(card_width, -1);
        card_box.style_context().add_class("kanso-share-card");
        if selected_flag.get() {
            card_box.style_context().add_class("selected");
        }

        card_box.pack_start(&preview_area, false, false, 0);

        let meta_row = GtkBox::new(Orientation::Horizontal, 8);
        meta_row.set_valign(Align::Center);
        meta_row.set_margin_start(2);
        meta_row.set_margin_end(2);
        icon_widget.set_valign(Align::Center);
        meta_row.pack_start(&icon_widget, false, false, 0);

        let text_col = GtkBox::new(Orientation::Vertical, 1);
        text_col.set_hexpand(true);

        let title_lbl = Label::new(Some(title));
        title_lbl.set_halign(Align::Fill);
        title_lbl.set_xalign(0.0);
        title_lbl.set_hexpand(true);
        title_lbl.set_ellipsize(EllipsizeMode::End);
        title_lbl.set_max_width_chars(1);
        title_lbl.style_context().add_class("kanso-body-strong");
        title_lbl
            .style_context()
            .add_class("kanso-share-card-title");

        let sub_lbl = Label::new(Some(subtitle));
        sub_lbl.set_halign(Align::Fill);
        sub_lbl.set_xalign(0.0);
        sub_lbl.set_hexpand(true);
        sub_lbl.set_ellipsize(EllipsizeMode::End);
        sub_lbl.set_max_width_chars(1);
        sub_lbl.style_context().add_class("kanso-micro");
        sub_lbl.style_context().add_class("kanso-share-card-sub");

        text_col.pack_start(&title_lbl, false, false, 0);
        text_col.pack_start(&sub_lbl, false, false, 0);
        meta_row.pack_start(&text_col, true, true, 0);
        card_box.pack_start(&meta_row, false, false, 0);

        event_box.add(&card_box);

        {
            let card_c = card_box.clone();
            let area_c = preview_area.clone();
            let hov = Rc::clone(&hovered_flag);
            event_box.connect_enter_notify_event(move |_, _| {
                hov.set(true);
                card_c.style_context().add_class("hovered");
                area_c.queue_draw();
                Propagation::Proceed
            });
        }
        {
            let card_c = card_box.clone();
            let area_c = preview_area.clone();
            let hov = Rc::clone(&hovered_flag);
            event_box.connect_leave_notify_event(move |_, _| {
                hov.set(false);
                card_c.style_context().remove_class("hovered");
                area_c.queue_draw();
                Propagation::Proceed
            });
        }

        {
            let ui_weak = Rc::downgrade(ui_rc);
            event_box.connect_button_press_event(move |_, ev| {
                if ev.button() != 1 {
                    return Propagation::Proceed;
                }
                if let Some(u) = ui_weak.upgrade() {
                    let mut this = u.borrow_mut();
                    this.select_source(source_id);
                    if ev.event_type() == EventType::DoubleButtonPress {
                        this.confirm_and_close();
                    }
                }
                Propagation::Stop
            });
        }

        BuiltCard {
            source_id,
            event_box,
            card_box,
            preview_area,
            selected_flag,
        }
    }

    fn select_source(&mut self, source_id: usize) {
        self.state.select_id(source_id);
        let active_id = self.state.active_selected_id();
        let cards = match self.state.active_tab {
            SourceTab::Screens => &self.screens_cards,
            SourceTab::Windows => &self.windows_cards,
        };
        for card in cards {
            let sel = active_id == Some(card.source_id);
            card.selected_flag.set(sel);
            set_css_class(&card.card_box, "selected", sel);
            card.preview_area.queue_draw();
        }
        self.arrangement_area.queue_draw();
        self.sync_footer_and_buttons();
    }

    fn sync_footer_and_buttons(&self) {
        if let Some(summary) = self.state.selected_summary() {
            self.footer_status.set_text(&format!("Selected: {summary}"));
            self.share_btn.set_sensitive(true);
        } else {
            self.footer_status.set_text("No source selected");
            self.share_btn.set_sensitive(false);
        }
    }

    fn confirm_and_close(&mut self) {
        let Some(raw) = self.state.confirm_raw_line().map(str::to_string) else {
            return;
        };
        *self.confirmed_line.borrow_mut() = Some(raw);
        self.close_picker();
    }

    fn handle_key_press(&mut self, ev: &gtk::gdk::EventKey) -> KeyPressAction {
        let keyval = ev.keyval();
        let mods = ev.state();
        let ctrl = mods.contains(ModifierType::CONTROL_MASK);
        let search_focused = self.search_entry.has_focus();

        if keyval == keys::Escape {
            if self.state.active_tab == SourceTab::Windows && !self.state.search_query.is_empty() {
                return KeyPressAction::ClearSearch;
            }
            self.close_picker();
            return KeyPressAction::Done(Propagation::Stop);
        }

        if keyval == keys::Return || keyval == keys::KP_Enter {
            self.confirm_and_close();
            return KeyPressAction::Done(Propagation::Stop);
        }

        if ctrl
            && (keyval == keys::f || keyval == keys::F)
            && self.state.active_tab == SourceTab::Windows
        {
            self.search_revealed = true;
            self.sync_search_visibility();
            return KeyPressAction::FocusSearch;
        }

        if (keyval == keys::Tab || keyval == keys::ISO_Left_Tab)
            && self.state.sources.has_both_tabs()
        {
            let next = match self.state.active_tab {
                SourceTab::Screens => SourceTab::Windows,
                SourceTab::Windows => SourceTab::Screens,
            };
            self.switch_tab(next);
            return KeyPressAction::Done(Propagation::Stop);
        }

        let nav = match keyval {
            keys::Up => Some(GridNav::Up),
            keys::Down => Some(GridNav::Down),
            keys::Left if !search_focused => Some(GridNav::Left),
            keys::Right if !search_focused => Some(GridNav::Right),
            keys::Home if !search_focused => Some(GridNav::Home),
            keys::End if !search_focused => Some(GridNav::End),
            _ => None,
        };
        if let Some(dir) = nav {
            let cols = self.layout.tab(self.state.active_tab).columns;
            if let Some(next_id) = self.state.move_selection(dir, cols) {
                self.select_source(next_id);
            }
            return KeyPressAction::Done(Propagation::Stop);
        }

        if !search_focused
            && !ctrl
            && !mods.contains(ModifierType::MOD1_MASK)
            && self.state.active_tab == SourceTab::Windows
            && self.state.sources.windows.len() >= 2
        {
            if let Some(ch) = keyval.to_unicode() {
                if !ch.is_control() && !ch.is_whitespace() {
                    self.search_revealed = true;
                    self.sync_search_visibility();
                    let mut current = self.search_entry.text().to_string();
                    current.push(ch);
                    return KeyPressAction::SetSearchAndFocus(current);
                }
            }
        }

        KeyPressAction::Done(Propagation::Proceed)
    }
}

enum KeyPressAction {
    Done(Propagation),
    ClearSearch,
    FocusSearch,
    SetSearchAndFocus(String),
}

struct BuiltCard {
    source_id: usize,
    event_box: EventBox,
    card_box: GtkBox,
    preview_area: DrawingArea,
    selected_flag: Rc<Cell<bool>>,
}

impl BuiltCard {
    fn into_card_handle(self) -> CardHandle {
        CardHandle {
            source_id: self.source_id,
            card_box: self.card_box,
            preview_area: self.preview_area,
            selected_flag: self.selected_flag,
        }
    }
}

fn apply_backdrop_cutout(backdrop: &Window, window: &Window) {
    let bw = backdrop.allocated_width();
    let bh = backdrop.allocated_height();
    let ww = window.allocated_width();
    let wh = window.allocated_height();
    if bw <= 1 || bh <= 1 || ww <= 1 || wh <= 1 {
        return;
    }
    let cutout_x = ((bw - ww) / 2).max(0);
    let cutout_y = ((bh - wh) / 2).max(0);
    let region = cairo::Region::create_rectangle(&cairo::RectangleInt::new(0, 0, bw, bh));
    let _ = region.subtract_rectangle(&cairo::RectangleInt::new(cutout_x, cutout_y, ww, wh));
    backdrop.input_shape_combine_region(Some(&region));
}

fn apply_rgba_visual(window: &Window) {
    if let Some(screen) = gtk::prelude::WidgetExt::screen(window) {
        if let Some(visual) = screen.rgba_visual() {
            window.set_visual(Some(&visual));
        }
    }
}

fn build_tab_button(icon_name: &str, text: &str) -> Button {
    let btn = Button::new();
    btn.set_relief(ReliefStyle::None);
    btn.set_can_focus(false);
    btn.style_context().add_class("kanso-share-tab-btn");

    let row = GtkBox::new(Orientation::Horizontal, 6);
    let icon = Image::from_icon_name(Some(icon_name), IconSize::Menu);
    icon.set_pixel_size(15);
    let lbl = Label::new(Some(text));
    lbl.style_context().add_class("kanso-caption-strong");
    row.pack_start(&icon, false, false, 0);
    row.pack_start(&lbl, false, false, 0);
    btn.add(&row);
    btn
}

fn set_css_class(widget: &impl IsA<gtk::Widget>, class: &str, enabled: bool) {
    let ctx = widget.style_context();
    if enabled {
        ctx.add_class(class);
    } else {
        ctx.remove_class(class);
    }
}

fn active_monitor_workarea() -> (i32, i32) {
    if let Some(disp) = Display::default() {
        if let Some(mon) = disp.primary_monitor().or_else(|| disp.monitor(0)) {
            let geo = mon.workarea();
            if geo.width() > 0 && geo.height() > 0 {
                return (geo.width(), geo.height());
            }
        }
    }
    (1920, 1080)
}

fn lookup_accent_rgba(widget: &impl IsA<gtk::Widget>) -> (f64, f64, f64) {
    let ctx = widget.style_context();
    for name in ["kanso_accent", "accent_bg_color", "theme_selected_bg_color"] {
        if let Some(rgba) = ctx.lookup_color(name) {
            return (rgba.red(), rgba.green(), rgba.blue());
        }
    }
    (0.655, 0.545, 0.980)
}

fn lookup_token_rgba(
    widget: &impl IsA<gtk::Widget>,
    token: &str,
    fallback: (f64, f64, f64, f64),
) -> (f64, f64, f64, f64) {
    widget
        .style_context()
        .lookup_color(token)
        .map(|rgba| (rgba.red(), rgba.green(), rgba.blue(), rgba.alpha()))
        .unwrap_or(fallback)
}

fn cairo_rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.clamp(0.0, (w.min(h)) * 0.5);
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, pi * 0.5);
    cr.arc(x + r, y + h - r, r, pi * 0.5, pi);
    cr.arc(x + r, y + r, r, pi, 1.5 * pi);
    cr.close_path();
}

#[allow(clippy::too_many_arguments)]
fn draw_preview_surface(
    area: &DrawingArea,
    cr: &cairo::Context,
    source_id: usize,
    placeholder_icon: Option<&Pixbuf>,
    top_left_badge: Option<&str>,
    bottom_right_badge: Option<&str>,
    selected: bool,
    hovered: bool,
    is_light: bool,
    is_monitor: bool,
) {
    let w = f64::from(area.allocated_width()).max(1.0);
    let h = f64::from(area.allocated_height()).max(1.0);
    let radius = crate::style::current_preview_corner_radius();
    let (ar, ag, ab) = lookup_accent_rgba(area);

    let _ = cr.save();
    cairo_rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, radius);
    cr.clip();

    let backdrop = lookup_token_rgba(
        area,
        "kanso_bg_recessed",
        if is_light {
            (0.0, 0.0, 0.0, 0.04)
        } else {
            (0.0, 0.0, 0.0, 0.12)
        },
    );
    cr.set_source_rgba(backdrop.0, backdrop.1, backdrop.2, backdrop.3);
    let _ = cr.paint();

    if let Some(thumb) = capture::get_cached_thumb(source_id) {
        let tw = f64::from(thumb.width()).max(1.0);
        let th = f64::from(thumb.height()).max(1.0);
        let scale = (w / tw).min(h / th);
        let draw_w = tw * scale;
        let draw_h = th * scale;
        let ox = (w - draw_w) * 0.5;
        let oy = (h - draw_h) * 0.5;

        let _ = cr.save();
        cr.translate(ox, oy);
        cr.scale(scale, scale);
        let _ = cr.set_source_surface(&thumb, 0.0, 0.0);
        cr.source().set_filter(cairo::Filter::Bilinear);
        let _ = cr.paint();
        let _ = cr.restore();
    } else if let Some(pb) = placeholder_icon {
        let pw = f64::from(pb.width());
        let ph = f64::from(pb.height());
        let ox = (w - pw) * 0.5;
        let oy = (h - ph) * 0.5;
        gtk::gdk::prelude::GdkContextExt::set_source_pixbuf(cr, pb, ox, oy);
        let _ = cr.paint_with_alpha(0.92);
    } else {
        let bx = w * 0.32;
        let by = h * 0.28;
        let bw = w * 0.36;
        let bh = h * 0.44;
        cairo_rounded_rect(cr, bx, by, bw, bh, 6.0);
        if is_monitor {
            let active = lookup_token_rgba(area, "kanso_active", (ar, ag, ab, 0.22));
            cr.set_source_rgba(active.0, active.1, active.2, active.3);
        } else {
            let fill = lookup_token_rgba(
                area,
                "kanso_hover",
                if is_light {
                    (0.0, 0.0, 0.0, 0.08)
                } else {
                    (1.0, 1.0, 1.0, 0.09)
                },
            );
            cr.set_source_rgba(fill.0, fill.1, fill.2, fill.3);
        }
        let _ = cr.fill();
    }

    if let Some(badge) = top_left_badge {
        let selected_fg = lookup_token_rgba(
            area,
            "kanso_accent_fg",
            if is_light {
                (1.0, 1.0, 1.0, 1.0)
            } else {
                (0.08, 0.08, 0.08, 1.0)
            },
        );
        draw_pill_badge(
            area,
            cr,
            badge,
            8.0,
            8.0,
            false,
            if selected {
                (ar, ag, ab, 0.92)
            } else {
                (0.08, 0.08, 0.08, 0.78)
            },
            if selected {
                selected_fg
            } else {
                (0.96, 0.96, 0.96, 1.0)
            },
        );
    }

    if let Some(badge) = bottom_right_badge {
        draw_pill_badge(
            area,
            cr,
            badge,
            w - 8.0,
            h - 8.0,
            true,
            (0.06, 0.06, 0.06, 0.76),
            (0.94, 0.94, 0.94, 0.95),
        );
    }

    let _ = cr.restore();

    cairo_rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, radius);
    if selected {
        cr.set_source_rgba(ar, ag, ab, 0.85);
        cr.set_line_width(1.5);
    } else if hovered {
        let b = lookup_token_rgba(
            area,
            "kanso_border_hi",
            if is_light {
                (0.0, 0.0, 0.0, 0.26)
            } else {
                (1.0, 1.0, 1.0, 0.18)
            },
        );
        cr.set_source_rgba(b.0, b.1, b.2, b.3);
        cr.set_line_width(1.0);
    } else {
        let b = lookup_token_rgba(
            area,
            "kanso_border",
            if is_light {
                (0.0, 0.0, 0.0, 0.16)
            } else {
                (1.0, 1.0, 1.0, 0.11)
            },
        );
        cr.set_source_rgba(b.0, b.1, b.2, b.3);
        cr.set_line_width(1.0);
    }
    let _ = cr.stroke();
}

#[allow(clippy::too_many_arguments)]
fn draw_pill_badge(
    area: &DrawingArea,
    cr: &cairo::Context,
    text: &str,
    anchor_x: f64,
    anchor_y: f64,
    align_bottom_right: bool,
    bg_rgba: (f64, f64, f64, f64),
    fg_rgba: (f64, f64, f64, f64),
) {
    let layout = area.create_pango_layout(Some(text));
    let mut font = area.pango_context().font_description().unwrap_or_default();
    let base_sz = if font.size() > 0 {
        font.size()
    } else {
        10 * pango::SCALE
    };
    font.set_size(((f64::from(base_sz) * 0.78).round() as i32).max(7 * pango::SCALE));
    font.set_weight(pango::Weight::Bold);
    layout.set_font_description(Some(&font));

    let (tw, th) = layout.pixel_size();
    let pad_x = 7.0;
    let pad_y = 3.0;
    let pill_w = f64::from(tw) + pad_x * 2.0;
    let pill_h = f64::from(th) + pad_y * 2.0;
    let x = if align_bottom_right {
        anchor_x - pill_w
    } else {
        anchor_x
    };
    let y = if align_bottom_right {
        anchor_y - pill_h
    } else {
        anchor_y
    };

    cairo_rounded_rect(cr, x, y, pill_w, pill_h, 6.0);
    cr.set_source_rgba(bg_rgba.0, bg_rgba.1, bg_rgba.2, bg_rgba.3);
    let _ = cr.fill();

    apply_layout_rgba(&layout, fg_rgba);
    gtk::render_layout(&area.style_context(), cr, x + pad_x, y + pad_y, &layout);
}

fn apply_layout_rgba(layout: &pango::Layout, rgba: (f64, f64, f64, f64)) {
    let attrs = pango::AttrList::new();
    let r = (rgba.0.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let g = (rgba.1.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let b = (rgba.2.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let a = (rgba.3.clamp(0.0, 1.0) * 65535.0).round() as u16;
    attrs.insert(pango::AttrColor::new_foreground(r, g, b));
    attrs.insert(pango::AttrInt::new_foreground_alpha(a));
    layout.set_attributes(Some(&attrs));
}

fn draw_arrangement_diagram(
    area: &DrawingArea,
    cr: &cairo::Context,
    rects: &[ArrangementRect],
    selected_id: Option<usize>,
    hovered_id: Option<usize>,
    is_light: bool,
) {
    let (ar, ag, ab) = lookup_accent_rgba(area);
    let active_fill = lookup_token_rgba(area, "kanso_active", (ar, ag, ab, 0.24));
    let hover_fill = lookup_token_rgba(
        area,
        "kanso_hover",
        if is_light {
            (0.0, 0.0, 0.0, 0.08)
        } else {
            (1.0, 1.0, 1.0, 0.09)
        },
    );
    let base_fill = lookup_token_rgba(
        area,
        "kanso_control_bg",
        if is_light {
            (0.0, 0.0, 0.0, 0.045)
        } else {
            (1.0, 1.0, 1.0, 0.045)
        },
    );
    let hover_border = lookup_token_rgba(
        area,
        "kanso_border_hi",
        if is_light {
            (0.0, 0.0, 0.0, 0.26)
        } else {
            (1.0, 1.0, 1.0, 0.18)
        },
    );
    let base_border = lookup_token_rgba(
        area,
        "kanso_border",
        if is_light {
            (0.0, 0.0, 0.0, 0.16)
        } else {
            (1.0, 1.0, 1.0, 0.11)
        },
    );
    let num_rgba = lookup_token_rgba(
        area,
        "kanso_fg",
        if is_light {
            (0.09, 0.09, 0.09, 1.0)
        } else {
            (0.95, 0.95, 0.95, 1.0)
        },
    );
    let conn_rgba = lookup_token_rgba(
        area,
        "kanso_fg_muted",
        if is_light {
            (0.28, 0.28, 0.28, 1.0)
        } else {
            (0.65, 0.65, 0.65, 1.0)
        },
    );

    for r in rects {
        let is_sel = selected_id == Some(r.monitor_id);
        let is_hov = hovered_id == Some(r.monitor_id);

        cairo_rounded_rect(cr, r.x, r.y, r.w, r.h, 7.0);
        if is_sel {
            cr.set_source_rgba(active_fill.0, active_fill.1, active_fill.2, active_fill.3);
        } else if is_hov {
            cr.set_source_rgba(hover_fill.0, hover_fill.1, hover_fill.2, hover_fill.3);
        } else {
            cr.set_source_rgba(base_fill.0, base_fill.1, base_fill.2, base_fill.3);
        }
        let _ = cr.fill_preserve();

        if is_sel {
            cr.set_source_rgba(ar, ag, ab, 0.95);
            cr.set_line_width(1.75);
        } else if is_hov {
            cr.set_source_rgba(
                hover_border.0,
                hover_border.1,
                hover_border.2,
                hover_border.3,
            );
            cr.set_line_width(1.2);
        } else {
            cr.set_source_rgba(base_border.0, base_border.1, base_border.2, base_border.3);
            cr.set_line_width(1.0);
        }
        let _ = cr.stroke();

        let num_text = format!("{}", r.display_number);
        let num_layout = area.create_pango_layout(Some(&num_text));
        let mut num_font = area.pango_context().font_description().unwrap_or_default();
        let base_sz = if num_font.size() > 0 {
            num_font.size()
        } else {
            10 * pango::SCALE
        };
        num_font.set_size(((f64::from(base_sz) * 1.1).round() as i32).max(10 * pango::SCALE));
        num_font.set_weight(pango::Weight::Bold);
        num_layout.set_font_description(Some(&num_font));

        let (nw, nh) = num_layout.pixel_size();
        let show_conn = r.h >= 44.0 && r.w >= 64.0;
        let conn_layout = area.create_pango_layout(Some(&r.connector));
        let mut conn_font = area.pango_context().font_description().unwrap_or_default();
        conn_font.set_size(((f64::from(base_sz) * 0.74).round() as i32).max(7 * pango::SCALE));
        conn_layout.set_font_description(Some(&conn_font));
        let (cw, ch) = conn_layout.pixel_size();

        let total_h = if show_conn {
            f64::from(nh + ch + 1)
        } else {
            f64::from(nh)
        };
        let start_y = r.y + (r.h - total_h) * 0.5;

        apply_layout_rgba(&num_layout, num_rgba);
        gtk::render_layout(
            &area.style_context(),
            cr,
            r.x + (r.w - f64::from(nw)) * 0.5,
            start_y,
            &num_layout,
        );

        if show_conn {
            apply_layout_rgba(&conn_layout, conn_rgba);
            gtk::render_layout(
                &area.style_context(),
                cr,
                r.x + (r.w - f64::from(cw)) * 0.5,
                start_y + f64::from(nh) + 1.0,
                &conn_layout,
            );
        }
    }
}
