use crate::pages::color_picker::{draw_accent_circle, ColorPickerButton, ACCENT_CIRCLE_SIZE};
use crate::pages::wallpaper;
use crate::pages::{
    disable_scroll_wheel, make_page_scaffold_with_undo, make_section, make_setting_row,
    make_setting_row_with_label, schedule_refocus_own_window, BuiltPage, DropdownButton,
    EditableSlider, PageUndoHandle,
};
use crate::style;
use gtk::glib::{self, SourceId};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, CssProvider, DrawingArea, Entry, Label, Orientation, ReliefStyle,
    Separator, StateFlags, Switch,
};
use kanso_settings_core::acrylic::{
    apply_acrylic_config, apply_acrylic_config_with_mode_switch, load_acrylic_config,
    parse_app_list_csv, read_current_wallpaper, switch_theme_mode, AccentPreset, AcrylicConfig,
    AcrylicPreset, ThemeMode,
};
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::wallpaper::{
    apply_wallpaper_with_fit, ensure_gradient_wallpaper, is_gradient_wallpaper, read_wallpaper_fit,
    GradientWallpaperState, WallpaperFit, WallpaperLibrary,
};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
struct AppearanceSnapshot {
    acrylic: AcrylicConfig,
    wallpaper: PathBuf,
    wallpaper_fit: WallpaperFit,
    gradient: GradientWallpaperState,
}

struct AppearanceHandles {
    preset_dropdown: DropdownButton,
    swatch_areas: Vec<DrawingArea>,
    accent_color: ColorPickerButton,
    offset: EditableSlider,
    iterations: EditableSlider,
    degrade: EditableSlider,
    noise: EditableSlider,
    vibrancy: EditableSlider,
    contrast: EditableSlider,
    tint_title: Label,
    tint_color: ColorPickerButton,
    tint_alpha: EditableSlider,
    window_opacity: EditableSlider,
    surface_opacity: EditableSlider,
    inner_surface_opacity: EditableSlider,
    corner_radius: EditableSlider,
    skip_csd_rounded_corners_switch: Switch,
    shadow_radius: EditableSlider,
    shadow_offset_y: EditableSlider,
    outline_switch: Switch,
    outline_color_row: GtkBox,
    outline_color: ColorPickerButton,
    outline_opacity: EditableSlider,
    shell_outline_toggle_row: GtkBox,
    shell_outline_switch: Switch,
    shell_outline_follow_switch: Switch,
    shell_outline_color_row: GtkBox,
    shell_outline_color: ColorPickerButton,
    shell_outline_opacity: EditableSlider,
    bevel_switch: Switch,
    bevel_color_row: GtkBox,
    bevel_color: ColorPickerButton,
    bevel_opacity: EditableSlider,
    translucent_alpha: EditableSlider,
    opaque_entry: Entry,
    translucent_entry: Entry,
    mode_seg: kanso_ui::Segmented,
    btn_reset: Button,
}

fn with_disk_folder_color(paths: &KansoPaths, mut cfg: AcrylicConfig) -> AcrylicConfig {
    cfg.folder_color = load_acrylic_config(paths).folder_color;
    cfg
}

fn mode_titled(base: &str, mode: ThemeMode) -> String {
    format!("{base} — {}", mode.label())
}

