use crate::layer_shell;
use crate::pages::{
    bind_setting_label_highlight, make_page_scaffold_with_undo, make_section, make_setting_row,
    schedule_refocus_own_window, BuiltPage, DropdownButton, EditableSlider, PageUndoHandle,
    UndoFooter,
};
use gtk::cairo::{Context, FontSlant, FontWeight};
use gtk::gdk::{Cursor, Display as GdkDisplay, EventMask, Monitor, RGBA};
use gtk::glib::{self, SourceId};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DrawingArea, FlowBox, Label, Orientation, SelectionMode, Switch,
    Window, WindowType,
};
use kanso_settings_core::displays::{
    apply_display_layout, apply_topology_preset, attach_and_normalize_after_drop,
    can_disable_display, compute_auto_scaled_layout, count_kanshi_profiles, describe_app_scale,
    detect_topology_preset, discover_running_apps, format_refresh_mhz, format_resolution_label,
    format_scale_percent, hint_xwayland_primary, layouts_differ, load_app_scales,
    load_display_preferences, normalize_layout_origin, persist_kanshi_profile, probe_backlight,
    probe_gpu_summary, query_live_displays, remove_app_scale, repack_after_logical_resize,
    save_app_scales, save_display_preferences, set_backlight_percent, snap_drag_position,
    test_display_layout, upsert_app_scale, AppScaleOverride, DisplayHead, DisplayPreferences,
    DisplaySnapGuide, DisplayTopologyPreset, DisplayTransform, RunningAppCandidate,
    SnapGuideOrientation, APP_SCALE_MAX, APP_SCALE_MIN, CONFIRM_REVERT_SECONDS, DISPLAY_SCALE_MAX,
    DISPLAY_SCALE_MIN,
};
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::paths::KansoPaths;
use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::fs;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const CANVAS_HEIGHT_PX: i32 = 220;
const CANVAS_PADDING_PX: f64 = 26.0;
const SNAP_THRESHOLD_LOGICAL: i32 = 56;

#[derive(Debug, Clone, Copy, Default)]
struct CanvasTransform {
    scale: f64,
    offset_x: f64,
    offset_y: f64,
}

#[derive(Debug, Clone, Copy)]
struct DragState {
    head_idx: usize,
    start_ptr_x: f64,
    start_ptr_y: f64,
    start_head_x: i32,
    start_head_y: i32,
    moved: bool,
}

struct DisplaysModel {
    live_heads: Vec<DisplayHead>,
    draft_heads: Vec<DisplayHead>,
    selected_idx: usize,
    prefs: DisplayPreferences,
    resolutions_cache: Vec<(i32, i32)>,
    refresh_cache: Vec<i32>,
    orientation_cache: Vec<DisplayTransform>,
    topology_options: Vec<DisplayTopologyPreset>,
    snap_guides: Vec<DisplaySnapGuide>,
    drag: Option<DragState>,
    transform: CanvasTransform,
    error_message: Option<String>,
}

struct DisplayPageHandles {
    pending_bar: GtkBox,
    pending_label: Label,
    apply_btn: Button,
    discard_btn: Button,

    canvas: DrawingArea,
    selector_row: FlowBox,
    topology_row: GtkBox,
    topology_dd: DropdownButton,
    identify_btn: Button,
    auto_scale_btn: Button,

    empty_notice_box: GtkBox,
    empty_notice_lbl: Label,

    detail_card: GtkBox,
    detail_title: Label,
    detail_subtitle: Label,
    enabled_switch: Switch,
    enabled_desc: Label,
    primary_row: GtkBox,
    primary_btn: Button,
    primary_badge: Label,
    resolution_dd: DropdownButton,
    refresh_dd: DropdownButton,
    scale_desc: Label,
    scale_preset_box: FlowBox,
    scale_slider: EditableSlider,
    orientation_dd: DropdownButton,
    vrr_switch: Switch,
    vrr_desc: Label,

    auto_scale_switch: Switch,
    panel_val_lbl: Label,
    kanshi_val_lbl: Label,
}

type RefreshSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

