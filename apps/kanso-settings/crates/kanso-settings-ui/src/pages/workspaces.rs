use crate::pages::{
    add_card_separator, bind_setting_label_highlight, make_card, make_page_scaffold_with_undo,
    make_setting_row, schedule_refocus_own_window, BuiltPage, DropdownButton, EditableSlider,
    PageUndoHandle,
};
use gtk::cairo;
use gtk::gdk::{Cursor, EventMask, RGBA};
use gtk::glib::{self, SourceId};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DrawingArea, Entry, Grid, IconSize, Image, Label, Orientation,
    Switch,
};
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::taskbar::load_taskbar_config;
use kanso_settings_core::tools::{find_in_path, launch_detached};
use kanso_settings_core::workspaces::{
    apply_workspaces_config, convert_dimensions_for_mode, load_workspace_shortcuts,
    load_workspaces_config, query_live_workspace_state, switch_live_workspace, toggle_live_expo,
    LiveWorkspaceState, ScaleWorkspaceSelectorPosition, WorkspaceLayoutMode, WorkspaceOsdPosition,
    WorkspaceWraparound, WorkspacesConfig, MAX_GRID_AXIS, MAX_GRID_UI_AXIS, MAX_NAMED_WORKSPACES,
    MIN_GRID_AXIS,
};
use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::rc::Rc;
use std::time::Duration;

const PREVIEW_CANVAS_HEIGHT: i32 = 176;
const LIVE_POLL_INTERVAL_MS: u64 = 650;

#[derive(Debug, Clone, Copy, PartialEq)]
struct WorkspaceCellRect {
    col: i32,
    row: i32,
    index_1based: usize,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// Computes uniformly proportioned, centered workspace tile rectangles for the Cairo preview.
fn compute_workspace_cells(
    canvas_w: f64,
    canvas_h: f64,
    cols: i32,
    rows: i32,
    output_aspect: f64,
) -> Vec<WorkspaceCellRect> {
    let cols = cols.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
    let rows = rows.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
    if canvas_w <= 8.0 || canvas_h <= 8.0 {
        return Vec::new();
    }

    let aspect = if output_aspect.is_finite() {
        output_aspect.clamp(1.25, 2.20)
    } else {
        16.0 / 9.0
    };
    let max_dim = cols.max(rows);
    let pad = 14.0;
    let gap = if max_dim <= 3 {
        10.0
    } else if max_dim <= 6 {
        7.0
    } else {
        4.5
    };

    let avail_w = (canvas_w - 2.0 * pad - gap * ((cols - 1) as f64)).max(8.0);
    let avail_h = (canvas_h - 2.0 * pad - gap * ((rows - 1) as f64)).max(8.0);

    let max_cell_w = avail_w / (cols as f64);
    let max_cell_h = avail_h / (rows as f64);

    // Keep tiles realistically proportioned while preventing giant oversized single tiles.
    let mut cell_h = max_cell_h.min(max_cell_w / aspect);
    let mut cell_w = cell_h * aspect;
    if cols == 1 && rows == 1 {
        let cap_h = (canvas_h - 2.0 * pad) * 0.78;
        if cell_h > cap_h {
            cell_h = cap_h;
            cell_w = cell_h * aspect;
        }
    }

    let total_w = cell_w * (cols as f64) + gap * ((cols - 1) as f64);
    let total_h = cell_h * (rows as f64) + gap * ((rows - 1) as f64);
    let origin_x = ((canvas_w - total_w) * 0.5).max(pad * 0.5);
    let origin_y = ((canvas_h - total_h) * 0.5).max(pad * 0.5);

    let mut out = Vec::with_capacity((cols * rows) as usize);
    for r in 0..rows {
        for c in 0..cols {
            let index_1based = (r * cols + c + 1) as usize;
            out.push(WorkspaceCellRect {
                col: c,
                row: r,
                index_1based,
                x: origin_x + (c as f64) * (cell_w + gap),
                y: origin_y + (r as f64) * (cell_h + gap),
                w: cell_w,
                h: cell_h,
            });
        }
    }
    out
}

fn hit_test_workspace_cell(
    cells: &[WorkspaceCellRect],
    px: f64,
    py: f64,
) -> Option<WorkspaceCellRect> {
    cells
        .iter()
        .copied()
        .find(|c| px >= c.x && px <= c.x + c.w && py >= c.y && py <= c.y + c.h)
}

struct WorkspacesHandles {
    canvas: DrawingArea,
    summary_lbl: Label,
    active_badge_lbl: Label,
    mode_buttons: [(WorkspaceLayoutMode, Button); 3],
    strip_box: GtkBox,
    strip_count: EditableSlider,
    grid_box: GtkBox,
    grid_cols: EditableSlider,
    grid_rows: EditableSlider,

    wraparound_dd: DropdownButton,
    switch_duration: EditableSlider,
    switch_gap: EditableSlider,
    edge_drag: Switch,
    edge_delay: EditableSlider,

    scale_selector_enabled: Switch,
    scale_selector_position_dd: DropdownButton,

    expo_duration: EditableSlider,
    expo_offset: EditableSlider,
    expo_brightness: EditableSlider,
    expo_keyboard: Switch,

    vswipe_enabled: Switch,
    vswipe_fingers_dd: DropdownButton,
    vswipe_smooth: Switch,
    vswipe_free: Switch,

    osd_enabled: Switch,
    osd_position_dd: DropdownButton,
    osd_duration: EditableSlider,
    names_grid: Grid,
    names_overflow_lbl: Label,

    taskbar_filter_badge: Label,
    shortcuts_box: GtkBox,
}

type RebuildNamesFn = Rc<dyn Fn(&WorkspacesConfig)>;

pub fn build_workspaces_page(paths: KansoPaths) -> BuiltPage {
    let (container, scrolled, body, footer) = make_page_scaffold_with_undo(
        "Workspaces",
        "Configure virtual desktop grid layout, workspace switching, Expo overview, touchpad gestures, and switch indicator.",
        "Changes write ~/.config/wayfire.ini and apply live in Wayfire.",
    );

    let initial = load_workspaces_config(&paths);
    let defaults = WorkspacesConfig::default();

    let state = Rc::new(RefCell::new(initial.clone()));
    let live_state: Rc<RefCell<Option<LiveWorkspaceState>>> =
        Rc::new(RefCell::new(if paths.is_live_home() {
            query_live_workspace_state()
        } else {
            None
        }));
    let hovered_cell: Rc<Cell<Option<(i32, i32)>>> = Rc::new(Cell::new(None));
    let history = Rc::new(RefCell::new(UndoStack::new(initial.clone())));
    let suppress = Rc::new(Cell::new(false));
    let pending_apply: Rc<RefCell<Option<SourceId>>> = Rc::new(RefCell::new(None));
    let poll_source: Rc<RefCell<Option<SourceId>>> = Rc::new(RefCell::new(None));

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
            match apply_workspaces_config(&paths, &cfg, false) {
                Ok(_) => {
                    schedule_refocus_own_window();
                    footer.set_status_ok(&format!(
                        "Applied live ({} — ~/.config/wayfire.ini).",
                        cfg.layout_summary()
                    ));
                }
                Err(err) => {
                    footer.set_status_warn(&format!("Failed to update wayfire.ini: {err}"));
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
            let pending_inner = pending_apply.clone();
            let source_id = glib::timeout_add_local_once(Duration::from_millis(80), move || {
                pending_inner.borrow_mut().take();
                apply_live_now();
            });
            *pending_apply.borrow_mut() = Some(source_id);
        })
    };

    // ── Card 1: Workspace Layout & Live Preview ─────────────────────────────
    let layout_card = make_card(
        "Workspace Layout",
        Some("Choose how many workspaces to arrange in a strip or 2D grid. Click any tile to switch live."),
    );

    let canvas_frame = GtkBox::new(Orientation::Vertical, 0);
    canvas_frame.set_hexpand(true);
    canvas_frame
        .style_context()
        .add_class("kanso-display-canvas-frame");

    let canvas = DrawingArea::new();
    canvas.set_size_request(-1, PREVIEW_CANVAS_HEIGHT);
    canvas.set_hexpand(true);
    canvas.add_events(
        EventMask::POINTER_MOTION_MASK
            | EventMask::LEAVE_NOTIFY_MASK
            | EventMask::BUTTON_PRESS_MASK,
    );
    canvas_frame.pack_start(&canvas, true, true, 0);
    layout_card.pack_start(&canvas_frame, false, false, 0);

