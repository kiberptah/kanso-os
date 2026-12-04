use crate::pages::{
    disable_scroll_wheel, make_card, make_page_scaffold_with_undo, make_setting_row,
    schedule_refocus_own_window, BuiltPage, EditableSlider, PageUndoHandle,
};
use gtk::cairo::{Context, FontSlant, FontWeight, LineCap, LineJoin, LinearGradient};
use gtk::gdk::{EventMask, RGBA};
use gtk::glib::{self, SourceId};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, ComboBoxText, DrawingArea, Entry, Label, Orientation, Switch,
};
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::input::{
    apply_input_config, linear_ramp_speed_multiplier, load_input_config,
    sample_mouse_curve_for_plot, AccelProfile, InputConfig, MouseAccelCurve,
};
use kanso_settings_core::paths::KansoPaths;
use std::cell::{Cell, RefCell};
use std::f64::consts::FRAC_PI_2;
use std::f64::consts::PI;
use std::rc::Rc;
use std::time::Duration;

const PLOT_V_IN_MAX: f64 = 4.0;
const PLOT_V_OUT_MAX: f64 = 15.0;
const PLOT_SAMPLES: usize = 96;

struct CurveOptionWidget {
    curve: MouseAccelCurve,
    button: Button,
    radio_dot: DrawingArea,
}