pub fn build_displays_page(paths: KansoPaths) -> BuiltPage {
    let (container, scrolled, body, footer) = make_page_scaffold_with_undo(
        "Displays",
        &[
            ("Arrangement", "displays#arrangement"),
            ("Selected display", "displays#display"),
            ("App scaling", "displays#app-scaling"),
            ("Scaling and profiles", "displays#profiles"),
        ],
        "Apply changes to preview your layout for 15 seconds.",
    );

    let initial_prefs = load_display_preferences(&paths);
    let (initial_heads, initial_error) = match query_live_displays() {
        Ok(h) => (h, None),
        Err(e) => (Vec::new(), Some(e)),
    };

    let model = Rc::new(RefCell::new(DisplaysModel {
        live_heads: initial_heads.clone(),
        draft_heads: initial_heads.clone(),
        selected_idx: 0,
        prefs: initial_prefs.clone(),
        resolutions_cache: Vec::new(),
        refresh_cache: Vec::new(),
        orientation_cache: Vec::new(),
        topology_options: Vec::new(),
        snap_guides: Vec::new(),
        drag: None,
        transform: CanvasTransform::default(),
        error_message: initial_error,
    }));

    let history = Rc::new(RefCell::new(UndoStack::new(initial_heads)));
    let suppress = Rc::new(Cell::new(false));
    let identify_windows: Rc<RefCell<Vec<Window>>> = Rc::new(RefCell::new(Vec::new()));
    let identify_timer: Rc<RefCell<Option<SourceId>>> = Rc::new(RefCell::new(None));

    // ── Pending Changes Action Bar ──────────────────────────────────────────
    let pending_bar = GtkBox::new(Orientation::Horizontal, 10);
    pending_bar
        .style_context()
        .add_class("kanso-display-pending-bar");
    let pending_label = Label::new(Some("Preview changes for 15 seconds before saving."));
    pending_label.set_halign(Align::Start);
    pending_label.set_xalign(0.0);
    pending_label.set_hexpand(true);
    pending_label.set_line_wrap(true);
    pending_label.style_context().add_class("kanso-body-lg");
    pending_label
        .style_context()
        .add_class("kanso-setting-title");

    let discard_btn = kanso_ui::button("Discard", kanso_ui::Action::Secondary);
    let apply_btn = kanso_ui::button("Apply Changes", kanso_ui::Action::Primary);

    pending_bar.pack_start(&pending_label, true, true, 0);
    pending_bar.pack_end(&apply_btn, false, false, 0);
    pending_bar.pack_end(&discard_btn, false, false, 0);
    body.pack_start(&pending_bar, false, false, 0);

    // ── Error / Empty Notice Box ────────────────────────────────────────────
    let empty_notice_box = make_section("Display connection", None);
    let empty_notice_lbl = Label::new(None);
    empty_notice_lbl.set_halign(Align::Start);
    empty_notice_lbl.set_xalign(0.0);
    empty_notice_lbl.set_line_wrap(true);
    empty_notice_lbl.style_context().add_class("kanso-caption");
    empty_notice_lbl.style_context().add_class("kanso-muted");
    empty_notice_box.pack_start(&empty_notice_lbl, false, false, 0);
    body.pack_start(&empty_notice_box, false, false, 0);

    // ── Arrangement Canvas ──────────────────────────────────────────
    let arrange_card = GtkBox::new(Orientation::Vertical, 10);
    arrange_card.style_context().add_class("ku-section");

    let arrange_hdr = GtkBox::new(Orientation::Horizontal, 8);
    let arrange_title_col = GtkBox::new(Orientation::Vertical, 2);
    let arrange_title = Label::new(Some("Display arrangement"));
    arrange_title.set_halign(Align::Start);
    arrange_title.set_xalign(0.0);
    arrange_title.set_line_wrap(true);
    arrange_title.style_context().add_class("kanso-subtitle");
    let arrange_sub = Label::new(Some("Select a display to edit it. Drag to rearrange."));
    arrange_sub.set_halign(Align::Start);
    arrange_sub.set_xalign(0.0);
    arrange_sub.set_line_wrap(true);
    arrange_sub.style_context().add_class("kanso-body");
    arrange_sub.style_context().add_class("kanso-muted");
    arrange_title_col.pack_start(&arrange_title, false, false, 0);
    arrange_title_col.pack_start(&arrange_sub, false, false, 0);

    let identify_btn = kanso_ui::button("Identify", kanso_ui::Action::Secondary);
    identify_btn.set_valign(Align::Center);
    identify_btn.set_tooltip_text(Some("Show display numbers on each active monitor"));

    let auto_scale_btn = kanso_ui::button("Auto-Scale", kanso_ui::Action::Secondary);
    auto_scale_btn.set_valign(Align::Center);
    auto_scale_btn.set_tooltip_text(Some(
        "Apply recommended HiDPI scale computed from each display's EDID panel size and resolution",
    ));

    let refresh_btn = kanso_ui::button("Refresh", kanso_ui::Action::Secondary);
    refresh_btn.set_valign(Align::Center);

    arrange_hdr.pack_start(&arrange_title_col, true, true, 0);
    arrange_hdr.pack_end(&refresh_btn, false, false, 0);
    arrange_hdr.pack_end(&auto_scale_btn, false, false, 0);
    arrange_hdr.pack_end(&identify_btn, false, false, 0);
    arrange_card.pack_start(&arrange_hdr, false, false, 0);

    let canvas_frame = GtkBox::new(Orientation::Vertical, 0);
    canvas_frame
        .style_context()
        .add_class("kanso-display-canvas-frame");
    let canvas = DrawingArea::new();
    canvas.set_size_request(360, CANVAS_HEIGHT_PX);
    canvas.set_hexpand(true);
    canvas.add_events(
        EventMask::BUTTON_PRESS_MASK
            | EventMask::BUTTON_RELEASE_MASK
            | EventMask::POINTER_MOTION_MASK
            | EventMask::LEAVE_NOTIFY_MASK,
    );
    canvas_frame.pack_start(&canvas, true, true, 0);
    arrange_card.pack_start(&canvas_frame, false, false, 0);

    let selector_row = FlowBox::new();
    selector_row.set_selection_mode(SelectionMode::None);
    selector_row.set_homogeneous(false);
    selector_row.set_column_spacing(8);
    selector_row.set_row_spacing(6);
    selector_row.set_min_children_per_line(1);
    selector_row.set_max_children_per_line(8);
    selector_row.set_halign(Align::Fill);
    selector_row.style_context().add_class("kanso-pill-flow");
    arrange_card.pack_start(&selector_row, false, false, 0);

    let (topology_row, topology_ctrl) = make_setting_row(
        "Multiple Displays",
        "Extend your desktop across monitors or output to a single display.",
    );
    let topology_dd = DropdownButton::new(&["Extend Displays"], "Extend Displays");
    topology_dd.set_width(240);
    topology_ctrl.pack_start(&topology_dd.button, false, false, 0);
    arrange_card.pack_start(&topology_row, false, false, 0);

    body.pack_start(&arrange_card, false, false, 0);

    // ── Selected Display Settings ───────────────────────────────────
    let detail_card = GtkBox::new(Orientation::Vertical, 10);
    detail_card.style_context().add_class("ku-section");

    let detail_hdr = GtkBox::new(Orientation::Vertical, 2);
    let detail_title = Label::new(Some("Selected Display"));
    detail_title.set_halign(Align::Start);
    detail_title.set_xalign(0.0);
    detail_title.set_line_wrap(true);
    detail_title.style_context().add_class("kanso-subtitle");
    let detail_subtitle = Label::new(None);
    detail_subtitle.set_halign(Align::Start);
    detail_subtitle.set_xalign(0.0);
    detail_subtitle.set_line_wrap(true);
    detail_subtitle.style_context().add_class("kanso-caption");
    detail_subtitle.style_context().add_class("kanso-muted");
    detail_hdr.pack_start(&detail_title, false, false, 0);
    detail_hdr.pack_start(&detail_subtitle, false, false, 0);
    detail_card.pack_start(&detail_hdr, false, false, 0);

    // Enable Display switch
    let enabled_row = kanso_ui::row();
    let enabled_text = kanso_ui::column(3);
    let enabled_lbl = kanso_ui::label("Enable display", "kanso-body-lg kanso-setting-title");
    let enabled_desc = kanso_ui::supporting("");
    enabled_text.add(&enabled_lbl);
    enabled_text.add(&enabled_desc);
    enabled_row.pack_start(&enabled_text, true, true, 0);
    let enabled_switch = kanso_ui::settings::toggle(false);
    enabled_switch.set_valign(Align::Center);
    if let Some(a) = enabled_switch.accessible() {
        a.set_name(&enabled_lbl.text());
    }
    bind_setting_label_highlight(&enabled_lbl, &enabled_switch);
    enabled_row.add(&enabled_switch);
    detail_card.pack_start(&enabled_row, false, false, 0);

    // Primary Display row (visible when >= 2 active displays)
    let (primary_row, primary_ctrl) = make_setting_row(
        "Primary Display",
        "Preferred main monitor for apps and XWayland fullscreen games.",
    );
    let primary_badge = Label::new(Some("Primary"));
    primary_badge
        .style_context()
        .add_class("kanso-caption-strong");
    primary_badge.style_context().add_class("kanso-monospace");
    primary_badge.style_context().add_class("kanso-value-badge");
    let primary_btn = kanso_ui::button("Make Primary", kanso_ui::Action::Secondary);
    primary_ctrl.pack_start(&primary_badge, false, false, 0);
    primary_ctrl.pack_start(&primary_btn, false, false, 0);
    detail_card.pack_start(&primary_row, false, false, 0);

    // Resolution & Refresh Rate
    let (res_row, res_ctrl) = make_setting_row(
        "Resolution",
        "Native pixel resolution of the selected monitor.",
    );
    let resolution_dd = DropdownButton::new(&["1920 × 1080"], "1920 × 1080");
    resolution_dd.set_width(270);
    res_ctrl.pack_start(&resolution_dd.button, false, false, 0);
    detail_card.pack_start(&res_row, false, false, 0);

    let (hz_row, hz_ctrl) = make_setting_row(
        "Refresh Rate",
        "Higher refresh rates make motion and cursor movement smoother.",
    );
    let refresh_dd = DropdownButton::new(&["60 Hz"], "60 Hz");
    refresh_dd.set_width(180);
    hz_ctrl.pack_start(&refresh_dd.button, false, false, 0);
    detail_card.pack_start(&hz_row, false, false, 0);

    // Scale section (quick preset pills + editable slider + "Looks like" readout)
    let scale_header = GtkBox::new(Orientation::Vertical, 2);
    let scale_title = Label::new(Some("Scale"));
    scale_title.set_halign(Align::Start);
    scale_title.style_context().add_class("kanso-body-lg");
    scale_title.style_context().add_class("kanso-setting-title");
    let scale_desc = Label::new(Some("Recommended: 100% · Looks like 1920 × 1080"));
    scale_desc.set_halign(Align::Start);
    scale_desc.set_xalign(0.0);
    scale_desc.set_line_wrap(true);
    scale_desc.style_context().add_class("kanso-caption");
    scale_desc.style_context().add_class("kanso-muted");
    scale_header.pack_start(&scale_title, false, false, 0);
    scale_header.pack_start(&scale_desc, false, false, 0);
    detail_card.pack_start(&scale_header, false, false, 0);

    let scale_preset_box = FlowBox::new();
    scale_preset_box.set_selection_mode(SelectionMode::None);
    scale_preset_box.set_homogeneous(false);
    scale_preset_box.set_column_spacing(6);
    scale_preset_box.set_row_spacing(6);
    scale_preset_box.set_min_children_per_line(1);
    scale_preset_box.set_max_children_per_line(8);
    scale_preset_box.set_halign(Align::Fill);
    scale_preset_box
        .style_context()
        .add_class("kanso-pill-flow");
    bind_setting_label_highlight(&scale_title, &scale_preset_box);
    detail_card.pack_start(&scale_preset_box, false, false, 0);

    let scale_slider = EditableSlider::add_row(
        &detail_card,
        "Custom Scale",
        "Fine-tune fractional scaling from 50% to 300%.",
        DISPLAY_SCALE_MIN,
        DISPLAY_SCALE_MAX,
        0.05,
        1.0,
        100.0,
        0,
        Some("%"),
    )
    .with_default(1.0);

    // Orientation
    let (ori_row, ori_ctrl) = make_setting_row(
        "Orientation",
        "Rotate the display for landscape or vertical portrait monitors.",
    );
    let orientation_dd = DropdownButton::new(&["Landscape"], "Landscape");
    orientation_dd.set_width(220);
    ori_ctrl.pack_start(&orientation_dd.button, false, false, 0);
    detail_card.pack_start(&ori_row, false, false, 0);

    // Variable Refresh Rate (Adaptive Sync)
    let vrr_row = GtkBox::new(Orientation::Horizontal, 12);
    let vrr_txt = GtkBox::new(Orientation::Vertical, 2);
    vrr_txt.set_hexpand(true);
    let vrr_lbl = Label::new(Some("Variable Refresh Rate (Adaptive Sync)"));
    vrr_lbl.set_halign(Align::Start);
    vrr_lbl.set_xalign(0.0);
    vrr_lbl.set_line_wrap(true);
    vrr_lbl.style_context().add_class("kanso-body-lg");
    vrr_lbl.style_context().add_class("kanso-setting-title");
    let vrr_desc = Label::new(Some(
        "Enable FreeSync / G-Sync dynamic refresh on supported displays.",
    ));
    vrr_desc.set_halign(Align::Start);
    vrr_desc.set_xalign(0.0);
    vrr_desc.set_line_wrap(true);
    vrr_desc.style_context().add_class("kanso-caption");
    vrr_desc.style_context().add_class("kanso-muted");
    vrr_txt.pack_start(&vrr_lbl, false, false, 0);
    vrr_txt.pack_start(&vrr_desc, false, false, 0);
    let vrr_switch = kanso_ui::settings::toggle(false);
    vrr_switch.set_valign(Align::Center);
    bind_setting_label_highlight(&vrr_lbl, &vrr_switch);
    vrr_row.pack_start(&vrr_txt, true, true, 0);
    vrr_row.pack_end(&vrr_switch, false, false, 0);
    detail_card.pack_start(&vrr_row, false, false, 0);

    // Optional hardware Brightness slider (laptops / sysfs backlight only)
    if let Some(bl) = probe_backlight(&paths) {
        let bl_slider = EditableSlider::add_row(
            &detail_card,
            "Screen Brightness",
            &format!("Hardware backlight ({})", bl.device),
            5.0,
            100.0,
            1.0,
            bl.percent as f64,
            1.0,
            0,
            Some("%"),
        );
        let dev = bl.device;
        let footer_bl = footer.clone();
        bl_slider.connect_committed(move |val| {
            let pct = val.round() as i32;
            if let Err(err) = set_backlight_percent(&dev, pct) {
                footer_bl.set_status_warn(&format!("Brightness update failed: {err}"));
            }
        });
    }

    body.pack_start(&detail_card, false, false, 0);

    // ── Per-Application UI Scaling ──────────────────────────────────────────
    let app_scale_card = make_section(
        "App scaling",
        Some(
            "Scale individual apps smaller or larger than your display. Changes apply live to running Wayland and XWayland windows.",
        ),
    );

    let (pick_app_row, pick_app_ctrl) = make_setting_row(
        "Pick a running app",
        "Choose an open window to fill its exact app ID below.",
    );
    let running_apps_cache: Rc<RefCell<Vec<RunningAppCandidate>>> =
        Rc::new(RefCell::new(Vec::new()));
    let running_dd = DropdownButton::new(&["Running apps…"], "Running apps…");
    running_dd.set_width(220);
    pick_app_ctrl.pack_start(&running_dd.button, false, false, 0);
    app_scale_card.pack_start(&pick_app_row, false, false, 0);

    let (add_app_row, add_app_ctrl) = make_setting_row(
        "App ID or wildcard",
        "Enter an app ID or pattern such as Unity-* to add an override.",
    );
    let app_id_entry = kanso_ui::entry();
    app_id_entry.set_placeholder_text(Some("e.g. Unity-*"));
    app_id_entry.set_width_chars(14);
    app_id_entry.set_valign(Align::Center);
    if let Some(a) = app_id_entry.accessible() {
        a.set_name("App ID or wildcard pattern");
    }

    let add_app_btn = kanso_ui::button("Add", kanso_ui::Action::Secondary);
    add_app_btn.set_valign(Align::Center);

    add_app_ctrl.pack_start(&app_id_entry, false, false, 0);
    add_app_ctrl.pack_start(&add_app_btn, false, false, 0);
    app_scale_card.pack_start(&add_app_row, false, false, 0);

    let app_scale_list = kanso_ui::column(kanso_ui::GAP);
    app_scale_card.pack_start(&app_scale_list, false, false, 0);
    body.pack_start(&app_scale_card, false, false, 0);

    let app_scales_state: Rc<RefCell<Vec<AppScaleOverride>>> =
        Rc::new(RefCell::new(load_app_scales(&paths)));
    let refresh_app_scales_slot: RefreshSlot = Rc::new(RefCell::new(None));

    let refresh_running_apps: Rc<dyn Fn()> = {
        let running_apps_cache = running_apps_cache.clone();
        let running_dd = running_dd.clone();
        Rc::new(move || {
            let apps = discover_running_apps();
            let mut labels = vec!["Running apps…".to_string()];
            for app in &apps {
                if app.title.eq_ignore_ascii_case(&app.app_id) {
                    labels.push(app.app_id.clone());
                } else {
                    labels.push(format!("{} ({})", app.app_id, app.title));
                }
            }
            *running_apps_cache.borrow_mut() = apps;
            running_dd.set_options(&labels, "Running apps…");
        })
    };

    let rebuild_app_scales_ui: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let app_scales_state = app_scales_state.clone();
        let app_scale_list = app_scale_list.clone();
        let footer = footer.clone();
        let refresh_slot = refresh_app_scales_slot.clone();
        Rc::new(move || {
            for child in app_scale_list.children() {
                app_scale_list.remove(&child);
            }
            let entries = app_scales_state.borrow().clone();
            if entries.is_empty() {
                let empty_lbl = kanso_ui::supporting(
                    "No app scaling overrides configured. All apps currently follow your display scale.",
                );
                app_scale_list.pack_start(&empty_lbl, false, false, 0);
                app_scale_list.show_all();
                return;
            }

            for entry in entries {
                let row_container = kanso_ui::column(0);
                let slider = EditableSlider::add_row(
                    &row_container,
                    &entry.app_id,
                    &describe_app_scale(&entry),
                    APP_SCALE_MIN,
                    APP_SCALE_MAX,
                    0.05,
                    entry.scale,
                    100.0,
                    0,
                    Some("%"),
                )
                .with_default(1.0);

                // Attach a quiet reset/remove button to the right of the slider's control cluster.
                if let Some(row_widget) = row_container.children().into_iter().next() {
                    if let Ok(row_box) = row_widget.downcast::<GtkBox>() {
                        if let Some(ctrl_widget) = row_box.children().into_iter().last() {
                            if let Ok(ctrl_box) = ctrl_widget.downcast::<GtkBox>() {
                                let remove_btn = kanso_ui::icon_button(
                                    "window-close-symbolic",
                                    &format!("Reset {} to display scale", entry.app_id),
                                );
                                remove_btn.set_valign(Align::Center);
                                ctrl_box.pack_start(&remove_btn, false, false, 0);

                                let paths_rm = paths.clone();
                                let state_rm = app_scales_state.clone();
                                let footer_rm = footer.clone();
                                let slot_rm = refresh_slot.clone();
                                let app_id_rm = entry.app_id.clone();
                                remove_btn.connect_clicked(move |_| {
                                    let mut next = state_rm.borrow().clone();
                                    if remove_app_scale(&mut next, &app_id_rm) {
                                        match save_app_scales(&paths_rm, &next) {
                                            Ok(()) => {
                                                *state_rm.borrow_mut() = next;
                                                footer_rm.set_status_ok(&format!(
                                                    "Reset {app_id_rm} to display scale."
                                                ));
                                                if let Some(ref cb) = *slot_rm.borrow() {
                                                    cb();
                                                }
                                            }
                                            Err(err) => {
                                                footer_rm.set_status_warn(&format!(
                                                    "Failed to save app scaling: {err}"
                                                ));
                                            }
                                        }
                                    }
                                });
                            }
                        }
                    }
                }

                let paths_chg = paths.clone();
                let state_chg = app_scales_state.clone();
                let footer_chg = footer.clone();
                let slot_chg = refresh_slot.clone();
                let app_id_chg = entry.app_id.clone();
                slider.connect_committed(move |val| {
                    let rounded = (val * 20.0).round() / 20.0;
                    let mut next = state_chg.borrow().clone();
                    match upsert_app_scale(&mut next, &app_id_chg, rounded) {
                        Ok(changed) if changed => match save_app_scales(&paths_chg, &next) {
                            Ok(()) => {
                                *state_chg.borrow_mut() = next;
                                let pct = (rounded * 100.0).round() as i32;
                                if pct == 100 {
                                    footer_chg.set_status_ok(&format!(
                                        "Reset {app_id_chg} to display scale."
                                    ));
                                } else {
                                    footer_chg.set_status_ok(&format!(
                                        "Updated {app_id_chg} scale to {pct}%."
                                    ));
                                }
                                if let Some(ref cb) = *slot_chg.borrow() {
                                    cb();
                                }
                            }
                            Err(err) => {
                                footer_chg
                                    .set_status_warn(&format!("Failed to save app scaling: {err}"));
                            }
                        },
                        Ok(_) => {}
                        Err(err) => footer_chg.set_status_warn(&err),
                    }
                });

                app_scale_list.pack_start(&row_container, false, false, 0);
            }
            app_scale_list.show_all();
        })
    };
    *refresh_app_scales_slot.borrow_mut() = Some(rebuild_app_scales_ui.clone());

    {
        let running_apps_cache = running_apps_cache.clone();
        let app_id_entry = app_id_entry.clone();
        let running_dd_sel = running_dd.clone();
        running_dd.connect_selected(move |idx, _| {
            if idx == 0 {
                return;
            }
            if let Some(cand) = running_apps_cache.borrow().get(idx - 1) {
                app_id_entry.set_text(&cand.app_id);
                app_id_entry.grab_focus();
                app_id_entry.set_position(-1);
            }
            running_dd_sel.set_label_quiet("Running apps…");
        });
    }

    let add_app_action: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let app_id_entry = app_id_entry.clone();
        let app_scales_state = app_scales_state.clone();
        let rebuild_app_scales_ui = rebuild_app_scales_ui.clone();
        let footer = footer.clone();
        Rc::new(move || {
            let raw_id = app_id_entry.text().to_string();
            let mut next = app_scales_state.borrow().clone();
            let already = next
                .iter()
                .any(|e| e.app_id.eq_ignore_ascii_case(raw_id.trim()));
            if already {
                footer.set_status_ok(&format!(
                    "{} already has a scale override below.",
                    raw_id.trim()
                ));
                return;
            }
            match upsert_app_scale(&mut next, &raw_id, 1.25) {
                Ok(_) => match save_app_scales(&paths, &next) {
                    Ok(()) => {
                        let added_id = raw_id.trim().to_string();
                        *app_scales_state.borrow_mut() = next;
                        app_id_entry.set_text("");
                        rebuild_app_scales_ui();
                        footer.set_status_ok(&format!(
                            "Added {added_id} at 125% scale. Adjust slider for smaller or larger."
                        ));
                    }
                    Err(err) => {
                        footer.set_status_warn(&format!("Failed to save app scaling: {err}"));
                    }
                },
                Err(err) => {
                    footer.set_status_warn(&err);
                }
            }
        })
    };
    {
        let add_app_action = add_app_action.clone();
        add_app_btn.connect_clicked(move |_| add_app_action());
    }
    {
        let add_app_action = add_app_action.clone();
        app_id_entry.connect_activate(move |_| add_app_action());
    }

    // ── Automatic Scaling & Hardware Profiles ───────────────────────
    let sys_card = make_section(
        "Scaling and profiles",
        Some("Saved layouts apply at login and when you connect a display."),
    );

    let (auto_row, auto_ctrl) = make_setting_row(
        "Automatically Scale New Displays",
        "Apply EDID-recommended HiDPI scaling on login for newly connected monitors without a saved profile.",
    );
    let auto_scale_switch = kanso_ui::settings::toggle(initial_prefs.auto_scale_new_displays);
    auto_scale_switch.set_valign(Align::Center);
    auto_ctrl.pack_start(&auto_scale_switch, false, false, 0);
    sys_card.pack_start(&auto_row, false, false, 0);

    let (gpu_row, gpu_ctrl) = make_setting_row("Detected GPU", "");
    let gpu_val_lbl = Label::new(Some("Detecting…"));
    gpu_val_lbl.set_halign(Align::End);
    gpu_val_lbl.set_xalign(1.0);
    gpu_val_lbl.set_line_wrap(true);
    gpu_val_lbl.style_context().add_class("kanso-caption");
    gpu_val_lbl.style_context().add_class("kanso-muted");
    gpu_ctrl.pack_start(&gpu_val_lbl, false, false, 0);
    sys_card.pack_start(&gpu_row, false, false, 0);

    let (panel_row, panel_ctrl) = make_setting_row("Selected Panel Info", "");
    let panel_val_lbl = Label::new(Some("—"));
    panel_val_lbl.set_halign(Align::End);
    panel_val_lbl.set_xalign(1.0);
    panel_val_lbl.set_line_wrap(true);
    panel_val_lbl.style_context().add_class("kanso-caption");
    panel_val_lbl.style_context().add_class("kanso-muted");
    panel_ctrl.pack_start(&panel_val_lbl, false, false, 0);
    sys_card.pack_start(&panel_row, false, false, 0);

    let (kanshi_row, kanshi_ctrl) = make_setting_row("Saved Profiles (kanshi)", "");
    let kanshi_val_lbl = Label::new(Some("—"));
    kanshi_val_lbl.set_halign(Align::End);
    kanshi_val_lbl.set_xalign(1.0);
    kanshi_val_lbl.style_context().add_class("kanso-caption");
    kanshi_val_lbl.style_context().add_class("kanso-muted");
    kanshi_ctrl.pack_start(&kanshi_val_lbl, false, false, 0);
    sys_card.pack_start(&kanshi_row, false, false, 0);

    body.pack_start(&sys_card, false, false, 0);

    // Async GPU probe so opening Displays never blocks UI startup.
    {
        let (tx, rx) = mpsc::channel::<String>();
        thread::spawn(move || {
            let gpus = probe_gpu_summary();
            let text = if gpus.is_empty() {
                "Unknown GPU".to_string()
            } else {
                gpus.join("\n")
            };
            let _ = tx.send(text);
        });
        let gpu_lbl = gpu_val_lbl.clone();
        glib::timeout_add_local(Duration::from_millis(60), move || match rx.try_recv() {
            Ok(text) => {
                gpu_lbl.set_text(&text);
                glib::ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
        });
    }

    let handles = Rc::new(DisplayPageHandles {
        pending_bar,
        pending_label,
        apply_btn,
        discard_btn,
        canvas,
        selector_row,
        topology_row,
        topology_dd,
        identify_btn,
        auto_scale_btn,
        empty_notice_box,
        empty_notice_lbl,
        detail_card,
        detail_title,
        detail_subtitle,
        enabled_switch,
        enabled_desc,
        primary_row,
        primary_btn,
        primary_badge,
        resolution_dd,
        refresh_dd,
        scale_desc,
        scale_preset_box,
        scale_slider,
        orientation_dd,
        vrr_switch,
        vrr_desc,
        auto_scale_switch,
        panel_val_lbl,
        kanshi_val_lbl,
    });

    // ── Helper Closures ─────────────────────────────────────────────────────
    let refresh_undo_buttons: Rc<dyn Fn()> = {
        let model = model.clone();
        let history = history.clone();
        let footer = footer.clone();
        Rc::new(move || {
            let cur = model.borrow().draft_heads.clone();
            let h = history.borrow();
            let dirty = layouts_differ(h.current(), &cur);
            footer.update_sensitivity(h.can_undo() || dirty, h.can_redo() && !dirty);
        })
    };

    let dismiss_identify: Rc<dyn Fn()> = {
        let identify_windows = identify_windows.clone();
        let identify_timer = identify_timer.clone();
        Rc::new(move || {
            if let Some(id) = identify_timer.borrow_mut().take() {
                id.remove();
            }
            for win in identify_windows.borrow_mut().drain(..) {
                win.close();
            }
        })
    };

    // Forward-declared refresh_ui slot so dynamically created pill buttons can invoke it.
    let refresh_ui_slot: RefreshSlot = Rc::new(RefCell::new(None));

    let refresh_ui: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let model = model.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let history = history.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        let refresh_ui_slot = refresh_ui_slot.clone();
        Rc::new(move || {
            suppress.set(true);

            // Update kanshi profile count readout.
            let kanshi_text = fs::read_to_string(paths.kanshi_config()).unwrap_or_default();
            let prof_count = count_kanshi_profiles(&kanshi_text);
            if prof_count == 0 {
                handles
                    .kanshi_val_lbl
                    .set_text("No profiles saved yet (auto-saved on Apply)");
            } else if prof_count == 1 {
                handles
                    .kanshi_val_lbl
                    .set_text("1 profile saved (~/.config/kanshi/config)");
            } else {
                handles.kanshi_val_lbl.set_text(&format!(
                    "{prof_count} profiles saved (~/.config/kanshi/config)"
                ));
            }

            let mut m = model.borrow_mut();
            let count = m.draft_heads.len();
            if count == 0 {
                handles.pending_bar.hide();
                handles.detail_card.hide();
                handles.selector_row.hide();
                handles.topology_row.hide();
                handles.identify_btn.set_sensitive(false);
                handles.auto_scale_btn.set_sensitive(false);
                handles.empty_notice_box.show();
                let msg = m.error_message.as_deref().unwrap_or(
                    "No active Wayland outputs were reported. Click Refresh to re-query Wayfire.",
                );
                handles.empty_notice_lbl.set_text(msg);
                handles.canvas.queue_draw();
                suppress.set(false);
                drop(m);
                refresh_undo_buttons();
                return;
            }

            handles.empty_notice_box.hide();
            handles.detail_card.show();
            handles.identify_btn.set_sensitive(true);
            handles.auto_scale_btn.set_sensitive(true);

            if m.selected_idx >= count {
                m.selected_idx = 0;
            }
            let sel = m.selected_idx;

            // Pending bar visibility
            let has_pending = layouts_differ(&m.live_heads, &m.draft_heads);
            if has_pending {
                handles
                    .pending_label
                    .set_text("Preview changes for 15 seconds before saving.");
                handles.pending_bar.show();
            } else {
                handles.pending_bar.hide();
            }

            // Rebuild monitor selector pills (when >= 2 monitors)
            for child in handles.selector_row.children() {
                handles.selector_row.remove(&child);
            }
            if count >= 2 {
                for (i, head) in m.draft_heads.iter().enumerate() {
                    let pill_lbl = if head.enabled {
                        format!("{} · {}", i + 1, head.short_label())
                    } else {
                        format!("{} · {} (Off)", i + 1, head.short_label())
                    };
                    let btn = super::choice_button(&pill_lbl);
                    super::set_current(&btn, i == sel);
                    let model_cb = model.clone();
                    let slot_cb = refresh_ui_slot.clone();
                    btn.connect_clicked(move |_| {
                        model_cb.borrow_mut().selected_idx = i;
                        if let Some(f) = slot_cb.borrow().as_ref().cloned() {
                            f();
                        }
                    });
                    btn.show();
                    handles.selector_row.add(&btn);
                }
                handles.selector_row.show_all();

                // Multiple Displays topology selector
                let mut topo_presets = vec![DisplayTopologyPreset::Extend];
                let mut topo_labels = vec!["Extend Displays".to_string()];
                for (i, h) in m.draft_heads.iter().enumerate() {
                    topo_presets.push(DisplayTopologyPreset::Only(i));
                    topo_labels.push(format!("Show Only on {} ({})", i + 1, h.short_label()));
                }
                let active_topo = match detect_topology_preset(&m.draft_heads) {
                    Some(DisplayTopologyPreset::Extend) => topo_labels[0].clone(),
                    Some(DisplayTopologyPreset::Only(i)) if i + 1 < topo_labels.len() => {
                        topo_labels[i + 1].clone()
                    }
                    _ => "Custom".to_string(),
                };
                m.topology_options = topo_presets;
                handles.topology_dd.set_options(&topo_labels, &active_topo);
                handles.topology_row.show();
            } else {
                handles.selector_row.hide();
                handles.topology_row.hide();
            }

            // Populate Selected Display card
            let head = m.draft_heads[sel].clone();
            let enabled_count = m.draft_heads.iter().filter(|h| h.enabled).count();
            let can_disable = can_disable_display(&m.draft_heads, sel);
            let is_primary =
                resolve_primary_name(&m.draft_heads, &m.prefs).is_some_and(|p| p == head.name);

            handles.detail_title.set_text(&format!(
                "Display {} — {}",
                sel + 1,
                head.friendly_name()
            ));

            let mut meta_parts = vec![head.name.clone()];
            if let Some(diag) = head.diagonal_inches() {
                meta_parts.push(format!("{diag:.1}\""));
            }
            if let Some(ppi) = head.native_ppi() {
                meta_parts.push(format!("{} PPI", ppi.round() as i32));
            }
            if !head.serial_number.trim().is_empty() {
                meta_parts.push(format!("S/N {}", head.serial_number.trim()));
            }
            handles.detail_subtitle.set_text(&meta_parts.join(" · "));

            // Hardware panel summary in Card 3
            let phys_summary =
                if let (Some(diag), Some(ppi)) = (head.diagonal_inches(), head.native_ppi()) {
                    format!(
                        "{:.1}\" ({} × {} mm · {} PPI)",
                        diag,
                        head.physical_width_mm,
                        head.physical_height_mm,
                        ppi.round() as i32
                    )
                } else {
                    format!("{} (no physical EDID size reported)", head.name)
                };
            handles.panel_val_lbl.set_text(&phys_summary);

            // Enable switch
            handles.enabled_switch.set_active(head.enabled);
            handles
                .enabled_switch
                .set_sensitive(!head.enabled || can_disable);
            if head.enabled && !can_disable {
                handles
                    .enabled_desc
                    .set_text("At least one display must remain enabled.");
            } else {
                handles
                    .enabled_desc
                    .set_text("Turn this display output on or off.");
            }

            // Primary display row
            if enabled_count >= 2 && head.enabled {
                handles.primary_row.show();
                if is_primary {
                    handles.primary_badge.show();
                    handles.primary_btn.hide();
                } else {
                    handles.primary_badge.hide();
                    handles.primary_btn.show();
                }
            } else {
                handles.primary_row.hide();
            }

            // Resolutions dropdown
            let pref_mode = head.preferred_mode();
            let resolutions = head.unique_resolutions();
            let res_labels: Vec<String> = resolutions
                .iter()
                .map(|&(w, h)| {
                    let is_pref = pref_mode.is_some_and(|p| p.width == w && p.height == h);
                    format_resolution_label(w, h, is_pref)
                })
                .collect();
            let cur_res_pref = pref_mode
                .is_some_and(|p| p.width == head.mode_width && p.height == head.mode_height);
            let cur_res_label =
                format_resolution_label(head.mode_width, head.mode_height, cur_res_pref);
            m.resolutions_cache = resolutions;
            handles
                .resolution_dd
                .set_options(&res_labels, &cur_res_label);
            handles.resolution_dd.button.set_sensitive(head.enabled);

            // Refresh Rate dropdown
            let rates = head.refresh_rates_for(head.mode_width, head.mode_height);
            let rate_labels: Vec<String> = rates.iter().map(|&r| format_refresh_mhz(r)).collect();
            let cur_rate_label = format_refresh_mhz(head.mode_refresh_mhz);
            m.refresh_cache = rates;
            handles
                .refresh_dd
                .set_options(&rate_labels, &cur_rate_label);
            handles
                .refresh_dd
                .button
                .set_sensitive(head.enabled && !m.refresh_cache.is_empty());

            // Scale readout & preset pills
            let rec_scale = head.recommended_scale();
            let (lw, lh) = head.logical_size();
            handles.scale_desc.set_text(&format!(
                "Recommended: {} · Looks like {} × {}",
                format_scale_percent(rec_scale),
                lw,
                lh
            ));

            for child in handles.scale_preset_box.children() {
                handles.scale_preset_box.remove(&child);
            }
            let mut presets = vec![1.00, 1.25, 1.50, 1.75, 2.00];
            if rec_scale > 2.01 && !presets.iter().any(|&p| (p - rec_scale).abs() < 0.01) {
                presets.push(rec_scale);
            }
            for preset in presets {
                let is_rec = (preset - rec_scale).abs() < 0.01;
                let is_cur = (preset - head.scale).abs() < 0.01;
                let lbl = if is_rec {
                    format!("{} ★", format_scale_percent(preset))
                } else {
                    format_scale_percent(preset)
                };
                let btn = super::choice_button(&lbl);
                super::set_current(&btn, is_cur);
                if is_rec {
                    btn.set_tooltip_text(Some("Recommended scale based on EDID panel density"));
                }
                btn.set_sensitive(head.enabled);
                let model_cb = model.clone();
                let history_cb = history.clone();
                let slot_cb = refresh_ui_slot.clone();
                btn.connect_clicked(move |_| {
                    {
                        let mut mm = model_cb.borrow_mut();
                        let idx = mm.selected_idx;
                        if idx < mm.draft_heads.len() {
                            let prev = mm.draft_heads.clone();
                            mm.draft_heads[idx].scale = preset;
                            repack_after_logical_resize(&prev, &mut mm.draft_heads, idx);
                            history_cb.borrow_mut().record(mm.draft_heads.clone());
                        }
                    }
                    if let Some(f) = slot_cb.borrow().as_ref().cloned() {
                        f();
                    }
                });
                btn.show();
                handles.scale_preset_box.add(&btn);
            }
            handles.scale_preset_box.show_all();

            handles.scale_slider.set_default_value(Some(rec_scale));
            handles.scale_slider.set_value_quiet(head.scale);
            handles.scale_slider.scale.set_sensitive(head.enabled);
            handles.scale_slider.entry.set_sensitive(head.enabled);

            // Orientation dropdown
            let mut ori_list = DisplayTransform::STANDARD_ORIENTATIONS.to_vec();
            if head.transform.is_flipped() && !ori_list.contains(&head.transform) {
                ori_list.push(head.transform);
            }
            let ori_labels: Vec<String> = ori_list.iter().map(|t| t.label().to_string()).collect();
            m.orientation_cache = ori_list;
            handles
                .orientation_dd
                .set_options(&ori_labels, head.transform.label());
            handles.orientation_dd.button.set_sensitive(head.enabled);

            // VRR switch (greyed out when unsupported by monitor/GPU)
            let vrr_available =
                head.enabled && (head.adaptive_sync_supported || head.adaptive_sync);
            handles.vrr_switch.set_active(head.adaptive_sync);
            handles.vrr_switch.set_sensitive(vrr_available);
            if !head.enabled {
                handles
                    .vrr_desc
                    .set_text("Enable this display to configure Variable Refresh Rate.");
            } else if !vrr_available {
                handles
                    .vrr_desc
                    .set_text("Not supported by this display or GPU output.");
            } else {
                handles
                    .vrr_desc
                    .set_text("Enable FreeSync / G-Sync dynamic refresh on supported displays.");
            }

            // Auto-scale preference switch
            handles
                .auto_scale_switch
                .set_active(m.prefs.auto_scale_new_displays);

            handles.canvas.queue_draw();
            drop(m);
            suppress.set(false);
            refresh_undo_buttons();
        })
    };
    *refresh_ui_slot.borrow_mut() = Some(refresh_ui.clone());

    // Live reload from Wayfire
    let reload_live_displays: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let model = model.clone();
        let history = history.clone();
        let refresh_ui = refresh_ui.clone();
        let dismiss_identify = dismiss_identify.clone();
        let footer = footer.clone();
        let app_scales_state = app_scales_state.clone();
        let rebuild_app_scales_ui = rebuild_app_scales_ui.clone();
        let refresh_running_apps = refresh_running_apps.clone();
        Rc::new(move || {
            dismiss_identify();
            let prefs = load_display_preferences(&paths);
            *app_scales_state.borrow_mut() = load_app_scales(&paths);
            rebuild_app_scales_ui();
            refresh_running_apps();
            match query_live_displays() {
                Ok(live) => {
                    {
                        let mut m = model.borrow_mut();
                        let prev_name = m.draft_heads.get(m.selected_idx).map(|h| h.name.clone());
                        m.live_heads = live.clone();
                        m.draft_heads = live.clone();
                        m.prefs = prefs;
                        m.error_message = None;
                        m.snap_guides.clear();
                        m.drag = None;
                        if let Some(name) = prev_name {
                            if let Some(pos) = live.iter().position(|h| h.name == name) {
                                m.selected_idx = pos;
                            } else {
                                m.selected_idx = 0;
                            }
                        } else {
                            m.selected_idx = 0;
                        }
                    }
                    history.borrow_mut().reset(live);
                    footer.set_status_ok("Synchronized with live Wayfire displays.");
                }
                Err(err) => {
                    let mut m = model.borrow_mut();
                    m.live_heads.clear();
                    m.draft_heads.clear();
                    m.error_message = Some(err.clone());
                    footer.set_status_warn(&err);
                }
            }
            refresh_ui();
        })
    };

    // ── Wire Arrangement Canvas Draw & Drag ─────────────────────────────────
    {
        let model = model.clone();
        handles.canvas.connect_draw(move |area, cr| {
            draw_arrangement_canvas(area, cr, &model);
            glib::Propagation::Proceed
        });
    }

    {
        let model = model.clone();
        let refresh_ui = refresh_ui.clone();
        handles.canvas.connect_button_press_event(move |area, ev| {
            if ev.button() != 1 {
                return glib::Propagation::Proceed;
            }
            let (px, py) = ev.position();
            let hit = {
                let m = model.borrow();
                hit_test_display(&m, px, py)
            };
            if let Some(idx) = hit {
                {
                    let mut m = model.borrow_mut();
                    m.selected_idx = idx;
                    let enabled_count = m.draft_heads.iter().filter(|h| h.enabled).count();
                    if m.draft_heads[idx].enabled && enabled_count >= 2 {
                        m.drag = Some(DragState {
                            head_idx: idx,
                            start_ptr_x: px,
                            start_ptr_y: py,
                            start_head_x: m.draft_heads[idx].x,
                            start_head_y: m.draft_heads[idx].y,
                            moved: false,
                        });
                        set_cursor(area, "grabbing");
                    }
                }
                refresh_ui();
            }
            glib::Propagation::Stop
        });
    }

    {
        let model = model.clone();
        handles.canvas.connect_motion_notify_event(move |area, ev| {
            let (px, py) = ev.position();
            let mut m = model.borrow_mut();
            if let Some(mut drag) = m.drag {
                let scale = m.transform.scale.max(0.001);
                let dx_logical = ((px - drag.start_ptr_x) / scale).round() as i32;
                let dy_logical = ((py - drag.start_ptr_y) / scale).round() as i32;
                if dx_logical.abs() > 2 || dy_logical.abs() > 2 {
                    drag.moved = true;
                }
                let raw_x = drag.start_head_x + dx_logical;
                let raw_y = drag.start_head_y + dy_logical;
                let (nx, ny, guides) = snap_drag_position(
                    &m.draft_heads,
                    drag.head_idx,
                    raw_x,
                    raw_y,
                    SNAP_THRESHOLD_LOGICAL,
                );
                m.draft_heads[drag.head_idx].x = nx;
                m.draft_heads[drag.head_idx].y = ny;
                m.snap_guides = guides;
                m.drag = Some(drag);
                area.queue_draw();
                return glib::Propagation::Stop;
            }
            let hovered = hit_test_display(&m, px, py);
            let enabled_count = m.draft_heads.iter().filter(|h| h.enabled).count();
            match hovered {
                Some(idx) if m.draft_heads[idx].enabled && enabled_count >= 2 => {
                    set_cursor(area, "grab");
                }
                Some(_) => set_cursor(area, "pointer"),
                None => set_cursor(area, "default"),
            }
            glib::Propagation::Proceed
        });
    }

    {
        let model = model.clone();
        let history = history.clone();
        let refresh_ui = refresh_ui.clone();
        handles.canvas.connect_button_release_event(move |area, _| {
            let finished = model.borrow_mut().drag.take();
            if let Some(drag) = finished {
                {
                    let mut m = model.borrow_mut();
                    m.snap_guides.clear();
                    if drag.moved {
                        attach_and_normalize_after_drop(&mut m.draft_heads, drag.head_idx);
                        history.borrow_mut().record(m.draft_heads.clone());
                    }
                }
                set_cursor(area, "grab");
                refresh_ui();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }

    // ── Wire Top Action Buttons (Identify, Auto-Scale, Refresh) ─────────────
    {
        let model = model.clone();
        let identify_windows = identify_windows.clone();
        let identify_timer = identify_timer.clone();
        let dismiss_identify = dismiss_identify.clone();
        let footer = footer.clone();
        handles.identify_btn.connect_clicked(move |_| {
            if !identify_windows.borrow().is_empty() {
                dismiss_identify();
                return;
            }
            let heads = model.borrow().live_heads.clone();
            if show_identify_overlays(
                &heads,
                &identify_windows,
                &identify_timer,
                dismiss_identify.clone(),
            ) {
                footer.set_status_ok("Showing display identifiers on active monitors.");
            } else {
                footer.set_status_warn("Identify overlays require Wayland gtk-layer-shell.");
            }
        });
    }

    {
        let model = model.clone();
        let history = history.clone();
        let refresh_ui = refresh_ui.clone();
        let footer = footer.clone();
        handles.auto_scale_btn.connect_clicked(move |_| {
            let changed = {
                let mut m = model.borrow_mut();
                let (scaled, changed) = compute_auto_scaled_layout(&m.draft_heads);
                if changed {
                    m.draft_heads = scaled;
                    history.borrow_mut().record(m.draft_heads.clone());
                }
                changed
            };
            if changed {
                refresh_ui();
                footer.set_status_ok(
                    "Staged EDID-recommended scale — click Apply Changes to activate.",
                );
            } else {
                footer.set_status_ok("Displays are already at their EDID-recommended scale.");
            }
        });
    }

    {
        let reload = reload_live_displays.clone();
        refresh_btn.connect_clicked(move |_| {
            reload();
        });
    }

    // ── Wire Multiple Displays Topology Dropdown ────────────────────────────
    {
        let model = model.clone();
        let history = history.clone();
        let suppress = suppress.clone();
        let refresh_ui = refresh_ui.clone();
        handles.topology_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            let maybe_preset = model.borrow().topology_options.get(idx).copied();
            if let Some(preset) = maybe_preset {
                {
                    let mut m = model.borrow_mut();
                    apply_topology_preset(&mut m.draft_heads, preset);
                    if let DisplayTopologyPreset::Only(only_idx) = preset {
                        m.selected_idx = only_idx;
                    }
                    history.borrow_mut().record(m.draft_heads.clone());
                }
                refresh_ui();
            }
        });
    }

    // ── Wire Selected Display Controls ──────────────────────────────────────
    {
        let model = model.clone();
        let history = history.clone();
        let suppress = suppress.clone();
        let refresh_ui = refresh_ui.clone();
        handles.enabled_switch.connect_active_notify(move |sw| {
            if suppress.get() {
                return;
            }
            let want = sw.is_active();
            {
                let mut m = model.borrow_mut();
                let idx = m.selected_idx;
                if idx < m.draft_heads.len() {
                    if !want && !can_disable_display(&m.draft_heads, idx) {
                        return;
                    }
                    m.draft_heads[idx].enabled = want;
                    if want {
                        attach_and_normalize_after_drop(&mut m.draft_heads, idx);
                    } else {
                        normalize_layout_origin(&mut m.draft_heads);
                    }
                    history.borrow_mut().record(m.draft_heads.clone());
                }
            }
            refresh_ui();
        });
    }

    {
        let paths = paths.clone();
        let model = model.clone();
        let refresh_ui = refresh_ui.clone();
        let footer = footer.clone();
        handles.primary_btn.connect_clicked(move |_| {
            let chosen = {
                let mut m = model.borrow_mut();
                let idx = m.selected_idx;
                if idx < m.draft_heads.len() && m.draft_heads[idx].enabled {
                    let name = m.draft_heads[idx].name.clone();
                    m.prefs.primary_output = Some(name.clone());
                    Some((name, m.prefs.clone()))
                } else {
                    None
                }
            };
            if let Some((name, prefs)) = chosen {
                if let Err(err) = save_display_preferences(&paths, &prefs) {
                    footer.set_status_warn(&format!("Failed to save primary display: {err}"));
                } else {
                    if paths.is_live_home() {
                        hint_xwayland_primary(&name);
                    }
                    footer.set_status_ok(&format!("Set {name} as primary display."));
                }
                refresh_ui();
            }
        });
    }

    {
        let model = model.clone();
        let history = history.clone();
        let suppress = suppress.clone();
        let refresh_ui = refresh_ui.clone();
        handles.resolution_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            {
                let mut m = model.borrow_mut();
                let sel = m.selected_idx;
                let maybe_res = m.resolutions_cache.get(idx).copied();
                if let (Some((w, h)), true) = (maybe_res, sel < m.draft_heads.len()) {
                    let prev = m.draft_heads.clone();
                    m.draft_heads[sel].set_resolution(w, h);
                    repack_after_logical_resize(&prev, &mut m.draft_heads, sel);
                    history.borrow_mut().record(m.draft_heads.clone());
                }
            }
            refresh_ui();
        });
    }

    {
        let model = model.clone();
        let history = history.clone();
        let suppress = suppress.clone();
        let refresh_ui = refresh_ui.clone();
        handles.refresh_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            {
                let mut m = model.borrow_mut();
                let sel = m.selected_idx;
                let maybe_rate = m.refresh_cache.get(idx).copied();
                if let (Some(rate), true) = (maybe_rate, sel < m.draft_heads.len()) {
                    m.draft_heads[sel].mode_refresh_mhz = rate;
                    history.borrow_mut().record(m.draft_heads.clone());
                }
            }
            refresh_ui();
        });
    }

    {
        let model = model.clone();
        let history = history.clone();
        let suppress = suppress.clone();
        let refresh_ui = refresh_ui.clone();
        handles.scale_slider.connect_committed(move |val| {
            if suppress.get() {
                return;
            }
            let rounded = (val * 20.0).round() / 20.0;
            {
                let mut m = model.borrow_mut();
                let sel = m.selected_idx;
                if sel < m.draft_heads.len() {
                    let prev = m.draft_heads.clone();
                    m.draft_heads[sel].scale = rounded.clamp(DISPLAY_SCALE_MIN, DISPLAY_SCALE_MAX);
                    repack_after_logical_resize(&prev, &mut m.draft_heads, sel);
                    history.borrow_mut().record(m.draft_heads.clone());
                }
            }
            refresh_ui();
        });
    }

    {
        let model = model.clone();
        let history = history.clone();
        let suppress = suppress.clone();
        let refresh_ui = refresh_ui.clone();
        handles.orientation_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            {
                let mut m = model.borrow_mut();
                let sel = m.selected_idx;
                let maybe_ori = m.orientation_cache.get(idx).copied();
                if let (Some(ori), true) = (maybe_ori, sel < m.draft_heads.len()) {
                    let prev = m.draft_heads.clone();
                    m.draft_heads[sel].transform = ori;
                    repack_after_logical_resize(&prev, &mut m.draft_heads, sel);
                    history.borrow_mut().record(m.draft_heads.clone());
                }
            }
            refresh_ui();
        });
    }

    {
        let model = model.clone();
        let history = history.clone();
        let suppress = suppress.clone();
        let refresh_ui = refresh_ui.clone();
        handles.vrr_switch.connect_active_notify(move |sw| {
            if suppress.get() {
                return;
            }
            {
                let mut m = model.borrow_mut();
                let sel = m.selected_idx;
                if sel < m.draft_heads.len() {
                    let want = sw.is_active();
                    if want && !m.draft_heads[sel].adaptive_sync_supported {
                        return;
                    }
                    m.draft_heads[sel].adaptive_sync = want;
                    history.borrow_mut().record(m.draft_heads.clone());
                }
            }
            refresh_ui();
        });
    }

    // ── Wire Automatic Scaling Preference Switch ────────────────────────────
    {
        let paths = paths.clone();
        let model = model.clone();
        let suppress = suppress.clone();
        let footer = footer.clone();
        handles.auto_scale_switch.connect_active_notify(move |sw| {
            if suppress.get() {
                return;
            }
            let prefs = {
                let mut m = model.borrow_mut();
                m.prefs.auto_scale_new_displays = sw.is_active();
                m.prefs.clone()
            };
            match save_display_preferences(&paths, &prefs) {
                Ok(()) => {
                    footer.set_status_ok(if prefs.auto_scale_new_displays {
                        "Automatic HiDPI scaling enabled for newly connected displays."
                    } else {
                        "Automatic HiDPI scaling disabled."
                    });
                }
                Err(err) => {
                    footer.set_status_warn(&format!("Failed to save display preference: {err}"));
                }
            }
        });
    }

    // ── Wire Discard & Safe Apply (+ 15s Revert Confirmation Dialog) ────────
    {
        let model = model.clone();
        let history = history.clone();
        let refresh_ui = refresh_ui.clone();
        let footer = footer.clone();
        handles.discard_btn.connect_clicked(move |_| {
            let live = {
                let mut m = model.borrow_mut();
                m.draft_heads = m.live_heads.clone();
                m.snap_guides.clear();
                m.live_heads.clone()
            };
            history.borrow_mut().reset(live);
            refresh_ui();
            footer.set_status_ok("Discarded pending display changes.");
        });
    }

    {
        let paths = paths.clone();
        let model = model.clone();
        let history = history.clone();
        let handles_apply = handles.clone();
        let refresh_ui = refresh_ui.clone();
        let dismiss_identify = dismiss_identify.clone();
        let footer = footer.clone();
        handles.apply_btn.connect_clicked(move |btn| {
            dismiss_identify();
            let (previous, mut candidate, prefs) = {
                let m = model.borrow();
                (m.live_heads.clone(), m.draft_heads.clone(), m.prefs.clone())
            };
            normalize_layout_origin(&mut candidate);

            // 1. Dry-test atomically with Wayfire before touching any screen mode!
            if let Err(err) = test_display_layout(&candidate) {
                handles_apply
                    .pending_label
                    .set_text(&format!("Cannot apply: {err}"));
                footer.set_status_warn(&err);
                return;
            }

            // 2. Apply live via wlr-output-management-unstable-v1.
            if let Err(err) = apply_display_layout(&candidate) {
                footer.set_status_warn(&err);
                return;
            }

            // 3. Present 15-second confirmation dialog with automatic revert protection.
            show_keep_or_revert_dialog(
                btn,
                paths.clone(),
                model.clone(),
                history.clone(),
                previous,
                candidate,
                prefs,
                refresh_ui.clone(),
                footer.clone(),
            );
        });
    }

    // ── Undo / Redo Wiring ──────────────────────────────────────────────────
    let do_undo: Rc<dyn Fn() -> bool> = {
        let model = model.clone();
        let history = history.clone();
        let refresh_ui = refresh_ui.clone();
        Rc::new(move || {
            let cur = model.borrow().draft_heads.clone();
            let dirty = layouts_differ(history.borrow().current(), &cur);
            let target = if dirty {
                Some(history.borrow().current().clone())
            } else {
                history.borrow_mut().undo()
            };
            if let Some(prev) = target {
                model.borrow_mut().draft_heads = prev;
                refresh_ui();
                true
            } else {
                false
            }
        })
    };

    let do_redo: Rc<dyn Fn() -> bool> = {
        let model = model.clone();
        let history = history.clone();
        let refresh_ui = refresh_ui.clone();
        Rc::new(move || {
            let target = history.borrow_mut().redo();
            if let Some(next) = target {
                model.borrow_mut().draft_heads = next;
                refresh_ui();
                true
            } else {
                false
            }
        })
    };

    let do_reset_undo: Rc<dyn Fn()> = {
        let model = model.clone();
        let history = history.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        let dismiss_identify = dismiss_identify.clone();
        Rc::new(move || {
            dismiss_identify();
            let cur = model.borrow().draft_heads.clone();
            history.borrow_mut().reset(cur);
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

    // Initialize children once. The general page show_all must preserve the
    // pending, no-display and multiple-display states chosen by refresh_ui.
    container.show_all();
    container.set_no_show_all(true);
    refresh_running_apps();
    rebuild_app_scales_ui();
    refresh_ui();

    BuiltPage {
        root: container.upcast(),
        scroller: scrolled,
        undo: Some(PageUndoHandle::new(
            move || do_undo(),
            move || do_redo(),
            move || do_reset_undo(),
        )),
        reload: Some(reload_live_displays),
        anchors: Default::default(),
    }
    .with_anchor("arrangement", &arrange_card)
    .with_anchor("display", &handles.detail_card)
    .with_anchor("app-scaling", &app_scale_card)
    .with_anchor("profiles", &sys_card)
}

#[allow(clippy::too_many_arguments)]
fn show_keep_or_revert_dialog(
    opener: &Button,
    paths: KansoPaths,
    model: Rc<RefCell<DisplaysModel>>,
    history: Rc<RefCell<UndoStack<Vec<DisplayHead>>>>,
    previous: Vec<DisplayHead>,
    applied: Vec<DisplayHead>,
    prefs: DisplayPreferences,
    refresh_ui: Rc<dyn Fn()>,
    footer: UndoFooter,
) {
    let heading = "Keep these display settings?";
    let card = kanso_ui::dialog::card(true);
    card.add(&kanso_ui::label(heading, "kanso-subtitle"));
    let countdown =
        kanso_ui::supporting(&format!("Reverting in {CONFIRM_REVERT_SECONDS} seconds."));
    card.add(&countdown);
    let revert = kanso_ui::button("Revert now", kanso_ui::Action::Secondary);
    let keep = kanso_ui::button("Keep changes", kanso_ui::Action::Primary);
    let actions = kanso_ui::row();
    actions.set_halign(Align::End);
    actions.add(&revert);
    actions.add(&keep);
    card.add(&actions);

    // Every exit except an explicit Keep (including Escape, closing the
    // window, hiding Settings over IPC or timeout) restores the old layout.
    let confirmed = Rc::new(Cell::new(false));
    let choice = confirmed.clone();
    keep.connect_clicked(move |_| choice.set(true));
    let cancel = revert.downgrade();
    let accept = keep.clone();
    let mut remaining = CONFIRM_REVERT_SECONDS;
    let timer = Rc::new(Cell::new(None::<SourceId>));
    let pending = timer.clone();
    timer.set(Some(glib::timeout_add_seconds_local(1, move || {
        remaining -= 1;
        if remaining == 0 {
            pending.take();
            if let Some(revert) = cancel.upgrade() {
                accept.set_sensitive(false);
                revert.emit_clicked();
            }
            return glib::ControlFlow::Break;
        }
        let unit = if remaining == 1 { "second" } else { "seconds" };
        countdown.set_text(&format!("Reverting in {remaining} {unit}."));
        glib::ControlFlow::Continue
    })));

    card.connect_destroy(move |_| {
        if let Some(id) = timer.take() {
            id.remove();
        }
        if confirmed.get() {
            let live_now = query_live_displays().unwrap_or_else(|_| applied.clone());
            {
                let mut m = model.borrow_mut();
                m.live_heads = live_now.clone();
                m.draft_heads = live_now.clone();
                m.snap_guides.clear();
            }
            history.borrow_mut().reset(live_now.clone());

            let _ = save_display_preferences(&paths, &prefs);
            if paths.is_live_home() {
                if let Some(primary) = resolve_primary_name(&live_now, &prefs) {
                    hint_xwayland_primary(&primary);
                }
            }
            match persist_kanshi_profile(&paths, &live_now, false) {
                Ok(_) => {
                    schedule_refocus_own_window();
                    footer.set_status_ok(
                        "Display settings applied and saved to ~/.config/kanshi/config.",
                    );
                }
                Err(err) => {
                    footer.set_status_warn(&format!(
                        "Applied live, but failed to save kanshi profile: {err}"
                    ));
                }
            }
            refresh_ui();
        } else {
            // Revert compositor back to previous working snapshot!
            match apply_display_layout(&previous) {
                Ok(()) => {
                    let restored = query_live_displays().unwrap_or_else(|_| previous.clone());
                    {
                        let mut m = model.borrow_mut();
                        m.live_heads = restored.clone();
                        m.draft_heads = restored.clone();
                        m.snap_guides.clear();
                    }
                    history.borrow_mut().reset(restored);
                    schedule_refocus_own_window();
                    footer.set_status_ok("Reverted to previous display configuration.");
                }
                Err(err) => {
                    footer.set_status_warn(&format!("Failed to revert displays: {err}"));
                }
            }
            refresh_ui();
        }
    });

    kanso_ui::dialog::present(
        opener,
        heading,
        &card,
        &revert,
        &keep,
        true,
        revert.upcast_ref(),
    );
}

// ── Identify Displays Layer-Shell Overlays ──────────────────────────────────

fn match_gdk_monitor(
    head: &DisplayHead,
    fallback_idx: usize,
    monitors: &[Monitor],
) -> Option<Monitor> {
    if monitors.is_empty() {
        return None;
    }
    // 1. Exact logical geometry match (x, y)
    let (lw, lh) = head.logical_size();
    for m in monitors {
        let g = m.geometry();
        if (g.x() - head.x).abs() <= 4
            && (g.y() - head.y).abs() <= 4
            && (g.width() - lw).abs() <= 8
            && (g.height() - lh).abs() <= 8
        {
            return Some(m.clone());
        }
    }
    // 2. Model name substring match
    if !head.model.trim().is_empty() {
        let want = head.model.trim().to_ascii_lowercase();
        for m in monitors {
            if let Some(m_model) = m.model() {
                if m_model.to_ascii_lowercase().contains(&want) {
                    return Some(m.clone());
                }
            }
        }
    }
    // 3. Fallback by enabled index
    monitors.get(fallback_idx).cloned()
}

fn show_identify_overlays(
    heads: &[DisplayHead],
    active_windows: &Rc<RefCell<Vec<Window>>>,
    timer_slot: &Rc<RefCell<Option<SourceId>>>,
    dismiss: Rc<dyn Fn()>,
) -> bool {
    if !layer_shell::is_supported() {
        return false;
    }
    let Some(gdk_display) = GdkDisplay::default() else {
        return false;
    };
    let mut monitors = Vec::new();
    for i in 0..gdk_display.n_monitors() {
        if let Some(m) = gdk_display.monitor(i) {
            monitors.push(m);
        }
    }

    let mut enabled_ordinal = 0usize;
    let mut created = Vec::new();
    for (idx, head) in heads.iter().enumerate() {
        if !head.enabled {
            continue;
        }
        let target_mon = match_gdk_monitor(head, enabled_ordinal, &monitors);
        enabled_ordinal += 1;

        let win = Window::new(WindowType::Toplevel);
        win.set_decorated(false);
        win.set_resizable(false);
        win.set_app_paintable(true);
        if let Some(screen) = gtk::prelude::GtkWindowExt::screen(&win) {
            if let Some(visual) = screen.rgba_visual() {
                win.set_visual(Some(&visual));
            }
        }
        win.style_context().add_class("kanso-identify-window");

        layer_shell::init_for_window(&win);
        layer_shell::set_namespace(&win, "kanso-display-identify");
        layer_shell::set_layer(&win, layer_shell::Layer::Overlay);
        layer_shell::set_keyboard_mode(&win, layer_shell::KeyboardMode::None);
        layer_shell::set_exclusive_zone(&win, -1);
        layer_shell::set_monitor(&win, target_mon.as_ref());
        layer_shell::set_anchor(&win, layer_shell::Edge::Bottom, true);
        layer_shell::set_anchor(&win, layer_shell::Edge::Left, true);
        layer_shell::set_margin(&win, layer_shell::Edge::Bottom, 34);
        layer_shell::set_margin(&win, layer_shell::Edge::Left, 34);

        let badge = GtkBox::new(Orientation::Horizontal, 16);
        badge.style_context().add_class("kanso-identify-badge");

        let num_lbl = Label::new(Some(&(idx + 1).to_string()));
        num_lbl.style_context().add_class("kanso-identify-number");

        let info_col = GtkBox::new(Orientation::Vertical, 2);
        info_col.set_valign(Align::Center);
        let name_lbl = Label::new(Some(&head.short_label()));
        name_lbl.set_halign(Align::Start);
        name_lbl.style_context().add_class("kanso-subtitle");
        name_lbl.style_context().add_class("kanso-identify-name");

        let (pw, ph) = head.active_pixel_size();
        let meta = format!(
            "{} · {} × {} @ {} · {}",
            head.name,
            pw,
            ph,
            format_refresh_mhz(head.mode_refresh_mhz),
            format_scale_percent(head.scale)
        );
        let meta_lbl = Label::new(Some(&meta));
        meta_lbl.set_halign(Align::Start);
        meta_lbl.style_context().add_class("kanso-caption");
        meta_lbl.style_context().add_class("kanso-identify-meta");

        info_col.pack_start(&name_lbl, false, false, 0);
        info_col.pack_start(&meta_lbl, false, false, 0);
        badge.pack_start(&num_lbl, false, false, 0);
        badge.pack_start(&info_col, false, false, 0);

        win.add(&badge);
        win.show_all();
        created.push(win);
    }

    if created.is_empty() {
        return false;
    }

    *active_windows.borrow_mut() = created;
    let id = glib::timeout_add_local_once(Duration::from_millis(2600), move || {
        dismiss();
    });
    *timer_slot.borrow_mut() = Some(id);
    true
}

// ── Arrangement Canvas Drawing & Geometry ───────────────────────────────────

fn resolve_primary_name(heads: &[DisplayHead], prefs: &DisplayPreferences) -> Option<String> {
    if let Some(ref pref_name) = prefs.primary_output {
        if heads.iter().any(|h| h.enabled && h.name == *pref_name) {
            return Some(pref_name.clone());
        }
    }
    // Default to the enabled display closest to origin (0, 0).
    heads
        .iter()
        .filter(|h| h.enabled)
        .min_by_key(|h| i64::from(h.x).pow(2) + i64::from(h.y).pow(2))
        .map(|h| h.name.clone())
}

fn display_canvas_rects(heads: &[DisplayHead]) -> Vec<(f64, f64, f64, f64)> {
    // Enabled displays use their exact logical (x, y, w, h). Disabled displays are staged neatly
    // in a compact dock strip to the right of enabled displays so users can still click them.
    let mut max_right = 0i32;
    let mut min_top = i32::MAX;
    let mut any_enabled = false;
    for h in heads.iter().filter(|h| h.enabled) {
        let (w, _) = h.logical_size();
        max_right = max_right.max(h.x + w);
        min_top = min_top.min(h.y);
        any_enabled = true;
    }
    if !any_enabled {
        min_top = 0;
    }

    let mut disabled_x = if any_enabled { max_right + 220 } else { 0 };
    heads
        .iter()
        .map(|h| {
            let (w, hh) = h.logical_size();
            if h.enabled {
                (h.x as f64, h.y as f64, w as f64, hh as f64)
            } else {
                let rx = disabled_x as f64;
                disabled_x += w + 140;
                (rx, min_top as f64, w as f64, hh as f64)
            }
        })
        .collect()
}

fn compute_canvas_transform(
    rects: &[(f64, f64, f64, f64)],
    canvas_w: f64,
    canvas_h: f64,
) -> CanvasTransform {
    if rects.is_empty()
        || canvas_w <= 2.0 * CANVAS_PADDING_PX
        || canvas_h <= 2.0 * CANVAS_PADDING_PX
    {
        return CanvasTransform {
            scale: 0.1,
            offset_x: canvas_w * 0.5,
            offset_y: canvas_h * 0.5,
        };
    }

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &(x, y, w, h) in rects {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + w);
        max_y = max_y.max(y + h);
    }

    let span_w = (max_x - min_x).max(1.0);
    let span_h = (max_y - min_y).max(1.0);
    let avail_w = (canvas_w - 2.0 * CANVAS_PADDING_PX).max(40.0);
    let avail_h = (canvas_h - 2.0 * CANVAS_PADDING_PX).max(40.0);
    let scale = (avail_w / span_w).min(avail_h / span_h).min(0.18);

    let drawn_w = span_w * scale;
    let drawn_h = span_h * scale;
    let offset_x = (canvas_w - drawn_w) * 0.5 - min_x * scale;
    let offset_y = (canvas_h - drawn_h) * 0.5 - min_y * scale;

    CanvasTransform {
        scale,
        offset_x,
        offset_y,
    }
}

fn hit_test_display(m: &DisplaysModel, px: f64, py: f64) -> Option<usize> {
    let rects = display_canvas_rects(&m.draft_heads);
    let tr = m.transform;
    if tr.scale <= 0.0 {
        return None;
    }

    // Test selected display first (painted on top), then reverse order.
    let mut order: Vec<usize> = (0..rects.len()).rev().collect();
    if let Some(pos) = order.iter().position(|&i| i == m.selected_idx) {
        let sel = order.remove(pos);
        order.insert(0, sel);
    }

    for idx in order {
        let (x, y, w, h) = rects[idx];
        let cx = tr.offset_x + x * tr.scale;
        let cy = tr.offset_y + y * tr.scale;
        let cw = w * tr.scale;
        let ch = h * tr.scale;
        if px >= cx && px <= cx + cw && py >= cy && py <= cy + ch {
            return Some(idx);
        }
    }
    None
}

fn set_cursor(area: &DrawingArea, name: &str) {
    if let Some(win) = area.window() {
        let cursor = Cursor::from_name(&win.display(), name);
        win.set_cursor(cursor.as_ref());
    }
}

fn lookup_color(ctx: &gtk::StyleContext, name: &str, fallback: RGBA) -> RGBA {
    ctx.lookup_color(name).unwrap_or(fallback)
}

fn rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI * 0.5);
    cr.arc(x + r, y + h - r, r, PI * 0.5, PI);
    cr.arc(x + r, y + r, r, PI, PI * 1.5);
    cr.close_path();
}