    // Live summary bar under preview canvas
    let summary_bar = GtkBox::new(Orientation::Horizontal, 8);
    summary_bar.set_hexpand(true);

    let summary_lbl = Label::new(Some(&initial.layout_summary()));
    summary_lbl.set_halign(Align::Start);
    summary_lbl.set_xalign(0.0);
    summary_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    summary_lbl
        .style_context()
        .add_class("kanso-caption-strong");
    summary_lbl.style_context().add_class("kanso-muted");

    let active_badge_lbl = Label::new(Some(&format_active_badge(
        &initial,
        live_state.borrow().as_ref(),
    )));
    active_badge_lbl.set_halign(Align::Start);
    active_badge_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    active_badge_lbl.set_max_width_chars(24);
    active_badge_lbl
        .style_context()
        .add_class("kanso-micro-strong");
    active_badge_lbl
        .style_context()
        .add_class("kanso-badge-accent");

    let expo_btn = Button::new();
    expo_btn.style_context().add_class("kanso-btn-secondary");
    expo_btn.set_tooltip_text(Some("Preview Workspace Overview (Super + Esc)"));
    let expo_btn_box = GtkBox::new(Orientation::Horizontal, 6);
    let expo_icon = Image::from_icon_name(Some("view-grid-symbolic"), IconSize::Menu);
    expo_icon.set_pixel_size(14);
    let expo_lbl = Label::new(Some("Overview"));
    expo_btn_box.pack_start(&expo_icon, false, false, 0);
    expo_btn_box.pack_start(&expo_lbl, false, false, 0);
    expo_btn.add(&expo_btn_box);

    summary_bar.pack_start(&summary_lbl, false, false, 0);
    summary_bar.pack_start(&active_badge_lbl, false, false, 0);
    summary_bar.pack_end(&expo_btn, false, false, 0);
    layout_card.pack_start(&summary_bar, false, false, 0);

    add_card_separator(&layout_card);

    // Layout mode pills
    let (mode_row, mode_ctrl) = make_setting_row(
        "Layout Mode",
        "Arrange workspaces as a linear strip or a 2D grid.",
    );
    let initial_mode = initial.layout_mode();
    let mode_pills_box = GtkBox::new(Orientation::Horizontal, 6);
    let mut mode_btn_vec: Vec<(WorkspaceLayoutMode, Button)> = Vec::with_capacity(3);
    for mode in WorkspaceLayoutMode::ALL {
        let btn = Button::with_label(mode.short_label());
        btn.style_context().add_class("kanso-display-pill");
        if mode == initial_mode {
            btn.style_context().add_class("kanso-display-pill-active");
        }
        mode_pills_box.pack_start(&btn, false, false, 0);
        mode_btn_vec.push((mode, btn));
    }
    let mode_buttons: [(WorkspaceLayoutMode, Button); 3] = mode_btn_vec
        .try_into()
        .expect("WorkspaceLayoutMode::ALL has exactly 3 entries");
    mode_ctrl.pack_start(&mode_pills_box, false, false, 0);
    layout_card.pack_start(&mode_row, false, false, 0);

    // Strip workspace count slider (visible in Horizontal / Vertical Strip modes)
    let strip_box = GtkBox::new(Orientation::Vertical, 12);
    let strip_count = EditableSlider::add_row(
        &strip_box,
        "Workspaces",
        "Total number of workspaces in the strip (1 to 10).",
        MIN_GRID_AXIS as f64,
        MAX_GRID_AXIS as f64,
        1.0,
        (initial.total_workspaces() as i32).clamp(MIN_GRID_AXIS, MAX_GRID_AXIS) as f64,
        1.0,
        0,
        None,
    )
    .with_default((defaults.vwidth * defaults.vheight) as f64);
    strip_box.show_all();
    strip_box.set_no_show_all(true);
    strip_box.set_visible(initial_mode != WorkspaceLayoutMode::Grid);
    layout_card.pack_start(&strip_box, false, false, 0);

    // 2D Grid Columns & Rows sliders (visible in 2D Grid mode)
    let grid_box = GtkBox::new(Orientation::Vertical, 12);
    let grid_cols = EditableSlider::add_row(
        &grid_box,
        "Columns",
        "Horizontal workspaces across each row.",
        2.0,
        MAX_GRID_UI_AXIS as f64,
        1.0,
        initial.vwidth.clamp(2, MAX_GRID_UI_AXIS) as f64,
        1.0,
        0,
        None,
    )
    .with_default(defaults.vwidth as f64);
    let grid_rows = EditableSlider::add_row(
        &grid_box,
        "Rows",
        "Vertical workspaces stacked top to bottom.",
        2.0,
        MAX_GRID_UI_AXIS as f64,
        1.0,
        initial.vheight.clamp(2, MAX_GRID_UI_AXIS) as f64,
        1.0,
        0,
        None,
    )
    .with_default(defaults.vheight as f64);
    grid_box.show_all();
    grid_box.set_no_show_all(true);
    grid_box.set_visible(initial_mode == WorkspaceLayoutMode::Grid);
    layout_card.pack_start(&grid_box, false, false, 0);

    body.pack_start(&layout_card, false, false, 0);

    // ── Card 2: Switching & Navigation ──────────────────────────────────────
    let nav_card = make_card("Switching & Navigation", None);

    let (wrap_row, wrap_ctrl) = make_setting_row(
        "Wrap-Around Switching",
        "Choose what happens when moving past the first or last workspace.",
    );
    let wraparound_dd = DropdownButton::new(
        &[
            WorkspaceWraparound::Disabled.label(),
            WorkspaceWraparound::GridEdge.label(),
            WorkspaceWraparound::Continuous.label(),
        ],
        initial.wraparound.label(),
    );
    wraparound_dd.set_width(210);
    wrap_ctrl.pack_start(&wraparound_dd.button, false, false, 0);
    nav_card.pack_start(&wrap_row, false, false, 0);

    let switch_duration = EditableSlider::add_row(
        &nav_card,
        "Switch Animation Duration",
        "Slide duration when switching workspaces (0 ms switches instantly).",
        0.0,
        1000.0,
        25.0,
        initial.switch_duration_ms as f64,
        1.0,
        0,
        Some("ms"),
    )
    .with_default(defaults.switch_duration_ms as f64);

    let switch_gap = EditableSlider::add_row(
        &nav_card,
        "Workspace Transition Gap",
        "Spacing between adjacent workspaces during slide transitions.",
        0.0,
        100.0,
        2.0,
        initial.switch_gap_px as f64,
        1.0,
        0,
        Some("px"),
    )
    .with_default(defaults.switch_gap_px as f64);

    add_card_separator(&nav_card);

    let edge_drag = add_switch_row(
        &nav_card,
        "Drag Window to Edge to Switch",
        "Hold a dragged window against the screen edge to move it to the adjacent workspace.",
        initial.edge_drag_switch,
    );
    let edge_delay = EditableSlider::add_row(
        &nav_card,
        "Edge Hold Delay",
        "Delay before switching workspaces while holding a dragged window at the edge.",
        50.0,
        1500.0,
        50.0,
        initial.edge_drag_delay_ms as f64,
        1.0,
        0,
        Some("ms"),
    )
    .with_default(defaults.edge_drag_delay_ms as f64);
    set_slider_sensitive(&edge_delay, initial.edge_drag_switch);

    body.pack_start(&nav_card, false, false, 0);

    // ── Card 3: Window Overview (Super + Tab) ───────────────────────────────
    let scale_card = make_card(
        "Window Overview (Super + Tab)",
        Some("Configure the interactive workspace selector dock shown in Window Overview."),
    );

    let scale_selector_enabled = add_switch_row(
        &scale_card,
        "Show Workspace Selector",
        "Display the workspace schematic dock in Window Overview when multiple workspaces exist.",
        initial.scale_workspace_selector,
    );

    let (scale_pos_row, scale_pos_ctrl) = make_setting_row(
        "Workspace Selector Position",
        "Screen corner or edge where the workspace selector dock appears.",
    );
    let scale_pos_labels: Vec<&str> = ScaleWorkspaceSelectorPosition::ALL
        .iter()
        .map(|p| p.label())
        .collect();
    let scale_selector_position_dd = DropdownButton::new(
        &scale_pos_labels,
        initial.scale_workspace_selector_position.label(),
    );
    scale_selector_position_dd.set_width(165);
    scale_selector_position_dd
        .button
        .set_sensitive(initial.scale_workspace_selector);
    scale_pos_ctrl.pack_start(&scale_selector_position_dd.button, false, false, 0);
    scale_card.pack_start(&scale_pos_row, false, false, 0);