struct InputHandles {
    mouse_speed: EditableSlider,
    mouse_curve_options: Vec<CurveOptionWidget>,
    curve_plot: DrawingArea,
    preview_speed: Rc<Cell<f64>>,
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
        "Configure Mouse sensitivity, acceleration curves, scrolling, Touchpad gestures, and Keyboard repeat — applied live to Wayfire.",
        "Changes to mouse, touchpad, and keyboard apply live.",
    );

    let state = Rc::new(RefCell::new(load_input_config(&paths)));
    let history = Rc::new(RefCell::new(UndoStack::new(state.borrow().clone())));
    let suppress = Rc::new(Cell::new(false));
    let pending_apply: Rc<RefCell<Option<SourceId>>> = Rc::new(RefCell::new(None));
    let pending_history: Rc<RefCell<Option<SourceId>>> = Rc::new(RefCell::new(None));
    let preview_speed = Rc::new(Cell::new(state.borrow().mouse_cursor_speed));
    let hovered_curve: Rc<Cell<Option<MouseAccelCurve>>> = Rc::new(Cell::new(None));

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
        "Pointer speed adjustment from -1.00 (slowest) to +1.00 (fastest); +0.10 is Kanso default.",
        -1.0,
        1.0,
        0.05,
        initial.mouse_cursor_speed,
        1.0,
        2,
        None,
    );

    // ── Mouse Acceleration Curve Selector + Live 2D Preview Plot ────────────
    let curve_section = GtkBox::new(Orientation::Vertical, 8);
    let curve_header = GtkBox::new(Orientation::Vertical, 2);
    let curve_heading = Label::new(Some("Acceleration Curve"));
    curve_heading.set_halign(Align::Start);
    curve_heading
        .style_context()
        .add_class("kanso-setting-title");
    let curve_desc = Label::new(Some(
        "Select a libinput pointer acceleration curve; preview shows output speed versus physical input speed.",
    ));
    curve_desc.set_halign(Align::Start);
    curve_desc.set_xalign(0.0);
    curve_desc.set_line_wrap(true);
    curve_desc.style_context().add_class("kanso-muted");
    curve_header.pack_start(&curve_heading, false, false, 0);
    curve_header.pack_start(&curve_desc, false, false, 0);
    curve_section.pack_start(&curve_header, false, false, 0);

    let curve_split = GtkBox::new(Orientation::Horizontal, 14);
    curve_split.set_hexpand(true);

    let selector_col = GtkBox::new(Orientation::Vertical, 6);
    selector_col.set_hexpand(true);
    selector_col.set_valign(Align::Center);

    let curve_plot = DrawingArea::new();
    curve_plot.set_size_request(264, 214);
    curve_plot.set_vexpand(true);
    {
        let state = state.clone();
        let preview_speed = preview_speed.clone();
        let hovered_curve = hovered_curve.clone();
        curve_plot.connect_draw(move |da, cr| {
            let active = state.borrow().mouse_accel_profile;
            draw_accel_curve_plot(da, cr, active, hovered_curve.get(), preview_speed.get());
            glib::Propagation::Proceed
        });
    }

    let plot_frame = GtkBox::new(Orientation::Vertical, 0);
    plot_frame
        .style_context()
        .add_class("kanso-curve-plot-frame");
    plot_frame.set_valign(Align::Fill);
    plot_frame.pack_start(&curve_plot, true, true, 0);

    let mut mouse_curve_options = Vec::with_capacity(MouseAccelCurve::ALL.len());
    for curve in MouseAccelCurve::ALL {
        let btn = Button::new();
        btn.set_hexpand(true);
        btn.style_context().add_class("kanso-curve-option");
        if curve == initial.mouse_accel_profile {
            btn.style_context().add_class("kanso-curve-option-active");
        }
        btn.add_events(EventMask::ENTER_NOTIFY_MASK | EventMask::LEAVE_NOTIFY_MASK);
        disable_scroll_wheel(&btn);

        let inner = GtkBox::new(Orientation::Horizontal, 10);
        inner.set_hexpand(true);

        let radio_dot = DrawingArea::new();
        radio_dot.set_size_request(16, 16);
        radio_dot.set_valign(Align::Center);
        {
            let state = state.clone();
            radio_dot.connect_draw(move |da, cr| {
                let selected = state.borrow().mouse_accel_profile == curve;
                draw_radio_dot(da, cr, selected);
                glib::Propagation::Proceed
            });
        }

        let text_col = GtkBox::new(Orientation::Vertical, 1);
        text_col.set_hexpand(true);
        text_col.set_valign(Align::Center);

        let name_lbl = Label::new(Some(curve.name()));
        name_lbl.set_halign(Align::Start);
        name_lbl.set_xalign(0.0);
        name_lbl.style_context().add_class("kanso-curve-title");

        let sub_lbl = Label::new(Some(curve.subtitle()));
        sub_lbl.set_halign(Align::Start);
        sub_lbl.set_xalign(0.0);
        sub_lbl.set_line_wrap(true);
        sub_lbl.style_context().add_class("kanso-curve-subtitle");

        text_col.pack_start(&name_lbl, false, false, 0);
        text_col.pack_start(&sub_lbl, false, false, 0);

        inner.pack_start(&radio_dot, false, false, 0);
        inner.pack_start(&text_col, true, true, 0);
        btn.add(&inner);

        // Hover comparison preview on the 2D plot
        {
            let hovered_curve = hovered_curve.clone();
            let curve_plot = curve_plot.clone();
            btn.connect_enter_notify_event(move |_, _| {
                hovered_curve.set(Some(curve));
                curve_plot.queue_draw();
                glib::Propagation::Proceed
            });
        }
        {
            let hovered_curve = hovered_curve.clone();
            let curve_plot = curve_plot.clone();
            btn.connect_leave_notify_event(move |_, _| {
                if hovered_curve.get() == Some(curve) {
                    hovered_curve.set(None);
                    curve_plot.queue_draw();
                }
                glib::Propagation::Proceed
            });
        }

        selector_col.pack_start(&btn, false, false, 0);
        mouse_curve_options.push(CurveOptionWidget {
            curve,
            button: btn,
            radio_dot,
        });
    }

    curve_split.pack_start(&selector_col, true, true, 0);
    curve_split.pack_end(&plot_frame, false, false, 0);
    curve_section.pack_start(&curve_split, false, false, 0);
    mouse_card.pack_start(&curve_section, false, false, 2);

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
        mouse_curve_options,
        curve_plot,
        preview_speed,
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

    // Live 2D plot update while dragging Pointer Sensitivity slider
    {
        let preview_speed = handles.preview_speed.clone();
        let curve_plot = handles.curve_plot.clone();
        handles.mouse_speed.scale.connect_value_changed(move |sc| {
            preview_speed.set(sc.value().clamp(-1.0, 1.0));
            curve_plot.queue_draw();
        });
    }

    {
        let preview_speed = handles.preview_speed.clone();
        let curve_plot = handles.curve_plot.clone();
        wire_slider(
            &handles.mouse_speed,
            &state,
            &suppress,
            &schedule_live_apply,
            &schedule_history_commit,
            move |c, v| {
                c.mouse_cursor_speed = v;
                preview_speed.set(v);
                curve_plot.queue_draw();
            },
        );
    }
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

    // Wire mouse acceleration curve buttons
    for opt in &handles.mouse_curve_options {
        let curve = opt.curve;
        let state = state.clone();
        let suppress = suppress.clone();
        let handles_ref = handles.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        opt.button.connect_clicked(move |_| {
            if suppress.get() {
                return;
            }
            if state.borrow().mouse_accel_profile == curve {
                return;
            }
            state.borrow_mut().mouse_accel_profile = curve;
            sync_curve_selector(&handles_ref, curve);
            schedule();
            record();
        });
    }

    // Wire touchpad acceleration dropdown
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

