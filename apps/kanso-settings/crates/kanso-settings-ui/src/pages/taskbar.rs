use crate::pages::{
    make_page_scaffold_with_undo, make_section, make_setting_row, schedule_refocus_own_window,
    BuiltPage, DropdownButton, EditableSlider, PageUndoHandle,
};
use gtk::glib::{self, SourceId};
use gtk::prelude::*;
use gtk::{Align, Box as GtkBox, Button, IconSize, Image, Label, Orientation, Switch};
use kanso_settings_core::fonts::load_font_config;
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::taskbar::{
    apply_taskbar_config, load_taskbar_config, restart_sfwbar, TaskbarConfig, TaskbarEdge,
    TaskbarLayer, TaskbarMonitorMode, TaskbarOverflowMode, TASKBAR_MAX_THICKNESS_PX,
    TASKBAR_MIN_THICKNESS_PX,
};
use kanso_settings_core::tray_icons::TrayIcons;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

mod tray;

#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskbarPageSettings {
    locked: bool,
    edge: TaskbarEdge,
    monitor_mode: TaskbarMonitorMode,
    layer: TaskbarLayer,
    overflow_mode: TaskbarOverflowMode,
    thickness_px: i32,
    size_percent: i32,
    margin_px: i32,
    auto_hide_ms: i32,
    font_size_px: i32,
    font_family: String,

    group_windows: bool,
    show_labels: bool,
    filter_workspace: bool,
    app_spacing_px: i32,
    show_tooltips: bool,
    preview_width_px: i32,

    show_start_button: bool,
    show_workspace_switcher: bool,
    workspace_scroll_wrap: bool,
    show_tray: bool,
    tray_icons: TrayIcons,
    show_audio_button: bool,
    show_keyboard_layout: bool,
    show_notifications_button: bool,
    show_clock: bool,
    show_show_desktop: bool,
}

impl TaskbarPageSettings {
    fn load(paths: &KansoPaths) -> Self {
        let mut page = Self::from_taskbar(&load_taskbar_config(paths));
        page.tray_icons = TrayIcons::load(paths).unwrap_or_default();
        page
    }

    fn from_taskbar(cfg: &TaskbarConfig) -> Self {
        Self {
            locked: cfg.locked,
            edge: cfg.edge,
            monitor_mode: cfg.monitor_mode,
            layer: cfg.layer,
            overflow_mode: cfg.overflow_mode,
            thickness_px: cfg.thickness_px,
            size_percent: cfg.size_percent,
            margin_px: cfg.margin_px,
            auto_hide_ms: cfg.auto_hide_ms,
            font_size_px: cfg.font_size_px,
            font_family: cfg.font_family.clone(),
            group_windows: cfg.group_windows,
            show_labels: cfg.show_labels,
            filter_workspace: cfg.filter_workspace,
            app_spacing_px: cfg.app_spacing_px,
            show_tooltips: cfg.show_tooltips,
            preview_width_px: cfg.preview_width_px,
            show_start_button: cfg.show_start_button,
            show_workspace_switcher: cfg.show_workspace_switcher,
            workspace_scroll_wrap: cfg.workspace_scroll_wrap,
            show_tray: cfg.show_tray,
            tray_icons: TrayIcons::default(),
            show_audio_button: cfg.show_audio_button,
            show_keyboard_layout: cfg.show_keyboard_layout,
            show_notifications_button: cfg.show_notifications_button,
            show_clock: cfg.show_clock,
            show_show_desktop: cfg.show_show_desktop,
        }
    }

    fn apply_into(&self, cfg: &mut TaskbarConfig) {
        cfg.locked = self.locked;
        cfg.edge = self.edge;
        cfg.monitor_mode = self.monitor_mode;
        cfg.layer = self.layer;
        cfg.overflow_mode = self.overflow_mode;
        cfg.thickness_px = self.thickness_px;
        cfg.size_percent = self.size_percent;
        cfg.margin_px = self.margin_px;
        cfg.auto_hide_ms = self.auto_hide_ms;
        cfg.font_size_px = self.font_size_px;
        cfg.font_family = self.font_family.clone();
        cfg.group_windows = self.group_windows;
        cfg.show_labels = self.show_labels;
        cfg.filter_workspace = self.filter_workspace;
        cfg.app_spacing_px = self.app_spacing_px;
        cfg.show_tooltips = self.show_tooltips;
        cfg.preview_width_px = self.preview_width_px;
        cfg.show_start_button = self.show_start_button;
        cfg.show_workspace_switcher = self.show_workspace_switcher;
        cfg.workspace_scroll_wrap = self.workspace_scroll_wrap;
        cfg.show_tray = self.show_tray;
        cfg.show_audio_button = self.show_audio_button;
        cfg.show_keyboard_layout = self.show_keyboard_layout;
        cfg.show_notifications_button = self.show_notifications_button;
        cfg.show_clock = self.show_clock;
        cfg.show_show_desktop = self.show_show_desktop;
    }
}