    body.pack_start(&scale_card, false, false, 0);

    // ── Card 4: Workspace Overview (Expo) ───────────────────────────────────
    let overview_card = make_card(
        "Workspace Overview (Expo)",
        Some("Tune the zoom-out overview showing all workspaces at once (Super + Esc)."),
    );

    let expo_duration = EditableSlider::add_row(
        &overview_card,
        "Zoom Animation Duration",
        "Duration of entering and exiting workspace overview.",
        0.0,
        1000.0,
        25.0,
        initial.expo_duration_ms as f64,
        1.0,
        0,
        Some("ms"),
    )
    .with_default(defaults.expo_duration_ms as f64);

    let expo_offset = EditableSlider::add_row(
        &overview_card,
        "Tile Spacing",
        "Gap between workspace thumbnails in overview mode.",
        0.0,
        60.0,
        2.0,
        initial.expo_offset_px as f64,
        1.0,
        0,
        Some("px"),
    )
    .with_default(defaults.expo_offset_px as f64);

    let expo_brightness = EditableSlider::add_row(
        &overview_card,
        "Inactive Workspace Brightness",
        "Dim unselected workspaces in overview (100% keeps all tiles equally bright).",
        0.20,
        1.00,
        0.05,
        initial.expo_inactive_brightness,
        100.0,
        0,
        Some("%"),
    )
    .with_default(defaults.expo_inactive_brightness);

    let expo_keyboard = add_switch_row(
        &overview_card,
        "Keyboard Navigation",
        "Use arrow keys to select a workspace in overview, Enter to confirm, and Esc to cancel.",
        initial.expo_keyboard_interaction,
    );

    body.pack_start(&overview_card, false, false, 0);

    // ── Card 4: Touchpad Swipe Gestures (vswipe) ────────────────────────────
    let gestures_card = make_card(
        "Touchpad Swipe Gestures",
        Some("Switch workspaces smoothly using multi-finger touchpad swipes (Wayfire vswipe plugin)."),
    );

    let vswipe_enabled = add_switch_row(
        &gestures_card,
        "Swipe to Switch Workspaces",
        "Enable multi-finger touchpad gestures to slide between workspaces.",
        initial.vswipe_enabled,
    );

    let (fingers_row, fingers_ctrl) = make_setting_row(
        "Swipe Fingers",
        "Number of fingers required on the touchpad to trigger a workspace swipe.",
    );
    let vswipe_fingers_dd = DropdownButton::new(
        &["3 Fingers", "4 Fingers"],
        fingers_label(initial.vswipe_fingers),
    );
    vswipe_fingers_dd.set_width(145);
    vswipe_fingers_dd
        .button
        .set_sensitive(initial.vswipe_enabled);
    fingers_ctrl.pack_start(&vswipe_fingers_dd.button, false, false, 0);
    gestures_card.pack_start(&fingers_row, false, false, 0);

    let vswipe_smooth = add_switch_row(
        &gestures_card,
        "Smooth 1:1 Gesture Follow",
        "Keep workspace motion fluidly tracking finger velocity during swipes.",
        initial.vswipe_smooth_transition,
    );
    vswipe_smooth.set_sensitive(initial.vswipe_enabled);

    let vswipe_free = add_switch_row(
        &gestures_card,
        "Free & Diagonal Swipe",
        "Allow diagonal movement and crossing multiple workspaces in a single gesture.",
        initial.vswipe_free_movement,
    );
    vswipe_free.set_sensitive(initial.vswipe_enabled);

    add_card_separator(&gestures_card);

    let (tp_link_row, tp_link_ctrl) = make_setting_row(
        "Touchpad Settings",
        "Configure touchpad speed, tap-to-click, natural scrolling, and palm rejection.",
    );
    let open_tp_btn = Button::new();
    open_tp_btn.style_context().add_class("kanso-btn-secondary");
    let tp_btn_box = GtkBox::new(Orientation::Horizontal, 6);
    let tp_btn_icon = Image::from_icon_name(Some("input-mouse-symbolic"), IconSize::Menu);
    tp_btn_icon.set_pixel_size(14);
    let tp_btn_lbl = Label::new(Some("Open Input"));
    let tp_btn_arrow = Image::from_icon_name(Some("go-next-symbolic"), IconSize::Menu);
    tp_btn_arrow.set_pixel_size(14);
    tp_btn_box.pack_start(&tp_btn_icon, false, false, 0);
    tp_btn_box.pack_start(&tp_btn_lbl, false, false, 0);
    tp_btn_box.pack_start(&tp_btn_arrow, false, false, 0);
    open_tp_btn.add(&tp_btn_box);
    open_tp_btn.connect_clicked(|_| {
        crate::window::navigate_to_page("input#touchpad");
    });
    tp_link_ctrl.pack_start(&open_tp_btn, false, false, 0);
    gestures_card.pack_start(&tp_link_row, false, false, 0);

    body.pack_start(&gestures_card, false, false, 0);

    // ── Card 5: Workspace Names & Switch Indicator ──────────────────────────
    let names_card = make_card(
        "Workspace Names & Switch Indicator",
        Some("Optionally show a brief on-screen label when switching workspaces and assign custom names."),
    );

    let osd_enabled = add_switch_row(
        &names_card,
        "Show Name on Switch",
        "Briefly overlay the workspace name on screen whenever you change workspaces.",
        initial.osd_enabled,
    );

    let (osd_pos_row, osd_pos_ctrl) = make_setting_row(
        "Indicator Position",
        "Screen position for the on-screen workspace indicator.",
    );
    let pos_labels: Vec<&str> = WorkspaceOsdPosition::ALL
        .iter()
        .map(|p| p.label())
        .collect();
    let osd_position_dd = DropdownButton::new(&pos_labels, initial.osd_position.label());
    osd_position_dd.set_width(165);
    osd_position_dd.button.set_sensitive(initial.osd_enabled);
    osd_pos_ctrl.pack_start(&osd_position_dd.button, false, false, 0);
    names_card.pack_start(&osd_pos_row, false, false, 0);

    let osd_duration = EditableSlider::add_row(
        &names_card,
        "Display Duration",
        "How long the on-screen workspace name remains visible.",
        100.0,
        3000.0,
        50.0,
        initial.osd_display_duration_ms as f64,
        1.0,
        0,
        Some("ms"),
    )
    .with_default(defaults.osd_display_duration_ms as f64);
    set_slider_sensitive(&osd_duration, initial.osd_enabled);

    add_card_separator(&names_card);

    let names_hdr_box = GtkBox::new(Orientation::Vertical, 2);
    let names_title = Label::new(Some("Custom Workspace Names"));
    names_title.set_halign(Align::Start);
    names_title.set_xalign(0.0);
    names_title.style_context().add_class("kanso-body-strong");
    names_title.style_context().add_class("kanso-setting-title");
    let names_sub = Label::new(Some(
        "Leave blank to keep default numbering (Workspace 1, 2, …). Press Enter or click outside to apply.",
    ));
    names_sub.set_halign(Align::Start);
    names_sub.set_xalign(0.0);
    names_sub.set_line_wrap(true);
    names_sub.style_context().add_class("kanso-caption");
    names_sub.style_context().add_class("kanso-muted");
    names_hdr_box.pack_start(&names_title, false, false, 0);
    names_hdr_box.pack_start(&names_sub, false, false, 0);
    names_card.pack_start(&names_hdr_box, false, false, 0);

    let names_grid = Grid::new();
    names_grid.set_column_spacing(12);
    names_grid.set_row_spacing(8);
    names_grid.set_column_homogeneous(true);
    names_grid.set_hexpand(true);
    bind_setting_label_highlight(&names_title, &names_grid);
    names_card.pack_start(&names_grid, false, false, 0);

    let names_overflow_lbl = Label::new(Some(
        "Custom naming displays the first 12 workspaces; additional workspaces keep default numbering.",
    ));
    names_overflow_lbl.set_halign(Align::Start);
    names_overflow_lbl.set_xalign(0.0);
    names_overflow_lbl.set_line_wrap(true);
    names_overflow_lbl.style_context().add_class("kanso-micro");
    names_overflow_lbl.style_context().add_class("kanso-muted");
    names_overflow_lbl.set_no_show_all(true);
    names_overflow_lbl.set_visible(initial.total_workspaces() > MAX_NAMED_WORKSPACES);
    names_card.pack_start(&names_overflow_lbl, false, false, 0);

    body.pack_start(&names_card, false, false, 0);

