//! Alternative Vertical List Window Switcher for Kanso OS (rebuilt from scratch).
//!
//! Layout per row:
//!   [icon (2x horizontal size, 72x72)] — [preview (size of icon, 72x72)] — [window name (left-aligned)]
//!
//! Constraints:
//! - Strictly fixed outer width regardless of window count or title lengths.
//! - Total panel height capped at <= 60% of active monitor vertical resolution.
//! - Identical mouse-hover & pointer rules to the horizontal switcher:
//!   subtle colorless hover highlight without altering keyboard selection,
//!   left-click activates immediately, middle-click closes the clicked window,
//!   right-click anywhere or click-outside cancels,
//!   scroll wheel inside the switcher window scrolls the list smoothly while
//!   scroll wheel outside moves selection (like Alt+Tab / Shift+Tab), zero tooltips.
//! - Top/bottom Up/Down overflow arrow bars with hidden-item counts and smooth
//!   vertical gradient fade tapering edge items to full transparency.

use crate::capture;
use crate::layer_shell::{self, Edge, KeyboardMode, Layer};
use crate::ui_common::{
    animations_enabled, apply_rgba_visual, build_nav_button, cairo_rounded_rect,
    flush_window_paint, is_emulated_scroll_event, set_event_window_pointer, set_item_hovered,
    set_item_selected, set_nav_indicator, set_window_input_passthrough, snapshot_widget,
    suppress_window_backdrop, warm_nav_icons, window_accessible_name, IconCache,
};
use gtk::cairo::{self, Operator};
use gtk::gdk::keys::{constants as keys, Key};
use gtk::gdk::{Display, EventMask, EventScroll, ModifierType, NotifyType, ScrollDirection};
use gtk::glib;
use gtk::pango::{self, EllipsizeMode};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DrawingArea, EventBox, IconSize, IconTheme, Image, Label,
    Orientation, PolicyType, ScrolledWindow, Window, WindowType,
};
use kanso_switcher_core::animation::{
    animated_viewport_extent, collapse_content_offset, sample_close_collapse,
    CLOSE_COLLAPSE_DURATION, CLOSE_COLLAPSE_WATCHDOG_SLACK,
};
use kanso_switcher_core::config::SwitcherConfig;
use kanso_switcher_core::icon::DesktopIconIndex;
use kanso_switcher_core::input::{FallbackKeyAction, ScrollStepAccumulator};
use kanso_switcher_core::model::{StepDirection, SwitcherSession};
use kanso_switcher_core::paths::{KansoSwitcherPaths, ThemeMode};
use kanso_switcher_core::vertical_layout::{
    compute_vertical_layout, compute_vertical_overflow_counts, scroll_offset_for_row,
    vertical_title_baseline, VerticalListLayout, VERTICAL_FRAME_CHROME_Y_NO_SCROLL_PX,
    VERTICAL_NAV_GAP_PX, VERTICAL_ROW_PADDING_Y_PX,
};
use kanso_switcher_core::wayfire::WayfireIpcClient;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

struct RowWidgets {
    view_id: i64,
    event_box: EventBox,
    row_box: GtkBox,
    preview_area: DrawingArea,
    title_area: DrawingArea,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VerticalKeyAction {
    Cancel,
    Commit,
    Step(StepDirection),
    SelectFirst,
    SelectLast,
    SwitchToScale { all_workspaces: bool },
    SwitchToExpo,
}

fn is_super_overview_combo(mods: ModifierType) -> bool {
    (mods.contains(ModifierType::SUPER_MASK) || mods.contains(ModifierType::MOD4_MASK))
        && !mods.contains(ModifierType::CONTROL_MASK)
}

fn map_vertical_key(key: Key, mods: ModifierType) -> Option<VerticalKeyAction> {
    let shift = mods.contains(ModifierType::SHIFT_MASK);
    if is_super_overview_combo(mods) {
        match key {
            keys::Tab | keys::KP_Tab => {
                return Some(VerticalKeyAction::SwitchToScale {
                    all_workspaces: shift,
                });
            }
            keys::ISO_Left_Tab => {
                return Some(VerticalKeyAction::SwitchToScale {
                    all_workspaces: true,
                });
            }
            keys::Escape => return Some(VerticalKeyAction::SwitchToExpo),
            _ => {}
        }
    }
    match key {
        keys::Escape => Some(VerticalKeyAction::Cancel),
        keys::Return | keys::KP_Enter | keys::space | keys::KP_Space => {
            Some(VerticalKeyAction::Commit)
        }
        keys::Down | keys::KP_Down | keys::Right | keys::KP_Right | keys::j | keys::l => {
            Some(VerticalKeyAction::Step(StepDirection::Next))
        }
        keys::Up | keys::KP_Up | keys::Left | keys::KP_Left | keys::k | keys::h => {
            Some(VerticalKeyAction::Step(StepDirection::Prev))
        }
        keys::Tab | keys::KP_Tab => Some(VerticalKeyAction::Step(if shift {
            StepDirection::Prev
        } else {
            StepDirection::Next
        })),
        keys::ISO_Left_Tab => Some(VerticalKeyAction::Step(StepDirection::Prev)),
        keys::Home | keys::KP_Home => Some(VerticalKeyAction::SelectFirst),
        keys::End | keys::KP_End => Some(VerticalKeyAction::SelectLast),
        _ => None,
    }
}

struct CollapsingRow {
    area: DrawingArea,
    full_slot_px: i32,
    current_slot_px: i32,
    item_offset_px: f64,
    opacity: Rc<Cell<f64>>,
    started_at: Instant,
}

pub struct VerticalSwitcher {
    self_weak: Weak<RefCell<Self>>,
    paths: KansoSwitcherPaths,
    wf_ipc: Rc<RefCell<WayfireIpcClient>>,
    config: SwitcherConfig,
    theme_mode: ThemeMode,

    session: Option<SwitcherSession>,
    layout: Option<VerticalListLayout>,
    rows: Vec<RowWidgets>,
    collapsing: Vec<CollapsingRow>,
    collapse_tick_id: Option<gtk::TickCallbackId>,
    collapse_watchdog: Option<glib::SourceId>,
    last_scroll_size: Option<(i32, i32)>,
    hovered_view_id: Option<i64>,
    monitor_width: i32,
    monitor_height: i32,
    visible: bool,
    using_native_backdrop: bool,
    open_seq: u64,
    drag_passthrough: bool,
    outside_scroll_accum: ScrollStepAccumulator,
    opened_at: Option<Instant>,