fn persist_taskbar_settings(paths: &KansoPaths, bar: &TaskbarPageSettings) -> Result<(), String> {
    let mut cfg = load_taskbar_config(paths);
    bar.apply_into(&mut cfg);
    apply_taskbar_config(paths, &cfg, false)
        .map(|_| {
            crate::window::mark_page_dirty("time");
            crate::window::mark_page_dirty("workspaces");
        })
        .map_err(|err| err.to_string())
}

struct TaskbarHandles {
    locked: Switch,
    edge_dd: DropdownButton,
    monitor_dd: DropdownButton,
    layer_dd: DropdownButton,
    overflow_dd: DropdownButton,
    thickness: EditableSlider,
    size_pct: EditableSlider,
    margin: EditableSlider,
    auto_hide: EditableSlider,
    font_size: EditableSlider,

    group_windows: Switch,
    show_labels: Switch,
    filter_workspace: Switch,
    app_spacing: EditableSlider,
    show_tooltips: Switch,
    preview_width: EditableSlider,

    show_start: Switch,
    show_workspace_switcher: Switch,
    workspace_scroll_wrap: Switch,
    show_tray: Switch,
    tray: Rc<tray::Section>,
    show_audio: Switch,
    show_keyboard_layout: Switch,
    show_notifications: Switch,
    show_clock: Switch,
    show_desktop: Switch,
}