fn lookup_theme_rgba(da: &DrawingArea, token: &str, fallback: (f64, f64, f64, f64)) -> RGBA {
    da.style_context()
        .lookup_color(token)
        .unwrap_or_else(|| RGBA::new(fallback.0, fallback.1, fallback.2, fallback.3))
}

fn draw_radio_dot(da: &DrawingArea, cr: &Context, selected: bool) {
    let a = da.allocation();
    let cx = a.width() as f64 / 2.0;
    let cy = a.height() as f64 / 2.0;
    let radius = (a.width().min(a.height()) as f64 / 2.0 - 1.5).max(3.0);

    let accent = lookup_theme_rgba(da, "kanso_accent", (0.23, 0.51, 0.96, 1.0));
    let accent_fg = lookup_theme_rgba(da, "kanso_accent_fg", (1.0, 1.0, 1.0, 1.0));
    let muted = lookup_theme_rgba(da, "kanso_fg_muted", (0.62, 0.62, 0.62, 1.0));

    if selected {
        cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
        cr.set_source_rgba(accent.red(), accent.green(), accent.blue(), 1.0);
        let _ = cr.fill();

        cr.arc(cx, cy, radius * 0.42, 0.0, 2.0 * PI);
        cr.set_source_rgba(accent_fg.red(), accent_fg.green(), accent_fg.blue(), 1.0);
        let _ = cr.fill();
    } else {
        cr.arc(cx, cy, radius - 0.5, 0.0, 2.0 * PI);
        cr.set_source_rgba(muted.red(), muted.green(), muted.blue(), 0.55);
        cr.set_line_width(1.5);
        let _ = cr.stroke();
    }
}

fn rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