    // ── Card 6: Taskbar & Shortcuts ─────────────────────────────────────────
    let shortcuts_card = make_card("Taskbar & Shortcuts", None);

    let initial_tb_filter = load_taskbar_config(&paths).filter_workspace;
    let (tb_row, tb_ctrl) = make_setting_row(
        "Taskbar Window Filter",
        "Control whether the taskbar lists windows from the active workspace only or all workspaces.",
    );
    let taskbar_filter_badge = Label::new(Some(taskbar_filter_label(initial_tb_filter)));
    taskbar_filter_badge
        .style_context()
        .add_class("kanso-caption-strong");
    taskbar_filter_badge
        .style_context()
        .add_class("kanso-value-badge");
    let open_tb_btn = Button::with_label("Configure…");
    open_tb_btn.style_context().add_class("kanso-btn-secondary");
    open_tb_btn.connect_clicked(|_| {
        crate::window::navigate_to_page("taskbar#window-list");
    });
    tb_ctrl.pack_start(&taskbar_filter_badge, false, false, 0);
    tb_ctrl.pack_start(&open_tb_btn, false, false, 0);
    shortcuts_card.pack_start(&tb_row, false, false, 0);

    add_card_separator(&shortcuts_card);

    let sc_hdr = Label::new(Some("Active Workspace Shortcuts (from wayfire.ini)"));
    sc_hdr.set_halign(Align::Start);
    sc_hdr.set_xalign(0.0);
    sc_hdr.style_context().add_class("kanso-caption-strong");
    sc_hdr.style_context().add_class("kanso-muted");
    shortcuts_card.pack_start(&sc_hdr, false, false, 0);

    let shortcuts_box = GtkBox::new(Orientation::Vertical, 8);
    shortcuts_box.set_hexpand(true);
    shortcuts_card.pack_start(&shortcuts_box, false, false, 0);

    let wcm_row = GtkBox::new(Orientation::Horizontal, 8);
    wcm_row.set_margin_top(4);
    let wcm_btn = Button::new();
    wcm_btn.style_context().add_class("kanso-btn-secondary");
    let wcm_btn_box = GtkBox::new(Orientation::Horizontal, 6);
    let wcm_icon = Image::from_icon_name(
        Some("preferences-desktop-keyboard-shortcuts-symbolic"),
        IconSize::Menu,
    );
    wcm_icon.set_pixel_size(14);
    let wcm_lbl = Label::new(Some("Customize Shortcuts in Wayfire Config Manager"));
    let wcm_arrow = Image::from_icon_name(Some("go-next-symbolic"), IconSize::Menu);
    wcm_arrow.set_pixel_size(14);
    wcm_btn_box.pack_start(&wcm_icon, false, false, 0);
    wcm_btn_box.pack_start(&wcm_lbl, false, false, 0);
    wcm_btn_box.pack_start(&wcm_arrow, false, false, 0);
    wcm_btn.add(&wcm_btn_box);
    {
        let footer = footer.clone();
        wcm_btn.connect_clicked(move |_| {
            if find_in_path("wcm").is_some() {
                match launch_detached("wcm", &[]) {
                    Ok(_) => footer.set_status_ok("Launched Wayfire Config Manager (wcm)."),
                    Err(err) => footer.set_status_warn(&format!("Failed to launch wcm: {err}")),
                }
            } else {
                crate::window::navigate_to_page("wm");
            }
        });
    }
    wcm_row.pack_start(&wcm_btn, false, false, 0);
    shortcuts_card.pack_start(&wcm_row, false, false, 0);

    body.pack_start(&shortcuts_card, false, false, 0);

    // ── Bottom Actions ──────────────────────────────────────────────────────
    let bottom_actions = GtkBox::new(Orientation::Horizontal, 8);
    let btn_reset = Button::with_label("Reset to Default");
    btn_reset.style_context().add_class("kanso-btn-secondary");
    bottom_actions.pack_end(&btn_reset, false, false, 0);
    body.pack_start(&bottom_actions, false, false, 4);

    let handles = Rc::new(WorkspacesHandles {
        canvas,
        summary_lbl,
        active_badge_lbl,
        mode_buttons,
        strip_box,
        strip_count,
        grid_box,
        grid_cols,
        grid_rows,
        wraparound_dd,
        switch_duration,
        switch_gap,
        edge_drag,
        edge_delay,
        scale_selector_enabled,
        scale_selector_position_dd,
        expo_duration,
        expo_offset,
        expo_brightness,
        expo_keyboard,
        vswipe_enabled,
        vswipe_fingers_dd,
        vswipe_smooth,
        vswipe_free,
        osd_enabled,
        osd_position_dd,
        osd_duration,
        names_grid,
        names_overflow_lbl,
        taskbar_filter_badge,
        shortcuts_box,
    });

    // Helper to rebuild dynamic custom workspace name entries whenever workspace count or config syncs
    let rebuild_names_grid: RebuildNamesFn = {
        let handles = handles.clone();
        let state = state.clone();
        let live_state = live_state.clone();
        let suppress = suppress.clone();
        let schedule_live_apply = schedule_live_apply.clone();
        let record_history_now = record_history_now.clone();
        Rc::new(move |cfg: &WorkspacesConfig| {
            for child in handles.names_grid.children() {
                handles.names_grid.remove(&child);
            }
            let total = cfg.total_workspaces();
            let count = total.min(MAX_NAMED_WORKSPACES);
            handles
                .names_overflow_lbl
                .set_visible(total > MAX_NAMED_WORKSPACES);

            for i in 0..count {
                let ws_num = i + 1;
                let col = (i % 2) as i32;
                let row = (i / 2) as i32;

                let cell = GtkBox::new(Orientation::Horizontal, 6);
                cell.set_hexpand(true);

                let idx_lbl = Label::new(Some(&format!("#{ws_num}")));
                idx_lbl.set_halign(Align::Center);
                idx_lbl.set_valign(Align::Center);
                idx_lbl.style_context().add_class("kanso-micro-strong");
                idx_lbl.style_context().add_class("kanso-monospace");
                idx_lbl.style_context().add_class("kanso-ws-index-badge");

                let entry = Entry::new();
                entry.set_hexpand(true);
                entry.set_width_chars(8);
                entry.set_placeholder_text(Some(&format!("Workspace {ws_num}")));
                entry.style_context().add_class("kanso-value-entry");
                if let Some(existing) = cfg.workspace_names.get(&ws_num) {
                    entry.set_text(existing);
                }

                let commit_name: Rc<dyn Fn(&Entry)> = {
                    let state = state.clone();
                    let live_state = live_state.clone();
                    let handles = handles.clone();
                    let suppress = suppress.clone();
                    let schedule = schedule_live_apply.clone();
                    let record = record_history_now.clone();
                    Rc::new(move |e: &Entry| {
                        if suppress.get() {
                            return;
                        }
                        let text = e.text().trim().to_string();
                        let changed = {
                            let mut st = state.borrow_mut();
                            let prev = st.workspace_names.get(&ws_num).cloned().unwrap_or_default();
                            if prev == text {
                                false
                            } else {
                                if text.is_empty() {
                                    st.workspace_names.remove(&ws_num);
                                } else {
                                    st.workspace_names.insert(ws_num, text);
                                }
                                true
                            }
                        };
                        if changed {
                            let cur = state.borrow().clone();
                            handles
                                .active_badge_lbl
                                .set_text(&format_active_badge(&cur, live_state.borrow().as_ref()));
                            handles.canvas.queue_draw();
                            schedule();
                            record();
                        }
                    })
                };

                {
                    let commit = commit_name.clone();
                    entry.connect_activate(move |e| commit(e));
                }
                {
                    let commit = commit_name;
                    entry.connect_focus_out_event(move |e, _| {
                        commit(e);
                        glib::Propagation::Proceed
                    });
                }

                cell.pack_start(&idx_lbl, false, false, 0);
                cell.pack_start(&entry, true, true, 0);
                cell.show_all();
                handles.names_grid.attach(&cell, col, row, 1, 1);
            }
        })
    };