pub fn build_taskbar_page(paths: KansoPaths) -> BuiltPage {
    let (container, scrolled, body, footer) = make_page_scaffold_with_undo(
        "Taskbar",
        &[
            ("Position and layout", "taskbar#layout"),
            ("Window list", "taskbar#window-list"),
            ("Modules", "taskbar#modules"),
            ("Clock", "taskbar#clock"),
            ("Tray icons", "taskbar#tray-icons"),
        ],
        "The taskbar updates automatically.",
    );

    let state = Rc::new(RefCell::new(TaskbarPageSettings::load(&paths)));
    let history = Rc::new(RefCell::new(UndoStack::new(state.borrow().clone())));
    let suppress = Rc::new(Cell::new(false));
    let pending_apply: Rc<RefCell<Option<SourceId>>> = Rc::new(RefCell::new(None));
    let pending_history: Rc<RefCell<Option<SourceId>>> = Rc::new(RefCell::new(None));

    let refresh_undo_buttons: Rc<dyn Fn()> = {
        let state = state.clone();
        let history = history.clone();
        let footer = footer.clone();
        Rc::new(move || {
            let cur = state.borrow().clone();
            let h = history.borrow();
            let dirty = *h.current() != cur;
            footer.update_sensitivity(h.can_undo() || dirty, h.can_redo() && !dirty);
        })
    };

    let record_history_now: Rc<dyn Fn()> = {
        let state = state.clone();
        let history = history.clone();
        let pending_history = pending_history.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_history.borrow_mut().take() {
                id.remove();
            }
            history.borrow_mut().record(state.borrow().clone());
            refresh_undo_buttons();
        })
    };

    // Immediate sfwbar writer + live restart (used on slider release and switch/dropdown changes)
    let apply_live_now: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let state = state.clone();
        let pending_apply = pending_apply.clone();
        let footer = footer.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
            let bar = state.borrow().clone();
            match persist_taskbar_settings(&paths, &bar) {
                Ok(_) => {
                    schedule_refocus_own_window();
                    footer.set_status_ok("Applied live to sfwbar.");
                }
                Err(err) => {
                    footer.set_status_warn(&format!("Failed to update sfwbar: {err}"));
                }
            }
        })
    };

    // Debounced sfwbar writer + live restart for switches/dropdowns
    let schedule_live_apply: Rc<dyn Fn()> = {
        let apply_live_now = apply_live_now.clone();
        let pending_apply = pending_apply.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
            let apply_live_now = apply_live_now.clone();
            let pending_apply_inner = pending_apply.clone();
            let source_id = glib::timeout_add_local_once(Duration::from_millis(220), move || {
                pending_apply_inner.borrow_mut().take();
                apply_live_now();
            });
            *pending_apply.borrow_mut() = Some(source_id);
        })
    };

    let initial = state.borrow().clone();

    // ── Position & Layout ───────────────────────────────────────────
    let layout_card = make_section("Position and layout", None);

    let locked = add_switch_row(
        &layout_card,
        "Lock Taskbar",
        "Lock position and size. Unlock to drag the taskbar to another screen edge or resize its border.",
        initial.locked,
    );

    let (edge_row, edge_ctrl) = make_setting_row("Screen Edge", "");
    let edge_dd = DropdownButton::new(
        &[
            TaskbarEdge::Bottom.label(),
            TaskbarEdge::Top.label(),
            TaskbarEdge::Left.label(),
            TaskbarEdge::Right.label(),
        ],
        initial.edge.label(),
    );
    edge_ctrl.pack_start(&edge_dd.button, false, false, 0);
    layout_card.pack_start(&edge_row, false, false, 0);

    let (mon_row, mon_ctrl) = make_setting_row("Monitors", "");
    let monitor_dd = DropdownButton::new(
        &[
            TaskbarMonitorMode::AllMonitors.label(),
            TaskbarMonitorMode::PrimaryOnly.label(),
        ],
        initial.monitor_mode.label(),
    );
    mon_ctrl.pack_start(&monitor_dd.button, false, false, 0);
    layout_card.pack_start(&mon_row, false, false, 0);

    let (layer_row, layer_ctrl) = make_setting_row("Layer", "");
    let layer_dd = DropdownButton::new(
        &[
            TaskbarLayer::Top.label(),
            TaskbarLayer::Bottom.label(),
            TaskbarLayer::Overlay.label(),
        ],
        initial.layer.label(),
    );
    layer_ctrl.pack_start(&layer_dd.button, false, false, 0);
    layout_card.pack_start(&layer_row, false, false, 0);

    let (overflow_row, overflow_ctrl) = make_setting_row(
        "Hide on Overflow",
        "Choose what moves first when space runs out. Tray icons move to the drawer and taskbar apps move to the overflow menu.",
    );
    let overflow_dd = DropdownButton::new(
        &[
            TaskbarOverflowMode::Tray.label(),
            TaskbarOverflowMode::Apps.label(),
        ],
        initial.overflow_mode.label(),
    );
    overflow_ctrl.pack_start(&overflow_dd.button, false, false, 0);
    layout_card.pack_start(&overflow_row, false, false, 0);

    let defaults = TaskbarConfig::default();
    let thickness = EditableSlider::add_row(
        &layout_card,
        "Thickness",
        "",
        TASKBAR_MIN_THICKNESS_PX as f64,
        TASKBAR_MAX_THICKNESS_PX as f64,
        1.0,
        initial.thickness_px as f64,
        1.0,
        0,
        Some("px"),
    )
    .with_default(defaults.thickness_px as f64);
    let size_pct = EditableSlider::add_row(
        &layout_card,
        "Bar Length",
        "",
        30.0,
        100.0,
        1.0,
        initial.size_percent as f64,
        1.0,
        0,
        Some("%"),
    )
    .with_default(defaults.size_percent as f64);
    let margin = EditableSlider::add_row(
        &layout_card,
        "Outer Margin",
        "",
        0.0,
        24.0,
        1.0,
        initial.margin_px as f64,
        1.0,
        0,
        Some("px"),
    )
    .with_default(defaults.margin_px as f64);
    let auto_hide = EditableSlider::add_row(
        &layout_card,
        "Auto-Hide Delay",
        "Delay before hiding when pointer leaves (0 ms keeps taskbar always visible).",
        0.0,
        5000.0,
        100.0,
        initial.auto_hide_ms as f64,
        1.0,
        0,
        Some("ms"),
    )
    .with_default(defaults.auto_hide_ms as f64);
    let font_size = EditableSlider::add_row(
        &layout_card,
        "Bar Font Size",
        "Base size at 10 pt system font (scales dynamically with system UI font size).",
        10.0,
        18.0,
        1.0,
        initial.font_size_px as f64,
        1.0,
        0,
        Some("px"),
    )
    .with_default(defaults.font_size_px as f64);
    body.pack_start(&layout_card, false, false, 0);

    // ── Window List ─────────────────────────────────────────────────
    let list_card = make_section("Window list", None);
    let group_windows = add_switch_row(
        &list_card,
        "Window Grouping",
        "Combine open windows of the same app into a single taskbar button.",
        initial.group_windows,
    );
    let show_labels = add_switch_row(&list_card, "Show Window Titles", "", initial.show_labels);
    let filter_workspace = add_switch_row(
        &list_card,
        "Current Workspace Only",
        "Show only windows from the active workspace.",
        initial.filter_workspace,
    );
    let app_spacing = EditableSlider::add_row(
        &list_card,
        "App Spacing",
        "Gap between app buttons on the taskbar (default 2 px).",
        0.0,
        10.0,
        1.0,
        initial.app_spacing_px as f64,
        1.0,
        0,
        Some("px"),
    )
    .with_default(defaults.app_spacing_px as f64);
    let show_tooltips = add_switch_row(
        &list_card,
        "Show Hover Previews",
        "Show live graphical window preview cards when hovering taskbar icons.",
        initial.show_tooltips,
    );
    let preview_width = EditableSlider::add_row(
        &list_card,
        "Hover Preview Size",
        "Width of live hover window preview cards (default 200 px).",
        120.0,
        480.0,
        10.0,
        initial.preview_width_px as f64,
        1.0,
        0,
        Some("px"),
    )
    .with_default(defaults.preview_width_px as f64);
    body.pack_start(&list_card, false, false, 0);

    // ── Bar Modules ─────────────────────────────────────────────────
    let mod_card = make_section("Modules", None);
    let show_start = add_switch_row(
        &mod_card,
        "App Launcher Button",
        "",
        initial.show_start_button,
    );
    let show_workspace_switcher = add_switch_row(
        &mod_card,
        "Workspace Switcher",
        "Scroll to switch workspaces or click to open a schematic layout grid.",
        initial.show_workspace_switcher,
    );
    let workspace_scroll_wrap = add_switch_row(
        &mod_card,
        "Wrap Workspace Scroll",
        "Cycle between the last and first workspace when scrolling on the workspace switcher.",
        initial.workspace_scroll_wrap,
    );
    workspace_scroll_wrap.set_sensitive(initial.show_workspace_switcher);
    let show_tray = add_switch_row(&mod_card, "System Tray", "", initial.show_tray);
    let show_audio = add_switch_row(
        &mod_card,
        "Audio Mixer Button",
        "",
        initial.show_audio_button,
    );
    let show_keyboard_layout = add_switch_row(
        &mod_card,
        "Keyboard Layout Indicator",
        "",
        initial.show_keyboard_layout,
    );
    let show_clock = add_switch_row(&mod_card, "Clock & Calendar", "", initial.show_clock);

    // Shortcut directly under the time widget toggle to open the dedicated Time & Date page.
    let time_link_row = GtkBox::new(Orientation::Horizontal, 8);
    time_link_row.set_hexpand(true);
    time_link_row.set_margin_bottom(2);

    let open_time_btn = Button::new();
    open_time_btn.set_halign(Align::Start);
    open_time_btn.set_valign(Align::Center);
    kanso_ui::set_action(&open_time_btn, kanso_ui::Action::Secondary);
    let open_time_box = GtkBox::new(Orientation::Horizontal, 6);
    let open_time_icon =
        Image::from_icon_name(Some("preferences-system-time-symbolic"), IconSize::Menu);
    open_time_icon.set_pixel_size(14);
    let open_time_lbl = Label::new(Some("Time & Date Settings"));
    let open_time_arrow = Image::from_icon_name(Some("go-next-symbolic"), IconSize::Menu);
    open_time_arrow.set_pixel_size(14);
    open_time_box.pack_start(&open_time_icon, false, false, 0);
    open_time_box.pack_start(&open_time_lbl, false, false, 0);
    open_time_box.pack_start(&open_time_arrow, false, false, 0);
    open_time_btn.add(&open_time_box);
    open_time_btn.connect_clicked(|_| {
        crate::window::navigate_to_page("time");
    });

    time_link_row.pack_start(&open_time_btn, false, false, 0);
    mod_card.pack_start(&time_link_row, false, false, 0);

    let show_notifications = add_switch_row(
        &mod_card,
        "Notifications Button",
        "",
        initial.show_notifications_button,
    );

    let notif_link_row = GtkBox::new(Orientation::Horizontal, 8);
    notif_link_row.set_hexpand(true);
    notif_link_row.set_margin_bottom(2);

    let open_notif_btn = Button::new();
    open_notif_btn.set_halign(Align::Start);
    open_notif_btn.set_valign(Align::Center);
    kanso_ui::set_action(&open_notif_btn, kanso_ui::Action::Secondary);
    let open_notif_box = GtkBox::new(Orientation::Horizontal, 6);
    let open_notif_icon = Image::from_icon_name(
        Some("preferences-system-notifications-symbolic"),
        IconSize::Menu,
    );
    open_notif_icon.set_pixel_size(14);
    let open_notif_lbl = Label::new(Some("Notification Settings"));
    let open_notif_arrow = Image::from_icon_name(Some("go-next-symbolic"), IconSize::Menu);
    open_notif_arrow.set_pixel_size(14);
    open_notif_box.pack_start(&open_notif_icon, false, false, 0);
    open_notif_box.pack_start(&open_notif_lbl, false, false, 0);
    open_notif_box.pack_start(&open_notif_arrow, false, false, 0);
    open_notif_btn.add(&open_notif_box);
    open_notif_btn.connect_clicked(|_| {
        crate::window::navigate_to_page("notifications");
    });

    notif_link_row.pack_start(&open_notif_btn, false, false, 0);
    mod_card.pack_start(&notif_link_row, false, false, 0);

    let show_desktop = add_switch_row(
        &mod_card,
        "Show Desktop Corner",
        "",
        initial.show_show_desktop,
    );
    body.pack_start(&mod_card, false, false, 0);

    let tray = tray::Section::new(&paths, &state, &footer, &record_history_now);
    body.pack_start(&tray.card, false, false, 0);

    // ── Bottom Actions ──────────────────────────────────────────────────────
    let bottom_actions = GtkBox::new(Orientation::Horizontal, 8);
    let btn_restart = kanso_ui::button("Restart Taskbar", kanso_ui::Action::Secondary);
    let btn_reset = kanso_ui::button("Reset to Default", kanso_ui::Action::Secondary);
    bottom_actions.pack_end(&btn_reset, false, false, 0);
    bottom_actions.pack_end(&btn_restart, false, false, 0);
    body.pack_start(&bottom_actions, false, false, 4);

    let handles = Rc::new(TaskbarHandles {
        locked,
        edge_dd,
        monitor_dd,
        layer_dd,
        overflow_dd,
        thickness,
        size_pct,
        margin,
        auto_hide,
        font_size,
        group_windows,
        show_labels,
        filter_workspace,
        app_spacing,
        show_tooltips,
        preview_width,
        show_start,
        show_workspace_switcher,
        workspace_scroll_wrap,
        show_tray,
        tray,
        show_audio,
        show_keyboard_layout,
        show_notifications,
        show_clock,
        show_desktop,
    });

    type RestoreTaskbarFn = Rc<dyn Fn(TaskbarPageSettings, &str) -> bool>;
    let restore_taskbar: RestoreTaskbarFn = {
        let paths = paths.clone();
        let state = state.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let footer = footer.clone();
        let pending_apply = pending_apply.clone();
        Rc::new(move |target: TaskbarPageSettings, msg: &str| {
            let mut current = state.borrow().clone();
            if let Err(err) = target.tray_icons.apply(&paths, &current.tray_icons) {
                footer.set_status_warn(&format!("Could not update tray icons: {err}"));
                return false;
            }
            // Tray preferences reload in place. Only restart for a bar change.
            current.tray_icons = target.tray_icons.clone();
            let pending = pending_apply.borrow_mut().take();
            if current != target || pending.is_some() {
                if let Some(id) = pending {
                    id.remove();
                }
                if let Err(err) = persist_taskbar_settings(&paths, &target) {
                    footer.set_status_warn(&format!("Failed to update sfwbar: {err}"));
                    return false;
                }
                schedule_refocus_own_window();
            }
            *state.borrow_mut() = target.clone();
            sync_widgets(&handles, &target, &suppress);
            footer.set_status_ok(msg);
            true
        })
    };

    let do_undo: Rc<dyn Fn() -> bool> = {
        let state = state.clone();
        let history = history.clone();
        let pending_history = pending_history.clone();
        let restore_taskbar = restore_taskbar.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_history.borrow_mut().take() {
                id.remove();
            }
            let current = state.borrow().clone();
            let target = {
                let mut h = history.borrow_mut();
                if *h.current() != current {
                    h.record(current);
                }
                h.undo()
            };
            let applied = target.is_some_and(|cfg| {
                let restored = restore_taskbar(cfg, "Undid last Taskbar change.");
                if !restored {
                    history.borrow_mut().redo();
                }
                restored
            });
            refresh_undo_buttons();
            applied
        })
    };

    let do_redo: Rc<dyn Fn() -> bool> = {
        let history = history.clone();
        let pending_history = pending_history.clone();
        let restore_taskbar = restore_taskbar.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_history.borrow_mut().take() {
                id.remove();
            }
            let target = history.borrow_mut().redo();
            let applied = target.is_some_and(|cfg| {
                let restored = restore_taskbar(cfg, "Redid Taskbar change.");
                if !restored {
                    history.borrow_mut().undo();
                }
                restored
            });
            refresh_undo_buttons();
            applied
        })
    };

    let do_reset_history: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let state = state.clone();
        let history = history.clone();
        let pending_apply = pending_apply.clone();
        let pending_history = pending_history.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
                let bar = state.borrow().clone();
                let _ = persist_taskbar_settings(&paths, &bar);
            }
            if let Some(id) = pending_history.borrow_mut().take() {
                id.remove();
            }
            history.borrow_mut().reset(state.borrow().clone());
            refresh_undo_buttons();
        })
    };

    {
        let do_undo = do_undo.clone();
        footer.undo_btn.connect_clicked(move |_| {
            do_undo();
        });
    }
    {
        let do_redo = do_redo.clone();
        footer.redo_btn.connect_clicked(move |_| {
            do_redo();
        });
    }

    // Wire dropdowns
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        handles.edge_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            if let Some(&edge) = TaskbarEdge::ALL.get(idx) {
                state.borrow_mut().edge = edge;
                schedule();
                record();
            }
        });
    }
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        handles.monitor_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            if let Some(&mode) = TaskbarMonitorMode::ALL.get(idx) {
                state.borrow_mut().monitor_mode = mode;
                schedule();
                record();
            }
        });
    }
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        handles.layer_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            if let Some(&layer) = TaskbarLayer::ALL.get(idx) {
                state.borrow_mut().layer = layer;
                schedule();
                record();
            }
        });
    }
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        handles.overflow_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            if let Some(&mode) = TaskbarOverflowMode::ALL.get(idx) {
                state.borrow_mut().overflow_mode = mode;
                schedule();
                record();
            }
        });
    }

    // Wire sliders (apply & restart sfwbar ONLY on release / text commit — never mid-drag)
    wire_slider(
        &handles.thickness,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.thickness_px = v.round() as i32,
    );
    wire_slider(
        &handles.size_pct,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.size_percent = v.round() as i32,
    );
    wire_slider(
        &handles.margin,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.margin_px = v.round() as i32,
    );
    wire_slider(
        &handles.auto_hide,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.auto_hide_ms = v.round() as i32,
    );
    wire_slider(
        &handles.font_size,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.font_size_px = v.round() as i32,
    );
    wire_slider(
        &handles.app_spacing,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.app_spacing_px = v.round() as i32,
    );
    wire_slider(
        &handles.preview_width,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.preview_width_px = v.round() as i32,
    );

    // Wire switches
    wire_switch(
        &handles.locked,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.locked = b,
    );
    wire_switch(
        &handles.group_windows,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.group_windows = b,
    );
    wire_switch(
        &handles.show_labels,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_labels = b,
    );
    wire_switch(
        &handles.filter_workspace,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.filter_workspace = b,
    );
    wire_switch(
        &handles.show_tooltips,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_tooltips = b,
    );
    wire_switch(
        &handles.show_start,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_start_button = b,
    );
    {
        let wrap_sw = handles.workspace_scroll_wrap.clone();
        wire_switch(
            &handles.show_workspace_switcher,
            &state,
            &suppress,
            &schedule_live_apply,
            &record_history_now,
            move |c, b| {
                c.show_workspace_switcher = b;
                wrap_sw.set_sensitive(b);
            },
        );
    }
    wire_switch(
        &handles.workspace_scroll_wrap,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.workspace_scroll_wrap = b,
    );
    wire_switch(
        &handles.show_tray,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_tray = b,
    );
    wire_switch(
        &handles.show_audio,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_audio_button = b,
    );
    wire_switch(
        &handles.show_keyboard_layout,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_keyboard_layout = b,
    );
    wire_switch(
        &handles.show_notifications,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_notifications_button = b,
    );
    wire_switch(
        &handles.show_clock,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_clock = b,
    );
    wire_switch(
        &handles.show_desktop,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_show_desktop = b,
    );

    // Wire Restart Taskbar
    {
        let footer = footer.clone();
        btn_restart.connect_clicked(move |_| match restart_sfwbar() {
            Ok(_) => {
                schedule_refocus_own_window();
                footer.set_status_ok("Restarted sfwbar taskbar.");
            }
            Err(err) => footer.set_status_warn(&format!("Failed to restart sfwbar: {err}")),
        });
    }

    // Wire Reset to Default
    {
        let paths = paths.clone();
        let handles = handles.clone();
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        let footer = footer.clone();
        btn_reset.connect_clicked(move |_| {
            let mut defaults = TaskbarPageSettings::from_taskbar(&TaskbarConfig::default());
            let ui_font = load_font_config(&paths).ui_family;
            if !ui_font.trim().is_empty() {
                defaults.font_family = ui_font;
            }
            if let Err(err) = defaults
                .tray_icons
                .apply(&paths, &state.borrow().tray_icons)
            {
                footer.set_status_warn(&format!("Could not reset tray icons: {err}"));
                return;
            }
            *state.borrow_mut() = defaults.clone();
            sync_widgets(&handles, &defaults, &suppress);
            schedule();
            record();
            footer.set_status_ok("Reset Taskbar to Kanso defaults.");
        });
    }

    let do_reload: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let state = state.clone();
        let history = history.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let pending_apply = pending_apply.clone();
        let pending_history = pending_history.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
            if let Some(id) = pending_history.borrow_mut().take() {
                id.remove();
            }
            let reloaded = TaskbarPageSettings::load(&paths);
            *state.borrow_mut() = reloaded.clone();
            sync_widgets(&handles, &reloaded, &suppress);
            history.borrow_mut().reset(reloaded);
            refresh_undo_buttons();
        })
    };

    let undo_handle = PageUndoHandle::new(
        move || do_undo(),
        move || do_redo(),
        move || do_reset_history(),
    );
    BuiltPage {
        root: container.upcast(),
        scroller: scrolled,
        undo: Some(undo_handle),
        reload: Some(do_reload),
        anchors: Default::default(),
    }
    .with_anchor("layout", &layout_card)
    .with_anchor("window-list", &list_card)
    .with_anchor("modules", &mod_card)
    .with_anchor("clock", &time_link_row)
    .with_anchor("tray-icons", &handles.tray.card)
}