fn draw_accel_curve_plot(
    da: &DrawingArea,
    cr: &Context,
    active_curve: MouseAccelCurve,
    hovered_curve: Option<MouseAccelCurve>,
    speed: f64,
) {
    let alloc = da.allocation();
    let w = alloc.width() as f64;
    let h = alloc.height() as f64;
    if w < 60.0 || h < 60.0 {
        return;
    }

    let accent = lookup_theme_rgba(da, "kanso_accent", (0.23, 0.51, 0.96, 1.0));
    let fg = lookup_theme_rgba(da, "kanso_fg", (0.93, 0.93, 0.93, 1.0));
    let muted = lookup_theme_rgba(da, "kanso_fg_muted", (0.62, 0.62, 0.62, 1.0));
    let border = lookup_theme_rgba(da, "kanso_border", (1.0, 1.0, 1.0, 0.14));

    let pad_left = 26.0;
    let pad_right = 10.0;
    let pad_top = 26.0;
    let pad_bottom = 24.0;

    let plot_x = pad_left;
    let plot_y = pad_top;
    let plot_w = (w - pad_left - pad_right).max(16.0);
    let plot_h = (h - pad_top - pad_bottom).max(16.0);

    let to_px = |v_in: f64, v_out: f64| -> (f64, f64) {
        let nx = (v_in / PLOT_V_IN_MAX).clamp(0.0, 1.0);
        let ny = (v_out / PLOT_V_OUT_MAX).clamp(0.0, 4.0);
        (plot_x + nx * plot_w, plot_y + plot_h - ny * plot_h)
    };

    // Header: active curve name (OS-neutral) + live speed indicator
    cr.select_font_face("Sans", FontSlant::Normal, FontWeight::Bold);
    cr.set_font_size(11.5);
    cr.set_source_rgba(fg.red(), fg.green(), fg.blue(), 0.95);
    cr.move_to(plot_x, 16.0);
    let _ = cr.show_text(active_curve.name());

    let badge = match hovered_curve {
        Some(h) if h != active_curve => format!("vs {}", h.name()),
        _ => match active_curve {
            MouseAccelCurve::Flat => format!("{:.2}x", (1.0 + speed.clamp(-1.0, 1.0)).max(0.005)),
            MouseAccelCurve::LinearRamp => {
                format!("{:.2}x", linear_ramp_speed_multiplier(speed))
            }
            MouseAccelCurve::Adaptive | MouseAccelCurve::Progressive => {
                format!("Speed {:+.2}", speed.clamp(-1.0, 1.0))
            }
        },
    };
    cr.select_font_face("Sans", FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(10.0);
    if let Ok(ext) = cr.text_extents(&badge) {
        cr.set_source_rgba(muted.red(), muted.green(), muted.blue(), 0.9);
        cr.move_to((plot_x + plot_w - ext.width()).max(plot_x + 70.0), 15.5);
        let _ = cr.show_text(&badge);
    }

    // Subtle plot backdrop & clip region
    let _ = cr.save();
    rounded_rect(cr, plot_x, plot_y, plot_w, plot_h, 6.0);
    cr.set_source_rgba(muted.red(), muted.green(), muted.blue(), 0.05);
    let _ = cr.fill_preserve();
    cr.clip();

    // Subtle 4x4 grid lines
    cr.set_source_rgba(border.red(), border.green(), border.blue(), 0.55);
    cr.set_line_width(0.8);
    for i in 1..4 {
        let frac = i as f64 / 4.0;
        let gx = plot_x + frac * plot_w;
        cr.move_to(gx, plot_y);
        cr.line_to(gx, plot_y + plot_h);
        let gy = plot_y + frac * plot_h;
        cr.move_to(plot_x, gy);
        cr.line_to(plot_x + plot_w, gy);
    }
    let _ = cr.stroke();

    // Dashed 1:1 reference line (v_out = v_in)
    let (r0x, r0y) = to_px(0.0, 0.0);
    let (r1x, r1y) = to_px(PLOT_V_IN_MAX, PLOT_V_IN_MAX);
    cr.set_source_rgba(muted.red(), muted.green(), muted.blue(), 0.42);
    cr.set_line_width(1.0);
    cr.set_dash(&[3.5, 3.5], 0.0);
    cr.move_to(r0x, r0y);
    cr.line_to(r1x, r1y);
    let _ = cr.stroke();
    cr.set_dash(&[], 0.0);

    cr.select_font_face("Sans", FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(9.0);
    cr.set_source_rgba(muted.red(), muted.green(), muted.blue(), 0.65);
    cr.move_to(r1x - 20.0, r1y - 4.0);
    let _ = cr.show_text("1:1");

    // Ghost strokes for unselected curves so shapes are recognizable at a glance
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    for curve in MouseAccelCurve::ALL {
        if curve == active_curve {
            continue;
        }
        let is_hovered = hovered_curve == Some(curve);
        let pts = sample_mouse_curve_for_plot(curve, speed, PLOT_V_IN_MAX, PLOT_SAMPLES);
        if let Some(&(x0, y0)) = pts.first() {
            let (px0, py0) = to_px(x0, y0);
            cr.move_to(px0, py0);
            for &(vx, vy) in pts.iter().skip(1) {
                let (px, py) = to_px(vx, vy);
                cr.line_to(px, py);
            }
            if is_hovered {
                cr.set_source_rgba(fg.red(), fg.green(), fg.blue(), 0.60);
                cr.set_line_width(1.65);
                cr.set_dash(&[4.5, 3.0], 0.0);
            } else {
                cr.set_source_rgba(muted.red(), muted.green(), muted.blue(), 0.22);
                cr.set_line_width(1.1);
                cr.set_dash(&[], 0.0);
            }
            let _ = cr.stroke();
            cr.set_dash(&[], 0.0);
        }
    }

    // Active curve area fill + bold accent stroke
    let active_pts = sample_mouse_curve_for_plot(active_curve, speed, PLOT_V_IN_MAX, PLOT_SAMPLES);
    if let Some(&(x0, y0)) = active_pts.first() {
        let (px0, py0) = to_px(x0, y0);
        cr.move_to(px0, plot_y + plot_h);
        cr.line_to(px0, py0);
        for &(vx, vy) in active_pts.iter().skip(1) {
            let (px, py) = to_px(vx, vy);
            cr.line_to(px, py);
        }
        let last_x = to_px(PLOT_V_IN_MAX, 0.0).0;
        cr.line_to(last_x, plot_y + plot_h);
        cr.close_path();

        let grad = LinearGradient::new(0.0, plot_y, 0.0, plot_y + plot_h);
        grad.add_color_stop_rgba(0.0, accent.red(), accent.green(), accent.blue(), 0.24);
        grad.add_color_stop_rgba(1.0, accent.red(), accent.green(), accent.blue(), 0.02);
        let _ = cr.set_source(&grad);
        let _ = cr.fill();

        cr.move_to(px0, py0);
        for &(vx, vy) in active_pts.iter().skip(1) {
            let (px, py) = to_px(vx, vy);
            cr.line_to(px, py);
        }
        cr.set_source_rgba(accent.red(), accent.green(), accent.blue(), 1.0);
        cr.set_line_width(2.4);
        let _ = cr.stroke();
    }

    let _ = cr.restore();

    // Crisp outer border & L-axis highlight
    rounded_rect(cr, plot_x, plot_y, plot_w, plot_h, 6.0);
    cr.set_source_rgba(border.red(), border.green(), border.blue(), 0.85);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Axis labels: Input Speed (bottom) & Output Speed (left rotated)
    cr.select_font_face("Sans", FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(10.0);
    cr.set_source_rgba(muted.red(), muted.green(), muted.blue(), 0.90);

    let x_label = "Input Speed";
    if let Ok(ext) = cr.text_extents(x_label) {
        cr.move_to(plot_x + (plot_w - ext.width()) / 2.0, h - 7.0);
        let _ = cr.show_text(x_label);
    }

    let y_label = "Output Speed";
    if let Ok(ext) = cr.text_extents(y_label) {
        let _ = cr.save();
        cr.translate(14.0, plot_y + (plot_h + ext.width()) / 2.0);
        cr.rotate(-FRAC_PI_2);
        cr.move_to(0.0, 0.0);
        let _ = cr.show_text(y_label);
        let _ = cr.restore();
    }
}

fn sync_curve_selector(h: &InputHandles, active: MouseAccelCurve) {
    for opt in &h.mouse_curve_options {
        let ctx = opt.button.style_context();
        if opt.curve == active {
            ctx.add_class("kanso-curve-option-active");
        } else {
            ctx.remove_class("kanso-curve-option-active");
        }
        opt.radio_dot.queue_draw();
    }
    h.curve_plot.queue_draw();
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
    h.preview_speed.set(cfg.mouse_cursor_speed);
    sync_curve_selector(h, cfg.mouse_accel_profile);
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
