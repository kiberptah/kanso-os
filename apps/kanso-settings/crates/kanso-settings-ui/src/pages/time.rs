use crate::pages::{
    make_card, make_page_scaffold_with_undo, make_setting_row, schedule_refocus_own_window,
    time_section, BuiltPage, DropdownButton, PageUndoHandle,
};
use gtk::glib::{self, SourceId};
use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, Orientation, Switch};
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::taskbar::{
    apply_taskbar_config, load_taskbar_config, ClockDateFormat, ClockDateSeparator, TaskbarConfig,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskbarClockSettings {
    clock_24h: bool,
    clock_show_seconds: bool,
    clock_show_date: bool,
    clock_date_format: ClockDateFormat,
    clock_date_separator: ClockDateSeparator,
    clock_two_line: bool,
    clock_time_first: bool,
    clock_fit_taskbar: bool,
    clock_fit_independent: bool,
    week_starts_on_sunday: bool,
}

impl TaskbarClockSettings {
    fn from_taskbar(cfg: &TaskbarConfig) -> Self {
        Self {
            clock_24h: cfg.clock_24h,
            clock_show_seconds: cfg.clock_show_seconds,
            clock_show_date: cfg.clock_show_date,
            clock_date_format: cfg.clock_date_format,
            clock_date_separator: cfg.clock_date_separator,
            clock_two_line: cfg.clock_two_line,
            clock_time_first: cfg.clock_time_first,
            clock_fit_taskbar: cfg.clock_fit_taskbar,
            clock_fit_independent: cfg.clock_fit_independent,
            week_starts_on_sunday: cfg.week_starts_on_sunday,
        }
    }

    fn apply_into(&self, cfg: &mut TaskbarConfig) {
        cfg.clock_24h = self.clock_24h;
        cfg.clock_show_seconds = self.clock_show_seconds;
        cfg.clock_show_date = self.clock_show_date;
        cfg.clock_date_format = self.clock_date_format;
        cfg.clock_date_separator = self.clock_date_separator;
        cfg.clock_two_line = self.clock_two_line;
        cfg.clock_time_first = self.clock_time_first;
        cfg.clock_fit_taskbar = self.clock_fit_taskbar;
        cfg.clock_fit_independent = self.clock_fit_independent;
        cfg.week_starts_on_sunday = self.week_starts_on_sunday;
    }
}

struct ClockHandles {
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
}

fn persist_clock_settings(paths: &KansoPaths, clock: &TaskbarClockSettings) -> Result<(), String> {
    let mut cfg = load_taskbar_config(paths);
    clock.apply_into(&mut cfg);
    apply_taskbar_config(paths, &cfg, false)
        .map(|_| {
            crate::window::mark_page_dirty("taskbar");
        })
        .map_err(|err| err.to_string())
}

pub fn build_time_page(paths: KansoPaths) -> BuiltPage {
    let (container, scrolled, body, footer) = make_page_scaffold_with_undo(
        "Time & Date",
        "Manage system clock, time zone, network time sync, and taskbar clock display.",
        "System clock changes apply immediately; taskbar clock formatting reloads sfwbar live.",
    );

    let initial_tb = load_taskbar_config(&paths);
    let state = Rc::new(RefCell::new(TaskbarClockSettings::from_taskbar(
        &initial_tb,
    )));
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

    let apply_live_now: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let state = state.clone();
        let pending_apply = pending_apply.clone();
        let footer = footer.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
            let clock = state.borrow().clone();
            match persist_clock_settings(&paths, &clock) {
                Ok(_) => {
                    schedule_refocus_own_window();
                    footer.set_status_ok("Applied taskbar clock formatting live to sfwbar.");
                }
                Err(err) => {
                    footer.set_status_warn(&format!("Failed to update sfwbar clock: {err}"));
                }
            }
        })
    };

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

    // ── Card 1: Date & Time (System Clock, Time Zone & NTP Sync) ────────────
    let system_card = make_card("Date & Time", None);
    let time_section =
        time_section::build_system_time_section(&system_card, initial.clock_24h, footer.clone());
    body.pack_start(&system_card, false, false, 0);

    // ── Card 2: Taskbar Clock & Calendar ────────────────────────────────────
    let clock_card = make_card(
        "Taskbar Clock & Calendar",
        Some("Customize how time, date, and calendar appear on the desktop taskbar."),
    );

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

    body.pack_start(&clock_card, false, false, 0);

    // ── Bottom Actions ──────────────────────────────────────────────────────
    let bottom_actions = GtkBox::new(Orientation::Horizontal, 8);
    let btn_reset = Button::with_label("Reset Clock Defaults");
    btn_reset.style_context().add_class("kanso-btn-secondary");
    bottom_actions.pack_end(&btn_reset, false, false, 0);
    body.pack_start(&bottom_actions, false, false, 4);

    let handles = Rc::new(ClockHandles {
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
    });

    type RestoreClockFn = Rc<dyn Fn(TaskbarClockSettings, &str)>;
    let restore_clock: RestoreClockFn = {
        let paths = paths.clone();
        let state = state.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let time_section = time_section.clone();
        let footer = footer.clone();
        Rc::new(move |target: TaskbarClockSettings, msg: &str| {
            *state.borrow_mut() = target.clone();
            let _ = persist_clock_settings(&paths, &target);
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
        let restore_clock = restore_clock.clone();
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
                restore_clock(cfg, "Undid last Time & Date change.");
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
        let restore_clock = restore_clock.clone();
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
                restore_clock(cfg, "Redid Time & Date change.");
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
                let clock = state.borrow().clone();
                let _ = persist_clock_settings(&paths, &clock);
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

    // Wire switches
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

    // Wire Reset Clock Defaults
    {
        let handles = handles.clone();
        let state = state.clone();
        let suppress = suppress.clone();
        let time_section = time_section.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        let footer = footer.clone();
        btn_reset.connect_clicked(move |_| {
            let defaults = TaskbarClockSettings::from_taskbar(&TaskbarConfig::default());
            *state.borrow_mut() = defaults.clone();
            sync_widgets(&handles, &defaults, &suppress);
            time_section.set_clock_24h(defaults.clock_24h);
            schedule();
            record();
            footer.set_status_ok("Reset taskbar clock formatting to Kanso defaults.");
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
            let reloaded = TaskbarClockSettings::from_taskbar(&load_taskbar_config(&paths));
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
    .with_anchor("system", &system_card)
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

fn wire_switch<M>(
    sw: &Switch,
    state: &Rc<RefCell<TaskbarClockSettings>>,
    suppress: &Rc<Cell<bool>>,
    schedule_apply: &Rc<dyn Fn()>,
    record_history: &Rc<dyn Fn()>,
    mutate: M,
) where
    M: Fn(&mut TaskbarClockSettings, bool) + 'static,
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

fn sync_widgets(h: &ClockHandles, cfg: &TaskbarClockSettings, suppress: &Rc<Cell<bool>>) {
    suppress.set(true);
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
    suppress.set(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanso_settings_core::taskbar::TaskbarEdge;

    #[test]
    fn clock_settings_apply_preserves_unrelated_taskbar_fields() {
        let mut tb = TaskbarConfig {
            edge: TaskbarEdge::Left,
            thickness_px: 58,
            font_size_px: 13,
            show_clock: false,
            ..TaskbarConfig::default()
        };

        let mut clock = TaskbarClockSettings::from_taskbar(&tb);
        clock.clock_24h = false;
        clock.clock_show_seconds = true;
        clock.clock_date_format = ClockDateFormat::Uk;
        clock.clock_date_separator = ClockDateSeparator::Slash;
        clock.week_starts_on_sunday = true;

        clock.apply_into(&mut tb);

        assert_eq!(tb.edge, TaskbarEdge::Left);
        assert_eq!(tb.thickness_px, 58);
        assert_eq!(tb.font_size_px, 13);
        assert!(!tb.show_clock);
        assert!(!tb.clock_24h);
        assert!(tb.clock_show_seconds);
        assert_eq!(tb.clock_date_format, ClockDateFormat::Uk);
        assert_eq!(tb.clock_date_separator, ClockDateSeparator::Slash);
        assert!(tb.week_starts_on_sunday);
    }
}
