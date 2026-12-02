use crate::pages::{
    make_card, make_page_scaffold_with_undo, make_setting_row, schedule_refocus_own_window,
    DropdownButton, EditableSlider, PageUndoHandle,
};
use gtk::glib::{self, SourceId};
use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, Orientation, ScrolledWindow, Switch};
use kanso_settings_core::fonts::load_font_config;
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::taskbar::{
    apply_taskbar_config, load_taskbar_config, restart_sfwbar, TaskbarConfig, TaskbarEdge,
    TaskbarGrouping, TaskbarLayer, TaskbarMonitorMode,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

struct TaskbarHandles {
    edge_dd: DropdownButton,
    monitor_dd: DropdownButton,
    layer_dd: DropdownButton,
    thickness: EditableSlider,
    tray_icon_size: EditableSlider,
    size_pct: EditableSlider,
    margin: EditableSlider,
    auto_hide: EditableSlider,

    grouping_dd: DropdownButton,
    show_icons: Switch,
    show_labels: Switch,
    show_tooltips: Switch,
    preview_width: EditableSlider,
    sort_windows: Switch,
    filter_workspace: Switch,
    button_width: EditableSlider,

    show_start: Switch,
    show_files: Switch,
    show_tray: Switch,
    show_audio: Switch,
    show_theme: Switch,
    show_notifications: Switch,
    show_clock: Switch,
    show_desktop: Switch,

    clock_24h: Switch,
    clock_seconds: Switch,
    clock_date: Switch,
    week_sunday: Switch,
    font_size: EditableSlider,
}

pub fn build_taskbar_page(paths: KansoPaths) -> (GtkBox, ScrolledWindow, PageUndoHandle) {
    let (container, scrolled, body, footer) = make_page_scaffold_with_undo(
        "Taskbar",
        "Configure the sfwbar desktop taskbar position, window list, modules, and clock.",
        "Changes write ~/.config/sfwbar/sfwbar.config and reload sfwbar live.",
    );

    let state = Rc::new(RefCell::new(load_taskbar_config(&paths)));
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

    let schedule_history_commit: Rc<dyn Fn()> = {
        let state = state.clone();
        let history = history.clone();
        let pending_history = pending_history.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_history.borrow_mut().take() {
                id.remove();
            }
            refresh_undo_buttons();
            let state = state.clone();
            let history = history.clone();
            let pending_history_inner = pending_history.clone();
            let refresh_undo_buttons = refresh_undo_buttons.clone();
            let source_id = glib::timeout_add_local_once(Duration::from_millis(350), move || {
                pending_history_inner.borrow_mut().take();
                history.borrow_mut().record(state.borrow().clone());
                refresh_undo_buttons();
            });
            *pending_history.borrow_mut() = Some(source_id);
        })
    };

    // Debounced sfwbar writer + live restart so dragging sliders only restarts sfwbar once settled
    let schedule_live_apply: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let state = state.clone();
        let pending_apply = pending_apply.clone();
        let footer = footer.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
            let paths = paths.clone();
            let state = state.clone();
            let pending_apply_inner = pending_apply.clone();
            let footer = footer.clone();
            let source_id = glib::timeout_add_local_once(Duration::from_millis(220), move || {
                pending_apply_inner.borrow_mut().take();
                let cfg = state.borrow().clone();
                match apply_taskbar_config(&paths, &cfg, false) {
                    Ok(_) => {
                        schedule_refocus_own_window();
                        footer.set_status_ok("Applied live to sfwbar.");
                    }
                    Err(err) => {
                        footer.set_status_warn(&format!("Failed to update sfwbar: {err}"));
                    }
                }
            });
            *pending_apply.borrow_mut() = Some(source_id);
        })
    };

    let initial = state.borrow().clone();

    // ── Card 1: Position & Layout ───────────────────────────────────────────
    let layout_card = make_card("Position & Layout", None);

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

    let thickness = EditableSlider::add_row(
        &layout_card,
        "Thickness",
        "",
        28.0,
        64.0,
        1.0,
        initial.thickness_px as f64,
        1.0,
        0,
        Some("px"),
    );
    let tray_icon_size = EditableSlider::add_row(
        &layout_card,
        "Tray Icon Size",
        "Icon size for system tray and status buttons (Wi-Fi, Bluetooth, audio, theme, notifications).",
        12.0,
        32.0,
        1.0,
        initial.tray_icon_size_px as f64,
        1.0,
        0,
        Some("px"),
    );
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
    );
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
    );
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
    );
    body.pack_start(&layout_card, false, false, 0);

    // ── Card 2: Window List ─────────────────────────────────────────────────
    let list_card = make_card("Window List", None);

    let (group_row, group_ctrl) = make_setting_row("Window Grouping", "");
    let grouping_dd = DropdownButton::new(
        &[TaskbarGrouping::Off.label(), TaskbarGrouping::Popup.label()],
        initial.group_windows.label(),
    );
    group_ctrl.pack_start(&grouping_dd.button, false, false, 0);
    list_card.pack_start(&group_row, false, false, 0);

    let show_icons = add_switch_row(&list_card, "Show App Icons", "", initial.show_icons);
    let show_labels = add_switch_row(&list_card, "Show Window Titles", "", initial.show_labels);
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
    );
    let sort_windows = add_switch_row(
        &list_card,
        "Auto-Sort Windows",
        "Turn off to drag and reorder taskbar buttons immediately (works with or without grouping).",
        initial.sort_windows,
    );
    let filter_workspace = add_switch_row(
        &list_card,
        "Current Workspace Only",
        "Show only windows from the active workspace.",
        initial.filter_workspace,
    );
    let button_width = EditableSlider::add_row(
        &list_card,
        "Task Button Size",
        "Minimum button width (horizontal) or height (vertical); 0 px fits tightly as a square.",
        0.0,
        220.0,
        2.0,
        initial.button_min_width_px as f64,
        1.0,
        0,
        Some("px"),
    );
    body.pack_start(&list_card, false, false, 0);

    // ── Card 3: Bar Modules ─────────────────────────────────────────────────
    let mod_card = make_card("Bar Modules", None);
    let show_start = add_switch_row(
        &mod_card,
        "App Launcher Button",
        "",
        initial.show_start_button,
    );
    let show_files = add_switch_row(&mod_card, "Files Shortcut", "", initial.show_files_button);
    let show_tray = add_switch_row(&mod_card, "System Tray", "", initial.show_tray);
    let show_audio = add_switch_row(
        &mod_card,
        "Audio Mixer Button",
        "",
        initial.show_audio_button,
    );
    let show_theme = add_switch_row(
        &mod_card,
        "Dark / Light Toggle Button",
        "",
        initial.show_theme_toggle,
    );
    let show_notifications = add_switch_row(
        &mod_card,
        "Notifications Button",
        "",
        initial.show_notifications_button,
    );
    let show_clock = add_switch_row(&mod_card, "Clock & Calendar", "", initial.show_clock);
    let show_desktop = add_switch_row(
        &mod_card,
        "Show Desktop Corner",
        "",
        initial.show_show_desktop,
    );
    body.pack_start(&mod_card, false, false, 0);

    // ── Card 4: Clock & Typography ──────────────────────────────────────────
    let clock_card = make_card("Clock & Typography", None);
    let clock_24h = add_switch_row(&clock_card, "24-Hour Clock", "", initial.clock_24h);
    let clock_seconds = add_switch_row(&clock_card, "Show Seconds", "", initial.clock_show_seconds);
    let clock_date = add_switch_row(&clock_card, "Show Date in Bar", "", initial.clock_show_date);
    let week_sunday = add_switch_row(
        &clock_card,
        "Week Starts on Sunday",
        "",
        initial.week_starts_on_sunday,
    );
    let font_size = EditableSlider::add_row(
        &clock_card,
        "Bar Font Size",
        "",
        10.0,
        18.0,
        1.0,
        initial.font_size_px as f64,
        1.0,
        0,
        Some("px"),
    );
    body.pack_start(&clock_card, false, false, 0);

    // ── Bottom Actions ──────────────────────────────────────────────────────
    let bottom_actions = GtkBox::new(Orientation::Horizontal, 8);
    let btn_restart = Button::with_label("Restart Taskbar");
    btn_restart.style_context().add_class("kanso-btn-secondary");
    let btn_reset = Button::with_label("Reset to Default");
    btn_reset.style_context().add_class("kanso-btn-secondary");
    bottom_actions.pack_end(&btn_reset, false, false, 0);
    bottom_actions.pack_end(&btn_restart, false, false, 0);
    body.pack_start(&bottom_actions, false, false, 4);

    let handles = Rc::new(TaskbarHandles {
        edge_dd,
        monitor_dd,
        layer_dd,
        thickness,
        tray_icon_size,
        size_pct,
        margin,
        auto_hide,
        grouping_dd,
        show_icons,
        show_labels,
        show_tooltips,
        preview_width,
        sort_windows,
        filter_workspace,
        button_width,
        show_start,
        show_files,
        show_tray,
        show_audio,
        show_theme,
        show_notifications,
        show_clock,
        show_desktop,
        clock_24h,
        clock_seconds,
        clock_date,
        week_sunday,
        font_size,
    });

    type RestoreTaskbarFn = Rc<dyn Fn(TaskbarConfig, &str)>;
    let restore_taskbar: RestoreTaskbarFn = {
        let paths = paths.clone();
        let state = state.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let footer = footer.clone();
        Rc::new(move |target: TaskbarConfig, msg: &str| {
            *state.borrow_mut() = target.clone();
            let _ = apply_taskbar_config(&paths, &target, false);
            sync_widgets(&handles, &target, &suppress);
            schedule_refocus_own_window();
            footer.set_status_ok(msg);
        })
    };

    let do_undo: Rc<dyn Fn() -> bool> = {
        let state = state.clone();
        let history = history.clone();
        let pending_apply = pending_apply.clone();
        let pending_history = pending_history.clone();
        let restore_taskbar = restore_taskbar.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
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
            if let Some(cfg) = target {
                restore_taskbar(cfg, "Undid last Taskbar change.");
                refresh_undo_buttons();
                true
            } else {
                refresh_undo_buttons();
                false
            }
        })
    };

    let do_redo: Rc<dyn Fn() -> bool> = {
        let history = history.clone();
        let pending_apply = pending_apply.clone();
        let pending_history = pending_history.clone();
        let restore_taskbar = restore_taskbar.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
            if let Some(id) = pending_history.borrow_mut().take() {
                id.remove();
            }
            let target = history.borrow_mut().redo();
            if let Some(cfg) = target {
                restore_taskbar(cfg, "Redid Taskbar change.");
                refresh_undo_buttons();
                true
            } else {
                refresh_undo_buttons();
                false
            }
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
                let cfg = state.borrow().clone();
                let _ = apply_taskbar_config(&paths, &cfg, false);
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
        handles.grouping_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            if let Some(&grouping) = TaskbarGrouping::ALL.get(idx) {
                state.borrow_mut().group_windows = grouping;
                schedule();
                record();
            }
        });
    }

    // Wire sliders
    wire_slider(
        &handles.thickness,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.thickness_px = v.round() as i32,
    );
    wire_slider(
        &handles.tray_icon_size,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.tray_icon_size_px = v.round() as i32,
    );
    wire_slider(
        &handles.size_pct,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.size_percent = v.round() as i32,
    );
    wire_slider(
        &handles.margin,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.margin_px = v.round() as i32,
    );
    wire_slider(
        &handles.auto_hide,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.auto_hide_ms = v.round() as i32,
    );
    wire_slider(
        &handles.button_width,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.button_min_width_px = v.round() as i32,
    );
    wire_slider(
        &handles.preview_width,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.preview_width_px = v.round() as i32,
    );
    wire_slider(
        &handles.font_size,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.font_size_px = v.round() as i32,
    );

    // Wire switches
    wire_switch(
        &handles.show_icons,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_icons = b,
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
        &handles.show_tooltips,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_tooltips = b,
    );
    wire_switch(
        &handles.sort_windows,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.sort_windows = b,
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
        &handles.show_start,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_start_button = b,
    );
    wire_switch(
        &handles.show_files,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_files_button = b,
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
        &handles.show_theme,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.show_theme_toggle = b,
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
    wire_switch(
        &handles.clock_24h,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.clock_24h = b,
    );
    wire_switch(
        &handles.clock_seconds,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.clock_show_seconds = b,
    );
    wire_switch(
        &handles.clock_date,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.clock_show_date = b,
    );
    wire_switch(
        &handles.week_sunday,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.week_starts_on_sunday = b,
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
            let mut defaults = TaskbarConfig::default();
            let ui_font = load_font_config(&paths).ui_family;
            if !ui_font.trim().is_empty() {
                defaults.font_family = ui_font;
            }
            *state.borrow_mut() = defaults.clone();
            sync_widgets(&handles, &defaults, &suppress);
            schedule();
            record();
            footer.set_status_ok("Reset Taskbar to Kanso defaults.");
        });
    }

    let undo_handle = PageUndoHandle::new(
        move || do_undo(),
        move || do_redo(),
        move || do_reset_history(),
    );
    (container, scrolled, undo_handle)
}