fn draw_arrangement_canvas(
    area: &DrawingArea,
    cr: &Context,
    model_rc: &Rc<RefCell<DisplaysModel>>,
) {
    let w = f64::from(area.allocated_width());
    let h = f64::from(area.allocated_height());
    if w <= 1.0 || h <= 1.0 {
        return;
    }

    let style_ctx = area.style_context();
    let fg = lookup_color(&style_ctx, "kanso_fg", RGBA::new(0.92, 0.92, 0.94, 1.0));
    let fg_muted = lookup_color(
        &style_ctx,
        "kanso_fg_muted",
        RGBA::new(0.65, 0.65, 0.70, 1.0),
    );
    let accent = lookup_color(&style_ctx, "kanso_accent", RGBA::new(0.21, 0.52, 0.89, 1.0));
    let accent_fg = lookup_color(&style_ctx, "kanso_accent_fg", RGBA::new(1.0, 1.0, 1.0, 1.0));
    let border_hi = lookup_color(
        &style_ctx,
        "kanso_border_hi",
        RGBA::new(0.5, 0.5, 0.5, 0.30),
    );
    let control_edge = lookup_color(
        &style_ctx,
        "kanso_control_edge",
        RGBA::new(0.5, 0.5, 0.5, 0.65),
    );
    let shadow = lookup_color(&style_ctx, "kanso_shadow", RGBA::new(0.0, 0.0, 0.0, 0.24));
    let surface = lookup_color(
        &style_ctx,
        "kanso_bg_elevated",
        RGBA::new(0.14, 0.14, 0.16, 0.9),
    );

    // Subtle dot grid background
    cr.set_source_rgba(fg_muted.red(), fg_muted.green(), fg_muted.blue(), 0.14);
    let step = 18.0;
    let mut gx = step;
    while gx < w - 4.0 {
        let mut gy = step;
        while gy < h - 4.0 {
            cr.arc(gx, gy, 1.0, 0.0, 2.0 * PI);
            let _ = cr.fill();
            gy += step;
        }
        gx += step;
    }

    let mut m = model_rc.borrow_mut();
    if m.draft_heads.is_empty() {
        cr.select_font_face("Sans", FontSlant::Normal, FontWeight::Normal);
        cr.set_font_size(13.0);
        cr.set_source_rgba(fg_muted.red(), fg_muted.green(), fg_muted.blue(), 0.8);
        let msg = "No displays detected";
        if let Ok(ext) = cr.text_extents(msg) {
            cr.move_to((w - ext.width()) * 0.5, (h + ext.height()) * 0.5);
            let _ = cr.show_text(msg);
        }
        return;
    }

    let rects = display_canvas_rects(&m.draft_heads);
    // Keep camera stable while dragging so the dragged monitor never fights viewport recentering!
    if m.drag.is_none() || m.transform.scale <= 0.0 {
        m.transform = compute_canvas_transform(&rects, w, h);
    }
    let tr = m.transform;
    let selected_idx = m.selected_idx;
    let primary_name = resolve_primary_name(&m.draft_heads, &m.prefs);
    let multi_enabled = m.draft_heads.iter().filter(|d| d.enabled).count() >= 2;

    // Draw magnetic snap alignment guides while dragging.
    if !m.snap_guides.is_empty() {
        cr.save().ok();
        cr.set_source_rgba(accent.red(), accent.green(), accent.blue(), 0.72);
        cr.set_line_width(1.25);
        cr.set_dash(&[5.0, 4.0], 0.0);
        for g in &m.snap_guides {
            match g.orientation {
                SnapGuideOrientation::Vertical => {
                    let x = tr.offset_x + g.coord as f64 * tr.scale;
                    let y0 = (tr.offset_y + g.start as f64 * tr.scale - 10.0).max(6.0);
                    let y1 = (tr.offset_y + g.end as f64 * tr.scale + 10.0).min(h - 6.0);
                    cr.move_to(x, y0);
                    cr.line_to(x, y1);
                    let _ = cr.stroke();
                }
                SnapGuideOrientation::Horizontal => {
                    let y = tr.offset_y + g.coord as f64 * tr.scale;
                    let x0 = (tr.offset_x + g.start as f64 * tr.scale - 10.0).max(6.0);
                    let x1 = (tr.offset_x + g.end as f64 * tr.scale + 10.0).min(w - 6.0);
                    cr.move_to(x0, y);
                    cr.line_to(x1, y);
                    let _ = cr.stroke();
                }
            }
        }
        cr.restore().ok();
    }

    // Paint unselected displays first, then selected display on top.
    let mut order: Vec<usize> = (0..m.draft_heads.len()).collect();
    if let Some(pos) = order.iter().position(|&i| i == selected_idx) {
        let sel = order.remove(pos);
        order.push(sel);
    }

    for idx in order {
        let head = &m.draft_heads[idx];
        let (lx, ly, lw, lh) = rects[idx];
        let rx = tr.offset_x + lx * tr.scale + 1.5;
        let ry = tr.offset_y + ly * tr.scale + 1.5;
        let rw = (lw * tr.scale - 3.0).max(28.0);
        let rh = (lh * tr.scale - 3.0).max(24.0);
        let is_selected = idx == selected_idx;
        let is_primary =
            multi_enabled && head.enabled && primary_name.as_deref() == Some(head.name.as_str());

        // Soft drop shadow
        rounded_rect(cr, rx, ry + 2.0, rw, rh, 10.0);
        let shadow_alpha = if is_selected {
            shadow.alpha()
        } else {
            shadow.alpha() * 0.55
        };
        cr.set_source_rgba(shadow.red(), shadow.green(), shadow.blue(), shadow_alpha);
        let _ = cr.fill();

        // Card fill
        rounded_rect(cr, rx, ry, rw, rh, 10.0);
        if !head.enabled {
            cr.set_source_rgba(surface.red(), surface.green(), surface.blue(), 0.45);
        } else if is_selected {
            cr.set_source_rgba(
                surface.red() * 0.84 + accent.red() * 0.16,
                surface.green() * 0.84 + accent.green() * 0.16,
                surface.blue() * 0.84 + accent.blue() * 0.16,
                0.96,
            );
        } else {
            cr.set_source_rgba(surface.red(), surface.green(), surface.blue(), 0.90);
        }
        let _ = cr.fill_preserve();

        // Card outline
        cr.save().ok();
        if !head.enabled {
            cr.set_dash(&[5.0, 4.0], 0.0);
            cr.set_line_width(1.2);
            cr.set_source_rgba(fg_muted.red(), fg_muted.green(), fg_muted.blue(), 0.5);
        } else if is_selected {
            cr.set_line_width(2.2);
            cr.set_source_rgba(accent.red(), accent.green(), accent.blue(), 0.95);
        } else {
            cr.set_line_width(1.25);
            cr.set_source_rgba(
                control_edge.red(),
                control_edge.green(),
                control_edge.blue(),
                border_hi.alpha().max(0.32),
            );
        }
        let _ = cr.stroke();
        cr.restore().ok();

        // Clip interior labels
        cr.save().ok();
        rounded_rect(cr, rx + 3.0, ry + 3.0, rw - 6.0, rh - 6.0, 7.0);
        cr.clip();

        // Centered numbered circle badge
        let badge_r = (rh * 0.17).clamp(11.0, 17.0);
        let badge_cx = rx + rw * 0.5;
        let has_room_for_meta = rh >= 78.0 && rw >= 96.0;
        let badge_cy = if has_room_for_meta {
            ry + rh * 0.38
        } else {
            ry + rh * 0.5
        };

        cr.arc(badge_cx, badge_cy, badge_r, 0.0, 2.0 * PI);
        if !head.enabled {
            cr.set_source_rgba(fg_muted.red(), fg_muted.green(), fg_muted.blue(), 0.25);
        } else if is_selected {
            cr.set_source_rgba(accent.red(), accent.green(), accent.blue(), 1.0);
        } else {
            cr.set_source_rgba(fg_muted.red(), fg_muted.green(), fg_muted.blue(), 0.30);
        }
        let _ = cr.fill();

        let num_str = (idx + 1).to_string();
        cr.select_font_face("Sans", FontSlant::Normal, FontWeight::Bold);
        cr.set_font_size((badge_r * 1.05).clamp(11.0, 16.0));
        if is_selected && head.enabled {
            cr.set_source_rgba(accent_fg.red(), accent_fg.green(), accent_fg.blue(), 1.0);
        } else {
            cr.set_source_rgba(
                fg.red(),
                fg.green(),
                fg.blue(),
                if head.enabled { 0.95 } else { 0.55 },
            );
        }
        if let Ok(ext) = cr.text_extents(&num_str) {
            cr.move_to(
                badge_cx - ext.width() * 0.5 - ext.x_bearing(),
                badge_cy - ext.height() * 0.5 - ext.y_bearing(),
            );
            let _ = cr.show_text(&num_str);
        }

        if has_room_for_meta {
            // Monitor short name
            let title = head.short_label();
            cr.select_font_face("Sans", FontSlant::Normal, FontWeight::Bold);
            cr.set_font_size(11.5);
            cr.set_source_rgba(
                fg.red(),
                fg.green(),
                fg.blue(),
                if head.enabled { 0.92 } else { 0.55 },
            );
            let title_y = badge_cy + badge_r + 16.0;
            if let Ok(ext) = cr.text_extents(&title) {
                cr.move_to(badge_cx - ext.width() * 0.5, title_y);
                let _ = cr.show_text(&title);
            }

            // Logical resolution + scale (or Disabled)
            let sub = if head.enabled {
                let (pw, ph) = head.active_pixel_size();
                format!("{pw}×{ph} · {}", format_scale_percent(head.scale))
            } else {
                "Disabled".to_string()
            };
            cr.select_font_face("Sans", FontSlant::Normal, FontWeight::Normal);
            cr.set_font_size(10.0);
            cr.set_source_rgba(fg_muted.red(), fg_muted.green(), fg_muted.blue(), 0.88);
            if let Ok(ext) = cr.text_extents(&sub) {
                cr.move_to(badge_cx - ext.width() * 0.5, title_y + 14.0);
                let _ = cr.show_text(&sub);
            }
        }

        // Primary star badge in top-right corner
        if is_primary && rw >= 64.0 && rh >= 40.0 {
            cr.select_font_face("Sans", FontSlant::Normal, FontWeight::Bold);
            cr.set_font_size(11.0);
            cr.set_source_rgba(accent.red(), accent.green(), accent.blue(), 0.95);
            cr.move_to(rx + rw - 18.0, ry + 16.0);
            let _ = cr.show_text("★");
        }

        cr.restore().ok();
    }
}