    backdrop: Window,
    window: Window,
    frame: GtkBox,
    top_nav_btn: Button,
    top_count_label: Label,
    bottom_nav_btn: Button,
    bottom_count_label: Label,
    fade_top: Rc<Cell<bool>>,
    fade_bottom: Rc<Cell<bool>>,
    scroll: ScrolledWindow,
    list_box: GtkBox,
}

impl VerticalSwitcher {
    pub fn new(
        paths: KansoSwitcherPaths,
        wf_ipc: Rc<RefCell<WayfireIpcClient>>,
        config: SwitcherConfig,
        theme_mode: ThemeMode,
    ) -> Rc<RefCell<Self>> {
        let layer_supported = layer_shell::is_supported();

        // Fullscreen transparent backdrop for click-outside cancel & global vertical scroll.
        let backdrop = Window::new(WindowType::Toplevel);
        backdrop.set_title("kanso-switcher-backdrop");
        backdrop.set_decorated(false);
        backdrop.set_resizable(false);
        backdrop.set_skip_taskbar_hint(true);
        backdrop.set_skip_pager_hint(true);
        backdrop.set_accept_focus(false);
        backdrop.set_app_paintable(true);
        backdrop
            .style_context()
            .add_class("kanso-vswitcher-backdrop");
        apply_rgba_visual(&backdrop);
        backdrop.add_events(
            EventMask::BUTTON_PRESS_MASK | EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK,
        );
        backdrop.connect_draw(|_, cr| {
            cr.set_operator(Operator::Source);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            let _ = cr.paint();
            glib::Propagation::Stop
        });

        if layer_supported {
            layer_shell::init_for_window(&backdrop);
            layer_shell::set_namespace(&backdrop, "kanso-switcher-backdrop");
            layer_shell::set_layer(&backdrop, Layer::Overlay);
            layer_shell::set_exclusive_zone(&backdrop, -1);
            layer_shell::set_keyboard_mode(&backdrop, KeyboardMode::None);
            layer_shell::set_anchor(&backdrop, Edge::Left, true);
            layer_shell::set_anchor(&backdrop, Edge::Right, true);
            layer_shell::set_anchor(&backdrop, Edge::Top, true);
            layer_shell::set_anchor(&backdrop, Edge::Bottom, true);
        }

        // Centered fixed-width Acrylic vertical switcher panel on Overlay layer.
        let window = Window::new(WindowType::Toplevel);
        kanso_ui::foundation::bind_window(&window);
        window.set_title("Kanso Switcher");
        window.set_decorated(false);
        window.set_resizable(false);
        window.set_skip_taskbar_hint(true);
        window.set_skip_pager_hint(true);
        window.set_app_paintable(true);
        window.style_context().add_class("kanso-vswitcher-window");
        apply_rgba_visual(&window);
        suppress_window_backdrop(&window);
        window.add_events(
            EventMask::KEY_PRESS_MASK
                | EventMask::KEY_RELEASE_MASK
                | EventMask::BUTTON_PRESS_MASK
                | EventMask::SCROLL_MASK
                | EventMask::SMOOTH_SCROLL_MASK,
        );
        window.connect_draw(|_, cr| {
            cr.save().ok();
            cr.set_operator(Operator::Source);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            let _ = cr.paint();
            cr.restore().ok();
            glib::Propagation::Proceed
        });

        if layer_supported {
            layer_shell::init_for_window(&window);
            layer_shell::set_namespace(&window, "kanso-switcher");
            layer_shell::set_layer(&window, Layer::Overlay);
            layer_shell::set_exclusive_zone(&window, 0);
            layer_shell::set_keyboard_mode(&window, KeyboardMode::Exclusive);
            layer_shell::set_anchor(&window, Edge::Left, false);
            layer_shell::set_anchor(&window, Edge::Right, false);
            layer_shell::set_anchor(&window, Edge::Top, false);
            layer_shell::set_anchor(&window, Edge::Bottom, false);
        }

        let frame = GtkBox::new(Orientation::Vertical, VERTICAL_NAV_GAP_PX);
        frame.style_context().add_class("kanso-vswitcher-frame");

        let (top_nav_btn, top_count_label) = build_nav_button(Edge::Top);
        let (bottom_nav_btn, bottom_count_label) = build_nav_button(Edge::Bottom);

        let scroll = ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        kanso_ui::style_scroll(&scroll);
        scroll.set_propagate_natural_width(false);
        scroll.set_propagate_natural_height(false);
        scroll.add_events(
            EventMask::BUTTON_PRESS_MASK | EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK,
        );
        scroll.style_context().add_class("kanso-vswitcher-scroll");

        let list_box = GtkBox::new(Orientation::Vertical, 0);
        list_box.set_hexpand(true);
        list_box.set_halign(Align::Fill);
        list_box.set_valign(Align::Start);
        list_box.style_context().add_class("kanso-vswitcher-list");
        scroll.add(&list_box);

        // Smooth top/bottom vertical edge gradient fade masking clipped edge rows
        // cleanly down to full transparency.
        let fade_top = Rc::new(Cell::new(false));
        let fade_bottom = Rc::new(Cell::new(false));
        if let Some(viewport) = scroll.child() {
            let ft = Rc::clone(&fade_top);
            let fb = Rc::clone(&fade_bottom);
            let list_for_draw = list_box.clone();
            viewport.connect_draw(move |vp, cr| {
                let do_top = ft.get();
                let do_bottom = fb.get();
                if !do_top && !do_bottom {
                    return glib::Propagation::Proceed;
                }
                let Some(container) = vp.downcast_ref::<gtk::Container>() else {
                    return glib::Propagation::Proceed;
                };

                let w = f64::from(vp.allocated_width()).max(1.0);
                let h = f64::from(vp.allocated_height()).max(1.0);
                let fade_px = 76.0_f64.min(h * 0.24);
                let (_, cy1, _, cy2) = cr.clip_extents().unwrap_or((0.0, 0.0, w, h));
                let touches_fade = (do_top && cy1 < fade_px) || (do_bottom && cy2 > h - fade_px);
                if !touches_fade {
                    return glib::Propagation::Proceed;
                }
                let edge_clear_px = 6.0_f64.min(fade_px * 0.25);

                cr.save().ok();
                cr.rectangle(0.0, 0.0, w, h);
                cr.clip();
                cr.push_group();
                container.propagate_draw(&list_for_draw, cr);
                let _ = cr.pop_group_to_source();

                let grad = cairo::LinearGradient::new(0.0, 0.0, 0.0, h);
                if do_top {
                    grad.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
                    grad.add_color_stop_rgba(
                        (edge_clear_px / h).clamp(0.0, 0.45),
                        0.0,
                        0.0,
                        0.0,
                        0.0,
                    );
                    grad.add_color_stop_rgba(
                        (fade_px * 0.55 / h).clamp(0.0, 0.47),
                        0.0,
                        0.0,
                        0.0,
                        0.55,
                    );
                    grad.add_color_stop_rgba((fade_px / h).clamp(0.0, 0.49), 0.0, 0.0, 0.0, 1.0);
                } else {
                    grad.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 1.0);
                }
                if do_bottom {
                    grad.add_color_stop_rgba(
                        (1.0 - fade_px / h).clamp(0.51, 1.0),
                        0.0,
                        0.0,
                        0.0,
                        1.0,
                    );
                    grad.add_color_stop_rgba(
                        (1.0 - fade_px * 0.55 / h).clamp(0.53, 1.0),
                        0.0,
                        0.0,
                        0.0,
                        0.55,
                    );
                    grad.add_color_stop_rgba(
                        (1.0 - edge_clear_px / h).clamp(0.55, 1.0),
                        0.0,
                        0.0,
                        0.0,
                        0.0,
                    );
                    grad.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
                } else {
                    grad.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 1.0);
                }
                let _ = cr.mask(&grad);
                cr.restore().ok();
                glib::Propagation::Stop
            });
        }

        frame.pack_start(&top_nav_btn, false, false, 0);
        frame.pack_start(&scroll, false, false, 0);
        frame.pack_start(&bottom_nav_btn, false, false, 0);
        window.add(&frame);

        // Pre-show static container hierarchy and warm CSS/Pango/SVG icon caches once
        // at startup so the first Alt+Tab frame never pays for librsvg or font loading.
        frame.show_all();
        let _ = frame.preferred_size();
        warm_nav_icons(&[(&top_nav_btn, Edge::Top), (&bottom_nav_btn, Edge::Bottom)]);
        top_nav_btn.hide();
        bottom_nav_btn.hide();
        let _ = frame.create_pango_layout(Some("Ag")).pixel_extents();

        let ui = Rc::new(RefCell::new(Self {
            self_weak: Weak::new(),
            paths,
            wf_ipc,
            config,
            theme_mode,
            session: None,
            layout: None,
            rows: Vec::new(),
            collapsing: Vec::new(),
            collapse_tick_id: None,
            collapse_watchdog: None,
            last_scroll_size: None,
            hovered_view_id: None,
            monitor_width: 1920,
            monitor_height: 1080,
            visible: false,
            using_native_backdrop: false,
            open_seq: 0,
            drag_passthrough: false,
            outside_scroll_accum: ScrollStepAccumulator::default(),
            opened_at: None,
            backdrop,
            window,
            frame,
            top_nav_btn,
            top_count_label,
            bottom_nav_btn,
            bottom_count_label,
            fade_top,
            fade_bottom,
            scroll,
            list_box,
        }));