pub fn build_appearance_page(paths: KansoPaths, css_provider: Rc<CssProvider>) -> BuiltPage {
    let (container, scrolled, body, footer) = make_page_scaffold_with_undo(
        "Appearance",
        &[
            ("Theme and accent", "appearance#theme"),
            ("Wallpaper", "appearance#wallpaper"),
            ("Acrylic glass", "appearance#acrylic"),
            ("Window borders", "appearance#borders"),
            ("Window outline", "appearance#outline"),
            ("Shell outline", "appearance#shell-outline"),
            ("Bevel", "appearance#bevel"),
            ("App overrides", "appearance#rules"),
        ],
        "Changes apply immediately.",
    );

    let state = Rc::new(RefCell::new(load_acrylic_config(&paths)));
    let wallpaper_state = Rc::new(RefCell::new(read_current_wallpaper(&paths)));
    let wallpaper_fit_state = Rc::new(RefCell::new(read_wallpaper_fit(&paths)));
    let gradient_state = Rc::new(RefCell::new(WallpaperLibrary::load(&paths).gradient));
    let snapshot_now = {
        let state = state.clone();
        let wallpaper_state = wallpaper_state.clone();
        let wallpaper_fit_state = wallpaper_fit_state.clone();
        let gradient_state = gradient_state.clone();
        Rc::new(move || AppearanceSnapshot {
            acrylic: state.borrow().clone(),
            wallpaper: wallpaper_state.borrow().clone(),
            wallpaper_fit: *wallpaper_fit_state.borrow(),
            gradient: gradient_state.borrow().clone(),
        })
    };
    let history = Rc::new(RefCell::new(UndoStack::new(snapshot_now())));
    let suppress = Rc::new(Cell::new(false));
    let pending_apply: Rc<RefCell<Option<SourceId>>> = Rc::new(RefCell::new(None));
    let pending_history: Rc<RefCell<Option<SourceId>>> = Rc::new(RefCell::new(None));

    let refresh_undo_buttons: Rc<dyn Fn()> = {
        let snapshot_now = snapshot_now.clone();
        let history = history.clone();
        let footer = footer.clone();
        Rc::new(move || {
            let current = snapshot_now();
            let h = history.borrow();
            let dirty = *h.current() != current;
            footer.update_sensitivity(h.can_undo() || dirty, h.can_redo() && !dirty);
        })
    };

    let record_history_now: Rc<dyn Fn()> = {
        let snapshot_now = snapshot_now.clone();
        let history = history.clone();
        let pending_history = pending_history.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_history.borrow_mut().take() {
                id.remove();
            }
            history.borrow_mut().record(snapshot_now());
            refresh_undo_buttons();
        })
    };

    let schedule_history_commit: Rc<dyn Fn()> = {
        let snapshot_now = snapshot_now.clone();
        let history = history.clone();
        let pending_history = pending_history.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_history.borrow_mut().take() {
                id.remove();
            }
            refresh_undo_buttons();
            let snapshot_now = snapshot_now.clone();
            let history = history.clone();
            let pending_history_inner = pending_history.clone();
            let refresh_undo_buttons = refresh_undo_buttons.clone();
            let source_id = glib::timeout_add_local_once(Duration::from_millis(350), move || {
                pending_history_inner.borrow_mut().take();
                history.borrow_mut().record(snapshot_now());
                refresh_undo_buttons();
            });
            *pending_history.borrow_mut() = Some(source_id);
        })
    };

    // Debounced live writer so dragging sliders stays silky smooth
    let schedule_live_apply: Rc<dyn Fn(bool)> = {
        let paths = paths.clone();
        let state = state.clone();
        let pending_apply = pending_apply.clone();
        let footer = footer.clone();
        let css_provider = css_provider.clone();
        Rc::new(move |reload_css: bool| {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
            let paths = paths.clone();
            let state = state.clone();
            let pending_apply_inner = pending_apply.clone();
            let footer = footer.clone();
            let css_provider = css_provider.clone();
            let source_id = glib::timeout_add_local_once(Duration::from_millis(65), move || {
                pending_apply_inner.borrow_mut().take();
                let cfg = with_disk_folder_color(&paths, state.borrow().clone());
                match apply_acrylic_config(&paths, &cfg, false) {
                    Ok(_) => {
                        if reload_css {
                            style::reload_provider(&css_provider, &paths);
                        }
                        schedule_refocus_own_window();
                        footer.set_status_ok("Applied live to Wayfire and Acrylic tokens.");
                    }
                    Err(err) => {
                        footer.set_status_warn(&format!("Failed to apply Acrylic settings: {err}"));
                    }
                }
            });
            *pending_apply.borrow_mut() = Some(source_id);
        })
    };

    // ── Theme & Accent ──────────────────────────────────────────────
    let theme_card = make_section("Theme and accent", None);

    let (mode_row, mode_ctrl) = make_setting_row("Color Mode", "");
    let mode_seg = kanso_ui::segmented(
        &["Dark", "Light"],
        usize::from(state.borrow().mode == ThemeMode::Light),
    );
    mode_ctrl.pack_start(mode_seg.widget(), false, false, 0);
    theme_card.pack_start(&mode_row, false, false, 0);

    let initial = state.borrow().clone();

    let (accent_row, accent_ctrl) = make_setting_row("Accent Color", "");
    accent_ctrl.set_spacing(6);
    let mut swatch_buttons: Vec<(Button, AccentPreset)> = Vec::new();
    let mut swatch_areas: Vec<DrawingArea> = Vec::new();
    for preset in AccentPreset::ALL {
        let btn = kanso_ui::styled(Button::new(), "kanso-accent-circle-btn");
        btn.set_relief(ReliefStyle::None);
        btn.set_valign(Align::Center);
        btn.set_halign(Align::Center);
        btn.set_size_request(ACCENT_CIRCLE_SIZE, ACCENT_CIRCLE_SIZE);
        if let Some(a) = btn.accessible() {
            a.set_name(preset.name());
        }
        let tip = format!(
            "{}{}\nLight {} · Dark {}\n{}",
            preset.name(),
            if preset == AccentPreset::Graphite {
                " (Default)"
            } else {
                ""
            },
            preset.light_hex(),
            preset.dark_hex(),
            preset.description(),
        );
        btn.set_tooltip_text(Some(&tip));

        let da = DrawingArea::new();
        da.set_size_request(ACCENT_CIRCLE_SIZE, ACCENT_CIRCLE_SIZE);
        da.set_valign(Align::Center);
        da.set_halign(Align::Center);
        {
            let state = state.clone();
            let btn_weak = btn.downgrade();
            da.connect_draw(move |area, cr| {
                let a = area.allocation();
                let cfg = state.borrow();
                let color = preset.color_for_mode(cfg.mode);
                let selected = cfg.active_accent_preset() == Some(preset);
                let hovered = btn_weak
                    .upgrade()
                    .is_some_and(|b| b.state_flags().contains(StateFlags::PRELIGHT));
                draw_accent_circle(
                    cr,
                    a.width() as f64,
                    a.height() as f64,
                    color,
                    cfg.mode,
                    selected,
                    hovered,
                );
                glib::Propagation::Proceed
            });
        }
        {
            let da_ref = da.clone();
            btn.connect_state_flags_changed(move |_, _| {
                da_ref.queue_draw();
            });
        }
        btn.add(&da);
        accent_ctrl.pack_start(&btn, false, false, 0);
        swatch_buttons.push((btn, preset));
        swatch_areas.push(da);
    }

    let accent_sep = Separator::new(Orientation::Vertical);
    accent_sep.style_context().add_class("kanso-accent-sep");
    accent_sep.set_valign(Align::Center);
    accent_sep.set_size_request(1, 18);
    accent_ctrl.pack_start(&accent_sep, false, false, 4);

    let accent_color_btn = ColorPickerButton::new_accent_with_wallpaper(
        initial.active_accent(),
        initial.mode,
        initial.accent_same_for_both,
        initial.active_accent_preset().is_none(),
        paths.clone(),
    );
    accent_ctrl.pack_start(&accent_color_btn.button, false, false, 0);
    accent_ctrl.pack_start(&accent_color_btn.shade_label, false, false, 2);
    theme_card.pack_start(&accent_row, false, false, 0);
    body.pack_start(&theme_card, false, false, 0);

    // ── Wallpaper ───────────────────────────────────────────────────
    let wallpaper_section = {
        let wallpaper_state = wallpaper_state.clone();
        let wallpaper_fit_state = wallpaper_fit_state.clone();
        let gradient_state = gradient_state.clone();
        let accent_color_btn = accent_color_btn.clone();
        let record_history_now = record_history_now.clone();
        wallpaper::build_wallpaper_section(
            paths.clone(),
            initial.mode,
            initial.active_accent(),
            footer.clone(),
            move |wp, fit, grad| {
                *wallpaper_state.borrow_mut() = wp.to_path_buf();
                *wallpaper_fit_state.borrow_mut() = fit;
                *gradient_state.borrow_mut() = grad;
                accent_color_btn.invalidate_wallpaper();
                record_history_now();
            },
        )
    };
    body.pack_start(&wallpaper_section.section, false, false, 0);

    // ── Acrylic Glass (Live) ────────────────────────────────────────
    let acrylic_card = make_section("Acrylic glass", None);

    let initial_preset_label = initial
        .detect_preset()
        .map(AcrylicPreset::label)
        .unwrap_or("Custom");

    let (preset_row, preset_ctrl) = make_setting_row("Acrylic Preset", "");
    let preset_dropdown = DropdownButton::new(
        &[
            AcrylicPreset::Subtle.label(),
            AcrylicPreset::Standard.label(),
            AcrylicPreset::Performance.label(),
        ],
        initial_preset_label,
    );
    preset_ctrl.pack_start(&preset_dropdown.button, false, false, 0);
    acrylic_card.pack_start(&preset_row, false, false, 0);

    let defaults = AcrylicConfig::kanso_default(initial.mode);
    let init_mat = *initial.active_material();
    let def_mat = *defaults.active_material();
    let init_tint = initial.active_tint();
    let def_tint = defaults.active_tint();
    let window_opacity = EditableSlider::add_row(
        &acrylic_card,
        "Unfocused Window Opacity",
        "",
        0.40,
        1.00,
        0.01,
        initial.window_opacity,
        100.0,
        0,
        Some("%"),
    )
    .with_default(defaults.window_opacity);
    let surface_opacity = EditableSlider::add_row(
        &acrylic_card,
        &mode_titled("Glass Surface Opacity", initial.mode),
        "",
        0.00,
        1.00,
        0.01,
        init_mat.surface_opacity,
        100.0,
        0,
        Some("%"),
    )
    .with_default(def_mat.surface_opacity);
    let inner_surface_opacity = EditableSlider::add_row(
        &acrylic_card,
        &mode_titled("Inner Section Opacity", initial.mode),
        "Adjust the opacity of panels and sidebars.",
        0.00,
        1.00,
        0.01,
        init_mat.inner_surface_opacity,
        100.0,
        0,
        Some("%"),
    )
    .with_default(def_mat.inner_surface_opacity);

    let offset = EditableSlider::add_row(
        &acrylic_card,
        &mode_titled("Blur Radius Offset", initial.mode),
        "Higher values spread the blur farther.",
        0.0,
        6.0,
        0.1,
        init_mat.kawase_offset,
        1.0,
        2,
        None,
    )
    .with_default(def_mat.kawase_offset);
    let iterations = EditableSlider::add_row(
        &acrylic_card,
        &mode_titled("Blur Iterations", initial.mode),
        "Number of Kawase passes (0 disables blur; higher = more GPU work & wider repaints).",
        0.0,
        6.0,
        1.0,
        init_mat.kawase_iterations as f64,
        1.0,
        0,
        None,
    )
    .with_default(def_mat.kawase_iterations as f64);
    let degrade = EditableSlider::add_row(
        &acrylic_card,
        &mode_titled("Blur Degrade Factor", initial.mode),
        "Internal blur downsampling (higher = faster GPU performance; noise stays crisp 1:1).",
        1.0,
        6.0,
        1.0,
        init_mat.kawase_degrade as f64,
        1.0,
        0,
        Some("x"),
    )
    .with_default(def_mat.kawase_degrade as f64);

    let vibrancy = EditableSlider::add_row(
        &acrylic_card,
        &mode_titled("Color Vibrancy", initial.mode),
        "Selectively boosts muted backdrop colors without clipping saturated tones.",
        -0.5,
        1.5,
        0.05,
        init_mat.vibrancy,
        1.0,
        2,
        None,
    )
    .with_default(def_mat.vibrancy);
    let contrast = EditableSlider::add_row(
        &acrylic_card,
        &mode_titled("Contrast Curve", initial.mode),
        "Backdrop luminosity contrast multiplier (1.00 is neutral).",
        0.7,
        1.5,
        0.02,
        init_mat.contrast,
        1.0,
        2,
        None,
    )
    .with_default(def_mat.contrast);

    let (tint_row, tint_ctrl, tint_title) = make_setting_row_with_label(
        &mode_titled("Acrylic Tint Color", initial.mode),
        "Color overlay mixed onto the blurred backdrop.",
    );
    let tint_color_btn = ColorPickerButton::new_tint(init_tint, initial.mode);
    tint_ctrl.add(&tint_color_btn.button);
    tint_ctrl.add(&tint_color_btn.shade_label);
    acrylic_card.pack_start(&tint_row, false, false, 0);

    let tint_alpha = EditableSlider::add_row(
        &acrylic_card,
        &mode_titled("Tint Opacity", initial.mode),
        "Blend strength of the Acrylic tint color (0% disables tint).",
        0.0,
        0.60,
        0.01,
        init_tint.a,
        100.0,
        0,
        Some("%"),
    )
    .with_default(def_tint.a);
    let noise = EditableSlider::add_row(
        &acrylic_card,
        &mode_titled("Noise Grain Strength", initial.mode),
        "Procedural screen-space frosted glass grain (0.000 disables grain).",
        0.0,
        0.12,
        0.002,
        init_mat.noise_strength,
        1.0,
        3,
        None,
    )
    .with_default(def_mat.noise_strength);
    body.pack_start(&acrylic_card, false, false, 0);

    // ── Window Borders ──────────────────────────────────────────────
    let chrome_card = make_section("Window borders", None);
    let corner_radius = EditableSlider::add_row(
        &chrome_card,
        "Rounded Corner Radius",
        "",
        0.0,
        20.0,
        1.0,
        initial.corner_radius as f64,
        1.0,
        0,
        Some("px"),
    )
    .with_default(defaults.corner_radius as f64);

    let (skip_csd_row, skip_csd_ctrl) = make_setting_row(
        "Skip Rounding Custom-Header Apps",
        "Don't apply system rounded corners to apps that draw their own header bar; let them use their own top and bottom corners.",
    );
    let skip_csd_rounded_corners_switch =
        kanso_ui::settings::toggle(initial.skip_csd_rounded_corners);
    skip_csd_rounded_corners_switch.set_valign(Align::Center);
    disable_scroll_wheel(&skip_csd_rounded_corners_switch);
    skip_csd_ctrl.pack_start(&skip_csd_rounded_corners_switch, false, false, 0);
    chrome_card.pack_start(&skip_csd_row, false, false, 0);

    let shadow_radius = EditableSlider::add_row(
        &chrome_card,
        "Shadow Radius",
        "",
        0.0,
        40.0,
        1.0,
        initial.shadow_radius as f64,
        1.0,
        0,
        Some("px"),
    )
    .with_default(defaults.shadow_radius as f64);
    let shadow_offset_y = EditableSlider::add_row(
        &chrome_card,
        "Vertical Shadow Offset",
        "Percentage of the shadow radius. Negative values move the shadow up.",
        -100.0,
        100.0,
        1.0,
        initial.shadow_offset_y as f64,
        1.0,
        0,
        Some("%"),
    )
    .with_default(defaults.shadow_offset_y as f64);

    let (outline_toggle_row, outline_toggle_ctrl) = make_setting_row(
        "Window Outline",
        "Optional 1px rounded outline around floating and maximized windows.",
    );
    let outline_switch = kanso_ui::settings::toggle(initial.outline_enabled);
    outline_switch.set_valign(Align::Center);
    disable_scroll_wheel(&outline_switch);
    outline_toggle_ctrl.pack_start(&outline_switch, false, false, 0);
    chrome_card.pack_start(&outline_toggle_row, false, false, 0);

    let (outline_color_row, outline_color_ctrl) = make_setting_row(
        "Outline Color",
        "Border tint applied to focused and unfocused windows.",
    );
    outline_color_ctrl.set_spacing(6);
    let outline_color_btn = ColorPickerButton::new_swatch(
        initial.active_outline(),
        initial.mode,
        initial.outline_same_for_both,
        "Window outline color (RGB, HSV, Hex)",
    );
    outline_color_ctrl.pack_start(&outline_color_btn.button, false, false, 0);
    outline_color_ctrl.pack_start(&outline_color_btn.shade_label, false, false, 2);
    outline_color_row.set_sensitive(initial.outline_enabled);
    chrome_card.pack_start(&outline_color_row, false, false, 0);

    let outline_opacity = EditableSlider::add_row(
        &chrome_card,
        "Outline Opacity",
        "Border visibility on focused windows (unfocused windows dim proportionally).",
        0.00,
        1.00,
        0.01,
        initial.active_outline().a,
        100.0,
        0,
        Some("%"),
    )
    .with_default(defaults.active_outline().a);
    set_slider_sensitive(&outline_opacity, initial.outline_enabled);

    let shell_indep_active = !initial.shell_outline_follow_window && initial.shell_outline_enabled;
    let (shell_outline_toggle_row, shell_outline_toggle_ctrl) = make_setting_row(
        "Shell Outline",
        "1px outline around taskbar, launcher, extruded widgets, and menus.",
    );
    let shell_outline_switch =
        kanso_ui::settings::toggle(initial.effective_shell_outline_enabled());
    shell_outline_switch.set_valign(Align::Center);
    disable_scroll_wheel(&shell_outline_switch);
    shell_outline_toggle_ctrl.pack_start(&shell_outline_switch, false, false, 0);
    shell_outline_toggle_row.set_sensitive(!initial.shell_outline_follow_window);
    chrome_card.pack_start(&shell_outline_toggle_row, false, false, 0);

    let (shell_outline_follow_row, shell_outline_follow_ctrl) = make_setting_row(
        "Follow Window Outline",
        "Mirror Window Outline's toggle, color, and opacity on shell surfaces.",
    );
    let shell_outline_follow_switch =
        kanso_ui::settings::toggle(initial.shell_outline_follow_window);
    shell_outline_follow_switch.set_valign(Align::Center);
    disable_scroll_wheel(&shell_outline_follow_switch);
    shell_outline_follow_ctrl.pack_start(&shell_outline_follow_switch, false, false, 0);
    chrome_card.pack_start(&shell_outline_follow_row, false, false, 0);

    let (shell_outline_color_row, shell_outline_color_ctrl) = make_setting_row(
        "Shell Outline Color",
        "Border tint applied to taskbar, launcher, extruded widgets, and menus.",
    );
    shell_outline_color_ctrl.set_spacing(6);
    let shell_outline_color_btn = ColorPickerButton::new_swatch(
        initial.effective_shell_outline_display(),
        initial.mode,
        if initial.shell_outline_follow_window {
            initial.outline_same_for_both
        } else {
            initial.shell_outline_same_for_both
        },
        "Shell outline color (RGB, HSV, Hex)",
    );
    shell_outline_color_ctrl.pack_start(&shell_outline_color_btn.button, false, false, 0);
    shell_outline_color_ctrl.pack_start(&shell_outline_color_btn.shade_label, false, false, 2);
    shell_outline_color_row.set_sensitive(shell_indep_active);
    chrome_card.pack_start(&shell_outline_color_row, false, false, 0);

    let shell_outline_opacity = EditableSlider::add_row(
        &chrome_card,
        "Shell Outline Opacity",
        "Visibility of the 1px shell outline.",
        0.00,
        1.00,
        0.01,
        initial.effective_shell_outline_display().a,
        100.0,
        0,
        Some("%"),
    )
    .with_default(defaults.active_shell_outline().a);
    set_slider_sensitive(&shell_outline_opacity, shell_indep_active);

    let (bevel_toggle_row, bevel_toggle_ctrl) = make_setting_row(
        "Top Bevel",
        "2px inset specular light highlight along window headers and Kanso shell surfaces.",
    );
    let bevel_switch = kanso_ui::settings::toggle(initial.bevel_enabled);
    bevel_switch.set_valign(Align::Center);
    disable_scroll_wheel(&bevel_switch);
    bevel_toggle_ctrl.pack_start(&bevel_switch, false, false, 0);
    chrome_card.pack_start(&bevel_toggle_row, false, false, 0);

    let (bevel_color_row, bevel_color_ctrl) = make_setting_row(
        "Bevel Color",
        "Specular top-edge highlight color for windows and shell surfaces.",
    );
    bevel_color_ctrl.set_spacing(6);
    let bevel_color_btn = ColorPickerButton::new_swatch(
        initial.active_bevel(),
        initial.mode,
        initial.bevel_same_for_both,
        "Window top bevel color (RGB, HSV, Hex)",
    );
    bevel_color_ctrl.pack_start(&bevel_color_btn.button, false, false, 0);
    bevel_color_ctrl.pack_start(&bevel_color_btn.shade_label, false, false, 2);
    bevel_color_row.set_sensitive(initial.bevel_enabled);
    chrome_card.pack_start(&bevel_color_row, false, false, 0);

    let bevel_opacity = EditableSlider::add_row(
        &chrome_card,
        "Bevel Opacity",
        "Strength of the top light bevel (unfocused windows dim proportionally).",
        0.00,
        1.00,
        0.01,
        initial.active_bevel().a,
        100.0,
        0,
        Some("%"),
    )
    .with_default(defaults.active_bevel().a);
    set_slider_sensitive(&bevel_opacity, initial.bevel_enabled);

    body.pack_start(&chrome_card, false, false, 0);

    // ── App-specific Overrides ──────────────────────────────────────
    let rules_card = make_section(
        "App overrides",
        Some("Choose which apps stay opaque or use extra transparency."),
    );

    let (opaque_row, opaque_ctrl) = make_setting_row(
        "Always Opaque Apps",
        "Enter app IDs separated by commas to turn off blur and transparency.",
    );
    let opaque_entry = kanso_ui::entry();
    opaque_entry.set_width_chars(12);
    opaque_entry.set_width_request(280);
    opaque_entry.set_text(&initial.opaque_apps.join(", "));
    opaque_ctrl.pack_start(&opaque_entry, false, false, 0);
    rules_card.pack_start(&opaque_row, false, false, 0);

    let (trans_row, trans_ctrl) = make_setting_row(
        "Translucent App Rules",
        "Enter app IDs separated by commas. These apps fade when unfocused.",
    );
    let translucent_entry = kanso_ui::entry();
    translucent_entry.set_width_chars(12);
    translucent_entry.set_width_request(280);
    translucent_entry.set_text(&initial.translucent_apps.join(", "));
    trans_ctrl.pack_start(&translucent_entry, false, false, 0);
    rules_card.pack_start(&trans_row, false, false, 0);

    let translucent_alpha = EditableSlider::add_row(
        &rules_card,
        "Translucent App Opacity",
        "Compositor alpha applied to matching unfocused apps above.",
        0.40,
        1.00,
        0.01,
        initial.translucent_app_alpha,
        100.0,
        0,
        Some("%"),
    )
    .with_default(defaults.translucent_app_alpha);

    let rules_footer = GtkBox::new(Orientation::Horizontal, 8);
    let apply_rules_btn = kanso_ui::button("Apply Window Rules", kanso_ui::Action::Primary);
    rules_footer.pack_end(&apply_rules_btn, false, false, 0);
    rules_card.pack_start(&rules_footer, false, false, 0);
    body.pack_start(&rules_card, false, false, 0);

    // ── Bottom Reset Action ─────────────────────────────────────────────────
    let bottom_actions = GtkBox::new(Orientation::Horizontal, 8);
    let btn_reset = kanso_ui::button(
        &format!("Reset {} Defaults", initial.mode.label()),
        kanso_ui::Action::Secondary,
    );
    bottom_actions.pack_end(&btn_reset, false, false, 0);
    body.pack_start(&bottom_actions, false, false, 4);

    let handles = Rc::new(AppearanceHandles {
        preset_dropdown,
        swatch_areas,
        accent_color: accent_color_btn,
        offset,
        iterations,
        degrade,
        noise,
        vibrancy,
        contrast,
        tint_title,
        tint_color: tint_color_btn,
        tint_alpha,
        window_opacity,
        surface_opacity,
        inner_surface_opacity,
        corner_radius,
        skip_csd_rounded_corners_switch,
        shadow_radius,
        shadow_offset_y,
        outline_switch,
        outline_color_row,
        outline_color: outline_color_btn,
        outline_opacity,
        shell_outline_toggle_row: shell_outline_toggle_row.clone(),
        shell_outline_switch,
        shell_outline_follow_switch,
        shell_outline_color_row,
        shell_outline_color: shell_outline_color_btn,
        shell_outline_opacity,
        bevel_switch,
        bevel_color_row,
        bevel_color: bevel_color_btn,
        bevel_opacity,
        translucent_alpha,
        opaque_entry,
        translucent_entry,
        mode_seg,
        btn_reset: btn_reset.clone(),
    });

    let update_preset_label: Rc<dyn Fn()> = {
        let state = state.clone();
        let handles = handles.clone();
        Rc::new(move || {
            let lbl = state
                .borrow()
                .detect_preset()
                .map(AcrylicPreset::label)
                .unwrap_or("Custom");
            handles.preset_dropdown.set_label_quiet(lbl);
        })
    };

    // Helper to restore an entire AppearanceSnapshot (used by Undo & Redo)
    type RestoreFn = Rc<dyn Fn(AppearanceSnapshot, &str)>;
    let restore_snapshot: RestoreFn = {
        let paths = paths.clone();
        let state = state.clone();
        let wallpaper_state = wallpaper_state.clone();
        let wallpaper_fit_state = wallpaper_fit_state.clone();
        let gradient_state = gradient_state.clone();
        let wallpaper_section = wallpaper_section.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let css_provider = css_provider.clone();
        let footer = footer.clone();
        Rc::new(move |target: AppearanceSnapshot, msg: &str| {
            let prev_acrylic = state.borrow().clone();
            let prev_wallpaper = wallpaper_state.borrow().clone();
            let prev_fit = *wallpaper_fit_state.borrow();
            let prev_gradient = gradient_state.borrow().clone();
            let acrylic_changed = prev_acrylic != target.acrylic;
            let switched = target.acrylic.mode != prev_acrylic.mode;
            let gradient_changed = prev_gradient != target.gradient;
            let mut wallpaper_err: Option<String> = None;

            // Restore persisted gradient seeds first so mode switches or gradient re-renders
            // use the snapshot's exact seed for both Dark and Light modes.
            if gradient_changed {
                let mut lib = WallpaperLibrary::load(&paths);
                lib.gradient = target.gradient.clone();
                let _ = lib.save(&paths, false);
                *gradient_state.borrow_mut() = target.gradient.clone();
            }

            if acrylic_changed {
                let target_acrylic = with_disk_folder_color(&paths, target.acrylic.clone());
                *state.borrow_mut() = target_acrylic.clone();
                let _ =
                    apply_acrylic_config_with_mode_switch(&paths, &target_acrylic, switched, false);
                style::reload_provider(&css_provider, &paths);
                sync_widgets_from_state(&handles, &target_acrylic, &suppress);
            }

            let target_is_gradient = is_gradient_wallpaper(&paths, &target.wallpaper);
            let need_gradient_rerender = target_is_gradient
                && (gradient_changed
                    || !target.wallpaper.is_file()
                    || prev_acrylic.active_accent() != target.acrylic.active_accent());
            if need_gradient_rerender {
                let target_mode = target.acrylic.mode;
                let seed = target.gradient.for_mode(target_mode).seed;
                if let Err(err) = ensure_gradient_wallpaper(
                    &paths,
                    target_mode,
                    target.acrylic.active_accent(),
                    seed,
                    true,
                    false,
                ) {
                    wallpaper_err = Some(err.to_string());
                }
            }

            let need_wallpaper_apply = need_gradient_rerender
                || prev_wallpaper != target.wallpaper
                || prev_fit != target.wallpaper_fit
                || (switched
                    && (read_current_wallpaper(&paths) != target.wallpaper
                        || read_wallpaper_fit(&paths) != target.wallpaper_fit));

            if wallpaper_err.is_none() && need_wallpaper_apply {
                if let Err(err) =
                    apply_wallpaper_with_fit(&paths, &target.wallpaper, target.wallpaper_fit, false)
                {
                    wallpaper_err = Some(err.to_string());
                }
            }

            if wallpaper_err.is_none() {
                *wallpaper_state.borrow_mut() = target.wallpaper.clone();
                *wallpaper_fit_state.borrow_mut() = target.wallpaper_fit;
                let fresh_grad = WallpaperLibrary::load(&paths).gradient;
                *gradient_state.borrow_mut() = fresh_grad.clone();
                wallpaper_section.sync(
                    &target.wallpaper,
                    target.wallpaper_fit,
                    target.acrylic.mode,
                    target.acrylic.active_accent(),
                    Some(&fresh_grad),
                );
                handles.accent_color.invalidate_wallpaper();
            }

            schedule_refocus_own_window();
            if let Some(err) = wallpaper_err {
                footer.set_status_warn(&format!("Wallpaper restore failed: {err}"));
            } else {
                footer.set_status_ok(msg);
            }
        })
    };

    // Undo / Redo / Reset closures
    let do_undo: Rc<dyn Fn() -> bool> = {
        let snapshot_now = snapshot_now.clone();
        let history = history.clone();
        let pending_apply = pending_apply.clone();
        let pending_history = pending_history.clone();
        let restore_snapshot = restore_snapshot.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
            if let Some(id) = pending_history.borrow_mut().take() {
                id.remove();
            }
            let current = snapshot_now();
            let target = {
                let mut h = history.borrow_mut();
                if *h.current() != current {
                    h.record(current);
                }
                h.undo()
            };
            if let Some(snap) = target {
                restore_snapshot(snap, "Undid last Appearance change.");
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
        let restore_snapshot = restore_snapshot.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
            }
            if let Some(id) = pending_history.borrow_mut().take() {
                id.remove();
            }
            let target = history.borrow_mut().redo();
            if let Some(snap) = target {
                restore_snapshot(snap, "Redid Appearance change.");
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
        let snapshot_now = snapshot_now.clone();
        let history = history.clone();
        let pending_apply = pending_apply.clone();
        let pending_history = pending_history.clone();
        let css_provider = css_provider.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
                let cfg = with_disk_folder_color(&paths, state.borrow().clone());
                let _ = apply_acrylic_config(&paths, &cfg, false);
                style::reload_provider(&css_provider, &paths);
            }
            if let Some(id) = pending_history.borrow_mut().take() {
                id.remove();
            }
            history.borrow_mut().reset(snapshot_now());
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

    // Wire sliders
    wire_slider(
        &handles.window_opacity,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        false,
        |cfg, v| cfg.window_opacity = v,
    );
    wire_slider(
        &handles.surface_opacity,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        true,
        |cfg, v| cfg.active_material_mut().surface_opacity = v,
    );
    wire_slider(
        &handles.inner_surface_opacity,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        true,
        |cfg, v| cfg.active_material_mut().inner_surface_opacity = v,
    );
    wire_slider(
        &handles.offset,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        false,
        |cfg, v| cfg.active_material_mut().kawase_offset = v,
    );
    wire_slider(
        &handles.iterations,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        false,
        |cfg, v| cfg.active_material_mut().kawase_iterations = v.round() as i32,
    );
    wire_slider(
        &handles.degrade,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        false,
        |cfg, v| cfg.active_material_mut().kawase_degrade = v.round() as i32,
    );
    wire_slider(
        &handles.noise,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        false,
        |cfg, v| cfg.active_material_mut().noise_strength = v,
    );
    wire_slider(
        &handles.vibrancy,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        false,
        |cfg, v| cfg.active_material_mut().vibrancy = v,
    );
    wire_slider(
        &handles.contrast,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        false,
        |cfg, v| cfg.active_material_mut().contrast = v,
    );
    wire_slider(
        &handles.tint_alpha,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        false,
        |cfg, v| cfg.set_active_tint_alpha(v),
    );
    wire_slider(
        &handles.corner_radius,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        true,
        |cfg, v| cfg.corner_radius = v.round() as i32,
    );
    wire_slider(
        &handles.shadow_radius,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        false,
        |cfg, v| cfg.shadow_radius = v.round() as i32,
    );
    wire_slider(
        &handles.shadow_offset_y,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        false,
        |cfg, v| cfg.shadow_offset_y = v.round() as i32,
    );
    {
        let state = state.clone();
        let handles_cb = handles.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let schedule_hist = schedule_history_commit.clone();
        let update_preset = update_preset_label.clone();
        handles.outline_opacity.connect_changed(move |v| {
            if suppress.get() {
                return;
            }
            let mirror = {
                let mut cfg = state.borrow_mut();
                cfg.set_active_outline_opacity(v);
                if cfg.shell_outline_follow_window {
                    Some(cfg.clone())
                } else {
                    None
                }
            };
            if let Some(cfg) = mirror {
                sync_shell_outline_widgets(&handles_cb, &cfg, &suppress);
            }
            update_preset();
            schedule(true);
            schedule_hist();
        });
    }
    wire_slider(
        &handles.shell_outline_opacity,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        true,
        |cfg, v| cfg.set_active_shell_outline_opacity(v),
    );
    wire_slider(
        &handles.bevel_opacity,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        true,
        |cfg, v| cfg.set_active_bevel_opacity(v),
    );

    // Wire Skip Rounding Custom-Header Apps toggle
    {
        let state = state.clone();
        let sw = handles.skip_csd_rounded_corners_switch.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        sw.connect_state_set(move |_, active| {
            if !suppress.get() {
                state.borrow_mut().skip_csd_rounded_corners = active;
                schedule(true);
                record();
            }
            glib::Propagation::Proceed
        });
    }

    // Wire Window Outline toggle & color picker
    {
        let state = state.clone();
        let sw = handles.outline_switch.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        sw.connect_state_set(move |_, active| {
            if !suppress.get() {
                let mirror = {
                    let mut cfg = state.borrow_mut();
                    cfg.outline_enabled = active;
                    if cfg.shell_outline_follow_window {
                        Some(cfg.clone())
                    } else {
                        None
                    }
                };
                handles.outline_color_row.set_sensitive(active);
                set_slider_sensitive(&handles.outline_opacity, active);
                if let Some(cfg) = mirror {
                    sync_shell_outline_widgets(&handles, &cfg, &suppress);
                }
                schedule(true);
                record();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let state = state.clone();
        let outline_picker = handles.outline_color.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let schedule_hist = schedule_history_commit.clone();
        let record = record_history_now.clone();
        outline_picker.connect_changed(move |col, commit| {
            if suppress.get() {
                return;
            }
            let mirror = {
                let mut cfg = state.borrow_mut();
                cfg.set_active_outline_color(col);
                if cfg.shell_outline_follow_window {
                    Some(cfg.clone())
                } else {
                    None
                }
            };
            if let Some(cfg) = mirror {
                sync_shell_outline_widgets(&handles, &cfg, &suppress);
            }
            schedule(true);
            if commit {
                record();
            } else {
                schedule_hist();
            }
        });
    }
    {
        let state = state.clone();
        let outline_picker = handles.outline_color.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        outline_picker.connect_same_for_both_changed(move |same| {
            if suppress.get() {
                return;
            }
            let mirror = {
                let mut cfg = state.borrow_mut();
                cfg.set_outline_same_for_both(same);
                if cfg.shell_outline_follow_window {
                    Some(cfg.clone())
                } else {
                    None
                }
            };
            if let Some(cfg) = mirror {
                sync_shell_outline_widgets(&handles, &cfg, &suppress);
            }
            schedule(true);
            record();
        });
    }

    // Wire Shell Outline toggle, follow-window toggle, & color picker
    {
        let state = state.clone();
        let sw = handles.shell_outline_switch.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        sw.connect_state_set(move |_, active| {
            if !suppress.get() {
                let next = {
                    let mut cfg = state.borrow_mut();
                    cfg.shell_outline_enabled = active;
                    cfg.clone()
                };
                sync_shell_outline_widgets(&handles, &next, &suppress);
                schedule(true);
                record();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let state = state.clone();
        let sw = handles.shell_outline_follow_switch.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        sw.connect_state_set(move |_, follow| {
            if !suppress.get() {
                let next = {
                    let mut cfg = state.borrow_mut();
                    cfg.shell_outline_follow_window = follow;
                    cfg.clone()
                };
                sync_shell_outline_widgets(&handles, &next, &suppress);
                schedule(true);
                record();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let state = state.clone();
        let picker = handles.shell_outline_color.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let schedule_hist = schedule_history_commit.clone();
        let record = record_history_now.clone();
        picker.connect_changed(move |col, commit| {
            if suppress.get() {
                return;
            }
            state.borrow_mut().set_active_shell_outline_color(col);
            schedule(true);
            if commit {
                record();
            } else {
                schedule_hist();
            }
        });
    }
    {
        let state = state.clone();
        let picker = handles.shell_outline_color.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        picker.connect_same_for_both_changed(move |same| {
            if suppress.get() {
                return;
            }
            state.borrow_mut().set_shell_outline_same_for_both(same);
            schedule(true);
            record();
        });
    }

    // Wire Window Top Bevel toggle & color picker
    {
        let state = state.clone();
        let sw = handles.bevel_switch.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        sw.connect_state_set(move |_, active| {
            if !suppress.get() {
                state.borrow_mut().bevel_enabled = active;
                handles.bevel_color_row.set_sensitive(active);
                set_slider_sensitive(&handles.bevel_opacity, active);
                schedule(true);
                record();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let state = state.clone();
        let bevel_picker = handles.bevel_color.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let schedule_hist = schedule_history_commit.clone();
        let record = record_history_now.clone();
        bevel_picker.connect_changed(move |col, commit| {
            if suppress.get() {
                return;
            }
            state.borrow_mut().set_active_bevel_color(col);
            schedule(true);
            if commit {
                record();
            } else {
                schedule_hist();
            }
        });
    }
    {
        let state = state.clone();
        let bevel_picker = handles.bevel_color.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        bevel_picker.connect_same_for_both_changed(move |same| {
            if suppress.get() {
                return;
            }
            state.borrow_mut().set_bevel_same_for_both(same);
            schedule(true);
            record();
        });
    }
    wire_slider(
        &handles.translucent_alpha,
        &state,
        &suppress,
        &schedule_live_apply,
        &schedule_history_commit,
        &update_preset_label,
        false,
        |cfg, v| cfg.translucent_app_alpha = v,
    );

    // Wire Accent Color adaptive preset circles & custom RGB/HSV/Hex color picker
    for (btn, preset) in swatch_buttons {
        let state = state.clone();
        let handles = handles.clone();
        let wallpaper_section = wallpaper_section.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        btn.connect_clicked(move |_| {
            let next = {
                let mut cfg = state.borrow_mut();
                cfg.apply_accent_preset(preset);
                cfg.clone()
            };
            suppress.set(true);
            handles.accent_color.set_state_quiet(
                next.active_accent(),
                next.mode,
                next.accent_same_for_both,
                next.active_accent_preset().is_none(),
            );
            for da in &handles.swatch_areas {
                da.queue_draw();
            }
            wallpaper_section.sync_theme(next.mode, next.active_accent());
            suppress.set(false);
            schedule(true);
            record();
        });
    }
    {
        let state = state.clone();
        let accent_picker = handles.accent_color.clone();
        let handles = handles.clone();
        let wallpaper_section = wallpaper_section.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let schedule_hist = schedule_history_commit.clone();
        let record = record_history_now.clone();
        accent_picker.connect_changed(move |col, commit| {
            if suppress.get() {
                return;
            }
            let (mode, accent, custom_active) = {
                let mut cfg = state.borrow_mut();
                cfg.set_active_accent(col);
                (
                    cfg.mode,
                    cfg.active_accent(),
                    cfg.active_accent_preset().is_none(),
                )
            };
            handles.accent_color.set_custom_active_quiet(custom_active);
            for da in &handles.swatch_areas {
                da.queue_draw();
            }
            wallpaper_section.sync_theme(mode, accent);
            schedule(true);
            if commit {
                record();
            } else {
                schedule_hist();
            }
        });
    }
    {
        let state = state.clone();
        let accent_picker = handles.accent_color.clone();
        let handles = handles.clone();
        let wallpaper_section = wallpaper_section.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        accent_picker.connect_same_for_both_changed(move |same| {
            if suppress.get() {
                return;
            }
            let (mode, accent, custom_active) = {
                let mut cfg = state.borrow_mut();
                cfg.set_accent_same_for_both(same);
                (
                    cfg.mode,
                    cfg.active_accent(),
                    cfg.active_accent_preset().is_none(),
                )
            };
            handles.accent_color.set_custom_active_quiet(custom_active);
            for da in &handles.swatch_areas {
                da.queue_draw();
            }
            wallpaper_section.sync_theme(mode, accent);
            schedule(true);
            record();
        });
    }

    // Wire tint color picker
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        let schedule_hist = schedule_history_commit.clone();
        handles.tint_color.connect_changed(move |color, commit| {
            if suppress.get() {
                return;
            }
            state.borrow_mut().set_active_tint_color(color);
            schedule(false);
            if commit {
                record();
            } else {
                schedule_hist();
            }
        });
    }

    // Wire per-app rules (Apply button + Enter + focus-out so changes never get missed)
    let commit_rules: Rc<dyn Fn()> = {
        let handles = handles.clone();
        let state = state.clone();
        let suppress = suppress.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        Rc::new(move || {
            if suppress.get() {
                return;
            }
            let next_opaque = parse_app_list_csv(&handles.opaque_entry.text());
            let next_trans = parse_app_list_csv(&handles.translucent_entry.text());
            let changed = {
                let mut cfg = state.borrow_mut();
                if cfg.opaque_apps != next_opaque || cfg.translucent_apps != next_trans {
                    cfg.opaque_apps = next_opaque;
                    cfg.translucent_apps = next_trans;
                    true
                } else {
                    false
                }
            };
            if changed {
                schedule(false);
                record();
            }
        })
    };
    {
        let commit_rules = commit_rules.clone();
        apply_rules_btn.connect_clicked(move |_| commit_rules());
    }
    for entry in [&handles.opaque_entry, &handles.translucent_entry] {
        {
            let commit_rules = commit_rules.clone();
            entry.connect_activate(move |_| commit_rules());
        }
        {
            let commit_rules = commit_rules.clone();
            entry.connect_focus_out_event(move |_, _| {
                commit_rules();
                glib::Propagation::Proceed
            });
        }
    }

    // Wire Dark / Light theme segmented control
    {
        let paths = paths.clone();
        let state = state.clone();
        let wallpaper_state = wallpaper_state.clone();
        let wallpaper_fit_state = wallpaper_fit_state.clone();
        let gradient_state = gradient_state.clone();
        let wallpaper_section = wallpaper_section.clone();
        let pending_apply = pending_apply.clone();
        let suppress = suppress.clone();
        let handles_cb = handles.clone();
        let css_provider = css_provider.clone();
        let footer = footer.clone();
        let record = record_history_now.clone();
        handles.mode_seg.connect_changed(move |index| {
            if suppress.get() {
                return;
            }
            let target_mode = if index == 1 {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            };
            // Flush any pending debounced accent/slider write before switching modes so edits persist
            if let Some(id) = pending_apply.borrow_mut().take() {
                id.remove();
                let current_cfg = with_disk_folder_color(&paths, state.borrow().clone());
                let _ = apply_acrylic_config(&paths, &current_cfg, false);
            }
            match switch_theme_mode(&paths, target_mode, false) {
                Ok(_) => {
                    let reloaded = load_acrylic_config(&paths);
                    *state.borrow_mut() = reloaded.clone();
                    let (reloaded_wp, reloaded_fit, reloaded_grad) =
                        wallpaper_section.reload(reloaded.mode, reloaded.active_accent());
                    *wallpaper_state.borrow_mut() = reloaded_wp;
                    *wallpaper_fit_state.borrow_mut() = reloaded_fit;
                    *gradient_state.borrow_mut() = reloaded_grad;
                    sync_widgets_from_state(&handles_cb, &reloaded, &suppress);
                    handles_cb.accent_color.invalidate_wallpaper();
                    style::reload_provider(&css_provider, &paths);
                    schedule_refocus_own_window();
                    record();
                    footer.set_status_ok(&format!(
                        "Switched system theme atomically to {} mode.",
                        target_mode.as_str()
                    ));
                }
                Err(err) => {
                    let actual = state.borrow().mode;
                    handles_cb
                        .mode_seg
                        .set_active_quiet(usize::from(actual == ThemeMode::Light));
                    footer.set_status_warn(&format!("Theme switch failed: {err}"));
                }
            }
        });
    }

    // Wire Acrylic Preset dropdown (Subtle, Standard, Performance)
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let preset_dd = handles.preset_dropdown.clone();
        let handles = handles.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        let footer = footer.clone();
        preset_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            let Some(&preset) = AcrylicPreset::ALL.get(idx) else {
                return;
            };
            let next = {
                let mut cfg = state.borrow_mut();
                cfg.apply_preset(preset);
                cfg.clone()
            };
            sync_widgets_from_state(&handles, &next, &suppress);
            schedule(true);
            record();
            footer.set_status_ok(&format!("Applied '{}' Acrylic preset.", preset.label()));
        });
    }

    // Wire Reset Active Mode to Kanso Defaults (preserving the other mode's customizations)
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let handles = handles.clone();
        let wallpaper_section = wallpaper_section.clone();
        let schedule = schedule_live_apply.clone();
        let record = record_history_now.clone();
        let footer = footer.clone();
        btn_reset.connect_clicked(move |_| {
            let next = {
                let mut cfg = state.borrow_mut();
                cfg.reset_active_mode_to_default();
                cfg.clone()
            };
            sync_widgets_from_state(&handles, &next, &suppress);
            wallpaper_section.sync_theme(next.mode, next.active_accent());
            schedule(true);
            record();
            footer.set_status_ok(&format!(
                "Reset {} mode Acrylic & window chrome to Kanso defaults.",
                next.mode.label()
            ));
        });
    }

    let do_reload: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let state = state.clone();
        let wallpaper_state = wallpaper_state.clone();
        let wallpaper_fit_state = wallpaper_fit_state.clone();
        let gradient_state = gradient_state.clone();
        let wallpaper_section = wallpaper_section.clone();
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
            let reloaded = load_acrylic_config(&paths);
            *state.borrow_mut() = reloaded.clone();
            let (reloaded_wp, reloaded_fit, reloaded_grad) =
                wallpaper_section.reload(reloaded.mode, reloaded.active_accent());
            *wallpaper_state.borrow_mut() = reloaded_wp.clone();
            *wallpaper_fit_state.borrow_mut() = reloaded_fit;
            *gradient_state.borrow_mut() = reloaded_grad.clone();
            sync_widgets_from_state(&handles, &reloaded, &suppress);
            handles.accent_color.invalidate_wallpaper();
            history.borrow_mut().reset(AppearanceSnapshot {
                acrylic: reloaded,
                wallpaper: reloaded_wp,
                wallpaper_fit: reloaded_fit,
                gradient: reloaded_grad,
            });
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
    .with_anchor("theme", &theme_card)
    .with_anchor("wallpaper", &wallpaper_section.section)
    .with_anchor("wallpaper-presets", &wallpaper_section.presets_row)
    .with_anchor("wallpaper-custom", &wallpaper_section.custom_row)
    .with_anchor("acrylic", &acrylic_card)
    .with_anchor("borders", &chrome_card)
    .with_anchor("outline", &outline_toggle_row)
    .with_anchor("shell-outline", &shell_outline_toggle_row)
    .with_anchor("bevel", &bevel_toggle_row)
    .with_anchor("rules", &rules_card)
}

#[allow(clippy::too_many_arguments)]
fn wire_slider<M>(
    slider: &EditableSlider,
    state: &Rc<RefCell<AcrylicConfig>>,
    suppress: &Rc<Cell<bool>>,
    schedule_apply: &Rc<dyn Fn(bool)>,
    schedule_history: &Rc<dyn Fn()>,
    update_preset_label: &Rc<dyn Fn()>,
    reload_css: bool,
    mutate: M,
) where
    M: Fn(&mut AcrylicConfig, f64) + 'static,
{
    let state = state.clone();
    let suppress = suppress.clone();
    let schedule_apply = schedule_apply.clone();
    let schedule_history = schedule_history.clone();
    let update_preset_label = update_preset_label.clone();
    slider.connect_changed(move |v| {
        if suppress.get() {
            return;
        }
        mutate(&mut state.borrow_mut(), v);
        update_preset_label();
        schedule_apply(reload_css);
        schedule_history();
    });
}

fn sync_widgets_from_state(h: &AppearanceHandles, cfg: &AcrylicConfig, suppress: &Rc<Cell<bool>>) {
    suppress.set(true);
    let preset_lbl = cfg
        .detect_preset()
        .map(AcrylicPreset::label)
        .unwrap_or("Custom");
    h.preset_dropdown.set_label_quiet(preset_lbl);
    h.accent_color.set_state_quiet(
        cfg.active_accent(),
        cfg.mode,
        cfg.accent_same_for_both,
        cfg.active_accent_preset().is_none(),
    );
    for da in &h.swatch_areas {
        da.queue_draw();
    }
    let mode_defaults = AcrylicConfig::kanso_default(cfg.mode);
    let mat = *cfg.active_material();
    let def_mat = *mode_defaults.active_material();
    let active_tint = cfg.active_tint();
    let def_tint = mode_defaults.active_tint();

    h.surface_opacity
        .set_title(&mode_titled("Glass Surface Opacity", cfg.mode));
    h.inner_surface_opacity
        .set_title(&mode_titled("Inner Section Opacity", cfg.mode));
    h.offset
        .set_title(&mode_titled("Blur Radius Offset", cfg.mode));
    h.iterations
        .set_title(&mode_titled("Blur Iterations", cfg.mode));
    h.degrade
        .set_title(&mode_titled("Blur Degrade Factor", cfg.mode));
    h.vibrancy
        .set_title(&mode_titled("Color Vibrancy", cfg.mode));
    h.contrast
        .set_title(&mode_titled("Contrast Curve", cfg.mode));
    h.tint_title
        .set_text(&mode_titled("Acrylic Tint Color", cfg.mode));
    h.tint_alpha
        .set_title(&mode_titled("Tint Opacity", cfg.mode));
    h.noise
        .set_title(&mode_titled("Noise Grain Strength", cfg.mode));
    h.btn_reset
        .set_label(&format!("Reset {} Defaults", cfg.mode.label()));

    h.window_opacity.set_value_quiet(cfg.window_opacity);
    h.surface_opacity
        .set_default_value(Some(def_mat.surface_opacity));
    h.surface_opacity.set_value_quiet(mat.surface_opacity);
    h.inner_surface_opacity
        .set_default_value(Some(def_mat.inner_surface_opacity));
    h.inner_surface_opacity
        .set_value_quiet(mat.inner_surface_opacity);
    h.offset.set_default_value(Some(def_mat.kawase_offset));
    h.offset.set_value_quiet(mat.kawase_offset);
    h.iterations
        .set_default_value(Some(def_mat.kawase_iterations as f64));
    h.iterations.set_value_quiet(mat.kawase_iterations as f64);
    h.degrade
        .set_default_value(Some(def_mat.kawase_degrade as f64));
    h.degrade.set_value_quiet(mat.kawase_degrade as f64);
    h.noise.set_default_value(Some(def_mat.noise_strength));
    h.noise.set_value_quiet(mat.noise_strength);
    h.vibrancy.set_default_value(Some(def_mat.vibrancy));
    h.vibrancy.set_value_quiet(mat.vibrancy);
    h.contrast.set_default_value(Some(def_mat.contrast));
    h.contrast.set_value_quiet(mat.contrast);
    h.tint_color
        .set_state_quiet(active_tint, cfg.mode, false, true);
    h.tint_alpha.set_default_value(Some(def_tint.a));
    h.tint_alpha.set_value_quiet(active_tint.a);
    h.corner_radius.set_value_quiet(cfg.corner_radius as f64);
    h.skip_csd_rounded_corners_switch
        .set_active(cfg.skip_csd_rounded_corners);
    h.shadow_radius.set_value_quiet(cfg.shadow_radius as f64);
    h.shadow_offset_y
        .set_value_quiet(cfg.shadow_offset_y as f64);
    h.outline_switch.set_active(cfg.outline_enabled);
    h.outline_color_row.set_sensitive(cfg.outline_enabled);
    h.outline_color.set_state_quiet(
        cfg.active_outline(),
        cfg.mode,
        cfg.outline_same_for_both,
        true,
    );
    h.outline_opacity
        .set_default_value(Some(mode_defaults.active_outline().a));
    h.outline_opacity.set_value_quiet(cfg.active_outline().a);
    set_slider_sensitive(&h.outline_opacity, cfg.outline_enabled);
    sync_shell_outline_widgets_inner(h, cfg, &mode_defaults);
    h.bevel_switch.set_active(cfg.bevel_enabled);
    h.bevel_color_row.set_sensitive(cfg.bevel_enabled);
    h.bevel_color
        .set_state_quiet(cfg.active_bevel(), cfg.mode, cfg.bevel_same_for_both, true);
    h.bevel_opacity
        .set_default_value(Some(mode_defaults.active_bevel().a));
    h.bevel_opacity.set_value_quiet(cfg.active_bevel().a);
    set_slider_sensitive(&h.bevel_opacity, cfg.bevel_enabled);
    h.translucent_alpha
        .set_value_quiet(cfg.translucent_app_alpha);
    h.opaque_entry.set_text(&cfg.opaque_apps.join(", "));
    h.translucent_entry
        .set_text(&cfg.translucent_apps.join(", "));
    h.mode_seg
        .set_active_quiet(usize::from(cfg.mode == ThemeMode::Light));
    suppress.set(false);
}

fn sync_shell_outline_widgets(
    h: &AppearanceHandles,
    cfg: &AcrylicConfig,
    suppress: &Rc<Cell<bool>>,
) {
    let prev = suppress.get();
    suppress.set(true);
    let mode_defaults = AcrylicConfig::kanso_default(cfg.mode);
    sync_shell_outline_widgets_inner(h, cfg, &mode_defaults);
    suppress.set(prev);
}

fn sync_shell_outline_widgets_inner(
    h: &AppearanceHandles,
    cfg: &AcrylicConfig,
    mode_defaults: &AcrylicConfig,
) {
    let follow = cfg.shell_outline_follow_window;
    let indep_active = !follow && cfg.shell_outline_enabled;
    let display = cfg.effective_shell_outline_display();
    let same = if follow {
        cfg.outline_same_for_both
    } else {
        cfg.shell_outline_same_for_both
    };
    h.shell_outline_follow_switch.set_active(follow);
    h.shell_outline_toggle_row.set_sensitive(!follow);
    h.shell_outline_switch
        .set_active(cfg.effective_shell_outline_enabled());
    h.shell_outline_color_row.set_sensitive(indep_active);
    h.shell_outline_color
        .set_state_quiet(display, cfg.mode, same, true);
    h.shell_outline_opacity
        .set_default_value(Some(mode_defaults.active_shell_outline().a));
    h.shell_outline_opacity.set_value_quiet(display.a);
    set_slider_sensitive(&h.shell_outline_opacity, indep_active);
}

fn set_slider_sensitive(slider: &EditableSlider, sensitive: bool) {
    slider.scale.set_sensitive(sensitive);
    slider.value_field.root.set_sensitive(sensitive);
    slider.entry.set_sensitive(sensitive);
}

#[cfg(test)]
pub(crate) fn assert_wallpaper_undo_and_theme_sync() {
    use std::fs;

    fn find_widget<F>(widget: &gtk::Widget, predicate: &F) -> Option<gtk::Widget>
    where
        F: Fn(&gtk::Widget) -> bool,
    {
        if predicate(widget) {
            return Some(widget.clone());
        }
        if let Some(container) = widget.downcast_ref::<gtk::Container>() {
            for child in container.children() {
                if let Some(found) = find_widget(&child, predicate) {
                    return Some(found);
                }
            }
        }
        None
    }

    fn collect_buttons_by_class(widget: &gtk::Widget, class: &str, out: &mut Vec<Button>) {
        if widget.style_context().has_class(class) {
            if let Ok(btn) = widget.clone().downcast::<Button>() {
                out.push(btn);
            }
        }
        if let Some(container) = widget.downcast_ref::<gtk::Container>() {
            for child in container.children() {
                collect_buttons_by_class(&child, class, out);
            }
        }
    }

    let base = std::env::temp_dir().join(format!(
        "kanso-appearance-wallpaper-test-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&base);
    let home = base.join("home");
    let sys = base.join("sys");
    let paths = KansoPaths::new(&home, &sys);

    let dark_wp = paths.default_wallpaper(true);
    let light_wp = paths.default_wallpaper(false);
    let grad_dark = paths.gradient_wallpaper(true);
    let grad_light = paths.gradient_wallpaper(false);
    let custom_wp = base.join("custom-photo.png");
    fs::create_dir_all(dark_wp.parent().unwrap()).unwrap();
    fs::write(&dark_wp, b"dark").unwrap();
    fs::write(&light_wp, b"light").unwrap();
    fs::write(&custom_wp, b"custom").unwrap();

    fs::create_dir_all(paths.hyprlock_conf().parent().unwrap()).unwrap();
    fs::write(
        paths.hyprlock_conf(),
        format!("background {{\n    path = {}\n}}\n", custom_wp.display()),
    )
    .unwrap();

    let css_provider = Rc::new(CssProvider::new());
    let page = build_appearance_page(paths.clone(), css_provider);

    let title = find_widget(&page.root, &|w| {
        w.style_context().has_class("kanso-page-title")
    })
    .and_then(|w| w.downcast::<Label>().ok())
    .expect("page title label");
    assert_eq!(title.text().as_str(), "Appearance");

    let mut tiles = Vec::new();
    collect_buttons_by_class(&page.root, "kanso-wallpaper-tile", &mut tiles);
    // First entry is the single Gradient tile (replacing both Kanso Dark and Kanso Light),
    // followed by the active custom photo.
    assert_eq!(tiles.len(), 2);
    let grad_tile = &tiles[0];
    let custom_tile = &tiles[1];
    assert!(grad_tile
        .style_context()
        .has_class("kanso-wallpaper-gradient-tile"));
    assert!(!grad_tile.style_context().has_class("ku-current"));
    assert!(custom_tile.style_context().has_class("ku-current"));

    // First click on Gradient generates and applies Dark's gradient wallpaper.
    grad_tile.clicked();
    assert_eq!(read_current_wallpaper(&paths), grad_dark);
    assert!(grad_dark.is_file());
    assert!(grad_tile.style_context().has_class("ku-current"));
    assert!(!custom_tile.style_context().has_class("ku-current"));
    let seed_dark_1 = WallpaperLibrary::load(&paths).gradient.dark.seed;
    let seed_light_initial = WallpaperLibrary::load(&paths).gradient.light.seed;

    // Second click while active regenerates Dark's gradient without touching Light's seed.
    grad_tile.clicked();
    let seed_dark_2 = WallpaperLibrary::load(&paths).gradient.dark.seed;
    assert_ne!(seed_dark_2, seed_dark_1);
    assert_eq!(
        WallpaperLibrary::load(&paths).gradient.light.seed,
        seed_light_initial
    );

    // Undo / Redo restores Dark's exact previous/next gradient seeds.
    let undo = page.undo.as_ref().expect("appearance undo handle");
    assert!(undo.undo());
    assert_eq!(
        WallpaperLibrary::load(&paths).gradient.dark.seed,
        seed_dark_1
    );
    assert!(undo.redo());
    assert_eq!(
        WallpaperLibrary::load(&paths).gradient.dark.seed,
        seed_dark_2
    );

    // Switching Color Mode to Light switches to Light's independent gradient wallpaper.
    let light_mode_btn = find_widget(&page.root, &|w| {
        w.downcast_ref::<Button>()
            .is_some_and(|b| b.label().as_deref() == Some("Light"))
    })
    .and_then(|w| w.downcast::<Button>().ok())
    .expect("Light mode button");
    light_mode_btn.clicked();
    assert_eq!(read_current_wallpaper(&paths), grad_light);
    assert!(grad_light.is_file());
    assert!(grad_tile.style_context().has_class("ku-current"));
    assert_eq!(
        WallpaperLibrary::load(&paths).gradient.dark.seed,
        seed_dark_2
    );

    // Clicking Gradient in Light mode regenerates only Light's gradient; Dark stays untouched.
    let seed_light_1 = WallpaperLibrary::load(&paths).gradient.light.seed;
    grad_tile.clicked();
    let seed_light_2 = WallpaperLibrary::load(&paths).gradient.light.seed;
    assert_ne!(seed_light_2, seed_light_1);
    assert_eq!(
        WallpaperLibrary::load(&paths).gradient.dark.seed,
        seed_dark_2
    );

    // Switching back to Dark restores Dark's saved gradient wallpaper and seed.
    let dark_mode_btn = find_widget(&page.root, &|w| {
        w.downcast_ref::<Button>()
            .is_some_and(|b| b.label().as_deref() == Some("Dark"))
    })
    .and_then(|w| w.downcast::<Button>().ok())
    .expect("Dark mode button");
    dark_mode_btn.clicked();
    assert_eq!(read_current_wallpaper(&paths), grad_dark);
    assert_eq!(
        WallpaperLibrary::load(&paths).gradient.dark.seed,
        seed_dark_2
    );
    assert_eq!(
        WallpaperLibrary::load(&paths).gradient.light.seed,
        seed_light_2
    );

    // Undoing returns to Light mode with Light's regenerated gradient.
    assert!(undo.undo());
    assert_eq!(read_current_wallpaper(&paths), grad_light);
    assert_eq!(
        WallpaperLibrary::load(&paths).gradient.light.seed,
        seed_light_2
    );

    let _ = fs::remove_dir_all(&base);
}