    let rebuild_shortcuts: Rc<dyn Fn(&WorkspacesConfig)> = {
        let paths = paths.clone();
        let handles = handles.clone();
        Rc::new(move |cfg: &WorkspacesConfig| {
            for child in handles.shortcuts_box.children() {
                handles.shortcuts_box.remove(&child);
            }
            let shortcuts = load_workspace_shortcuts(&paths, cfg);
            for item in shortcuts {
                let row = GtkBox::new(Orientation::Horizontal, 12);
                row.set_hexpand(true);
                row.style_context().add_class("kanso-ws-shortcut-row");

                let left = GtkBox::new(Orientation::Vertical, 1);
                left.set_hexpand(true);
                let title = Label::new(Some(&item.action));
                title.set_halign(Align::Start);
                title.set_xalign(0.0);
                title.style_context().add_class("kanso-body");
                let desc = Label::new(Some(&item.description));
                desc.set_halign(Align::Start);
                desc.set_xalign(0.0);
                desc.set_line_wrap(true);
                desc.style_context().add_class("kanso-micro");
                desc.style_context().add_class("kanso-muted");
                left.pack_start(&title, false, false, 0);
                left.pack_start(&desc, false, false, 0);

                let caps = make_keycap_row(&item.keycaps);
                caps.set_valign(Align::Center);

                row.pack_start(&left, true, true, 0);
                row.pack_end(&caps, false, false, 0);
                row.show_all();
                handles.shortcuts_box.pack_start(&row, false, false, 0);
            }
        })
    };

    // Populate initial dynamic grids
    rebuild_names_grid(&initial);
    rebuild_shortcuts(&initial);

    let refresh_layout_chrome: Rc<dyn Fn()> = {
        let handles = handles.clone();
        let state = state.clone();
        let live_state = live_state.clone();
        let rebuild_names_grid = rebuild_names_grid.clone();
        let rebuild_shortcuts = rebuild_shortcuts.clone();
        Rc::new(move || {
            let cfg = state.borrow().clone();
            handles.summary_lbl.set_text(&cfg.layout_summary());
            handles
                .active_badge_lbl
                .set_text(&format_active_badge(&cfg, live_state.borrow().as_ref()));
            rebuild_names_grid(&cfg);
            rebuild_shortcuts(&cfg);
            handles.canvas.queue_draw();
        })
    };

    // ── Interactive Workspace Grid Preview Canvas Drawing & Click ───────────
    {
        let state = state.clone();
        let live_state = live_state.clone();
        let hovered_cell = hovered_cell.clone();
        handles.canvas.connect_draw(move |area, cr| {
            let cfg = state.borrow();
            let live = live_state.borrow();
            draw_workspace_preview(area, cr, &cfg, live.as_ref(), hovered_cell.get());
            glib::Propagation::Proceed
        });
    }

    {
        let state = state.clone();
        let live_state = live_state.clone();
        let hovered_cell = hovered_cell.clone();
        handles.canvas.connect_motion_notify_event(move |area, ev| {
            let (px, py) = ev.position();
            let alloc = area.allocation();
            let cfg = state.borrow();
            let aspect = live_state
                .borrow()
                .as_ref()
                .map(|l| l.output_width / l.output_height)
                .unwrap_or(16.0 / 9.0);
            let cells = compute_workspace_cells(
                alloc.width() as f64,
                alloc.height() as f64,
                cfg.vwidth,
                cfg.vheight,
                aspect,
            );
            let next_hover = hit_test_workspace_cell(&cells, px, py).map(|c| (c.col, c.row));
            if hovered_cell.get() != next_hover {
                hovered_cell.set(next_hover);
                set_cursor(
                    area,
                    if next_hover.is_some() {
                        "pointer"
                    } else {
                        "default"
                    },
                );
                area.queue_draw();
            }
            glib::Propagation::Proceed
        });
    }

    {
        let hovered_cell = hovered_cell.clone();
        handles.canvas.connect_leave_notify_event(move |area, _| {
            if hovered_cell.get().is_some() {
                hovered_cell.set(None);
                set_cursor(area, "default");
                area.queue_draw();
            }
            glib::Propagation::Proceed
        });
    }