        ui.borrow_mut().self_weak = Rc::downgrade(&ui);
        Self::connect_signals(&ui);
        ui
    }

    fn connect_signals(ui: &Rc<RefCell<Self>>) {
        let (backdrop, window, scroll, top_nav_btn, bottom_nav_btn) = {
            let s = ui.borrow();
            (
                s.backdrop.clone(),
                s.window.clone(),
                s.scroll.clone(),
                s.top_nav_btn.clone(),
                s.bottom_nav_btn.clone(),
            )
        };

        // Click outside cancels switcher without changing focus.
        {
            let d = Rc::clone(ui);
            backdrop.connect_button_press_event(move |_, _| {
                if let Ok(mut state) = d.try_borrow_mut() {
                    state.cancel_and_hide();
                }
                glib::Propagation::Stop
            });
        }

        // Top & bottom overflow arrow buttons: left-click pages up/down, right-click cancels,
        // mouse wheel scrolls the vertical list.
        for (btn, dir_sign) in [(&top_nav_btn, -1.0_f64), (&bottom_nav_btn, 1.0_f64)] {
            let d_click = Rc::clone(ui);
            btn.connect_clicked(move |_| {
                if let Ok(state) = d_click.try_borrow() {
                    let step = state.page_step_px() * dir_sign;
                    state.scroll_by(step);
                }
            });

            let d_rclick = Rc::clone(ui);
            btn.connect_button_press_event(move |_, ev| {
                if ev.button() == 3 {
                    if let Ok(mut state) = d_rclick.try_borrow_mut() {
                        state.cancel_and_hide();
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });

            let d_scroll = Rc::clone(ui);
            btn.connect_scroll_event(move |_, ev| {
                if let Ok(mut state) = d_scroll.try_borrow_mut() {
                    return state.handle_scroll(ev);
                }
                glib::Propagation::Stop
            });
        }

        // Sync top/bottom arrow counts & gradient fade live as vertical scroll changes.
        let vadj = scroll.vadjustment();
        {
            let d_adj = Rc::clone(ui);
            vadj.connect_value_changed(move |_| {
                if let Ok(state) = d_adj.try_borrow() {
                    state.update_scroll_indicators();
                }
            });
        }
        {
            let d_adj = Rc::clone(ui);
            vadj.connect_changed(move |_| {
                if let Ok(state) = d_adj.try_borrow() {
                    state.update_scroll_indicators_inner(false);
                }
            });
        }

        // Right-click anywhere cancels without switching.
        {
            let d = Rc::clone(ui);
            window.connect_button_press_event(move |_, ev| {
                if ev.button() == 3 {
                    if let Ok(mut state) = d.try_borrow_mut() {
                        state.cancel_and_hide();
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        {
            let d = Rc::clone(ui);
            scroll.connect_button_press_event(move |_, ev| {
                if ev.button() == 3 {
                    if let Ok(mut state) = d.try_borrow_mut() {
                        state.cancel_and_hide();
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }

        // Scroll outside the switcher window steps selection like Tab / Shift+Tab;
        // scroll inside scrolls the viewport when a scrollbar is active, or steps
        // selection when all windows fit without a scrollbar.
        {
            let d = Rc::clone(ui);
            backdrop.connect_scroll_event(move |_, ev| {
                if let Ok(mut state) = d.try_borrow_mut() {
                    return state.handle_selection_scroll(ev);
                }
                glib::Propagation::Stop
            });
        }
        {
            let d = Rc::clone(ui);
            window.connect_scroll_event(move |_, ev| {
                if let Ok(mut state) = d.try_borrow_mut() {
                    return state.handle_scroll(ev);
                }
                glib::Propagation::Stop
            });
        }
        {
            let d = Rc::clone(ui);
            scroll.connect_scroll_event(move |_, ev| {
                if let Ok(mut state) = d.try_borrow_mut() {
                    return state.handle_scroll(ev);
                }
                glib::Propagation::Stop
            });
        }

        // Prevent window close from killing resident daemon.
        {
            let d = Rc::clone(ui);
            window.connect_delete_event(move |_, _| {
                if let Ok(mut state) = d.try_borrow_mut() {
                    state.cancel_and_hide();
                }
                glib::Propagation::Stop
            });
        }

        // Keyboard navigation while overlay has exclusive keyboard focus.
        {
            let d = Rc::clone(ui);
            window.connect_key_press_event(move |_, ev| {
                let key = ev.keyval();
                let mods = ev.state();

                if let Ok(mut state) = d.try_borrow_mut() {
                    return state.handle_key_press(key, mods);
                }
                glib::Propagation::Proceed
            });
        }

        // Backup Alt release commit detection via GTK in addition to wl_keyboard listener.
        {
            let d = Rc::clone(ui);
            window.connect_key_release_event(move |_, ev| {
                let key = ev.keyval();
                let is_alt = matches!(
                    key,
                    keys::Alt_L
                        | keys::Alt_R
                        | keys::Meta_L
                        | keys::Meta_R
                        | keys::ISO_Level3_Shift
                );
                if is_alt {
                    if let Ok(mut state) = d.try_borrow_mut() {
                        if state.visible
                            && state.session.as_ref().map(|s| s.hold_mode).unwrap_or(false)
                        {
                            state.commit_and_hide();
                            return glib::Propagation::Stop;
                        }
                    }
                }
                glib::Propagation::Proceed
            });
        }

        // Cancel cleanly if focus leaves unexpectedly after initial map grace period.
        {
            let d = Rc::clone(ui);
            window.connect_focus_out_event(move |_, _| {
                if let Ok(mut state) = d.try_borrow_mut() {
                    if state.visible {
                        let within_grace = state
                            .opened_at
                            .map(|t| t.elapsed() < Duration::from_millis(80))
                            .unwrap_or(false);
                        if !within_grace {
                            state.cancel_and_hide();
                        }
                    }
                }
                glib::Propagation::Proceed
            });
        }
    }

    fn handle_key_press(&mut self, key: Key, mods: ModifierType) -> glib::Propagation {
        if !self.visible {
            return glib::Propagation::Proceed;
        }
        let Some(action) = map_vertical_key(key, mods) else {
            return glib::Propagation::Proceed;
        };
        match action {
            VerticalKeyAction::Cancel => self.cancel_and_hide(),
            VerticalKeyAction::Commit => self.commit_and_hide(),
            VerticalKeyAction::Step(dir) => {
                if matches!(key, keys::Tab | keys::KP_Tab | keys::ISO_Left_Tab)
                    && mods.contains(ModifierType::MOD1_MASK)
                {
                    if let Some(ref mut sess) = self.session {
                        sess.hold_mode = true;
                    }
                }
                self.step_selection(dir);
            }
            VerticalKeyAction::SelectFirst => {
                if let Some(ref mut sess) = self.session {
                    sess.select_first();
                }
                self.sync_selection_ui();
            }
            VerticalKeyAction::SelectLast => {
                if let Some(ref mut sess) = self.session {
                    sess.select_last();
                }
                self.sync_selection_ui();
            }
            VerticalKeyAction::SwitchToScale { all_workspaces } => {
                self.switch_to_scale(all_workspaces);
            }
            VerticalKeyAction::SwitchToExpo => self.switch_to_expo(),
        }
        glib::Propagation::Stop
    }

    fn sync_nav_buttons(&self, viewport_width: i32, needs_scroll: bool) {
        let margin_end = if needs_scroll { 12 } else { 0 };
        self.top_nav_btn.set_margin_end(margin_end);
        self.bottom_nav_btn.set_margin_end(margin_end);
        self.top_nav_btn.set_size_request(viewport_width, -1);
        self.bottom_nav_btn.set_size_request(viewport_width, -1);
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn is_hold_mode(&self) -> bool {
        self.session.as_ref().map(|s| s.hold_mode).unwrap_or(false)
    }

    pub fn handle_fallback_key(&mut self, action: FallbackKeyAction) {
        if !self.visible {
            return;
        }
        match action {
            FallbackKeyAction::AltReleased => self.on_alt_released(),
            FallbackKeyAction::Cancel => self.cancel_and_hide(),
            FallbackKeyAction::Commit => self.commit_and_hide(),
            FallbackKeyAction::Step(dir) => self.step_selection(dir),
            FallbackKeyAction::SelectFirst => {
                if let Some(ref mut sess) = self.session {
                    sess.select_first();
                }
                self.sync_selection_ui();
            }
            FallbackKeyAction::SelectLast => {
                if let Some(ref mut sess) = self.session {
                    sess.select_last();
                }
                self.sync_selection_ui();
            }
            FallbackKeyAction::SwitchToScale { all_workspaces } => {
                self.switch_to_scale(all_workspaces);
            }
            FallbackKeyAction::SwitchToExpo => self.switch_to_expo(),
        }
    }

    pub fn status_counts(&self) -> (Option<usize>, Option<usize>) {
        (
            self.session.as_ref().map(|s| s.windows.len()),
            self.session.as_ref().map(|s| s.selected),
        )
    }

    pub fn step_active(&mut self, direction: StepDirection, hold_mode: bool) -> (usize, usize) {
        if let Some(ref mut sess) = self.session {
            if hold_mode {
                sess.hold_mode = true;
            }
            sess.step(direction);
        }
        self.sync_selection_ui();
        self.session
            .as_ref()
            .map(|s| (s.windows.len(), s.selected))
            .unwrap_or((0, 0))
    }

    pub fn apply_reload(&mut self, config: SwitcherConfig, theme_mode: ThemeMode) {
        self.config = config;
        self.theme_mode = theme_mode;
        if !self.collapsing.is_empty() {
            self.finish_collapses();
        }
        self.sync_row_margins();
        if self.visible {
            for row in &self.rows {
                row.preview_area.queue_draw();
                row.title_area.queue_draw();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn present_session(
        ui_rc: &Rc<RefCell<Self>>,
        session: SwitcherSession,
        config: SwitcherConfig,
        theme_mode: ThemeMode,
        icon_index: &DesktopIconIndex,
        icon_cache: &mut IconCache,
        monitor_width: i32,
        monitor_height: i32,
        drag_passthrough: bool,
    ) {
        let mut this = ui_rc.borrow_mut();
        this.config = config;
        this.theme_mode = theme_mode;
        this.monitor_width = monitor_width;
        this.monitor_height = monitor_height;

        capture::stop_all_captures();
        capture::bind_windows(&session.windows);

        let layout = compute_vertical_layout(
            &session.windows,
            monitor_width,
            monitor_height,
            &this.config,
        );
        this.rebuild_rows(ui_rc, &session, &layout, icon_index, icon_cache);

        // Capture targets computed now; actual `start_capture()` calls run in the
        // post-present idle tick so cached thumbnails paint on frame 1 without
        // delaying initial layer-shell presentation.
        let scale_factor = this.window.scale_factor().max(1);
        let interval_ms = this.config.capture_interval_ms();
        let capture_targets: Vec<(i64, i32)> = if capture::capture_available() {
            session
                .windows
                .iter()
                .zip(layout.rows.iter())
                .map(|(win, row_geo)| (win.id, row_geo.preview_size * 2 * scale_factor))
                .collect()
        } else {
            Vec::new()
        };

        let needs_scroll = layout.needs_scroll;
        let frame_ctx = this.frame.style_context();
        if needs_scroll {
            frame_ctx.add_class("scrolling");
        } else {
            frame_ctx.remove_class("scrolling");
        }

        // When scrolling, the outer frame drops its 12px right padding so the standard
        // 14px vertical scrollbar (5px left / 4px thumb / 5px right) sits centered
        // between the list right edge and the window border while keeping total panel width fixed.
        let scroll_width = if needs_scroll {
            layout.viewport_width + 12
        } else {
            layout.viewport_width
        };
        this.scroll
            .set_size_request(scroll_width, layout.viewport_height);
        this.last_scroll_size = Some((scroll_width, layout.viewport_height));
        this.scroll.set_policy(
            PolicyType::Never,
            if needs_scroll {
                PolicyType::Automatic
            } else {
                PolicyType::Never
            },
        );
        this.sync_nav_buttons(layout.viewport_width, needs_scroll);
        if needs_scroll {
            this.top_nav_btn.show();
            this.bottom_nav_btn.show();
        } else {
            this.top_nav_btn.hide();
            this.bottom_nav_btn.hide();
        }

        let initial_scroll = if needs_scroll {
            scroll_offset_for_row(&layout, session.selected)
        } else {
            0.0
        };
        let content_h = f64::from(layout.content_height);
        let viewport_h = f64::from(layout.viewport_height);

        this.open_seq = this.open_seq.wrapping_add(1);
        let open_seq = this.open_seq;

        this.session = Some(session);
        this.layout = Some(layout);
        this.hovered_view_id = None;
        this.visible = true;
        this.drag_passthrough = drag_passthrough;
        this.outside_scroll_accum.reset();
        this.opened_at = Some(Instant::now());

        let vadj = this.scroll.vadjustment();
        if needs_scroll {
            vadj.configure(
                initial_scroll,
                0.0,
                content_h,
                92.0,
                viewport_h * 0.65,
                viewport_h,
            );
        } else {
            vadj.set_value(0.0);
        }

        if layer_shell::is_supported() {
            layer_shell::set_monitor(&this.backdrop, None);
            layer_shell::set_monitor(&this.window, None);
            layer_shell::set_keyboard_mode(&this.window, KeyboardMode::Exclusive);
        }

        this.sync_selection_styles();
        this.update_scroll_indicators_inner(false);

        set_window_input_passthrough(&this.window, drag_passthrough);
        if drag_passthrough {
            capture::hide_backdrop();
            this.backdrop.hide();
            this.using_native_backdrop = false;
        } else if capture::show_backdrop() {
            this.backdrop.hide();
            this.using_native_backdrop = true;
        } else {
            this.using_native_backdrop = false;
            this.backdrop.show();
        }
        this.window.resize(1, 1);
        this.window.show();
        this.window.present();
        set_window_input_passthrough(&this.window, drag_passthrough);
        capture::set_watched_window(&this.window);
        if let Some(disp) = Display::default() {
            disp.flush();
        }

        // Start live preview capture after GTK commits the initial frame, and only
        // adjust scroll / indicators if actual widget allocation differed from layout.
        let d_post = Rc::downgrade(ui_rc);
        glib::idle_add_local_once(move || {
            if let Some(d) = d_post.upgrade() {
                if let Ok(state) = d.try_borrow() {
                    if state.visible && state.open_seq == open_seq {
                        let vadj = state.scroll.vadjustment();
                        let before = vadj.value();
                        state.scroll_selected_into_view();
                        let moved = (vadj.value() - before).abs() > 0.5;
                        state.update_scroll_indicators_inner(moved);
                        for (view_id, capture_max) in capture_targets {
                            capture::start_capture(view_id, capture_max, capture_max, interval_ms);
                        }
                    }
                }
            }
        });
    }

    fn page_step_px(&self) -> f64 {
        if let Some(ref layout) = self.layout {
            let row_step = f64::from(
                layout
                    .rows
                    .first()
                    .map(|r| r.row_height)
                    .unwrap_or(self.config.vertical_icon_size_px + 14)
                    + self.config.vertical_row_spacing_px,
            );
            (f64::from(layout.viewport_height) * 0.65).max(row_step)
        } else {
            240.0
        }
    }

    fn scroll_by(&self, delta_px: f64) {
        if !self.visible || delta_px.abs() <= 0.01 {
            return;
        }
        let vadj = self.scroll.vadjustment();
        let max_val = (vadj.upper() - vadj.page_size()).max(vadj.lower());
        let next = (vadj.value() + delta_px).clamp(vadj.lower(), max_val);
        vadj.set_value(next);
        self.update_scroll_indicators();
    }

    fn has_active_scrollbar(&self) -> bool {
        self.layout
            .as_ref()
            .map(|l| l.needs_scroll)
            .unwrap_or(false)
    }

    fn handle_scroll(&mut self, ev: &EventScroll) -> glib::Propagation {
        if !self.visible {
            return glib::Propagation::Proceed;
        }
        if !self.has_active_scrollbar() {
            return self.handle_selection_scroll(ev);
        }
        let delta_px = match ev.direction() {
            ScrollDirection::Up | ScrollDirection::Left => -92.0,
            ScrollDirection::Down | ScrollDirection::Right => 92.0,
            ScrollDirection::Smooth => {
                let (dx, dy) = ev.delta();
                let axis = if dy.abs() > 0.001 { dy } else { dx };
                axis * 72.0
            }
            _ => 0.0,
        };
        self.scroll_by(delta_px);
        glib::Propagation::Stop
    }

    pub fn handle_backdrop_scroll(
        &mut self,
        dx: f64,
        dy: f64,
        discrete_x: i32,
        discrete_y: i32,
        is_stop: bool,
    ) {
        if !self.visible {
            return;
        }
        let discrete = if discrete_y != 0 {
            discrete_y
        } else {
            discrete_x
        };
        if discrete != 0 {
            let dir = if discrete > 0 {
                StepDirection::Next
            } else {
                StepDirection::Prev
            };
            for _ in 0..discrete.unsigned_abs() {
                if let Some(step_dir) = self.outside_scroll_accum.push_discrete(dir, false) {
                    self.step_selection(step_dir);
                }
            }
            return;
        }
        if let Some((dir, steps)) = self.outside_scroll_accum.push_smooth(dx, dy, is_stop) {
            for _ in 0..steps {
                self.step_selection(dir);
            }
        }
    }

    fn handle_selection_scroll(&mut self, ev: &EventScroll) -> glib::Propagation {
        if !self.visible {
            return glib::Propagation::Proceed;
        }
        let is_emulated = is_emulated_scroll_event(ev);
        match ev.direction() {
            ScrollDirection::Up | ScrollDirection::Left => {
                if let Some(dir) = self
                    .outside_scroll_accum
                    .push_discrete(StepDirection::Prev, is_emulated)
                {
                    self.step_selection(dir);
                }
            }
            ScrollDirection::Down | ScrollDirection::Right => {
                if let Some(dir) = self
                    .outside_scroll_accum
                    .push_discrete(StepDirection::Next, is_emulated)
                {
                    self.step_selection(dir);
                }
            }
            ScrollDirection::Smooth => {
                let (dx, dy) = ev.delta();
                let is_stop = ev.is_scroll_stop_event();
                if let Some((dir, steps)) = self.outside_scroll_accum.push_smooth(dx, dy, is_stop) {
                    for _ in 0..steps {
                        self.step_selection(dir);
                    }
                }
            }
            _ => {}
        }
        glib::Propagation::Stop
    }

    fn sync_row_margins(&self) {
        let spacing = self.config.vertical_row_spacing_px;
        for (idx, row) in self.rows.iter().enumerate() {
            row.event_box
                .set_margin_top(if idx == 0 { 0 } else { spacing });
        }
    }

    fn rebuild_rows(
        &mut self,
        ui_rc: &Rc<RefCell<Self>>,
        session: &SwitcherSession,
        layout: &VerticalListLayout,
        icon_index: &DesktopIconIndex,
        icon_cache: &mut IconCache,
    ) {
        self.cancel_collapses(true);
        for child in self.list_box.children() {
            self.list_box.remove(&child);
        }
        self.rows.clear();
        self.list_box.set_spacing(0);

        let icon_theme = IconTheme::default();
        let is_light = self.theme_mode == ThemeMode::Light;

        for (idx, (win, row_geo)) in session.windows.iter().zip(layout.rows.iter()).enumerate() {
            let is_selected = idx == session.selected;
            let a11y_name = window_accessible_name(win);

            // InputOnly overlay above children so DrawingAreas never swallow hover, click, or scroll.
            let event_box = EventBox::new();
            event_box.set_visible_window(false);
            event_box.set_above_child(true);
            event_box.set_hexpand(true);
            event_box.set_halign(Align::Fill);
            event_box.add_events(
                EventMask::BUTTON_PRESS_MASK
                    | EventMask::ENTER_NOTIFY_MASK
                    | EventMask::LEAVE_NOTIFY_MASK
                    | EventMask::SCROLL_MASK
                    | EventMask::SMOOTH_SCROLL_MASK,
            );
            if let Some(accessible) = event_box.accessible() {
                accessible.set_name(&a11y_name);
            }

            let row_box = GtkBox::new(Orientation::Horizontal, 0);
            row_box.set_hexpand(true);
            row_box.set_halign(Align::Fill);
            row_box.set_valign(Align::Center);
            row_box.style_context().add_class("kanso-vswitcher-row");
            // Keep initial realization and :backdrop->focus transitions snap-instant;
            // pointer hover restores the normal 120ms fade via set_item_hovered().
            row_box.style_context().add_class("instant-selection");
            if is_selected {
                row_box.style_context().add_class("selected");
            }
            if win.minimized {
                row_box.style_context().add_class("minimized");
            }
            if let Some(accessible) = row_box.accessible() {
                accessible.set_name(&a11y_name);
            }

            let preview_size = row_geo.preview_size;
            let icon_size = row_geo.icon_size;
            let corner_radius = f64::from(
                self.config
                    .preview_corner_radius_px
                    .clamp(0, preview_size / 2),
            );

            // 1. Left: resolved app icon (2x classic horizontal icon size = 72x72px), served from memory cache.
            let icon_pb =
                icon_cache.pixbuf_for_app(&win.app_id, icon_index, icon_theme.as_ref(), icon_size);
            let icon_image = match icon_pb {
                Some(ref pb) => Image::from_pixbuf(Some(pb)),
                None => {
                    let img =
                        Image::from_icon_name(Some("application-x-executable"), IconSize::Dialog);
                    img.set_pixel_size(icon_size);
                    img
                }
            };
            icon_image.set_size_request(icon_size, icon_size);
            icon_image.set_halign(Align::Start);
            icon_image.set_valign(Align::Center);
            icon_image.style_context().add_class("kanso-vswitcher-icon");

            // 2. Middle: live rounded-corner window preview (exact size of the icon).
            let preview_area = DrawingArea::new();
            preview_area.set_size_request(preview_size, preview_size);
            preview_area.set_margin_start(12);
            preview_area.set_halign(Align::Start);
            preview_area.set_valign(Align::Center);

            let view_id = win.id;
            let is_minimized = win.minimized;
            preview_area.connect_draw(move |area, cr| {
                draw_square_preview(area, cr, view_id, corner_radius, is_light, is_minimized);
                glib::Propagation::Stop
            });

            // 3. Right: start-aligned window title rendered on a locked primary-font baseline
            // so tall Unicode glyphs / emojis never shift row heights or clip regular text.
            let sanitized_title = win.display_title().replace(['\r', '\n', '\t'], " ");
            let title_area = DrawingArea::new();
            title_area.set_size_request(1, icon_size);
            title_area.set_margin_start(14);
            title_area.set_hexpand(true);
            title_area.set_halign(Align::Fill);
            title_area.set_valign(Align::Center);
            title_area.style_context().add_class("kanso-subtitle");
            title_area
                .style_context()
                .add_class("kanso-vswitcher-title");
            title_area.connect_draw(move |area, cr| {
                draw_left_aligned_title(area, cr, &sanitized_title);
                glib::Propagation::Stop
            });

            row_box.pack_start(&icon_image, false, false, 0);
            row_box.pack_start(&preview_area, false, false, 0);
            row_box.pack_start(&title_area, true, true, 0);
            event_box.add(&row_box);

            // Mouse hovering rules matching the horizontal switcher:
            // subtle flat hover highlight alongside keyboard selection;
            // hovering does NOT alter `session.selected`.
            {
                let row_enter = row_box.clone();
                let d_enter = Rc::clone(ui_rc);
                event_box.connect_enter_notify_event(move |_, ev| {
                    if ev.detail() != NotifyType::Inferior {
                        set_event_window_pointer(ev.window().as_ref(), true);
                        set_item_hovered(&row_enter, true);
                        if let Ok(mut state) = d_enter.try_borrow_mut() {
                            state.hovered_view_id = Some(view_id);
                        }
                    }
                    glib::Propagation::Proceed
                });
            }
            {
                let row_leave = row_box.clone();
                let d_leave = Rc::clone(ui_rc);
                event_box.connect_leave_notify_event(move |_, ev| {
                    if ev.detail() != NotifyType::Inferior {
                        set_event_window_pointer(ev.window().as_ref(), false);
                        set_item_hovered(&row_leave, false);
                        if let Ok(mut state) = d_leave.try_borrow_mut() {
                            if state.hovered_view_id == Some(view_id) {
                                state.hovered_view_id = None;
                            }
                        }
                    }
                    glib::Propagation::Proceed
                });
            }

            // Forward scroll events over rows directly to the vertical list.
            {
                let d_scroll = Rc::clone(ui_rc);
                event_box.connect_scroll_event(move |_, ev| {
                    if let Ok(mut state) = d_scroll.try_borrow_mut() {
                        return state.handle_scroll(ev);
                    }
                    glib::Propagation::Stop
                });
            }

            // Left-click activates the clicked window; middle-click closes it;
            // right-click cancels without switching.
            let d_click = Rc::clone(ui_rc);
            event_box.connect_button_press_event(move |_, ev| match ev.button() {
                1 => {
                    if let Ok(mut state) = d_click.try_borrow_mut() {
                        if let Some(ref mut sess) = state.session {
                            sess.select_by_id(view_id);
                        }
                        state.commit_and_hide();
                    }
                    glib::Propagation::Stop
                }
                2 => {
                    let d_close = Rc::downgrade(&d_click);
                    glib::idle_add_local_once(move || {
                        if let Some(d) = d_close.upgrade() {
                            VerticalSwitcher::close_window_by_id(&d, view_id);
                        }
                    });
                    glib::Propagation::Stop
                }
                3 => {
                    if let Ok(mut state) = d_click.try_borrow_mut() {
                        state.cancel_and_hide();
                    }
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            });

            event_box.set_margin_top(if idx == 0 {
                0
            } else {
                self.config.vertical_row_spacing_px
            });
            event_box.show_all();
            self.list_box.pack_start(&event_box, false, false, 0);
            self.rows.push(RowWidgets {
                view_id: win.id,
                event_box,
                row_box,
                preview_area,
                title_area,
            });
        }
    }

    fn step_selection(&mut self, dir: StepDirection) {
        if let Some(ref mut sess) = self.session {
            sess.step(dir);
        }
        self.sync_selection_ui();
    }

    fn scroll_selected_into_view(&self) {
        let Some(ref sess) = self.session else {
            return;
        };
        let sel = sess.selected;
        let vadj = self.scroll.vadjustment();
        let lower = vadj.lower();
        let page = vadj.page_size();
        let max_scroll = (vadj.upper() - page).max(lower);

        if max_scroll > lower {
            let target_y = if let Some(row) = self.rows.get(sel) {
                let alloc = row.event_box.allocation();
                if alloc.height() > 0 && page > 0.0 {
                    let row_top = f64::from(alloc.y());
                    let row_bottom = row_top + f64::from(alloc.height());
                    let row_center = (row_top + row_bottom) * 0.5;
                    if sel == 0 {
                        lower
                    } else if sel + 1 >= self.rows.len() {
                        max_scroll
                    } else {
                        (row_center - page * 0.5).clamp(lower, max_scroll)
                    }
                } else if let Some(ref layout) = self.layout {
                    scroll_offset_for_row(layout, sel).clamp(lower, max_scroll)
                } else {
                    lower
                }
            } else {
                lower
            };
            vadj.set_value(target_y);
        } else if let Some(ref layout) = self.layout {
            if layout.needs_scroll {
                vadj.set_value(scroll_offset_for_row(layout, sel));
            }
        }
    }

    fn sync_selection_styles(&self) {
        let Some(ref sess) = self.session else {
            return;
        };
        let sel = sess.selected;
        if let Some(window) = sess.selected_window() {
            capture::selection_changed(window.id);
        }

        for (idx, row) in self.rows.iter().enumerate() {
            set_item_selected(&row.row_box, idx == sel);
        }
    }

    fn sync_selection_ui(&self) {
        self.sync_selection_styles();
        // Updating overflow fades invalidates the entire viewport. When only
        // selection moves, GTK can repaint just the two affected items.
        let adjustment = self.scroll.vadjustment();
        let before = adjustment.value();
        self.scroll_selected_into_view();
        if adjustment.value() != before {
            self.update_scroll_indicators();
        }
        flush_window_paint(&self.window);
    }

    fn cancel_collapses(&mut self, remove_widgets: bool) {
        if let Some(tick_id) = self.collapse_tick_id.take() {
            tick_id.remove();
        }
        if let Some(watchdog) = self.collapse_watchdog.take() {
            watchdog.remove();
        }
        if remove_widgets {
            for item in self.collapsing.drain(..) {
                self.list_box.remove(&item.area);
            }
        } else {
            self.collapsing.clear();
        }
    }

    fn apply_collapse_layout(&mut self) {
        let Some(ref layout) = self.layout else {
            return;
        };
        let needs_scroll = layout.needs_scroll;
        let scroll_width = if needs_scroll {
            layout.viewport_width + 12
        } else {
            layout.viewport_width
        };

        let collapsing_extra: i32 = self.collapsing.iter().map(|c| c.current_slot_px).sum();
        let target_vp_h = if needs_scroll {
            layout.viewport_height
        } else {
            let row_h = layout
                .rows
                .first()
                .map(|r| r.row_height)
                .unwrap_or(self.config.vertical_icon_size_px + VERTICAL_ROW_PADDING_Y_PX);
            let max_no_scroll_vp_h =
                (layout.max_panel_height - VERTICAL_FRAME_CHROME_Y_NO_SCROLL_PX).max(row_h);
            animated_viewport_extent(
                layout.content_height,
                collapsing_extra,
                row_h,
                max_no_scroll_vp_h,
            )
        };

        let target_size = (scroll_width, target_vp_h);
        if self.last_scroll_size != Some(target_size) {
            self.scroll.set_size_request(scroll_width, target_vp_h);
            self.last_scroll_size = Some(target_size);
            if !needs_scroll {
                self.window.resize(1, 1);
            }
        }
    }

    fn clamp_scroll_and_indicators(&self) {
        let vadj = self.scroll.vadjustment();
        let needs_scroll = self
            .layout
            .as_ref()
            .map(|l| l.needs_scroll)
            .unwrap_or(false);
        if !needs_scroll && self.collapsing.is_empty() {
            if (vadj.value() - vadj.lower()).abs() > 0.5 {
                vadj.set_value(vadj.lower());
            }
        } else {
            let max_scroll = (vadj.upper() - vadj.page_size()).max(vadj.lower());
            if vadj.value() > max_scroll {
                vadj.set_value(max_scroll);
            }
        }
        self.update_scroll_indicators();
        if let Some(vp) = self.scroll.child() {
            vp.queue_draw();
        }
    }

    fn finish_collapses(&mut self) {
        self.cancel_collapses(true);
        if !self.visible {
            return;
        }
        let needs_scroll = self
            .layout
            .as_ref()
            .map(|l| l.needs_scroll)
            .unwrap_or(false);
        self.scroll.set_policy(
            PolicyType::Never,
            if needs_scroll {
                PolicyType::Automatic
            } else {
                PolicyType::Never
            },
        );
        self.last_scroll_size = None;
        self.apply_collapse_layout();
        self.scroll.queue_resize();
        if !needs_scroll {
            self.window.resize(1, 1);
        }
        self.clamp_scroll_and_indicators();

        let d_post = self.self_weak.clone();
        glib::idle_add_local_once(move || {
            if let Some(d) = d_post.upgrade() {
                if let Ok(state) = d.try_borrow() {
                    if state.visible {
                        state.clamp_scroll_and_indicators();
                    }
                }
            }
        });
    }

    fn step_collapses(&mut self) -> glib::ControlFlow {
        if !self.visible || self.collapsing.is_empty() {
            self.collapse_tick_id = None;
            if let Some(watchdog) = self.collapse_watchdog.take() {
                watchdog.remove();
            }
            return glib::ControlFlow::Break;
        }
        if !animations_enabled(&self.window) {
            self.collapse_tick_id = None;
            self.finish_collapses();
            return glib::ControlFlow::Break;
        }

        let dur = CLOSE_COLLAPSE_DURATION.as_secs_f64().max(0.001);
        let mut finished_indices = Vec::new();

        for (idx, item) in self.collapsing.iter_mut().enumerate() {
            let t = (item.started_at.elapsed().as_secs_f64() / dur).clamp(0.0, 1.0);
            let sample = sample_close_collapse(item.full_slot_px, item.item_offset_px, t);
            if sample.finished {
                item.current_slot_px = 0;
                item.opacity.set(0.0);
                finished_indices.push(idx);
            } else {
                if item.current_slot_px != sample.slot_px {
                    item.current_slot_px = sample.slot_px;
                    item.area.set_size_request(1, sample.slot_px.max(1));
                }
                item.opacity.set(sample.opacity);
                item.area.queue_draw();
            }
        }

        for idx in finished_indices.into_iter().rev() {
            let item = self.collapsing.remove(idx);
            self.list_box.remove(&item.area);
        }

        if self.collapsing.is_empty() {
            // Returning `Break` removes the tick callback automatically; clear
            // `collapse_tick_id` first so `finish_collapses()` does not remove it twice.
            self.collapse_tick_id = None;
            self.finish_collapses();
            return glib::ControlFlow::Break;
        }

        self.apply_collapse_layout();
        self.clamp_scroll_and_indicators();
        glib::ControlFlow::Continue
    }

    fn ensure_collapse_animation(&mut self) {
        if self.collapsing.is_empty() {
            return;
        }
        if !animations_enabled(&self.window) {
            self.finish_collapses();
            return;
        }
        if self.collapse_tick_id.is_none() {
            let weak = self.self_weak.clone();
            let tick_id = self.window.add_tick_callback(move |_, _| {
                if let Some(d) = weak.upgrade() {
                    if let Ok(mut state) = d.try_borrow_mut() {
                        return state.step_collapses();
                    }
                }
                glib::ControlFlow::Break
            });
            self.collapse_tick_id = Some(tick_id);
        }

        if let Some(watchdog) = self.collapse_watchdog.take() {
            watchdog.remove();
        }
        let weak_wd = self.self_weak.clone();
        self.collapse_watchdog = Some(glib::timeout_add_local_once(
            CLOSE_COLLAPSE_DURATION + CLOSE_COLLAPSE_WATCHDOG_SLACK,
            move || {
                if let Some(d) = weak_wd.upgrade() {
                    if let Ok(mut state) = d.try_borrow_mut() {
                        state.collapse_watchdog = None;
                        if !state.collapsing.is_empty() {
                            state.finish_collapses();
                        }
                    }
                }
            },
        ));
    }

    fn close_window_by_id(ui_rc: &Rc<RefCell<Self>>, view_id: i64) {
        let (paths, wf_ipc) = {
            let this = ui_rc.borrow();
            if !this.visible {
                return;
            }
            let exists = this
                .session
                .as_ref()
                .and_then(|s| s.index_of(view_id))
                .is_some();
            if !exists {
                return;
            }
            (this.paths.clone(), Rc::clone(&this.wf_ipc))
        };

        if let Err(err) = wf_ipc.borrow_mut().close_window(&paths, view_id) {
            eprintln!("[kanso-switcher] {err}");
            return;
        }

        Self::apply_closed_window(ui_rc, view_id);
    }

    fn apply_closed_window(ui_rc: &Rc<RefCell<Self>>, view_id: i64) {
        let mut this = ui_rc.borrow_mut();
        if !this.visible {
            capture::stop_capture(view_id);
            return;
        }

        let will_be_empty = this
            .session
            .as_ref()
            .map(|s| s.windows.len() <= 1 && s.index_of(view_id).is_some())
            .unwrap_or(true);
        if will_be_empty {
            capture::stop_capture(view_id);
            if let Some(ref mut sess) = this.session {
                sess.remove_by_id(view_id);
            }
            this.hide_surfaces();
            return;
        }

        let animate_collapse = animations_enabled(&this.window);

        // Snapshot the closing row *without* selection/hover highlight and *before*
        // stopping live capture so its latest thumbnail stays crisp while fading out.
        let pos = this.rows.iter().position(|r| r.view_id == view_id);
        let snapshot = if animate_collapse {
            pos.and_then(|idx| {
                let row = &this.rows[idx];
                let ctx = row.row_box.style_context();
                ctx.remove_class("selected");
                ctx.remove_class("hovered");
                let scale = this.window.scale_factor().max(1);
                snapshot_widget(&row.row_box, scale)
            })
        } else {
            None
        };

        capture::stop_capture(view_id);

        let removed = this
            .session
            .as_mut()
            .and_then(|s| s.remove_by_id(view_id))
            .is_some();
        if !removed {
            return;
        }

        if let Some(idx) = pos {
            let row = this.rows.remove(idx);
            let box_idx = this
                .list_box
                .children()
                .iter()
                .position(|c| c == row.event_box.upcast_ref::<gtk::Widget>());
            this.list_box.remove(&row.event_box);

            let spacing = this.config.vertical_row_spacing_px;
            let item_offset_px = if idx == 0 {
                if let Some(new_first) = this.rows.first() {
                    new_first.event_box.set_margin_top(0);
                }
                0.0
            } else {
                f64::from(spacing)
            };

            if let Some((surface, _snap_w, snap_h)) = snapshot {
                let full_slot_px = snap_h + spacing;
                let opacity = Rc::new(Cell::new(1.0_f64));
                let collapse_area = DrawingArea::new();
                collapse_area.set_hexpand(true);
                collapse_area.set_halign(Align::Fill);
                collapse_area.set_valign(Align::Fill);
                collapse_area.set_size_request(1, full_slot_px.max(1));
                collapse_area.add_events(
                    EventMask::BUTTON_PRESS_MASK
                        | EventMask::SCROLL_MASK
                        | EventMask::SMOOTH_SCROLL_MASK,
                );
                {
                    let d_ev = Rc::clone(ui_rc);
                    collapse_area.connect_button_press_event(move |_, ev| {
                        if ev.button() == 3 {
                            if let Ok(mut state) = d_ev.try_borrow_mut() {
                                state.cancel_and_hide();
                            }
                        }
                        glib::Propagation::Stop
                    });
                }
                {
                    let d_scroll = Rc::clone(ui_rc);
                    collapse_area.connect_scroll_event(move |_, ev| {
                        if let Ok(mut state) = d_scroll.try_borrow_mut() {
                            return state.handle_scroll(ev);
                        }
                        glib::Propagation::Stop
                    });
                }
                {
                    let alpha_rc = Rc::clone(&opacity);
                    let full_f = f64::from(full_slot_px);
                    collapse_area.connect_draw(move |area, cr| {
                        let alpha = alpha_rc.get();
                        let aw = f64::from(area.allocated_width());
                        let ah = f64::from(area.allocated_height());
                        if alpha <= 0.001 || aw <= 0.5 || ah <= 0.5 {
                            return glib::Propagation::Stop;
                        }
                        let draw_y = collapse_content_offset(full_f, ah, item_offset_px);
                        cr.save().ok();
                        cr.rectangle(0.0, 0.0, aw, ah);
                        cr.clip();
                        let _ = cr.set_source_surface(&surface, 0.0, draw_y);
                        let _ = cr.paint_with_alpha(alpha);
                        cr.restore().ok();
                        glib::Propagation::Stop
                    });
                }

                this.list_box.pack_start(&collapse_area, false, false, 0);
                if let Some(child_idx) = box_idx {
                    this.list_box
                        .reorder_child(&collapse_area, child_idx as i32);
                }
                collapse_area.show();
                this.collapsing.push(CollapsingRow {
                    area: collapse_area,
                    full_slot_px,
                    current_slot_px: full_slot_px,
                    item_offset_px,
                    opacity,
                    started_at: Instant::now(),
                });
            }
        }
        if this.hovered_view_id == Some(view_id) {
            this.hovered_view_id = None;
        }

        let prev_needs_scroll = this
            .layout
            .as_ref()
            .map(|l| l.needs_scroll)
            .unwrap_or(false);
        let new_layout = {
            let sess = this.session.as_ref().expect("non-empty session");
            compute_vertical_layout(
                &sess.windows,
                this.monitor_width,
                this.monitor_height,
                &this.config,
            )
        };

        let needs_scroll = new_layout.needs_scroll;
        let animating = animate_collapse && !this.collapsing.is_empty();
        let frame_ctx = this.frame.style_context();
        if needs_scroll {
            frame_ctx.add_class("scrolling");
        } else {
            frame_ctx.remove_class("scrolling");
        }

        this.scroll.set_policy(
            PolicyType::Never,
            if needs_scroll {
                PolicyType::Automatic
            } else if animating {
                PolicyType::External
            } else {
                PolicyType::Never
            },
        );
        this.sync_nav_buttons(new_layout.viewport_width, needs_scroll);

        if needs_scroll {
            this.top_nav_btn.show_all();
            this.bottom_nav_btn.show_all();
        } else {
            this.top_nav_btn.hide();
            this.bottom_nav_btn.hide();
        }

        this.layout = Some(new_layout);
        // Switch highlight instantaneously to the next window before collapse progresses.
        this.sync_selection_styles();

        if prev_needs_scroll != needs_scroll {
            this.last_scroll_size = None;
        }
        if animating {
            this.apply_collapse_layout();
            this.clamp_scroll_and_indicators();
            this.ensure_collapse_animation();
        } else {
            this.finish_collapses();
        }
    }

    fn update_scroll_indicators(&self) {
        self.update_scroll_indicators_inner(true);
    }

    fn update_scroll_indicators_inner(&self, force_redraw_if_faded: bool) {
        let needs_scroll = self
            .layout
            .as_ref()
            .map(|l| l.needs_scroll)
            .unwrap_or(false);
        if !self.visible || !needs_scroll {
            let changed = self.fade_top.replace(false) || self.fade_bottom.replace(false);
            set_nav_indicator(&self.top_nav_btn, &self.top_count_label, Edge::Top, 0);
            set_nav_indicator(
                &self.bottom_nav_btn,
                &self.bottom_count_label,
                Edge::Bottom,
                0,
            );
            if changed {
                if let Some(vp) = self.scroll.child() {
                    vp.queue_draw();
                }
            }
            return;
        }

        let vadj = self.scroll.vadjustment();
        let page = vadj.page_size();
        let upper = vadj.upper();
        let (intervals, view_top, view_height, total_height): (Vec<(f64, f64)>, f64, f64, f64) =
            if page > 1.0
                && upper > page + 1.0
                && self
                    .rows
                    .iter()
                    .all(|r| r.event_box.allocation().height() > 0)
            {
                let ivs = self
                    .rows
                    .iter()
                    .map(|r| {
                        let a = r.event_box.allocation();
                        (f64::from(a.y()), f64::from(a.y() + a.height()))
                    })
                    .collect();
                (ivs, vadj.value(), page, upper)
            } else if let Some(ref layout) = self.layout {
                let ivs = layout
                    .rows
                    .iter()
                    .map(|r| (f64::from(r.y_offset), f64::from(r.y_offset + r.row_height)))
                    .collect();
                (
                    ivs,
                    vadj.value(),
                    f64::from(layout.viewport_height),
                    f64::from(layout.content_height),
                )
            } else {
                (Vec::new(), 0.0, 0.0, 0.0)
            };

        let (top_count, bottom_count) =
            compute_vertical_overflow_counts(&intervals, view_top, view_height, total_height);
        let next_ft = top_count > 0;
        let next_fb = bottom_count > 0;
        let fade_changed = self.fade_top.replace(next_ft) != next_ft
            || self.fade_bottom.replace(next_fb) != next_fb;

        set_nav_indicator(
            &self.top_nav_btn,
            &self.top_count_label,
            Edge::Top,
            top_count,
        );
        set_nav_indicator(
            &self.bottom_nav_btn,
            &self.bottom_count_label,
            Edge::Bottom,
            bottom_count,
        );

        // Redraw viewport when fade changes or when scrolling with an active gradient mask
        // so GTK's bin_window scroll blit cannot smear faded edge pixels.
        if fade_changed || (force_redraw_if_faded && (next_ft || next_fb)) {
            if let Some(vp) = self.scroll.child() {
                vp.queue_draw();
            }
        }
    }

    pub fn on_frame_ready(&self, view_id: i64) {
        if !self.visible {
            return;
        }
        for row in &self.rows {
            if row.view_id == view_id {
                row.preview_area.queue_draw();
                break;
            }
        }
    }

    pub fn on_kb_enter(&mut self, alt_held: bool) {
        if !self.visible {
            return;
        }
        let hold_mode = self.session.as_ref().map(|s| s.hold_mode).unwrap_or(false);
        if hold_mode && !alt_held {
            self.commit_and_hide();
            return;
        }
        if self.drag_passthrough {
            self.drag_passthrough = false;
            set_window_input_passthrough(&self.window, false);
            self.window.queue_draw();
        }
    }

    pub fn on_alt_released(&mut self) {
        if !self.visible {
            return;
        }
        let hold_mode = self.session.as_ref().map(|s| s.hold_mode).unwrap_or(false);
        if hold_mode {
            self.commit_and_hide();
        }
    }

    fn commit_and_hide(&mut self) {
        let target = self
            .session
            .as_ref()
            .and_then(|s| s.selected_window())
            .map(|w| (w.id, w.minimized));

        self.hide_surfaces();

        if let Some(disp) = Display::default() {
            disp.sync();
        }

        if let Some((view_id, was_minimized)) = target {
            if let Err(err) =
                self.wf_ipc
                    .borrow_mut()
                    .activate_window(&self.paths, view_id, was_minimized)
            {
                eprintln!("[kanso-switcher] {err}");
            }
        }
    }

    pub fn cancel_and_hide(&mut self) {
        self.hide_surfaces();
    }

    fn switch_to_scale(&mut self, all_workspaces: bool) {
        self.hide_surfaces();
        if let Some(disp) = Display::default() {
            disp.sync();
        }
        if let Err(err) = self
            .wf_ipc
            .borrow_mut()
            .activate_scale(&self.paths, all_workspaces)
        {
            eprintln!("[kanso-switcher] {err}");
        }
    }

    fn switch_to_expo(&mut self) {
        self.hide_surfaces();
        if let Some(disp) = Display::default() {
            disp.sync();
        }
        if let Err(err) = self.wf_ipc.borrow_mut().activate_expo(&self.paths) {
            eprintln!("[kanso-switcher] {err}");
        }
    }

    fn hide_surfaces(&mut self) {
        self.cancel_collapses(true);
        capture::stop_all_captures();
        capture::clear_watched_window();
        capture::hide_backdrop();
        self.visible = false;
        self.using_native_backdrop = false;
        self.drag_passthrough = false;
        self.outside_scroll_accum.reset();
        self.opened_at = None;
        self.session = None;
        self.layout = None;
        self.last_scroll_size = None;
        self.hovered_view_id = None;
        set_window_input_passthrough(&self.window, false);
        self.window.hide();
        self.backdrop.hide();
        if let Some(disp) = Display::default() {
            disp.flush();
        }
    }

    pub fn destroy(&mut self) {
        self.hide_surfaces();
        capture::clear_watched_window();
        unsafe {
            self.window.destroy();
            self.backdrop.destroy();
        }
    }
}

fn draw_square_preview(
    area: &DrawingArea,
    cr: &cairo::Context,
    view_id: i64,
    radius: f64,
    is_light: bool,
    minimized: bool,
) {
    let aw = f64::from(area.allocated_width());
    let ah = f64::from(area.allocated_height());
    if aw <= 1.0 || ah <= 1.0 {
        return;
    }

    let _ = cr.save();
    cairo_rounded_rect(cr, 0.0, 0.0, aw, ah, radius);
    cr.clip();

    // Recessed thumbnail well backing (avoid stacking outer acrylic fills).
    let backing = crate::ui_common::lookup_token_rgba(
        area,
        "kanso_bg_recessed",
        if is_light {
            (0.0, 0.0, 0.0, 0.04)
        } else {
            (0.0, 0.0, 0.0, 0.12)
        },
    );
    cr.set_source_rgba(backing.0, backing.1, backing.2, backing.3);
    let _ = cr.paint();

    if let Some(thumb) = capture::get_cached_thumb(view_id) {
        let sw = f64::from(thumb.width());
        let sh = f64::from(thumb.height());
        if sw > 0.0 && sh > 0.0 {
            let src_aspect = sw / sh;
            let extremity = src_aspect.max(1.0 / src_aspect);
            // Cover-fill the square preview cleanly edge-to-edge for normal desktop ratios
            // (4:3, 16:10, 16:9, portrait); gracefully letterbox ultra-extreme slivers.
            let scale = if extremity <= 2.6 {
                (aw / sw).max(ah / sh)
            } else {
                (aw / sw).min(ah / sh)
            };
            let dw = sw * scale;
            let dh = sh * scale;
            let ox = ((aw - dw) * 0.5).floor();
            let oy = ((ah - dh) * 0.5).floor();

            cr.translate(ox, oy);
            cr.scale(scale, scale);
            let _ = cr.set_source_surface(&thumb, 0.0, 0.0);
            cr.source().set_filter(cairo::Filter::Bilinear);
            if minimized {
                let _ = cr.paint_with_alpha(0.76);
            } else {
                let _ = cr.paint();
            }
        }
    } else {
        // Minimalist window wireframe silhouette while uncaptured / minimized so we don't
        // duplicate the large 72px app icon sitting directly beside this tile.
        let pad = (aw * 0.16).round();
        let w = (aw - pad * 2.0).max(8.0);
        let h = (ah - pad * 2.0).max(8.0);
        let body = crate::ui_common::lookup_token_rgba(
            area,
            "kanso_hover",
            if is_light {
                (0.0, 0.0, 0.0, 0.08)
            } else {
                (1.0, 1.0, 1.0, 0.09)
            },
        );
        let stroke = crate::ui_common::lookup_token_rgba(
            area,
            "kanso_border_hi",
            if is_light {
                (0.0, 0.0, 0.0, 0.26)
            } else {
                (1.0, 1.0, 1.0, 0.18)
            },
        );
        let bar = crate::ui_common::lookup_token_rgba(
            area,
            "kanso_pressed",
            if is_light {
                (0.0, 0.0, 0.0, 0.14)
            } else {
                (1.0, 1.0, 1.0, 0.14)
            },
        );
        cairo_rounded_rect(cr, pad, pad, w, h, 4.0);
        cr.set_source_rgba(body.0, body.1, body.2, body.3);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(stroke.0, stroke.1, stroke.2, stroke.3);
        cr.set_line_width(1.0);
        let _ = cr.stroke();

        // Top mini titlebar bar inside silhouette.
        let bar_h = (h * 0.22).clamp(6.0, 12.0);
        cr.rectangle(pad + 1.0, pad + 1.0, (w - 2.0).max(1.0), bar_h);
        cr.set_source_rgba(bar.0, bar.1, bar.2, bar.3);
        let _ = cr.fill();
    }

    let _ = cr.restore();

    // Subtle 1px hairline border on the thumbnail well itself (row state uses flat fills).
    let inset = 0.5;
    cairo_rounded_rect(
        cr,
        inset,
        inset,
        aw - inset * 2.0,
        ah - inset * 2.0,
        (radius - inset).max(0.0),
    );
    let b = crate::ui_common::lookup_token_rgba(
        area,
        "kanso_border",
        if is_light {
            (0.0, 0.0, 0.0, 0.16)
        } else {
            (1.0, 1.0, 1.0, 0.11)
        },
    );
    cr.set_source_rgba(b.0, b.1, b.2, b.3);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
}

fn title_alignment_and_origin(
    direction: gtk::TextDirection,
    pad_end: f64,
) -> (pango::Alignment, f64) {
    if direction == gtk::TextDirection::Rtl {
        (pango::Alignment::Right, pad_end)
    } else {
        (pango::Alignment::Left, 0.0)
    }
}

fn draw_left_aligned_title(area: &DrawingArea, cr: &cairo::Context, text: &str) {
    if text.is_empty() {
        return;
    }
    let aw = f64::from(area.allocated_width()).max(1.0);
    let ah = f64::from(area.allocated_height()).max(1.0);
    let pad_end = 4.0;
    let max_w = (aw - pad_end).max(1.0);

    // Reference metrics strictly from the primary UI font ("Ag") so mixed-script
    // fallback fonts (e.g. emojis, Tibetan, combining marks) never shift baselines.
    // Cached per font description so rapid repaints avoid reshaping "Ag" on every row.
    thread_local! {
        static REF_METRICS: RefCell<Option<(String, f64, f64)>> = const { RefCell::new(None) };
    }
    let style_ctx = area.style_context();
    let font_key = style_ctx.font(gtk::StateFlags::NORMAL).to_string();
    let (ref_h, ref_baseline) = REF_METRICS.with(|cache| {
        if let Some((ref cached_key, h, base)) = *cache.borrow() {
            if *cached_key == font_key {
                return (h, base);
            }
        }
        let ref_layout = area.create_pango_layout(Some("Ag"));
        let (_ref_ink, ref_log) = ref_layout.pixel_extents();
        let h = f64::from(ref_log.height().max(1));
        let base = f64::from(ref_layout.baseline()) / f64::from(pango::SCALE);
        *cache.borrow_mut() = Some((font_key, h, base));
        (h, base)
    });
    let target_baseline = vertical_title_baseline(ah, ref_h, ref_baseline);

    let (alignment, x) = title_alignment_and_origin(area.direction(), pad_end);
    let layout = area.create_pango_layout(Some(text));
    layout.set_single_paragraph_mode(true);
    layout.set_ellipsize(EllipsizeMode::End);
    layout.set_width((max_w * f64::from(pango::SCALE)).round() as i32);
    layout.set_alignment(alignment);

    let actual_baseline = f64::from(layout.baseline()) / f64::from(pango::SCALE);
    let y = (target_baseline - actual_baseline).round();

    cr.save().ok();
    cr.rectangle(0.0, 0.0, aw, ah);
    cr.clip();
    gtk::render_layout(&style_ctx, cr, x, y, &layout);
    cr.restore().ok();
}

#[cfg(test)]
pub(crate) fn assert_vertical_switcher_gtk_invariants() {
    use kanso_switcher_core::model::{WindowEntry, WindowGeometry};

    let paths = KansoSwitcherPaths::new(None);
    let wf_ipc = Rc::new(RefCell::new(WayfireIpcClient::new()));
    let cfg = SwitcherConfig::default();
    let ui = VerticalSwitcher::new(paths, wf_ipc, cfg.clone(), ThemeMode::Dark);
    let icon_index = DesktopIconIndex::default();
    let mut icon_cache = IconCache::new();

    // 10 windows force scrolling on 1080p (max 60% = 648px).
    let windows: Vec<WindowEntry> = (1..=10)
        .map(|id| WindowEntry {
            id,
            app_id: format!("app-{id}"),
            title: format!("Window {id}"),
            output_id: 1,
            output_name: "DP-1".into(),
            geometry: WindowGeometry {
                x: 0.0,
                y: 0.0,
                width: 1280.0,
                height: 720.0,
            },
            last_focus_timestamp: id as u64,
            activated: id == 1,
            minimized: id == 10,
            sticky: false,
            fullscreen: false,
            wset_index: 1,
            icon_name: None,
        })
        .collect();
    let session = SwitcherSession::open(windows, StepDirection::Next, false).unwrap();
    VerticalSwitcher::present_session(
        &ui,
        session,
        cfg,
        ThemeMode::Dark,
        &icon_index,
        &mut icon_cache,
        1920,
        1080,
        false,
    );

    {
        let mut s = ui.borrow_mut();
        assert_eq!(s.rows.len(), 10);
        assert!(s.frame.style_context().has_class("scrolling"));
        assert_eq!(s.top_nav_btn.margin_end(), 12);
        assert_eq!(s.bottom_nav_btn.margin_end(), 12);
        assert_eq!(
            s.rows[0]
                .event_box
                .accessible()
                .and_then(|a| a.accessible_name())
                .as_deref(),
            Some("Window 1 — app-1")
        );
        assert_eq!(
            s.rows[9]
                .event_box
                .accessible()
                .and_then(|a| a.accessible_name())
                .as_deref(),
            Some("Window 10 — app-10 (minimized)")
        );

        // Typography: canonical .kanso-subtitle with zero font-weight jump on selection.
        assert!(s.rows[0]
            .title_area
            .style_context()
            .has_class("kanso-subtitle"));
        assert!(s.rows[1]
            .title_area
            .style_context()
            .has_class("kanso-subtitle"));
        let unselected_font = s.rows[0]
            .title_area
            .style_context()
            .font(gtk::StateFlags::NORMAL);
        let selected_font = s.rows[1]
            .title_area
            .style_context()
            .font(gtk::StateFlags::NORMAL);
        assert_eq!(
            unselected_font.weight(),
            selected_font.weight(),
            "selection must leave vertical title font weight unchanged"
        );
        assert_eq!(
            unselected_font.size(),
            selected_font.size(),
            "selection must leave vertical title font size unchanged"
        );

        // Scrolling frame padding mirrors cleanly in RTL.
        s.frame.set_direction(gtk::TextDirection::Ltr);
        let ltr_ctx = s.frame.style_context();
        let ltr_pad = ltr_ctx.padding(ltr_ctx.state());
        assert_eq!((ltr_pad.left, ltr_pad.right), (12, 0));
        s.frame.set_direction(gtk::TextDirection::Rtl);
        let rtl_ctx = s.frame.style_context();
        assert!(rtl_ctx.state().contains(gtk::StateFlags::DIR_RTL));
        let rtl_pad = rtl_ctx.padding(rtl_ctx.state());
        assert_eq!((rtl_pad.left, rtl_pad.right), (0, 12));
        s.frame.set_direction(gtk::TextDirection::Ltr);

        let no_mods = ModifierType::empty();
        // Observe the actual fill on consecutive taps without waiting for a fade.
        for (mods, from, to) in [(no_mods, 1, 2), (ModifierType::SHIFT_MASK, 2, 1)] {
            s.handle_key_press(keys::Tab, mods);
            crate::ui_common::assert_selection_fill(&s.rows[to].row_box, true);
            crate::ui_common::assert_selection_fill(&s.rows[from].row_box, false);
        }

        // Keypad Home / End / Tab / Up / Down navigation works cleanly.
        assert_eq!(s.session.as_ref().unwrap().selected, 1);
        assert_eq!(
            s.handle_key_press(keys::KP_Down, no_mods),
            glib::Propagation::Stop
        );
        assert_eq!(s.session.as_ref().unwrap().selected, 2);
        assert_eq!(
            s.handle_key_press(keys::KP_Up, no_mods),
            glib::Propagation::Stop
        );
        assert_eq!(s.session.as_ref().unwrap().selected, 1);
        assert_eq!(
            s.handle_key_press(keys::KP_End, no_mods),
            glib::Propagation::Stop
        );
        assert_eq!(s.session.as_ref().unwrap().selected, 9);
        assert_eq!(
            s.handle_key_press(keys::KP_Home, no_mods),
            glib::Propagation::Stop
        );
        assert_eq!(s.session.as_ref().unwrap().selected, 0);
        assert_eq!(
            s.handle_key_press(keys::KP_Tab, no_mods),
            glib::Propagation::Stop
        );
        assert_eq!(s.session.as_ref().unwrap().selected, 1);
        assert_eq!(
            s.handle_key_press(keys::KP_Tab, ModifierType::SHIFT_MASK),
            glib::Propagation::Stop
        );
        assert_eq!(s.session.as_ref().unwrap().selected, 0);
    }

    // Reduced motion: closing a window skips the 200ms collapse animation and finishes immediately.
    let settings = gtk::Settings::default().unwrap();
    let prev_anim = settings.is_gtk_enable_animations();
    settings.set_gtk_enable_animations(false);
    VerticalSwitcher::apply_closed_window(&ui, 2);
    {
        let s = ui.borrow();
        assert_eq!(s.rows.len(), 9);
        assert!(
            s.collapsing.is_empty(),
            "reduced motion must skip vertical close collapse animation"
        );
        assert!(s.collapse_tick_id.is_none());
        assert!(s.collapse_watchdog.is_none());
    }
    settings.set_gtk_enable_animations(prev_anim);

    ui.borrow_mut().destroy();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertical_key_mapping_supports_keypad_and_shift_tab() {
        let none = ModifierType::empty();
        let shift = ModifierType::SHIFT_MASK;
        let super_alt = ModifierType::SUPER_MASK | ModifierType::MOD1_MASK;
        let super_alt_shift = super_alt | ModifierType::SHIFT_MASK;
        let super_ctrl = ModifierType::SUPER_MASK | ModifierType::CONTROL_MASK;

        assert_eq!(
            map_vertical_key(keys::KP_Up, none),
            Some(VerticalKeyAction::Step(StepDirection::Prev))
        );
        assert_eq!(
            map_vertical_key(keys::KP_Down, none),
            Some(VerticalKeyAction::Step(StepDirection::Next))
        );
        assert_eq!(
            map_vertical_key(keys::KP_Home, none),
            Some(VerticalKeyAction::SelectFirst)
        );
        assert_eq!(
            map_vertical_key(keys::KP_End, none),
            Some(VerticalKeyAction::SelectLast)
        );
        assert_eq!(
            map_vertical_key(keys::KP_Tab, none),
            Some(VerticalKeyAction::Step(StepDirection::Next))
        );
        assert_eq!(
            map_vertical_key(keys::KP_Tab, shift),
            Some(VerticalKeyAction::Step(StepDirection::Prev))
        );
        assert_eq!(
            map_vertical_key(keys::ISO_Left_Tab, shift),
            Some(VerticalKeyAction::Step(StepDirection::Prev))
        );
        assert_eq!(
            map_vertical_key(keys::Tab, super_alt),
            Some(VerticalKeyAction::SwitchToScale {
                all_workspaces: false
            })
        );
        assert_eq!(
            map_vertical_key(keys::ISO_Left_Tab, super_alt_shift),
            Some(VerticalKeyAction::SwitchToScale {
                all_workspaces: true
            })
        );
        assert_eq!(
            map_vertical_key(keys::Escape, super_alt),
            Some(VerticalKeyAction::SwitchToExpo)
        );
        assert_eq!(
            map_vertical_key(keys::Escape, ModifierType::MOD4_MASK),
            Some(VerticalKeyAction::SwitchToExpo)
        );
        assert_eq!(
            map_vertical_key(keys::Tab, super_ctrl),
            Some(VerticalKeyAction::Step(StepDirection::Next))
        );
    }

    #[test]
    fn vertical_title_alignment_mirrors_in_rtl() {
        assert_eq!(
            title_alignment_and_origin(gtk::TextDirection::Ltr, 4.0),
            (pango::Alignment::Left, 0.0)
        );
        assert_eq!(
            title_alignment_and_origin(gtk::TextDirection::Rtl, 4.0),
            (pango::Alignment::Right, 4.0)
        );
    }
}
