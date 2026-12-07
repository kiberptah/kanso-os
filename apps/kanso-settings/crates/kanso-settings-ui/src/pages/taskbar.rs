use crate::pages::{
    add_card_separator, make_card, make_page_scaffold_with_undo, make_setting_row,
    schedule_refocus_own_window, time_section, BuiltPage, DropdownButton, EditableSlider,
    PageUndoHandle,
};
use gtk::glib::{self, SourceId};
use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, Orientation, Switch};
use kanso_settings_core::fonts::load_font_config;
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::taskbar::{
    apply_taskbar_config, load_taskbar_config, restart_sfwbar, ClockDateFormat, ClockDateSeparator,
    TaskbarConfig, TaskbarEdge, TaskbarLayer, TaskbarMonitorMode, TASKBAR_MAX_THICKNESS_PX,
    TASKBAR_MIN_THICKNESS_PX,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

struct TaskbarHandles {
    locked: Switch,
    edge_dd: DropdownButton,
    monitor_dd: DropdownButton,
    layer_dd: DropdownButton,
    thickness: EditableSlider,
    size_pct: EditableSlider,
    margin: EditableSlider,
    auto_hide: EditableSlider,

    group_windows: Switch,
    show_labels: Switch,
    filter_workspace: Switch,
    app_spacing: EditableSlider,
    show_tooltips: Switch,
    preview_width: EditableSlider,

    show_start: Switch,
    show_tray: Switch,
    show_audio: Switch,
    show_keyboard_layout: Switch,
    show_notifications: Switch,
    show_clock: Switch,
    show_desktop: Switch,

    clock_24h: Switch,
    clock_seconds: Switch,
    clock_date: Switch,
    clock_date_format_dd: DropdownButton,
    clock_date_separator_dd: DropdownButton,
    clock_two_line: Switch,
    clock_time_first: Switch,
    clock_fit_taskbar: Switch,
    clock_fit_independent: Switch,
    week_sunday: Switch,
    font_size: EditableSlider,
}

pub fn build_taskbar_page(paths: KansoPaths) -> BuiltPage {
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

    // ── Card 1: Position & Layout ───────────────────────────────────────────
    let layout_card = make_card("Position & Layout", None);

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
    );
    add_card_separator(&list_card);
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
    body.pack_start(&list_card, false, false, 0);

    // ── Card 3: Bar Modules ─────────────────────────────────────────────────
    let mod_card = make_card("Bar Modules", None);
    let show_start = add_switch_row(
        &mod_card,
        "App Launcher Button",
        "",
        initial.show_start_button,
    );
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
    let show_notifications = add_switch_row(
        &mod_card,
        "Notifications Button",
        "",
        initial.show_notifications_button,
    );
    let show_desktop = add_switch_row(
        &mod_card,
        "Show Desktop Corner",
        "",
        initial.show_show_desktop,
    );
    body.pack_start(&mod_card, false, false, 0);

    // ── Card 4: Clock, Date & Time ──────────────────────────────────────────
    let clock_card = make_card("Clock, Date & Time", None);
    let time_section =
        time_section::build_system_time_section(&clock_card, initial.clock_24h, footer.clone());
    add_card_separator(&clock_card);
    let clock_24h = add_switch_row(&clock_card, "24-Hour Clock", "", initial.clock_24h);
    let clock_seconds = add_switch_row(&clock_card, "Show Seconds", "", initial.clock_show_seconds);
    let clock_date = add_switch_row(&clock_card, "Show Date in Bar", "", initial.clock_show_date);

    let (date_fmt_row, date_fmt_ctrl) = make_setting_row("Date Format", "");
    let initial_date_fmt_labels: Vec<String> = ClockDateFormat::ALL
        .iter()
        .map(|f| f.label(initial.clock_date_separator))
        .collect();
    let initial_date_fmt_refs: Vec<&str> =
        initial_date_fmt_labels.iter().map(String::as_str).collect();
    let initial_date_fmt_selected = initial
        .clock_date_format
        .label(initial.clock_date_separator);
    let clock_date_format_dd =
        DropdownButton::new(&initial_date_fmt_refs, &initial_date_fmt_selected);
    clock_date_format_dd
        .button
        .set_sensitive(initial.clock_show_date);
    date_fmt_ctrl.pack_start(&clock_date_format_dd.button, false, false, 0);
    clock_card.pack_start(&date_fmt_row, false, false, 0);

    let (date_sep_row, date_sep_ctrl) = make_setting_row(
        "Date Separator",
        "Separator between date parts (not used by text-only format).",
    );
    let date_sep_labels: Vec<&str> = ClockDateSeparator::ALL.iter().map(|s| s.label()).collect();
    let clock_date_separator_dd =
        DropdownButton::new(&date_sep_labels, initial.clock_date_separator.label());
    clock_date_separator_dd
        .button
        .set_sensitive(initial.clock_show_date && initial.clock_date_format.uses_separator());
    date_sep_ctrl.pack_start(&clock_date_separator_dd.button, false, false, 0);
    clock_card.pack_start(&date_sep_row, false, false, 0);

    let clock_two_line = add_switch_row(
        &clock_card,
        "Two-Line Time & Date",
        "Stack time and date on two lines (keeps 2 lines on vertical taskbars without splitting the weekday onto a third line).",
        initial.clock_two_line,
    );
    clock_two_line.set_sensitive(initial.clock_show_date);

    let clock_time_first = add_switch_row(
        &clock_card,
        "Time Before Date",
        "Display time before the date (when off, shows date first).",
        initial.clock_time_first,
    );
    clock_time_first.set_sensitive(initial.clock_show_date);

    let clock_fit_taskbar = add_switch_row(
        &clock_card,
        "Fit Taskbar Size",
        "Automatically reduce clock font size from the selected size until it fits inside the current taskbar thickness.",
        initial.clock_fit_taskbar,
    );

    let clock_fit_independent = add_switch_row(
        &clock_card,
        "Independent Time & Date Auto-Sizing",
        "Auto-size time and date separately on vertical taskbars so shorter lines stay larger instead of shrinking together.",
        initial.clock_fit_independent,
    );
    clock_fit_independent.set_sensitive(initial.clock_show_date && initial.clock_fit_taskbar);

    let week_sunday = add_switch_row(
        &clock_card,
        "Week Starts on Sunday",
        "",
        initial.week_starts_on_sunday,
    );
    let font_size = EditableSlider::add_row(
        &clock_card,
        "Bar Font Size",
        "Base size at 10 pt system font (scales dynamically with system UI font size).",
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
        locked,
        edge_dd,
        monitor_dd,
        layer_dd,
        thickness,
        size_pct,
        margin,
        auto_hide,
        group_windows,
        show_labels,
        filter_workspace,
        app_spacing,
        show_tooltips,
        preview_width,
        show_start,
        show_tray,
        show_audio,
        show_keyboard_layout,
        show_notifications,
        show_clock,
        show_desktop,
        clock_24h,
        clock_seconds,
        clock_date,
        clock_date_format_dd,
        clock_date_separator_dd,
        clock_two_line,
        clock_time_first,
        clock_fit_taskbar,
        clock_fit_independent,
        week_sunday,
        font_size,
    });

    type RestoreTaskbarFn = Rc<dyn Fn(TaskbarConfig, &str)>;
    let restore_taskbar: RestoreTaskbarFn = {
        let paths = paths.clone();
        let state = state.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let time_section = time_section.clone();
        let footer = footer.clone();
        Rc::new(move |target: TaskbarConfig, msg: &str| {
            *state.borrow_mut() = target.clone();
            let _ = apply_taskbar_config(&paths, &target, false);
            sync_widgets(&handles, &target, &suppress);
            time_section.set_clock_24h(target.clock_24h);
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
        let sep_dd = handles.clock_date_separator_dd.clone();
        handles
            .clock_date_format_dd
            .connect_selected(move |idx, _| {
                if suppress.get() {
                    return;
                }
                if let Some(&fmt) = ClockDateFormat::ALL.get(idx) {
                    let show_date = {
                        let mut cfg = state.borrow_mut();
                        cfg.clock_date_format = fmt;
                        cfg.clock_show_date
                    };
                    sep_dd
                        .button
                        .set_sensitive(show_date && fmt.uses_separator());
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
        let fmt_dd = handles.clock_date_format_dd.clone();
        handles
            .clock_date_separator_dd
            .connect_selected(move |idx, _| {
                if suppress.get() {
                    return;
                }
                if let Some(&sep) = ClockDateSeparator::ALL.get(idx) {
                    let active_fmt = {
                        let mut cfg = state.borrow_mut();
                        cfg.clock_date_separator = sep;
                        cfg.clock_date_format
                    };
                    let labels: Vec<String> =
                        ClockDateFormat::ALL.iter().map(|f| f.label(sep)).collect();
                    let selected = active_fmt.label(sep);
                    suppress.set(true);
                    fmt_dd.set_options(&labels, &selected);
                    suppress.set(false);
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
    wire_slider(
        &handles.font_size,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.font_size_px = v.round() as i32,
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
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        let time_section = time_section.clone();
        handles.clock_24h.connect_state_set(move |_, active| {
            if !suppress.get() {
                state.borrow_mut().clock_24h = active;
                time_section.set_clock_24h(active);
                schedule();
                record();
            }
            glib::Propagation::Proceed
        });
    }
    wire_switch(
        &handles.clock_seconds,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.clock_show_seconds = b,
    );
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        let fmt_dd = handles.clock_date_format_dd.clone();
        let sep_dd = handles.clock_date_separator_dd.clone();
        let two_line_sw = handles.clock_two_line.clone();
        let time_first_sw = handles.clock_time_first.clone();
        let fit_indep_sw = handles.clock_fit_independent.clone();
        handles.clock_date.connect_state_set(move |_, active| {
            if !suppress.get() {
                let (uses_sep, fit_enabled) = {
                    let mut cfg = state.borrow_mut();
                    cfg.clock_show_date = active;
                    (
                        cfg.clock_date_format.uses_separator(),
                        cfg.clock_fit_taskbar,
                    )
                };
                fmt_dd.button.set_sensitive(active);
                sep_dd.button.set_sensitive(active && uses_sep);
                two_line_sw.set_sensitive(active);
                time_first_sw.set_sensitive(active);
                fit_indep_sw.set_sensitive(active && fit_enabled);
                schedule();
                record();
            }
            glib::Propagation::Proceed
        });
    }
    wire_switch(
        &handles.clock_two_line,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.clock_two_line = b,
    );
    wire_switch(
        &handles.clock_time_first,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.clock_time_first = b,
    );
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        let fit_indep_sw = handles.clock_fit_independent.clone();
        handles
            .clock_fit_taskbar
            .connect_state_set(move |_, active| {
                if !suppress.get() {
                    let show_date = {
                        let mut cfg = state.borrow_mut();
                        cfg.clock_fit_taskbar = active;
                        cfg.clock_show_date
                    };
                    fit_indep_sw.set_sensitive(active && show_date);
                    schedule();
                    record();
                }
                glib::Propagation::Proceed
            });
    }
    wire_switch(
        &handles.clock_fit_independent,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.clock_fit_independent = b,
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
        let time_section = time_section.clone();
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
            time_section.set_clock_24h(defaults.clock_24h);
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
        let time_section = time_section.clone();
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
            let reloaded = load_taskbar_config(&paths);
            *state.borrow_mut() = reloaded.clone();
            sync_widgets(&handles, &reloaded, &suppress);
            time_section.set_clock_24h(reloaded.clock_24h);
            time_section.refresh();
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
    .with_anchor("clock", &clock_card)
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
    apply_on_commit: &Rc<dyn Fn()>,
    record_history: &Rc<dyn Fn()>,
    mutate: M,
) where
    M: Fn(&mut TaskbarConfig, f64) + 'static,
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
    h.locked.set_active(cfg.locked);
    h.edge_dd.set_label_quiet(cfg.edge.label());
    h.monitor_dd.set_label_quiet(cfg.monitor_mode.label());
    h.layer_dd.set_label_quiet(cfg.layer.label());
    h.thickness.set_value_quiet(cfg.thickness_px as f64);
    h.size_pct.set_value_quiet(cfg.size_percent as f64);
    h.margin.set_value_quiet(cfg.margin_px as f64);
    h.auto_hide.set_value_quiet(cfg.auto_hide_ms as f64);

    h.group_windows.set_active(cfg.group_windows);
    h.show_labels.set_active(cfg.show_labels);
    h.filter_workspace.set_active(cfg.filter_workspace);
    h.app_spacing.set_value_quiet(cfg.app_spacing_px as f64);
    h.show_tooltips.set_active(cfg.show_tooltips);
    h.preview_width.set_value_quiet(cfg.preview_width_px as f64);

    h.show_start.set_active(cfg.show_start_button);
    h.show_tray.set_active(cfg.show_tray);
    h.show_audio.set_active(cfg.show_audio_button);
    h.show_keyboard_layout.set_active(cfg.show_keyboard_layout);
    h.show_notifications
        .set_active(cfg.show_notifications_button);
    h.show_clock.set_active(cfg.show_clock);
    h.show_desktop.set_active(cfg.show_show_desktop);

    h.clock_24h.set_active(cfg.clock_24h);
    h.clock_seconds.set_active(cfg.clock_show_seconds);
    h.clock_date.set_active(cfg.clock_show_date);
    let date_fmt_labels: Vec<String> = ClockDateFormat::ALL
        .iter()
        .map(|f| f.label(cfg.clock_date_separator))
        .collect();
    let date_fmt_selected = cfg.clock_date_format.label(cfg.clock_date_separator);
    h.clock_date_format_dd
        .set_options(&date_fmt_labels, &date_fmt_selected);
    h.clock_date_format_dd
        .button
        .set_sensitive(cfg.clock_show_date);
    h.clock_date_separator_dd
        .set_label_quiet(cfg.clock_date_separator.label());
    h.clock_date_separator_dd
        .button
        .set_sensitive(cfg.clock_show_date && cfg.clock_date_format.uses_separator());
    h.clock_two_line.set_active(cfg.clock_two_line);
    h.clock_two_line.set_sensitive(cfg.clock_show_date);
    h.clock_time_first.set_active(cfg.clock_time_first);
    h.clock_time_first.set_sensitive(cfg.clock_show_date);
    h.clock_fit_taskbar.set_active(cfg.clock_fit_taskbar);
    h.clock_fit_independent
        .set_active(cfg.clock_fit_independent);
    h.clock_fit_independent
        .set_sensitive(cfg.clock_show_date && cfg.clock_fit_taskbar);
    h.week_sunday.set_active(cfg.week_starts_on_sunday);
    h.font_size.set_value_quiet(cfg.font_size_px as f64);
    suppress.set(false);
}