fn add_switch_row(card: &GtkBox, title: &str, description: &str, initial: bool) -> Switch {
    let (row, ctrl) = make_setting_row(title, description);
    let sw = kanso_ui::settings::toggle(initial);
    ctrl.pack_start(&sw, false, false, 0);
    card.pack_start(&row, false, false, 0);
    sw
}

fn wire_slider<M>(
    slider: &EditableSlider,
    state: &Rc<RefCell<TaskbarPageSettings>>,
    suppress: &Rc<Cell<bool>>,
    apply_on_commit: &Rc<dyn Fn()>,
    record_history: &Rc<dyn Fn()>,
    mutate: M,
) where
    M: Fn(&mut TaskbarPageSettings, f64) + 'static,
{
    let state = state.clone();
    let suppress = suppress.clone();
    let apply_on_commit = apply_on_commit.clone();
    let record_history = record_history.clone();
    slider.connect_committed(move |v| {
        if suppress.get() {
            return;
        }
        mutate(&mut state.borrow_mut(), v);
        apply_on_commit();
        record_history();
    });
}

fn wire_switch<M>(
    sw: &Switch,
    state: &Rc<RefCell<TaskbarPageSettings>>,
    suppress: &Rc<Cell<bool>>,
    schedule_apply: &Rc<dyn Fn()>,
    record_history: &Rc<dyn Fn()>,
    mutate: M,
) where
    M: Fn(&mut TaskbarPageSettings, bool) + 'static,
{
    let state = state.clone();
    let suppress = suppress.clone();
    let schedule_apply = schedule_apply.clone();
    let record_history = record_history.clone();
    sw.connect_state_set(move |_, active| {
        if !suppress.get() {
            mutate(&mut state.borrow_mut(), active);
            schedule_apply();
            record_history();
        }
        glib::Propagation::Proceed
    });
}