    {
        let paths = paths.clone();
        let state = state.clone();
        let live_state = live_state.clone();
        let handles_c = handles.clone();
        let footer = footer.clone();
        handles.canvas.connect_button_press_event(move |area, ev| {
            if ev.button() != 1 {
                return glib::Propagation::Proceed;
            }
            let (px, py) = ev.position();
            let alloc = area.allocation();
            let cfg = state.borrow().clone();
            let live_opt = live_state.borrow().clone();
            let aspect = live_opt
                .as_ref()
                .map(|l| l.output_width / l.output_height)
                .unwrap_or(16.0 / 9.0);
            let cells = compute_workspace_cells(
                alloc.width() as f64,
                alloc.height() as f64,
                cfg.vwidth,
                cfg.vheight,
                aspect,
            );
            if let Some(cell) = hit_test_workspace_cell(&cells, px, py) {
                if !paths.is_live_home() {
                    return glib::Propagation::Stop;
                }
                let output_id = live_opt
                    .map(|l| l.output_id)
                    .or_else(|| query_live_workspace_state().map(|l| l.output_id));
                if let Some(out_id) = output_id {
                    match switch_live_workspace(out_id, cell.col, cell.row) {
                        Ok(_) => {
                            if let Some(st) = live_state.borrow_mut().as_mut() {
                                st.active_x = cell.col;
                                st.active_y = cell.row;
                            }
                            let label = cfg.workspace_display_name(cell.index_1based);
                            handles_c
                                .active_badge_lbl
                                .set_text(&format_active_badge(&cfg, live_state.borrow().as_ref()));
                            area.queue_draw();
                            footer.set_status_ok(&format!("Switched to {label}."));
                        }
                        Err(err) => {
                            footer.set_status_warn(&format!("Could not switch workspace: {err}"));
                        }
                    }
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }

    // Overview preview button
    {
        let footer = footer.clone();
        expo_btn.connect_clicked(move |_| match toggle_live_expo() {
            Ok(_) => footer.set_status_ok("Toggled Workspace Overview (Expo)."),
            Err(err) => footer.set_status_warn(&format!("Expo overview unavailable: {err}")),
        });
    }

    // Poll live workspace state gently ONLY while this page is visible on screen
    {
        let paths = paths.clone();
        let state = state.clone();
        let live_state = live_state.clone();
        let handles_c = handles.clone();
        let poll_source = poll_source.clone();
        container.connect_map(move |_| {
            if !paths.is_live_home() {
                return;
            }
            if let Some(fresh) = query_live_workspace_state() {
                *live_state.borrow_mut() = Some(fresh);
                let cfg = state.borrow();
                handles_c
                    .active_badge_lbl
                    .set_text(&format_active_badge(&cfg, live_state.borrow().as_ref()));
                handles_c.canvas.queue_draw();
            }
            if poll_source.borrow().is_none() {
                let state_p = state.clone();
                let live_p = live_state.clone();
                let handles_p = handles_c.clone();
                let id = glib::timeout_add_local(
                    Duration::from_millis(LIVE_POLL_INTERVAL_MS),
                    move || {
                        let fresh = query_live_workspace_state();
                        if *live_p.borrow() != fresh {
                            *live_p.borrow_mut() = fresh;
                            let cfg = state_p.borrow();
                            handles_p
                                .active_badge_lbl
                                .set_text(&format_active_badge(&cfg, live_p.borrow().as_ref()));
                            handles_p.canvas.queue_draw();
                        }
                        glib::ControlFlow::Continue
                    },
                );
                *poll_source.borrow_mut() = Some(id);
            }
        });
    }
    {
        let poll_source = poll_source.clone();
        container.connect_unmap(move |_| {
            if let Some(id) = poll_source.borrow_mut().take() {
                id.remove();
            }
        });
    }
    {
        let poll_source = poll_source.clone();
        container.connect_destroy(move |_| {
            if let Some(id) = poll_source.borrow_mut().take() {
                id.remove();
            }
        });
    }

    // ── Restore / Undo / Redo / Reload ──────────────────────────────────────
    type RestoreWorkspacesFn = Rc<dyn Fn(WorkspacesConfig, &str)>;
    let restore_workspaces: RestoreWorkspacesFn = {
        let paths = paths.clone();
        let state = state.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let footer = footer.clone();
        let refresh_layout_chrome = refresh_layout_chrome.clone();
        Rc::new(move |target: WorkspacesConfig, msg: &str| {
            *state.borrow_mut() = target.clone();
            let _ = apply_workspaces_config(&paths, &target, false);
            sync_widgets(&handles, &target, &suppress);
            refresh_layout_chrome();
            schedule_refocus_own_window();
            footer.set_status_ok(msg);
        })
    };

    let do_undo: Rc<dyn Fn() -> bool> = {
        let state = state.clone();
        let history = history.clone();
        let pending_apply = pending_apply.clone();
        let restore_workspaces = restore_workspaces.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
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
                restore_workspaces(cfg, "Undid last Workspaces change.");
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
        let restore_workspaces = restore_workspaces.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
            let target = history.borrow_mut().redo();
            if let Some(cfg) = target {
                restore_workspaces(cfg, "Redid Workspaces change.");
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
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
                let cfg = state.borrow().clone();
                let _ = apply_workspaces_config(&paths, &cfg, false);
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

    // ── Wire Layout Mode Pills ──────────────────────────────────────────────
    for (mode, btn) in &handles.mode_buttons {
        let target_mode = *mode;
        let state = state.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let apply_now = apply_live_now.clone();
        let record = record_history_now.clone();
        let refresh_chrome = refresh_layout_chrome.clone();
        btn.connect_clicked(move |_| {
            if suppress.get() {
                return;
            }
            let next_cfg = {
                let mut st = state.borrow_mut();
                if st.layout_mode() == target_mode {
                    return;
                }
                let (nw, nh) = convert_dimensions_for_mode(st.vwidth, st.vheight, target_mode);
                st.vwidth = nw;
                st.vheight = nh;
                st.clone()
            };
            sync_widgets(&handles, &next_cfg, &suppress);
            refresh_chrome();
            apply_now();
            record();
        });
    }

    // ── Wire Strip / Grid Sliders ───────────────────────────────────────────
    {
        let state = state.clone();
        let handles_c = handles.clone();
        let suppress = suppress.clone();
        let apply_now = apply_live_now.clone();
        let record = record_history_now.clone();
        let refresh_chrome = refresh_layout_chrome.clone();
        handles.strip_count.connect_committed(move |val| {
            if suppress.get() {
                return;
            }
            let count = (val.round() as i32).clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
            let next_cfg = {
                let mut st = state.borrow_mut();
                match st.layout_mode() {
                    WorkspaceLayoutMode::VerticalStrip => {
                        st.vwidth = 1;
                        st.vheight = count;
                    }
                    _ => {
                        st.vwidth = count;
                        st.vheight = 1;
                    }
                }
                st.clone()
            };
            sync_widgets(&handles_c, &next_cfg, &suppress);
            refresh_chrome();
            apply_now();
            record();
        });
    }

    {
        let state = state.clone();
        let suppress = suppress.clone();
        let apply_now = apply_live_now.clone();
        let record = record_history_now.clone();
        let refresh_chrome = refresh_layout_chrome.clone();
        handles.grid_cols.connect_committed(move |val| {
            if suppress.get() {
                return;
            }
            let cols = (val.round() as i32).clamp(2, MAX_GRID_UI_AXIS);
            state.borrow_mut().vwidth = cols;
            refresh_chrome();
            apply_now();
            record();
        });
    }

    {
        let state = state.clone();
        let suppress = suppress.clone();
        let apply_now = apply_live_now.clone();
        let record = record_history_now.clone();
        let refresh_chrome = refresh_layout_chrome.clone();
        handles.grid_rows.connect_committed(move |val| {
            if suppress.get() {
                return;
            }
            let rows = (val.round() as i32).clamp(2, MAX_GRID_UI_AXIS);
            state.borrow_mut().vheight = rows;
            refresh_chrome();
            apply_now();
            record();
        });
    }

    // ── Wire Switching & Navigation Controls ────────────────────────────────
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        handles.wraparound_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            if let Some(&wrap) = WorkspaceWraparound::ALL.get(idx) {
                state.borrow_mut().wraparound = wrap;
                schedule();
                record();
            }
        });
    }

    wire_slider(
        &handles.switch_duration,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.switch_duration_ms = (v.round() as i32).clamp(0, 1000),
    );
    wire_slider(
        &handles.switch_gap,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.switch_gap_px = (v.round() as i32).clamp(0, 100),
    );

    {
        let state = state.clone();
        let handles_c = handles.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        handles.edge_drag.connect_state_set(move |_, active| {
            if !suppress.get() {
                state.borrow_mut().edge_drag_switch = active;
                set_slider_sensitive(&handles_c.edge_delay, active);
                schedule();
                record();
            }
            glib::Propagation::Proceed
        });
    }

    wire_slider(
        &handles.edge_delay,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.edge_drag_delay_ms = (v.round() as i32).clamp(0, 1500),
    );

    // ── Wire Window Overview (Super + Tab) Controls ─────────────────────────
    {
        let state = state.clone();
        let handles_c = handles.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        handles
            .scale_selector_enabled
            .connect_state_set(move |_, active| {
                if !suppress.get() {
                    state.borrow_mut().scale_workspace_selector = active;
                    handles_c
                        .scale_selector_position_dd
                        .button
                        .set_sensitive(active);
                    schedule();
                    record();
                }
                glib::Propagation::Proceed
            });
    }
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        handles
            .scale_selector_position_dd
            .connect_selected(move |idx, _| {
                if suppress.get() {
                    return;
                }
                if let Some(&pos) = ScaleWorkspaceSelectorPosition::ALL.get(idx) {
                    state.borrow_mut().scale_workspace_selector_position = pos;
                    schedule();
                    record();
                }
            });
    }

    // ── Wire Overview (Expo) Controls ───────────────────────────────────────
    wire_slider(
        &handles.expo_duration,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.expo_duration_ms = (v.round() as i32).clamp(0, 1000),
    );
    wire_slider(
        &handles.expo_offset,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.expo_offset_px = (v.round() as i32).clamp(0, 60),
    );
    wire_slider(
        &handles.expo_brightness,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.expo_inactive_brightness = (v.clamp(0.0, 1.0) * 100.0).round() / 100.0,
    );
    wire_switch(
        &handles.expo_keyboard,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.expo_keyboard_interaction = b,
    );

    // ── Wire Touchpad Swipe (vswipe) Controls ───────────────────────────────
    {
        let state = state.clone();
        let handles_c = handles.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        handles.vswipe_enabled.connect_state_set(move |_, active| {
            if !suppress.get() {
                state.borrow_mut().vswipe_enabled = active;
                handles_c.vswipe_fingers_dd.button.set_sensitive(active);
                handles_c.vswipe_smooth.set_sensitive(active);
                handles_c.vswipe_free.set_sensitive(active);
                schedule();
                record();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        handles.vswipe_fingers_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            state.borrow_mut().vswipe_fingers = if idx == 0 { 3 } else { 4 };
            schedule();
            record();
        });
    }
    wire_switch(
        &handles.vswipe_smooth,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.vswipe_smooth_transition = b,
    );
    wire_switch(
        &handles.vswipe_free,
        &state,
        &suppress,
        &schedule_live_apply,
        &record_history_now,
        |c, b| c.vswipe_free_movement = b,
    );

    // ── Wire Workspace Names & Switch Indicator Controls ────────────────────
    {
        let state = state.clone();
        let handles_c = handles.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        handles.osd_enabled.connect_state_set(move |_, active| {
            if !suppress.get() {
                state.borrow_mut().osd_enabled = active;
                handles_c.osd_position_dd.button.set_sensitive(active);
                set_slider_sensitive(&handles_c.osd_duration, active);
                schedule();
                record();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        handles.osd_position_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            if let Some(&pos) = WorkspaceOsdPosition::ALL.get(idx) {
                state.borrow_mut().osd_position = pos;
                schedule();
                record();
            }
        });
    }
    wire_slider(
        &handles.osd_duration,
        &state,
        &suppress,
        &apply_live_now,
        &record_history_now,
        |c, v| c.osd_display_duration_ms = (v.round() as i32).clamp(100, 3000),
    );

    // ── Wire Reset to Default ───────────────────────────────────────────────
    {
        let handles = handles.clone();
        let state = state.clone();
        let suppress = suppress.clone();
        let apply_now = apply_live_now.clone();
        let record = record_history_now.clone();
        let refresh_chrome = refresh_layout_chrome.clone();
        let footer = footer.clone();
        btn_reset.connect_clicked(move |_| {
            let defaults = WorkspacesConfig::default();
            *state.borrow_mut() = defaults.clone();
            sync_widgets(&handles, &defaults, &suppress);
            refresh_chrome();
            apply_now();
            record();
            footer.set_status_ok("Reset Workspaces to Kanso OS defaults.");
        });
    }

    // ── Live Reload Hook ────────────────────────────────────────────────────
    let do_reload: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let state = state.clone();
        let live_state = live_state.clone();
        let history = history.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let pending_apply = pending_apply.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        let refresh_chrome = refresh_layout_chrome.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
            let reloaded = load_workspaces_config(&paths);
            if paths.is_live_home() {
                *live_state.borrow_mut() = query_live_workspace_state();
            }
            *state.borrow_mut() = reloaded.clone();
            sync_widgets(&handles, &reloaded, &suppress);
            let tb_filter = load_taskbar_config(&paths).filter_workspace;
            handles
                .taskbar_filter_badge
                .set_text(taskbar_filter_label(tb_filter));
            refresh_chrome();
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
    .with_anchor("navigation", &nav_card)
    .with_anchor("window-overview", &scale_card)
    .with_anchor("overview", &overview_card)
    .with_anchor("gestures", &gestures_card)
    .with_anchor("names", &names_card)
    .with_anchor("shortcuts", &shortcuts_card)
}

fn add_switch_row(card: &GtkBox, title: &str, description: &str, initial: bool) -> Switch {
    let (row, ctrl) = make_setting_row(title, description);
    let sw = Switch::new();
    sw.set_active(initial);
    ctrl.pack_start(&sw, false, false, 0);
    card.pack_start(&row, false, false, 0);
    sw
}

fn set_slider_sensitive(slider: &EditableSlider, sensitive: bool) {
    slider.scale.set_sensitive(sensitive);
    slider.value_field.root.set_sensitive(sensitive);
    slider.entry.set_sensitive(sensitive);
}

fn wire_slider<M>(
    slider: &EditableSlider,
    state: &Rc<RefCell<WorkspacesConfig>>,
    suppress: &Rc<Cell<bool>>,
    apply_on_commit: &Rc<dyn Fn()>,
    record_history: &Rc<dyn Fn()>,
    mutate: M,
) where
    M: Fn(&mut WorkspacesConfig, f64) + 'static,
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
    state: &Rc<RefCell<WorkspacesConfig>>,
    suppress: &Rc<Cell<bool>>,
    schedule_apply: &Rc<dyn Fn()>,
    record_history: &Rc<dyn Fn()>,
    mutate: M,
) where
    M: Fn(&mut WorkspacesConfig, bool) + 'static,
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

fn sync_widgets(h: &WorkspacesHandles, cfg: &WorkspacesConfig, suppress: &Rc<Cell<bool>>) {
    suppress.set(true);

    let mode = cfg.layout_mode();
    for (btn_mode, btn) in &h.mode_buttons {
        let ctx = btn.style_context();
        if *btn_mode == mode {
            ctx.add_class("kanso-display-pill-active");
        } else {
            ctx.remove_class("kanso-display-pill-active");
        }
    }
    let is_grid = mode == WorkspaceLayoutMode::Grid;
    h.strip_box.set_visible(!is_grid);
    h.grid_box.set_visible(is_grid);
    h.strip_count.set_value_quiet(
        (cfg.total_workspaces() as i32).clamp(MIN_GRID_AXIS, MAX_GRID_AXIS) as f64,
    );
    h.grid_cols
        .set_value_quiet(cfg.vwidth.clamp(2, MAX_GRID_UI_AXIS) as f64);
    h.grid_rows
        .set_value_quiet(cfg.vheight.clamp(2, MAX_GRID_UI_AXIS) as f64);

    h.wraparound_dd.set_label_quiet(cfg.wraparound.label());
    h.switch_duration
        .set_value_quiet(cfg.switch_duration_ms as f64);
    h.switch_gap.set_value_quiet(cfg.switch_gap_px as f64);
    h.edge_drag.set_active(cfg.edge_drag_switch);
    h.edge_delay.set_value_quiet(cfg.edge_drag_delay_ms as f64);
    set_slider_sensitive(&h.edge_delay, cfg.edge_drag_switch);

    h.scale_selector_enabled
        .set_active(cfg.scale_workspace_selector);
    h.scale_selector_position_dd
        .set_label_quiet(cfg.scale_workspace_selector_position.label());
    h.scale_selector_position_dd
        .button
        .set_sensitive(cfg.scale_workspace_selector);

    h.expo_duration.set_value_quiet(cfg.expo_duration_ms as f64);
    h.expo_offset.set_value_quiet(cfg.expo_offset_px as f64);
    h.expo_brightness
        .set_value_quiet(cfg.expo_inactive_brightness);
    h.expo_keyboard.set_active(cfg.expo_keyboard_interaction);

    h.vswipe_enabled.set_active(cfg.vswipe_enabled);
    h.vswipe_fingers_dd
        .set_label_quiet(fingers_label(cfg.vswipe_fingers));
    h.vswipe_fingers_dd.button.set_sensitive(cfg.vswipe_enabled);
    h.vswipe_smooth.set_active(cfg.vswipe_smooth_transition);
    h.vswipe_smooth.set_sensitive(cfg.vswipe_enabled);
    h.vswipe_free.set_active(cfg.vswipe_free_movement);
    h.vswipe_free.set_sensitive(cfg.vswipe_enabled);

    h.osd_enabled.set_active(cfg.osd_enabled);
    h.osd_position_dd.set_label_quiet(cfg.osd_position.label());
    h.osd_position_dd.button.set_sensitive(cfg.osd_enabled);
    h.osd_duration
        .set_value_quiet(cfg.osd_display_duration_ms as f64);
    set_slider_sensitive(&h.osd_duration, cfg.osd_enabled);

    suppress.set(false);
}

fn fingers_label(fingers: i32) -> &'static str {
    if fingers <= 3 {
        "3 Fingers"
    } else {
        "4 Fingers"
    }
}

fn taskbar_filter_label(filter_workspace: bool) -> &'static str {
    if filter_workspace {
        "Current Workspace"
    } else {
        "All Workspaces"
    }
}

fn format_active_badge(cfg: &WorkspacesConfig, live: Option<&LiveWorkspaceState>) -> String {
    let Some(l) = live else {
        return "Active: Workspace 1".to_string();
    };
    let cols = cfg.vwidth.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
    let rows = cfg.vheight.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
    let ax = l.active_x.clamp(0, cols - 1);
    let ay = l.active_y.clamp(0, rows - 1);
    let idx = (ay * cols + ax + 1) as usize;
    format!("Active: {}", cfg.workspace_display_name(idx))
}

fn make_keycap_row(keys: &[String]) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 5);
    for (idx, key) in keys.iter().enumerate() {
        if idx > 0 {
            let plus = Label::new(Some("+"));
            plus.style_context().add_class("kanso-micro-strong");
            plus.style_context().add_class("kanso-keycap-plus");
            row.pack_start(&plus, false, false, 0);
        }
        let cap = Label::new(Some(key));
        cap.style_context().add_class("kanso-caption-strong");
        cap.style_context().add_class("kanso-monospace");
        cap.style_context().add_class("kanso-keycap");
        row.pack_start(&cap, false, false, 0);
    }
    row
}

