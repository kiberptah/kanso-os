use crate::pages::{
    disable_scroll_wheel, make_card, make_page_scaffold_with_undo, make_setting_row,
    schedule_refocus_own_window, BuiltPage, EditableSlider, PageUndoHandle,
};
use gtk::glib::{self, SourceId};
use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, ComboBoxText, Entry, Orientation, Switch};
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::input::{
    apply_input_config, load_input_config, AccelProfile, InputConfig,
};
use kanso_settings_core::paths::KansoPaths;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

struct InputHandles {
    mouse_speed: EditableSlider,
    mouse_accel: ComboBoxText,
    mouse_scroll: EditableSlider,
    mouse_natural: Switch,
    left_handed: Switch,
    middle_emu: Switch,
    cursor_size: EditableSlider,

    tp_speed: EditableSlider,
    tp_accel: ComboBoxText,
    tp_scroll: EditableSlider,
    tp_tap: Switch,
    tp_natural: Switch,
    tp_drag: Switch,
    tp_dwt: Switch,

    kb_layout: Entry,
    kb_variant: Entry,
    kb_delay: EditableSlider,
    kb_rate: EditableSlider,
    kb_numlock: Switch,
}

pub fn build_input_page(paths: KansoPaths) -> BuiltPage {
    let (container, scrolled, body, footer) = make_page_scaffold_with_undo(
        "Input",
        "Configure Mouse sensitivity, acceleration profile, scrolling, Touchpad gestures, and Keyboard repeat — applied live to Wayfire.",
        "Changes to mouse, touchpad, and keyboard apply live.",
    );

    let state = Rc::new(RefCell::new(load_input_config(&paths)));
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
            let source_id = glib::timeout_add_local_once(Duration::from_millis(65), move || {
                pending_apply_inner.borrow_mut().take();
                let cfg = state.borrow().clone();
                match apply_input_config(&paths, &cfg, false) {
                    Ok(_) => {
                        schedule_refocus_own_window();
                        footer.set_status_ok("Applied live to wayfire.ini [input].");
                    }
                    Err(err) => {
                        footer.set_status_warn(&format!("Failed to save input settings: {err}"));
                    }
                }
            });
            *pending_apply.borrow_mut() = Some(source_id);
        })
    };

    let initial = state.borrow().clone();

    // ── Card 1: Mouse ───────────────────────────────────────────────────────
    let mouse_card = make_card(
        "Mouse",
        Some("Adjust pointer sensitivity, acceleration curve, wheel scroll speed, and button behavior via libinput."),
    );

    let mouse_speed = EditableSlider::add_row(
        &mouse_card,
        "Pointer Sensitivity (Speed)",
        "Pointer speed adjustment from -1.00 (slowest) to +1.00 (fastest); 0.00 is default.",
        -1.0,
        1.0,
        0.05,
        initial.mouse_cursor_speed,
        1.0,
        2,
        None,
    );

    let (accel_row, accel_ctrl) = make_setting_row(
        "Acceleration Profile",
        "Choose 'Flat' for raw 1:1 pointer movement without acceleration, or 'Adaptive' for standard speed-based scaling.",
    );
    let mouse_accel = build_accel_combo(initial.mouse_accel_profile);
    accel_ctrl.pack_start(&mouse_accel, false, false, 0);
    mouse_card.pack_start(&accel_row, false, false, 0);

    let mouse_scroll = EditableSlider::add_row(
        &mouse_card,
        "Scroll Speed",
        "Mouse scroll wheel speed multiplier (1.00x is default).",
        0.1,
        5.0,
        0.1,
        initial.mouse_scroll_speed,
        1.0,
        2,
        Some("x"),
    );

    let mouse_natural = add_switch_row(
        &mouse_card,
        "Natural Scrolling",
        "Invert mouse wheel scroll direction so content moves with finger direction.",
        initial.mouse_natural_scroll,
    );
    let left_handed = add_switch_row(
        &mouse_card,
        "Left-Handed Mode",
        "Swap primary (left) and secondary (right) mouse buttons.",
        initial.left_handed_mode,
    );
    let middle_emu = add_switch_row(
        &mouse_card,
        "Middle-Click Emulation",
        "Press left and right buttons simultaneously to trigger middle click.",
        initial.middle_emulation,
    );

    let cursor_size = EditableSlider::add_row(
        &mouse_card,
        "Cursor Size",
        "Pointer cursor size in pixels (synced across Wayfire and GTK).",
        16.0,
        64.0,
        4.0,
        initial.cursor_size as f64,
        1.0,
        0,
        Some("px"),
    );

    let mouse_footer = GtkBox::new(Orientation::Horizontal, 10);
    let reset_btn = Button::with_label("Reset Input Defaults");
    reset_btn.style_context().add_class("kanso-btn-secondary");
    mouse_footer.pack_end(&reset_btn, false, false, 0);
    mouse_card.pack_start(&mouse_footer, false, false, 4);
    body.pack_start(&mouse_card, false, false, 0);

    // ── Card 2: Touchpad ────────────────────────────────────────────────────
    let tp_card = make_card(
        "Touchpad",
        Some("Laptop touchpad speed, scrolling, tap gestures, and palm rejection."),
    );

    let tp_speed = EditableSlider::add_row(
        &tp_card,
        "Touchpad Sensitivity (Speed)",
        "Touchpad pointer speed from -1.00 to +1.00.",
        -1.0,
        1.0,
        0.05,
        initial.touchpad_cursor_speed,
        1.0,
        2,
        None,
    );

    let (tp_accel_row, tp_accel_ctrl) = make_setting_row(
        "Touchpad Acceleration Profile",
        "Pointer acceleration curve for touchpad devices.",
    );
    let tp_accel = build_accel_combo(initial.touchpad_accel_profile);
    tp_accel_ctrl.pack_start(&tp_accel, false, false, 0);
    tp_card.pack_start(&tp_accel_row, false, false, 0);

    let tp_scroll = EditableSlider::add_row(
        &tp_card,
        "Touchpad Scroll Speed",
        "Touchpad scroll speed multiplier.",
        0.1,
        5.0,
        0.1,
        initial.touchpad_scroll_speed,
        1.0,
        2,
        Some("x"),
    );

    let tp_tap = add_switch_row(
        &tp_card,
        "Tap to Click",
        "Tap the touchpad lightly instead of physically pressing it.",
        initial.tap_to_click,
    );
    let tp_natural = add_switch_row(
        &tp_card,
        "Natural Scrolling (Touchpad)",
        "Invert two-finger scrolling direction on touchpads.",
        initial.natural_scroll,
    );
    let tp_drag = add_switch_row(
        &tp_card,
        "Tap and Drag",
        "Double-tap and hold to drag windows or select text.",
        initial.tap_and_drag,
    );
    let tp_dwt = add_switch_row(
        &tp_card,
        "Disable Touchpad While Typing",
        "Suppress accidental palm touches during keyboard input.",
        initial.disable_touchpad_while_typing,
    );
    body.pack_start(&tp_card, false, false, 0);

    // ── Card 3: Keyboard ────────────────────────────────────────────────────
    let kb_card = make_card(
        "Keyboard",
        Some("Key repeat timing, XKB layout/variant, and startup NumLock state."),
    );

    let kb_delay = EditableSlider::add_row(
        &kb_card,
        "Key Repeat Delay",
        "Time a key must be held before repeating starts.",
        100.0,
        1000.0,
        25.0,
        initial.kb_repeat_delay as f64,
        1.0,
        0,
        Some("ms"),
    );
    let kb_rate = EditableSlider::add_row(
        &kb_card,
        "Key Repeat Rate",
        "Characters per second once repeating starts.",
        10.0,
        100.0,
        5.0,
        initial.kb_repeat_rate as f64,
        1.0,
        0,
        Some("/s"),
    );
    let kb_numlock = add_switch_row(
        &kb_card,
        "Enable NumLock on Startup",
        "Turn NumLock on automatically when Wayfire starts.",
        initial.kb_numlock_default_state,
    );

    let (layout_row, layout_ctrl) = make_setting_row(
        "XKB Layout",
        "Comma-separated keyboard layouts (e.g. 'us' or 'us,de').",
    );
    let kb_layout = Entry::new();
    kb_layout.set_width_chars(20);
    kb_layout.set_text(&initial.xkb_layout);
    layout_ctrl.pack_start(&kb_layout, false, false, 0);
    kb_card.pack_start(&layout_row, false, false, 0);

    let (var_row, var_ctrl) = make_setting_row(
        "XKB Variant",
        "Optional layout variant (e.g. 'dvorak', 'colemak', or blank).",
    );
    let kb_variant = Entry::new();
    kb_variant.set_width_chars(20);
    kb_variant.set_text(&initial.xkb_variant);
    var_ctrl.pack_start(&kb_variant, false, false, 0);
    kb_card.pack_start(&var_row, false, false, 0);

    let kb_footer = GtkBox::new(Orientation::Horizontal, 8);
    let apply_kb_btn = Button::with_label("Apply Keyboard Layout");
    apply_kb_btn.style_context().add_class("kanso-btn-primary");
    kb_footer.pack_end(&apply_kb_btn, false, false, 0);
    kb_card.pack_start(&kb_footer, false, false, 0);
    body.pack_start(&kb_card, false, false, 0);

    let handles = Rc::new(InputHandles {
        mouse_speed,
        mouse_accel,
        mouse_scroll,
        mouse_natural,
        left_handed,
        middle_emu,
        cursor_size,
        tp_speed,
        tp_accel,
        tp_scroll,
        tp_tap,
        tp_natural,
        tp_drag,
        tp_dwt,
        kb_layout,
        kb_variant,
        kb_delay,
        kb_rate,
        kb_numlock,
    });

    type RestoreInputFn = Rc<dyn Fn(InputConfig, &str)>;
    let restore_input: RestoreInputFn = {
        let paths = paths.clone();
        let state = state.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let footer = footer.clone();
        Rc::new(move |target: InputConfig, msg: &str| {
            *state.borrow_mut() = target.clone();
            let _ = apply_input_config(&paths, &target, false);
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
        let restore_input = restore_input.clone();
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
                restore_input(cfg, "Undid last Input change.");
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
        let restore_input = restore_input.clone();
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
                restore_input(cfg, "Redid Input change.");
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
                let _ = apply_input_config(&paths, &cfg, false);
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

    wire_slider(
        &handles.mouse_speed,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.mouse_cursor_speed = v,
    );
    wire_slider(
        &handles.mouse_scroll,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.mouse_scroll_speed = v,
    );
    wire_slider(
        &handles.cursor_size,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.cursor_size = v.round() as i32,
    );
    wire_slider(
        &handles.tp_speed,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.touchpad_cursor_speed = v,
    );
    wire_slider(
        &handles.tp_scroll,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.touchpad_scroll_speed = v,
    );
    wire_slider(
        &handles.kb_delay,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.kb_repeat_delay = v.round() as i32,
    );
    wire_slider(
        &handles.kb_rate,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        |c, v| c.kb_repeat_rate = v.round() as i32,
    );

    // Wire acceleration dropdowns
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        handles.mouse_accel.connect_changed(move |combo| {
            if suppress.get() {
                return;
            }
            if let Some(idx) = combo.active() {
                state.borrow_mut().mouse_accel_profile = AccelProfile::from_index(idx);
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
        handles.tp_accel.connect_changed(move |combo| {
            if suppress.get() {
                return;
            }
            if let Some(idx) = combo.active() {
                state.borrow_mut().touchpad_accel_profile = AccelProfile::from_index(idx);
                schedule();
                record();
            }
        });
    }

    // Wire switches
    wire_switch(
        &handles.mouse_natural,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.mouse_natural_scroll = b,
    );
    wire_switch(
        &handles.left_handed,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.left_handed_mode = b,
    );
    wire_switch(
        &handles.middle_emu,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.middle_emulation = b,
    );
    wire_switch(
        &handles.tp_tap,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.tap_to_click = b,
    );
    wire_switch(
        &handles.tp_natural,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.natural_scroll = b,
    );
    wire_switch(
        &handles.tp_drag,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.tap_and_drag = b,
    );
    wire_switch(
        &handles.tp_dwt,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.disable_touchpad_while_typing = b,
    );
    wire_switch(
        &handles.kb_numlock,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.kb_numlock_default_state = b,
    );

    // Wire Apply Keyboard Layout button
    {
        let handles = handles.clone();
        let state = state.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        apply_kb_btn.connect_clicked(move |_| {
            {
                let mut cfg = state.borrow_mut();
                cfg.xkb_layout = handles.kb_layout.text().trim().to_string();
                cfg.xkb_variant = handles.kb_variant.text().trim().to_string();
            }
            schedule();
            record();
        });
    }

    // Wire Reset Input Defaults
    {
        let handles = handles.clone();
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        let footer = footer.clone();
        reset_btn.connect_clicked(move |_| {
            let defaults = InputConfig::default();
            *state.borrow_mut() = defaults.clone();
            sync_widgets(&handles, &defaults, &suppress);
            schedule();
            record();
            footer.set_status_ok("Reset Mouse, Touchpad, and Keyboard to Kanso defaults.");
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
            let reloaded = load_input_config(&paths);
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
    }
}

fn add_switch_row(card: &GtkBox, title: &str, description: &str, initial: bool) -> Switch {
    let (row, ctrl) = make_setting_row(title, description);
    let sw = Switch::new();
    sw.set_active(initial);
    ctrl.pack_start(&sw, false, false, 0);
    card.pack_start(&row, false, false, 0);
    sw
}

fn build_accel_combo(active: AccelProfile) -> ComboBoxText {
    let combo = ComboBoxText::new();
    combo.set_width_request(210);
    disable_scroll_wheel(&combo);
    for profile in AccelProfile::ALL {
        combo.append_text(profile.label());
    }
    combo.set_active(Some(active.index()));
    combo
}

fn wire_slider<M>(
    slider: &EditableSlider,
    state: &Rc<RefCell<InputConfig>>,
    suppress: &Rc<Cell<bool>>,
    schedule_apply: &Rc<dyn Fn()>,
    schedule_history: &Rc<dyn Fn()>,
    mutate: M,
) where
    M: Fn(&mut InputConfig, f64) + 'static,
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
    state: &Rc<RefCell<InputConfig>>,
    suppress: &Rc<Cell<bool>>,
    schedule_apply: &Rc<dyn Fn()>,
    record_history: &Rc<dyn Fn()>,
    mutate: M,
) where
    M: Fn(&mut InputConfig, bool) + 'static,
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

fn sync_widgets(h: &InputHandles, cfg: &InputConfig, suppress: &Rc<Cell<bool>>) {
    suppress.set(true);
    h.mouse_speed.set_value_quiet(cfg.mouse_cursor_speed);
    h.mouse_accel
        .set_active(Some(cfg.mouse_accel_profile.index()));
    h.mouse_scroll.set_value_quiet(cfg.mouse_scroll_speed);
    h.mouse_natural.set_active(cfg.mouse_natural_scroll);
    h.left_handed.set_active(cfg.left_handed_mode);
    h.middle_emu.set_active(cfg.middle_emulation);
    h.cursor_size.set_value_quiet(cfg.cursor_size as f64);

    h.tp_speed.set_value_quiet(cfg.touchpad_cursor_speed);
    h.tp_accel
        .set_active(Some(cfg.touchpad_accel_profile.index()));
    h.tp_scroll.set_value_quiet(cfg.touchpad_scroll_speed);
    h.tp_tap.set_active(cfg.tap_to_click);
    h.tp_natural.set_active(cfg.natural_scroll);
    h.tp_drag.set_active(cfg.tap_and_drag);
    h.tp_dwt.set_active(cfg.disable_touchpad_while_typing);

    h.kb_layout.set_text(&cfg.xkb_layout);
    h.kb_variant.set_text(&cfg.xkb_variant);
    h.kb_delay.set_value_quiet(cfg.kb_repeat_delay as f64);
    h.kb_rate.set_value_quiet(cfg.kb_repeat_rate as f64);
    h.kb_numlock.set_active(cfg.kb_numlock_default_state);
    suppress.set(false);
}