fn add_switch_row(card: &GtkBox, title: &str, description: &str, initial: bool) -> Switch {
    let (row, ctrl) = make_setting_row(title, description);
    let sw = Switch::new();
    sw.set_active(initial);
    ctrl.pack_start(&sw, false, false, 0);
    card.pack_start(&row, false, false, 0);
    sw
}

fn wire_slider<M>(
    slider: &EditableSlider,
    state: &Rc<RefCell<TaskbarConfig>>,
    suppress: &Rc<Cell<bool>>,
    schedule_apply: &Rc<dyn Fn()>,
    schedule_history: &Rc<dyn Fn()>,
    mutate: M,
) where
    M: Fn(&mut TaskbarConfig, f64) + 'static,
{
    let state = state.clone();
    let suppress = suppress.clone();
    let schedule_apply = schedule_apply.clone();
    let schedule_history = schedule_history.clone();
    slider.connect_changed(move |v| {
        if suppress.get() {
            return;
        }
        mutate(&mut state.borrow_mut(), v);
        schedule_apply();
        schedule_history();
    });
}

fn wire_switch<M>(
    sw: &Switch,
    state: &Rc<RefCell<TaskbarConfig>>,
    suppress: &Rc<Cell<bool>>,
    schedule_apply: &Rc<dyn Fn()>,
    record_history: &Rc<dyn Fn()>,
    mutate: M,
) where
    M: Fn(&mut TaskbarConfig, bool) + 'static,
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

