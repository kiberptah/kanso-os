use crate::pages::{
    make_page_scaffold_with_undo, make_section, make_setting_row, BuiltPage, DropdownButton,
    EditableSlider, PageUndoHandle,
};
use gtk::glib::{self, SourceId};
use gtk::prelude::*;
use gtk::{Box as GtkBox, Orientation, Switch};
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::notifications::{
    apply_notifications_settings, load_notifications_settings, NotificationToastCorner,
    NotificationsSettings, MAX_TOAST_TIMEOUT_SECONDS, MAX_VISIBLE_TOASTS,
    MIN_TOAST_TIMEOUT_SECONDS, MIN_VISIBLE_TOASTS,
};
use kanso_settings_core::paths::KansoPaths;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

struct NotificationsHandles {
    corner_dd: DropdownButton,
    follow_monitor: Switch,
    max_toasts: EditableSlider,
    timeout_secs: EditableSlider,
    dismiss_screenshot_on_paste: Switch,
    auto_dnd_fullscreen: Switch,
    auto_dnd_screen_share: Switch,
    critical_bypasses_dnd: Switch,
    persist_history: Switch,
    archive_enabled: Switch,
}

pub fn build_notifications_page(paths: KansoPaths) -> BuiltPage {
    let (container, scrolled, body, footer) = make_page_scaffold_with_undo(
        "Notifications",
        &[
            ("Toasts", "notifications#toasts"),
            ("Screenshots", "notifications#screenshots"),
            ("Do Not Disturb", "notifications#dnd"),
            ("History", "notifications#history"),
        ],
        "Changes apply live to notifications.",
    );

    let initial = load_notifications_settings(&paths);
    let defaults = NotificationsSettings::default();
    let state = Rc::new(RefCell::new(initial.clone()));
    let history = Rc::new(RefCell::new(UndoStack::new(initial.clone())));
    let suppress = Rc::new(Cell::new(false));
    let pending_apply: Rc<RefCell<Option<SourceId>>> = Rc::new(RefCell::new(None));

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
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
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
            let cfg = state.borrow().clone();
            match apply_notifications_settings(&paths, &cfg, false) {
                Ok(report) => {
                    if report.reloaded_daemon {
                        footer.set_status_ok("Applied live to notifications.");
                    } else {
                        footer.set_status_ok("Saved notification settings.");
                    }
                }
                Err(err) => {
                    footer.set_status_warn(&format!("Failed to save notification settings: {err}"));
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
            let source_id = glib::timeout_add_local_once(Duration::from_millis(120), move || {
                pending_apply_inner.borrow_mut().take();
                apply_live_now();
            });
            *pending_apply.borrow_mut() = Some(source_id);
        })
    };

    // ── Toasts ──────────────────────────────────────────────────────────────
    let toasts_card = make_section("Toasts", None);

    let (corner_row, corner_ctrl) = make_setting_row(
        "Popup Corner",
        "Screen corner where floating notification banners appear.",
    );
    let corner_dd = DropdownButton::new(
        &[
            NotificationToastCorner::BottomRight.label(),
            NotificationToastCorner::TopRight.label(),
            NotificationToastCorner::BottomLeft.label(),
            NotificationToastCorner::TopLeft.label(),
        ],
        initial.toast_corner.label(),
    );
    corner_ctrl.pack_start(&corner_dd.button, false, false, 0);
    toasts_card.pack_start(&corner_row, false, false, 0);

    let follow_monitor = add_switch_row(
        &toasts_card,
        "Follow Focused Monitor",
        "Show floating banners on whichever display currently has focus.",
        initial.follow_focused_monitor,
    );

    let max_toasts = EditableSlider::add_row(
        &toasts_card,
        "Max Visible Banners",
        "Maximum number of floating banners shown at once before collapsing into an overflow chip.",
        MIN_VISIBLE_TOASTS as f64,
        MAX_VISIBLE_TOASTS as f64,
        1.0,
        initial.max_visible_toasts as f64,
        1.0,
        0,
        None,
    )
    .with_default(defaults.max_visible_toasts as f64);

    let timeout_secs = EditableSlider::add_row(
        &toasts_card,
        "Banner Duration",
        "Default time before normal floating banners move into Notification Center.",
        MIN_TOAST_TIMEOUT_SECONDS as f64,
        MAX_TOAST_TIMEOUT_SECONDS as f64,
        1.0,
        initial.timeout_seconds_clamped() as f64,
        1.0,
        0,
        Some("s"),
    )
    .with_default(defaults.timeout_seconds_clamped() as f64);

    body.pack_start(&toasts_card, false, false, 0);

    // ── Screenshots ─────────────────────────────────────────────────────────
    let screenshots_card = make_section("Screenshots", None);

    let dismiss_screenshot_on_paste = add_switch_row(
        &screenshots_card,
        "Dismiss Screenshot Toast on Paste",
        "Automatically hide the floating Kanso Screenshot banner once you paste the screenshot. It stays available in Notification Center.",
        initial.dismiss_screenshot_toast_on_paste,
    );

    body.pack_start(&screenshots_card, false, false, 0);

    // ── Do Not Disturb ──────────────────────────────────────────────────────
    let dnd_card = make_section("Do Not Disturb", None);

    let auto_dnd_fullscreen = add_switch_row(
        &dnd_card,
        "Pause While Fullscreen",
        "Route non-critical notifications quietly into Notification Center while a fullscreen app is open.",
        initial.auto_dnd_fullscreen,
    );

    let auto_dnd_screen_share = add_switch_row(
        &dnd_card,
        "Pause While Screen Sharing",
        "Automatically hide floating banners while sharing your screen.",
        initial.auto_dnd_screen_share,
    );

    let critical_bypasses_dnd = add_switch_row(
        &dnd_card,
        "Allow Critical Alerts",
        "Still show critical notifications while Do Not Disturb is active.",
        initial.critical_bypasses_dnd,
    );

    body.pack_start(&dnd_card, false, false, 0);

    // ── History & Archive ───────────────────────────────────────────────────
    let history_card = make_section("History & Archive", None);

    let persist_history = add_switch_row(
        &history_card,
        "Keep History Across Logins",
        "Restore undismissed Notification Center items after logging back in.",
        initial.persist_history,
    );

    let archive_enabled = add_switch_row(
        &history_card,
        "Session Archive",
        "Keep dismissed notifications in an in-memory archive until you log out.",
        initial.archive_enabled,
    );

    body.pack_start(&history_card, false, false, 0);

    // ── Bottom Actions ──────────────────────────────────────────────────────
    let bottom_actions = GtkBox::new(Orientation::Horizontal, 8);
    let btn_reset = kanso_ui::button("Reset to Default", kanso_ui::Action::Secondary);
    bottom_actions.pack_end(&btn_reset, false, false, 0);
    body.pack_start(&bottom_actions, false, false, 4);

    let handles = Rc::new(NotificationsHandles {
        corner_dd,
        follow_monitor,
        max_toasts,
        timeout_secs,
        dismiss_screenshot_on_paste,
        auto_dnd_fullscreen,
        auto_dnd_screen_share,
        critical_bypasses_dnd,
        persist_history,
        archive_enabled,
    });

    type RestoreNotificationsFn = Rc<dyn Fn(NotificationsSettings, &str)>;
    let restore_settings: RestoreNotificationsFn = {
        let paths = paths.clone();
        let state = state.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let pending_apply = pending_apply.clone();
        let footer = footer.clone();
        Rc::new(move |target: NotificationsSettings, msg: &str| {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
            *state.borrow_mut() = target.clone();
            sync_widgets(&handles, &target, &suppress);
            match apply_notifications_settings(&paths, &target, false) {
                Ok(_) => footer.set_status_ok(msg),
                Err(err) => {
                    footer.set_status_warn(&format!("Failed to save notification settings: {err}"));
                }
            }
        })
    };

    // ── Wire controls ───────────────────────────────────────────────────────
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let apply_live_now = apply_live_now.clone();
        let record_history_now = record_history_now.clone();
        handles.corner_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            if let Some(&corner) = NotificationToastCorner::ALL.get(idx) {
                state.borrow_mut().toast_corner = corner;
                apply_live_now();
                record_history_now();
            }
        });
    }

    wire_switch(
        &handles.follow_monitor,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.follow_focused_monitor = b,
    );

    wire_slider(
        &handles.max_toasts,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| {
            c.max_visible_toasts =
                (v.round() as usize).clamp(MIN_VISIBLE_TOASTS, MAX_VISIBLE_TOASTS)
        },
    );

    wire_slider(
        &handles.timeout_secs,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| {
            let secs =
                (v.round() as u32).clamp(MIN_TOAST_TIMEOUT_SECONDS, MAX_TOAST_TIMEOUT_SECONDS);
            c.timeout_normal_ms = secs * 1000;
        },
    );

    wire_switch(
        &handles.dismiss_screenshot_on_paste,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.dismiss_screenshot_toast_on_paste = b,
    );

    wire_switch(
        &handles.auto_dnd_fullscreen,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.auto_dnd_fullscreen = b,
    );

    wire_switch(
        &handles.auto_dnd_screen_share,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.auto_dnd_screen_share = b,
    );

    wire_switch(
        &handles.critical_bypasses_dnd,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.critical_bypasses_dnd = b,
    );

    wire_switch(
        &handles.persist_history,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.persist_history = b,
    );

    wire_switch(
        &handles.archive_enabled,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.archive_enabled = b,
    );

    {
        let restore_settings = restore_settings.clone();
        let record_history_now = record_history_now.clone();
        btn_reset.connect_clicked(move |_| {
            restore_settings(
                NotificationsSettings::default(),
                "Reset notifications to Kanso defaults.",
            );
            record_history_now();
        });
    }

    // ── Undo / Redo / Reload ────────────────────────────────────────────────
    let do_undo: Rc<dyn Fn() -> bool> = {
        let state = state.clone();
        let history = history.clone();
        let restore_settings = restore_settings.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            let cur = state.borrow().clone();
            let mut h = history.borrow_mut();
            if *h.current() != cur {
                h.record(cur);
            }
            if let Some(prev) = h.undo() {
                drop(h);
                restore_settings(prev, "Undid notification change.");
                refresh_undo_buttons();
                true
            } else {
                false
            }
        })
    };

    let do_redo: Rc<dyn Fn() -> bool> = {
        let history = history.clone();
        let restore_settings = restore_settings.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            let next = history.borrow_mut().redo();
            if let Some(next) = next {
                restore_settings(next, "Redid notification change.");
                refresh_undo_buttons();
                true
            } else {
                false
            }
        })
    };

    let do_reset_history: Rc<dyn Fn()> = {
        let state = state.clone();
        let history = history.clone();
        let pending_apply = pending_apply.clone();
        let apply_live_now = apply_live_now.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if pending_apply.borrow().is_some() {
                apply_live_now();
            }
            history.borrow_mut().reset(state.borrow().clone());
            refresh_undo_buttons();
        })
    };

    footer.undo_btn.connect_clicked({
        let do_undo = do_undo.clone();
        move |_| {
            let _ = do_undo();
        }
    });
    footer.redo_btn.connect_clicked({
        let do_redo = do_redo.clone();
        move |_| {
            let _ = do_redo();
        }
    });

    let reload_fn: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let state = state.clone();
        let history = history.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let pending_apply = pending_apply.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
            let fresh = load_notifications_settings(&paths);
            *state.borrow_mut() = fresh.clone();
            sync_widgets(&handles, &fresh, &suppress);
            history.borrow_mut().reset(fresh);
            refresh_undo_buttons();
        })
    };

    refresh_undo_buttons();

    let undo_handle = PageUndoHandle::new(
        move || do_undo(),
        move || do_redo(),
        move || do_reset_history(),
    );

    BuiltPage {
        root: container.upcast(),
        scroller: scrolled,
        undo: Some(undo_handle),
        reload: Some(reload_fn),
        anchors: std::collections::HashMap::new(),
    }
    .with_anchor("toasts", &toasts_card)
    .with_anchor("screenshots", &screenshots_card)
    .with_anchor("dnd", &dnd_card)
    .with_anchor("history", &history_card)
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
    state: &Rc<RefCell<NotificationsSettings>>,
    suppress: &Rc<Cell<bool>>,
    apply_on_commit: &Rc<dyn Fn()>,
    record_history: &Rc<dyn Fn()>,
    mutate: M,
) where
    M: Fn(&mut NotificationsSettings, f64) + 'static,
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
    state: &Rc<RefCell<NotificationsSettings>>,
    suppress: &Rc<Cell<bool>>,
    schedule_apply: &Rc<dyn Fn()>,
    record_history: &Rc<dyn Fn()>,
    mutate: M,
) where
    M: Fn(&mut NotificationsSettings, bool) + 'static,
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

fn sync_widgets(h: &NotificationsHandles, cfg: &NotificationsSettings, suppress: &Rc<Cell<bool>>) {
    suppress.set(true);
    h.corner_dd.set_label_quiet(cfg.toast_corner.label());
    h.follow_monitor.set_active(cfg.follow_focused_monitor);
    h.max_toasts.set_value_quiet(cfg.max_visible_toasts as f64);
    h.timeout_secs
        .set_value_quiet(cfg.timeout_seconds_clamped() as f64);
    h.dismiss_screenshot_on_paste
        .set_active(cfg.dismiss_screenshot_toast_on_paste);
    h.auto_dnd_fullscreen.set_active(cfg.auto_dnd_fullscreen);
    h.auto_dnd_screen_share
        .set_active(cfg.auto_dnd_screen_share);
    h.critical_bypasses_dnd
        .set_active(cfg.critical_bypasses_dnd);
    h.persist_history.set_active(cfg.persist_history);
    h.archive_enabled.set_active(cfg.archive_enabled);
    suppress.set(false);
}