fn set_cursor<W: WidgetExt>(widget: &W, name: &str) {
    if let Some(gdk_win) = widget.window() {
        let display = gdk_win.display();
        let cursor = Cursor::from_name(&display, name);
        gdk_win.set_cursor(cursor.as_ref());
    }
}

fn lookup_color(ctx: &gtk::StyleContext, name: &str, fallback: RGBA) -> RGBA {
    ctx.lookup_color(name).unwrap_or(fallback)
}

fn rounded_rect_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI * 0.5);
    cr.arc(x + r, y + h - r, r, PI * 0.5, PI);
    cr.arc(x + r, y + r, r, PI, PI * 1.5);
    cr.close_path();
}

fn draw_workspace_preview(
    area: &DrawingArea,
    cr: &cairo::Context,
    cfg: &WorkspacesConfig,
    live: Option<&LiveWorkspaceState>,
    hovered: Option<(i32, i32)>,
) {
    let alloc = area.allocation();
    let w = alloc.width() as f64;
    let h = alloc.height() as f64;
    if w <= 4.0 || h <= 4.0 {
        return;
    }

    let style_ctx = area.style_context();
    let fg = lookup_color(&style_ctx, "kanso_fg", RGBA::new(0.92, 0.92, 0.94, 1.0));
    let fg_muted = lookup_color(
        &style_ctx,
        "kanso_fg_muted",
        RGBA::new(0.65, 0.65, 0.70, 1.0),
    );
    let accent = lookup_color(&style_ctx, "kanso_accent", RGBA::new(0.38, 0.45, 0.95, 1.0));
    let border = lookup_color(&style_ctx, "kanso_border", RGBA::new(0.5, 0.5, 0.5, 0.25));
    let border_hi = lookup_color(
        &style_ctx,
        "kanso_border_hi",
        RGBA::new(0.7, 0.7, 0.7, 0.40),
    );
    let active_fill = lookup_color(&style_ctx, "kanso_active", RGBA::new(0.5, 0.5, 0.8, 0.22));
    let hover_fill = lookup_color(
        &style_ctx,
        "kanso_accent_subtle",
        RGBA::new(0.5, 0.5, 0.8, 0.10),
    );
    let accent_edge = lookup_color(
        &style_ctx,
        "kanso_accent_edge",
        RGBA::new(0.5, 0.5, 0.8, 0.58),
    );
    let bar_indicator = lookup_color(
        &style_ctx,
        "kanso_bar_indicator",
        RGBA::new(0.6, 0.6, 0.6, 0.8),
    );
    let surface = lookup_color(
        &style_ctx,
        "kanso_bg_elevated",
        RGBA::new(0.14, 0.14, 0.16, 0.72),
    );

    let aspect = live
        .map(|l| l.output_width / l.output_height)
        .unwrap_or(16.0 / 9.0);
    let cols = cfg.vwidth.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
    let rows = cfg.vheight.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
    let cells = compute_workspace_cells(w, h, cols, rows, aspect);

    let active_pos = live.map(|l| (l.active_x.clamp(0, cols - 1), l.active_y.clamp(0, rows - 1)));

    for cell in &cells {
        let is_active = active_pos.is_some_and(|(ax, ay)| ax == cell.col && ay == cell.row);
        let is_hovered = hovered.is_some_and(|(hx, hy)| hx == cell.col && hy == cell.row);
        let radius = (cell.h * 0.16).clamp(4.0, 9.0);

        // Tile fill
        rounded_rect_path(cr, cell.x, cell.y, cell.w, cell.h, radius);
        if is_active {
            cr.set_source_rgba(
                active_fill.red(),
                active_fill.green(),
                active_fill.blue(),
                active_fill.alpha(),
            );
        } else if is_hovered {
            cr.set_source_rgba(
                hover_fill.red(),
                hover_fill.green(),
                hover_fill.blue(),
                hover_fill.alpha(),
            );
        } else {
            cr.set_source_rgba(
                surface.red(),
                surface.green(),
                surface.blue(),
                surface.alpha(),
            );
        }
        let _ = cr.fill_preserve();

        // Tile border
        if is_active {
            cr.set_line_width(1.8);
            cr.set_source_rgba(accent.red(), accent.green(), accent.blue(), 0.95);
        } else if is_hovered {
            cr.set_line_width(1.3);
            cr.set_source_rgba(
                accent_edge.red(),
                accent_edge.green(),
                accent_edge.blue(),
                accent_edge.alpha(),
            );
        } else {
            cr.set_line_width(1.0);
            cr.set_source_rgba(
                border_hi.red(),
                border_hi.green(),
                border_hi.blue(),
                border_hi.alpha().max(border.alpha()),
            );
        }
        let _ = cr.stroke();

        // Subtle inner top bevel when active
        if is_active && cell.w >= 36.0 && cell.h >= 24.0 {
            let dot_r = (cell.h * 0.065).clamp(2.2, 3.6);
            cr.arc(
                cell.x + cell.w - dot_r * 2.4,
                cell.y + dot_r * 2.4,
                dot_r,
                0.0,
                2.0 * PI,
            );
            cr.set_source_rgba(accent.red(), accent.green(), accent.blue(), 0.95);
            let _ = cr.fill();
        }

        // Workspace number & optional custom name
        let custom_name = cfg
            .workspace_names
            .get(&cell.index_1based)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        let win_count = live
            .and_then(|l| l.window_counts.get(&(cell.col, cell.row)).copied())
            .unwrap_or(0);

        let show_name = custom_name.is_some() && cell.h >= 46.0 && cell.w >= 58.0;
        let show_dots = win_count > 0 && cell.h >= 34.0 && cell.w >= 36.0;

        let num_font_size = (cell.h * 0.30).clamp(9.5, 16.0);
        cr.select_font_face(
            "sans-serif",
            cairo::FontSlant::Normal,
            cairo::FontWeight::Bold,
        );
        cr.set_font_size(num_font_size);
        let num_text = cell.index_1based.to_string();
        if let Ok(ext) = cr.text_extents(&num_text) {
            let cx = cell.x + (cell.w - ext.width()) * 0.5 - ext.x_bearing();
            let vertical_shift = if show_name {
                -cell.h * 0.12
            } else if show_dots {
                -cell.h * 0.06
            } else {
                0.0
            };
            let cy = cell.y + (cell.h + ext.height()) * 0.5 + vertical_shift;
            if is_active {
                cr.set_source_rgba(fg.red(), fg.green(), fg.blue(), 0.98);
            } else if is_hovered {
                cr.set_source_rgba(fg.red(), fg.green(), fg.blue(), 0.90);
            } else {
                cr.set_source_rgba(fg.red(), fg.green(), fg.blue(), 0.78);
            }
            cr.move_to(cx, cy);
            let _ = cr.show_text(&num_text);
        }

        if let Some(name) = custom_name.filter(|_| show_name) {
            let name_font = (cell.h * 0.16).clamp(8.5, 11.0);
            cr.select_font_face(
                "sans-serif",
                cairo::FontSlant::Normal,
                cairo::FontWeight::Normal,
            );
            cr.set_font_size(name_font);
            let truncated = truncate_for_width(cr, name, cell.w - 14.0);
            if let Ok(ext) = cr.text_extents(&truncated) {
                let tx = cell.x + (cell.w - ext.width()) * 0.5 - ext.x_bearing();
                let ty = cell.y + cell.h * 0.68 + ext.height() * 0.3;
                if is_active {
                    cr.set_source_rgba(fg.red(), fg.green(), fg.blue(), 0.88);
                } else {
                    cr.set_source_rgba(fg_muted.red(), fg_muted.green(), fg_muted.blue(), 0.86);
                }
                cr.move_to(tx, ty);
                let _ = cr.show_text(&truncated);
            }
        }

        // Subtle miniature window pills along the bottom edge when windows occupy this workspace
        if show_dots {
            let dots = win_count.min(4);
            let pill_w = (cell.w * 0.12).clamp(6.0, 12.0);
            let pill_h = 3.0;
            let pill_gap = 3.0;
            let row_w = (dots as f64) * pill_w + ((dots - 1) as f64) * pill_gap;
            let start_x = cell.x + (cell.w - row_w) * 0.5;
            let py = cell.y + cell.h - pill_h - 5.0;
            for i in 0..dots {
                let px = start_x + (i as f64) * (pill_w + pill_gap);
                rounded_rect_path(cr, px, py, pill_w, pill_h, 1.5);
                if is_active {
                    cr.set_source_rgba(accent.red(), accent.green(), accent.blue(), 0.85);
                } else {
                    cr.set_source_rgba(
                        bar_indicator.red(),
                        bar_indicator.green(),
                        bar_indicator.blue(),
                        bar_indicator.alpha(),
                    );
                }
                let _ = cr.fill();
            }
        }
    }
}