fn sync_widgets(h: &TaskbarHandles, cfg: &TaskbarConfig, suppress: &Rc<Cell<bool>>) {
    suppress.set(true);
    h.edge_dd.set_label_quiet(cfg.edge.label());
    h.monitor_dd.set_label_quiet(cfg.monitor_mode.label());
    h.layer_dd.set_label_quiet(cfg.layer.label());
    h.thickness.set_value_quiet(cfg.thickness_px as f64);
    h.tray_icon_size
        .set_value_quiet(cfg.tray_icon_size_px as f64);
    h.size_pct.set_value_quiet(cfg.size_percent as f64);
    h.margin.set_value_quiet(cfg.margin_px as f64);
    h.auto_hide.set_value_quiet(cfg.auto_hide_ms as f64);

    h.grouping_dd.set_label_quiet(cfg.group_windows.label());
    h.show_icons.set_active(cfg.show_icons);
    h.show_labels.set_active(cfg.show_labels);
    h.show_tooltips.set_active(cfg.show_tooltips);
    h.preview_width.set_value_quiet(cfg.preview_width_px as f64);
    h.sort_windows.set_active(cfg.sort_windows);
    h.filter_workspace.set_active(cfg.filter_workspace);
    h.button_width
        .set_value_quiet(cfg.button_min_width_px as f64);

    h.show_start.set_active(cfg.show_start_button);
    h.show_files.set_active(cfg.show_files_button);
    h.show_tray.set_active(cfg.show_tray);
    h.show_audio.set_active(cfg.show_audio_button);
    h.show_theme.set_active(cfg.show_theme_toggle);
    h.show_notifications
        .set_active(cfg.show_notifications_button);
    h.show_clock.set_active(cfg.show_clock);
    h.show_desktop.set_active(cfg.show_show_desktop);

    h.clock_24h.set_active(cfg.clock_24h);
    h.clock_seconds.set_active(cfg.clock_show_seconds);
    h.clock_date.set_active(cfg.clock_show_date);
    h.week_sunday.set_active(cfg.week_starts_on_sunday);
    h.font_size.set_value_quiet(cfg.font_size_px as f64);
    suppress.set(false);
}