fn sync_widgets(h: &TaskbarHandles, cfg: &TaskbarPageSettings, suppress: &Rc<Cell<bool>>) {
    suppress.set(true);
    h.locked.set_active(cfg.locked);
    h.edge_dd.set_label_quiet(cfg.edge.label());
    h.monitor_dd.set_label_quiet(cfg.monitor_mode.label());
    h.layer_dd.set_label_quiet(cfg.layer.label());
    h.overflow_dd.set_label_quiet(cfg.overflow_mode.label());
    h.thickness.set_value_quiet(cfg.thickness_px as f64);
    h.size_pct.set_value_quiet(cfg.size_percent as f64);
    h.margin.set_value_quiet(cfg.margin_px as f64);
    h.auto_hide.set_value_quiet(cfg.auto_hide_ms as f64);
    h.font_size.set_value_quiet(cfg.font_size_px as f64);

    h.group_windows.set_active(cfg.group_windows);
    h.show_labels.set_active(cfg.show_labels);
    h.filter_workspace.set_active(cfg.filter_workspace);
    h.app_spacing.set_value_quiet(cfg.app_spacing_px as f64);
    h.show_tooltips.set_active(cfg.show_tooltips);
    h.preview_width.set_value_quiet(cfg.preview_width_px as f64);

    h.show_start.set_active(cfg.show_start_button);
    h.show_workspace_switcher
        .set_active(cfg.show_workspace_switcher);
    h.workspace_scroll_wrap
        .set_active(cfg.workspace_scroll_wrap);
    h.workspace_scroll_wrap
        .set_sensitive(cfg.show_workspace_switcher);
    h.show_tray.set_active(cfg.show_tray);
    h.tray.sync();
    h.show_audio.set_active(cfg.show_audio_button);
    h.show_keyboard_layout.set_active(cfg.show_keyboard_layout);
    h.show_notifications
        .set_active(cfg.show_notifications_button);
    h.show_clock.set_active(cfg.show_clock);
    h.show_desktop.set_active(cfg.show_show_desktop);
    suppress.set(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanso_settings_core::taskbar::{ClockDateFormat, ClockDateSeparator};

    #[test]
    fn taskbar_page_settings_apply_preserves_clock_fields() {
        let mut tb = TaskbarConfig {
            clock_24h: false,
            clock_show_seconds: true,
            clock_date_format: ClockDateFormat::Iso,
            clock_date_separator: ClockDateSeparator::Hyphen,
            week_starts_on_sunday: true,
            ..TaskbarConfig::default()
        };

        let mut bar = TaskbarPageSettings::from_taskbar(&tb);
        bar.edge = TaskbarEdge::Top;
        bar.overflow_mode = TaskbarOverflowMode::Apps;
        bar.thickness_px = 42;
        bar.font_size_px = 14;
        bar.show_clock = false;

        bar.apply_into(&mut tb);

        assert_eq!(tb.edge, TaskbarEdge::Top);
        assert_eq!(tb.overflow_mode, TaskbarOverflowMode::Apps);
        assert_eq!(tb.thickness_px, 42);
        assert_eq!(tb.font_size_px, 14);
        assert!(!tb.show_clock);
        assert!(!tb.clock_24h);
        assert!(tb.clock_show_seconds);
        assert_eq!(tb.clock_date_format, ClockDateFormat::Iso);
        assert_eq!(tb.clock_date_separator, ClockDateSeparator::Hyphen);
        assert!(tb.week_starts_on_sunday);
    }
}