fn truncate_for_width(cr: &cairo::Context, text: &str, max_w: f64) -> String {
    if max_w <= 12.0 {
        return String::new();
    }
    if cr.text_extents(text).is_ok_and(|e| e.width() <= max_w) {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate = format!("{}…", chars.iter().collect::<String>().trim_end());
        if cr
            .text_extents(&candidate)
            .is_ok_and(|e| e.width() <= max_w)
        {
            return candidate;
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_cells_stay_within_canvas_bounds_across_grid_sizes() {
        for (cols, rows) in [(1, 1), (4, 1), (1, 4), (2, 2), (3, 2), (6, 4), (8, 8)] {
            let cells = compute_workspace_cells(560.0, 176.0, cols, rows, 16.0 / 9.0);
            assert_eq!(cells.len(), (cols * rows) as usize);
            for c in &cells {
                assert!(c.x >= 0.0 && c.y >= 0.0);
                assert!(c.x + c.w <= 560.5);
                assert!(c.y + c.h <= 176.5);
                assert!(c.w > 0.0 && c.h > 0.0);
            }
            // Hit-test center of first and last cells
            let first = cells[0];
            assert_eq!(
                hit_test_workspace_cell(&cells, first.x + first.w * 0.5, first.y + first.h * 0.5),
                Some(first)
            );
            let last = *cells.last().unwrap();
            assert_eq!(
                hit_test_workspace_cell(&cells, last.x + last.w * 0.5, last.y + last.h * 0.5),
                Some(last)
            );
        }
    }
}
