//! Classic horizontal rounded-preview switcher UI (preserved intact so switching
//! back via `kanso-switcher layout horizontal` restores the original look 1:1).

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
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::pango::{self, EllipsizeMode};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DrawingArea, EventBox, IconTheme, Image, Label, Orientation,
    PolicyType, ScrolledWindow, Window, WindowType,
};
use kanso_switcher_core::animation::{
    animated_viewport_extent, collapse_content_offset, sample_close_collapse,
    CLOSE_COLLAPSE_DURATION, CLOSE_COLLAPSE_WATCHDOG_SLACK,
};
use kanso_switcher_core::config::SwitcherConfig;
use kanso_switcher_core::icon::DesktopIconIndex;
use kanso_switcher_core::input::{FallbackKeyAction, ScrollStepAccumulator};
use kanso_switcher_core::layout::{
    caption_target_baseline, compute_overflow_counts, compute_strip_layout, scroll_offset_for_card,
    StripLayout, FRAME_PADDING_X_PX, MIN_STRIP_WIDTH_PX,
};
use kanso_switcher_core::model::{StepDirection, SwitcherSession};
use kanso_switcher_core::paths::{KansoSwitcherPaths, ThemeMode};
use kanso_switcher_core::wayfire::WayfireIpcClient;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

struct CardWidgets {
    view_id: i64,
    event_box: EventBox,
    card_box: GtkBox,
    preview_area: DrawingArea,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HorizontalKeyAction {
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

fn map_horizontal_key(key: Key, mods: ModifierType, rtl: bool) -> Option<HorizontalKeyAction> {
    let shift = mods.contains(ModifierType::SHIFT_MASK);
    if is_super_overview_combo(mods) {
        match key {
            keys::Tab | keys::KP_Tab => {
                return Some(HorizontalKeyAction::SwitchToScale {
                    all_workspaces: shift,
                });
            }
            keys::ISO_Left_Tab => {
                return Some(HorizontalKeyAction::SwitchToScale {
                    all_workspaces: true,
                });
            }
            keys::Escape => return Some(HorizontalKeyAction::SwitchToExpo),
            _ => {}
        }
    }
    match key {
        keys::Escape => Some(HorizontalKeyAction::Cancel),
        keys::Return | keys::KP_Enter | keys::space | keys::KP_Space => {
            Some(HorizontalKeyAction::Commit)
        }
        keys::Right | keys::KP_Right => Some(HorizontalKeyAction::Step(if rtl {
            StepDirection::Prev
        } else {
            StepDirection::Next
        })),
        keys::Left | keys::KP_Left => Some(HorizontalKeyAction::Step(if rtl {
            StepDirection::Next
        } else {
            StepDirection::Prev
        })),
        keys::Down | keys::KP_Down | keys::l => {
            Some(HorizontalKeyAction::Step(StepDirection::Next))
        }
        keys::Up | keys::KP_Up | keys::h => Some(HorizontalKeyAction::Step(StepDirection::Prev)),
        keys::Tab | keys::KP_Tab => Some(HorizontalKeyAction::Step(if shift {
            StepDirection::Prev
        } else {
            StepDirection::Next
        })),
        keys::ISO_Left_Tab => Some(HorizontalKeyAction::Step(StepDirection::Prev)),
        keys::Home | keys::KP_Home => Some(HorizontalKeyAction::SelectFirst),
        keys::End | keys::KP_End => Some(HorizontalKeyAction::SelectLast),
        _ => None,
    }
}

struct CollapsingCard {
    area: DrawingArea,
    full_slot_px: i32,
    current_slot_px: i32,
    item_offset_px: f64,
    fixed_height_px: i32,
    opacity: Rc<Cell<f64>>,
    started_at: Instant,
}

pub struct HorizontalSwitcher {
    self_weak: Weak<RefCell<Self>>,
    paths: KansoSwitcherPaths,
    wf_ipc: Rc<RefCell<WayfireIpcClient>>,
    config: SwitcherConfig,
    theme_mode: ThemeMode,

    session: Option<SwitcherSession>,
    layout: Option<StripLayout>,
    cards: Vec<CardWidgets>,
    collapsing: Vec<CollapsingCard>,
    collapse_tick_id: Option<gtk::TickCallbackId>,
    collapse_watchdog: Option<glib::SourceId>,
    last_scroll_size: Option<(i32, i32)>,
    hovered_view_id: Option<i64>,
    caption_follows_hover: bool,
    monitor_width: i32,
    visible: bool,
    using_native_backdrop: bool,
    open_seq: u64,
    drag_passthrough: bool,
    outside_scroll_accum: ScrollStepAccumulator,
    opened_at: Option<Instant>,

    backdrop: Window,
    window: Window,
    frame: GtkBox,
    left_nav_btn: Button,
    left_count_label: Label,
    right_nav_btn: Button,
    right_count_label: Label,
    fade_left: Rc<Cell<bool>>,
    fade_right: Rc<Cell<bool>>,
    has_scrollbar: Rc<Cell<bool>>,
    scroll: ScrolledWindow,
    row_box: GtkBox,
    caption_area: DrawingArea,
    caption_text: Rc<RefCell<String>>,
}

impl HorizontalSwitcher {
    pub fn new(
        paths: KansoSwitcherPaths,
        wf_ipc: Rc<RefCell<WayfireIpcClient>>,
        config: SwitcherConfig,
        theme_mode: ThemeMode,
    ) -> Rc<RefCell<Self>> {
        let layer_supported = layer_shell::is_supported();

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
            .add_class("kanso-switcher-backdrop");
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

        let window = Window::new(WindowType::Toplevel);
        kanso_ui::foundation::bind_window(&window);
        window.set_title("Kanso Switcher");
        window.set_decorated(false);
        window.set_resizable(false);
        window.set_skip_taskbar_hint(true);
        window.set_skip_pager_hint(true);
        window.set_app_paintable(true);
        window.style_context().add_class("kanso-switcher-window");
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

        let frame = GtkBox::new(Orientation::Vertical, 0);
        frame.style_context().add_class("kanso-switcher-frame");
        if config.show_selected_title {
            frame.style_context().add_class("has-caption");
        }

        let scroll = ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        scroll.set_policy(PolicyType::Automatic, PolicyType::Never);
        kanso_ui::style_scroll(&scroll);
        scroll.set_propagate_natural_height(true);
        scroll.set_propagate_natural_width(false);
        scroll.add_events(
            EventMask::BUTTON_PRESS_MASK | EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK,
        );
        scroll.style_context().add_class("kanso-switcher-scroll");

        let row_box = GtkBox::new(Orientation::Horizontal, 0);
        row_box.set_halign(Align::Center);
        row_box.set_valign(Align::Center);
        row_box.style_context().add_class("kanso-switcher-row");
        scroll.add(&row_box);

        let fade_left = Rc::new(Cell::new(false));
        let fade_right = Rc::new(Cell::new(false));
        if let Some(viewport) = scroll.child() {
            let fl = Rc::clone(&fade_left);
            let fr = Rc::clone(&fade_right);
            let row_for_draw = row_box.clone();
            viewport.connect_draw(move |vp, cr| {
                let do_left = fl.get();
                let do_right = fr.get();
                if !do_left && !do_right {
                    return glib::Propagation::Proceed;
                }
                let Some(container) = vp.downcast_ref::<gtk::Container>() else {
                    return glib::Propagation::Proceed;
                };

                let w = f64::from(vp.allocated_width()).max(1.0);
                let h = f64::from(vp.allocated_height()).max(1.0);
                let fade_px = 140.0_f64.min(w * 0.22);
                let edge_clear_px = 10.0_f64.min(fade_px * 0.25);

                cr.save().ok();
                cr.rectangle(0.0, 0.0, w, h);
                cr.clip();
                cr.push_group();
                container.propagate_draw(&row_for_draw, cr);
                let _ = cr.pop_group_to_source();

                let grad = cairo::LinearGradient::new(0.0, 0.0, w, 0.0);
                if do_left {
                    grad.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
                    grad.add_color_stop_rgba(
                        (edge_clear_px / w).clamp(0.0, 0.45),
                        0.0,
                        0.0,
                        0.0,
                        0.0,
                    );
                    grad.add_color_stop_rgba(
                        (fade_px * 0.55 / w).clamp(0.0, 0.47),
                        0.0,
                        0.0,
                        0.0,
                        0.55,
                    );
                    grad.add_color_stop_rgba((fade_px / w).clamp(0.0, 0.49), 0.0, 0.0, 0.0, 1.0);
                } else {
                    grad.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 1.0);
                }
                if do_right {
                    grad.add_color_stop_rgba(
                        (1.0 - fade_px / w).clamp(0.51, 1.0),
                        0.0,
                        0.0,
                        0.0,
                        1.0,
                    );
                    grad.add_color_stop_rgba(
                        (1.0 - fade_px * 0.55 / w).clamp(0.53, 1.0),
                        0.0,
                        0.0,
                        0.0,
                        0.55,
                    );
                    grad.add_color_stop_rgba(
                        (1.0 - edge_clear_px / w).clamp(0.55, 1.0),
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

        let (left_nav_btn, left_count_label) = build_nav_button(Edge::Left);
        let (right_nav_btn, right_count_label) = build_nav_button(Edge::Right);

        let strip_hbox = GtkBox::new(Orientation::Horizontal, 8);
        strip_hbox.set_valign(Align::Center);
        strip_hbox.pack_start(&left_nav_btn, false, false, 0);
        strip_hbox.pack_start(&scroll, false, false, 0);
        strip_hbox.pack_start(&right_nav_btn, false, false, 0);

        let has_scrollbar = Rc::new(Cell::new(false));
        let caption_text = Rc::new(RefCell::new(String::new()));
        let caption_area = DrawingArea::new();
        caption_area.set_hexpand(true);
        caption_area.set_vexpand(false);
        caption_area.set_size_request(1, 52);
        caption_area.add_events(
            EventMask::BUTTON_PRESS_MASK | EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK,
        );
        caption_area.style_context().add_class("kanso-subtitle");
        caption_area
            .style_context()
            .add_class("kanso-switcher-caption");
        {
            let text_rc = Rc::clone(&caption_text);
            let has_scrollbar_rc = Rc::clone(&has_scrollbar);
            caption_area.connect_draw(move |area, cr| {
                let text = text_rc.borrow();
                if text.is_empty() {
                    return glib::Propagation::Stop;
                }
                let aw = f64::from(area.allocated_width()).max(1.0);
                let ah = f64::from(area.allocated_height()).max(1.0);
                let pad_x = 8.0;
                let max_w = (aw - pad_x * 2.0).max(1.0);

                let ref_layout = area.create_pango_layout(Some("Ag"));
                let (_ref_ink, ref_log) = ref_layout.pixel_extents();
                let ref_h = f64::from(ref_log.height().max(1));
                let ref_baseline = f64::from(ref_layout.baseline()) / f64::from(pango::SCALE);
                let top_above_area = if has_scrollbar_rc.get() { 5.0 } else { 0.0 };
                let bottom_below_area = 1.0;
                let target_baseline = caption_target_baseline(
                    ah,
                    ref_h,
                    ref_baseline,
                    top_above_area,
                    bottom_below_area,
                );

                let layout = area.create_pango_layout(Some(text.as_str()));
                layout.set_single_paragraph_mode(true);
                layout.set_ellipsize(EllipsizeMode::End);
                layout.set_width((max_w * f64::from(pango::SCALE)).round() as i32);

                let (_ink, log) = layout.pixel_extents();
                let actual_baseline = f64::from(layout.baseline()) / f64::from(pango::SCALE);
                let x = ((aw - f64::from(log.width())) * 0.5).floor().max(pad_x);
                let y = (target_baseline - actual_baseline).round();

                cr.save().ok();
                cr.rectangle(0.0, 0.0, aw, ah);
                cr.clip();
                gtk::render_layout(&area.style_context(), cr, x, y, &layout);
                cr.restore().ok();
                glib::Propagation::Stop
            });
        }

        frame.pack_start(&strip_hbox, false, false, 0);
        frame.pack_start(&caption_area, false, false, 0);
        window.add(&frame);

        // Pre-show static container hierarchy and warm CSS/Pango/SVG icon caches once
        // at startup so the first Alt+Tab frame never pays for librsvg or font loading.
        frame.show_all();
        let _ = frame.preferred_size();
        warm_nav_icons(&[(&left_nav_btn, Edge::Left), (&right_nav_btn, Edge::Right)]);
        left_nav_btn.hide();
        right_nav_btn.hide();
        let _ = caption_area.create_pango_layout(Some("Ag")).pixel_extents();

        let ui = Rc::new(RefCell::new(Self {
            self_weak: Weak::new(),
            paths,
            wf_ipc,
            config,
            theme_mode,
            session: None,
            layout: None,
            cards: Vec::new(),
            collapsing: Vec::new(),
            collapse_tick_id: None,
            collapse_watchdog: None,
            last_scroll_size: None,
            hovered_view_id: None,
            caption_follows_hover: false,
            monitor_width: 1920,
            visible: false,
            using_native_backdrop: false,
            open_seq: 0,
            drag_passthrough: false,
            outside_scroll_accum: ScrollStepAccumulator::default(),
            opened_at: None,
            backdrop,
            window,
            frame,
            left_nav_btn,
            left_count_label,
            right_nav_btn,
            right_count_label,
            fade_left,
            fade_right,
            has_scrollbar,
            scroll,
            row_box,
            caption_area,
            caption_text,
        }));

        ui.borrow_mut().self_weak = Rc::downgrade(&ui);
        Self::connect_signals(&ui);
        ui
    }

    fn connect_signals(ui: &Rc<RefCell<Self>>) {
        let (backdrop, window, scroll, caption_area, left_nav_btn, right_nav_btn) = {
            let s = ui.borrow();
            (
                s.backdrop.clone(),
                s.window.clone(),
                s.scroll.clone(),
                s.caption_area.clone(),
                s.left_nav_btn.clone(),
                s.right_nav_btn.clone(),
            )
        };

        {
            let d = Rc::clone(ui);
            backdrop.connect_button_press_event(move |_, _| {
                if let Ok(mut state) = d.try_borrow_mut() {
                    state.cancel_and_hide();
                }
                glib::Propagation::Stop
            });
        }

        for (btn, delta) in [(&left_nav_btn, -280.0_f64), (&right_nav_btn, 280.0_f64)] {
            let d_click = Rc::clone(ui);
            btn.connect_clicked(move |_| {
                if let Ok(state) = d_click.try_borrow() {
                    state.scroll_by(delta);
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

        let hadj = scroll.hadjustment();
        {
            let d_adj = Rc::clone(ui);
            hadj.connect_value_changed(move |_| {
                if let Ok(state) = d_adj.try_borrow() {
                    state.update_scroll_indicators();
                }
            });
        }
        {
            let d_adj = Rc::clone(ui);
            hadj.connect_changed(move |_| {
                if let Ok(state) = d_adj.try_borrow() {
                    state.update_scroll_indicators();
                }
            });
        }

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
        {
            let d = Rc::clone(ui);
            caption_area.connect_button_press_event(move |_, ev| {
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
            caption_area.connect_scroll_event(move |_, ev| {
                if let Ok(mut state) = d.try_borrow_mut() {
                    return state.handle_scroll(ev);
                }
                glib::Propagation::Stop
            });
        }

        // Scroll outside the switcher window steps selection like Tab / Shift+Tab;
        // scroll inside scrolls the strip when a scrollbar is active, or steps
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

        {
            let d = Rc::clone(ui);
            window.connect_delete_event(move |_, _| {
                if let Ok(mut state) = d.try_borrow_mut() {
                    state.cancel_and_hide();
                }
                glib::Propagation::Stop
            });
        }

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
        let rtl = self.window.direction() == gtk::TextDirection::Rtl;
        let Some(action) = map_horizontal_key(key, mods, rtl) else {
            return glib::Propagation::Proceed;
        };
        match action {
            HorizontalKeyAction::Cancel => self.cancel_and_hide(),
            HorizontalKeyAction::Commit => self.commit_and_hide(),
            HorizontalKeyAction::Step(dir) => {
                if matches!(key, keys::Tab | keys::KP_Tab | keys::ISO_Left_Tab)
                    && mods.contains(ModifierType::MOD1_MASK)
                {
                    if let Some(ref mut sess) = self.session {
                        sess.hold_mode = true;
                    }
                }
                self.step_selection(dir);
            }
            HorizontalKeyAction::SelectFirst => {
                self.caption_follows_hover = false;
                if let Some(ref mut sess) = self.session {
                    sess.select_first();
                }
                self.sync_selection_ui();
            }
            HorizontalKeyAction::SelectLast => {
                self.caption_follows_hover = false;
                if let Some(ref mut sess) = self.session {
                    sess.select_last();
                }
                self.sync_selection_ui();
            }
            HorizontalKeyAction::SwitchToScale { all_workspaces } => {
                self.switch_to_scale(all_workspaces);
            }
            HorizontalKeyAction::SwitchToExpo => self.switch_to_expo(),
        }
        glib::Propagation::Stop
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
                self.caption_follows_hover = false;
                if let Some(ref mut sess) = self.session {
                    sess.select_first();
                }
                self.sync_selection_ui();
            }
            FallbackKeyAction::SelectLast => {
                self.caption_follows_hover = false;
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
        self.caption_follows_hover = false;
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
        self.sync_card_margins();
        self.sync_caption_height();
        if self.visible {
            for card in &self.cards {
                card.preview_area.queue_draw();
            }
            self.caption_area.queue_draw();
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
        drag_passthrough: bool,
    ) {
        let mut this = ui_rc.borrow_mut();
        this.config = config;
        this.theme_mode = theme_mode;
        this.monitor_width = monitor_width;

        capture::stop_all_captures();
        capture::bind_windows(&session.windows);

        let layout = compute_strip_layout(&session.windows, monitor_width, &this.config);
        this.rebuild_cards(ui_rc, &session, &layout, icon_index, icon_cache);

        let scale_factor = this.window.scale_factor().max(1);
        let interval_ms = this.config.capture_interval_ms();
        let capture_targets: Vec<(i64, i32, i32)> = if capture::capture_available() {
            session
                .windows
                .iter()
                .zip(layout.cards.iter())
                .map(|(win, card_geo)| {
                    (
                        win.id,
                        card_geo.preview_width * scale_factor,
                        card_geo.preview_height * scale_factor,
                    )
                })
                .collect()
        } else {
            Vec::new()
        };

        let scrollbar_allowance = if layout.needs_scroll { 18 } else { 0 };
        let card_height = this.config.preview_height_px + this.config.icon_size_px + 34;
        let scroll_height = card_height + scrollbar_allowance;
        this.scroll
            .set_size_request(layout.viewport_width, scroll_height);
        this.last_scroll_size = Some((layout.viewport_width, scroll_height));
        this.scroll.set_policy(
            if layout.needs_scroll {
                PolicyType::Automatic
            } else {
                PolicyType::Never
            },
            PolicyType::Never,
        );

        let needs_scroll = layout.needs_scroll;
        this.has_scrollbar.set(needs_scroll);
        if needs_scroll {
            this.left_nav_btn.show();
            this.right_nav_btn.show();
        } else {
            this.left_nav_btn.hide();
            this.right_nav_btn.hide();
        }
        this.sync_caption_height();
        this.caption_area
            .set_visible(this.config.show_selected_title);

        let initial_scroll = if needs_scroll {
            scroll_offset_for_card(&layout, session.selected)
        } else {
            0.0
        };
        let content_w = f64::from(layout.content_width);
        let viewport_w = f64::from(layout.viewport_width);

        this.open_seq = this.open_seq.wrapping_add(1);
        let open_seq = this.open_seq;

        this.session = Some(session);
        this.layout = Some(layout);
        this.hovered_view_id = None;
        this.caption_follows_hover = false;
        this.visible = true;
        this.drag_passthrough = drag_passthrough;
        this.outside_scroll_accum.reset();
        this.opened_at = Some(Instant::now());

        let hadj = this.scroll.hadjustment();
        if needs_scroll {
            hadj.configure(
                initial_scroll,
                0.0,
                content_w,
                110.0,
                viewport_w * 0.65,
                viewport_w,
            );
        } else {
            hadj.set_value(0.0);
        }

        if layer_shell::is_supported() {
            layer_shell::set_monitor(&this.backdrop, None);
            layer_shell::set_monitor(&this.window, None);
            layer_shell::set_keyboard_mode(&this.window, KeyboardMode::Exclusive);
        }

        this.sync_selection_styles();
        this.update_caption();
        this.update_scroll_indicators();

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

        let d_post = Rc::downgrade(ui_rc);
        glib::idle_add_local_once(move || {
            if let Some(d) = d_post.upgrade() {
                if let Ok(state) = d.try_borrow() {
                    if state.visible && state.open_seq == open_seq {
                        let hadj = state.scroll.hadjustment();
                        let before = hadj.value();
                        state.scroll_selected_into_view();
                        if (hadj.value() - before).abs() > 0.5 {
                            state.update_scroll_indicators();
                        }
                        for (view_id, target_w, target_h) in capture_targets {
                            capture::start_capture(view_id, target_w, target_h, interval_ms);
                        }
                    }
                }
            }
        });
    }

    fn sync_caption_height(&self) {
        let ctx = self.frame.style_context();
        if self.config.show_selected_title {
            ctx.add_class("has-caption");
        } else {
            ctx.remove_class("has-caption");
        }
        let ref_layout = self.caption_area.create_pango_layout(Some("Ag"));
        let (_ink, log) = ref_layout.pixel_extents();
        let height = (log.height() + 30).max(52);
        self.caption_area.set_size_request(1, height);
    }

    fn scroll_by(&self, delta_px: f64) {
        if !self.visible || delta_px.abs() <= 0.01 {
            return;
        }
        let hadj = self.scroll.hadjustment();
        let max_val = (hadj.upper() - hadj.page_size()).max(hadj.lower());
        let next = (hadj.value() + delta_px).clamp(hadj.lower(), max_val);
        hadj.set_value(next);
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
            ScrollDirection::Up | ScrollDirection::Left => -110.0,
            ScrollDirection::Down | ScrollDirection::Right => 110.0,
            ScrollDirection::Smooth => {
                let (dx, dy) = ev.delta();
                (dx + dy) * 96.0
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

    fn sync_card_margins(&self) {
        let spacing = self.config.card_spacing_px;
        for (idx, card) in self.cards.iter().enumerate() {
            card.event_box
                .set_margin_start(if idx == 0 { 0 } else { spacing });
        }
    }

    fn rebuild_cards(
        &mut self,
        ui_rc: &Rc<RefCell<Self>>,
        session: &SwitcherSession,
        layout: &StripLayout,
        icon_index: &DesktopIconIndex,
        icon_cache: &mut IconCache,
    ) {
        self.cancel_collapses(true);
        for child in self.row_box.children() {
            self.row_box.remove(&child);
        }
        self.cards.clear();
        self.row_box.set_spacing(0);

        let icon_theme = IconTheme::default();
        let icon_size = self.config.icon_size_px;
        let corner_radius = f64::from(self.config.preview_corner_radius_px);
        let is_light = self.theme_mode == ThemeMode::Light;

        for (idx, (win, card_geo)) in session.windows.iter().zip(layout.cards.iter()).enumerate() {
            let is_selected = idx == session.selected;
            let a11y_name = window_accessible_name(win);

            let event_box = EventBox::new();
            event_box.set_visible_window(false);
            event_box.set_above_child(true);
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

            let vbox = GtkBox::new(Orientation::Vertical, 8);
            vbox.set_halign(Align::Center);
            vbox.set_valign(Align::Center);
            vbox.style_context().add_class("kanso-switcher-card");
            // Keep initial realization and :backdrop->focus transitions snap-instant;
            // pointer hover restores the normal 120ms fade via set_item_hovered().
            vbox.style_context().add_class("instant-selection");
            if is_selected {
                vbox.style_context().add_class("selected");
            }
            if win.minimized {
                vbox.style_context().add_class("minimized");
            }
            if let Some(accessible) = vbox.accessible() {
                accessible.set_name(&a11y_name);
            }

            let icon_pb =
                icon_cache.pixbuf_for_app(&win.app_id, icon_index, icon_theme.as_ref(), icon_size);
            let placeholder_pb =
                icon_cache.pixbuf_for_app(&win.app_id, icon_index, icon_theme.as_ref(), 48);

            let preview_area = DrawingArea::new();
            preview_area.set_size_request(card_geo.preview_width, card_geo.preview_height);
            preview_area.set_halign(Align::Center);
            preview_area.set_valign(Align::Center);

            let view_id = win.id;
            preview_area.connect_draw(move |area, cr| {
                draw_rounded_preview(
                    area,
                    cr,
                    view_id,
                    corner_radius,
                    is_light,
                    placeholder_pb.as_ref(),
                );
                glib::Propagation::Stop
            });

            let icon_image = match icon_pb {
                Some(ref pb) => Image::from_pixbuf(Some(pb)),
                None => {
                    let img =
                        Image::from_icon_name(Some("application-x-executable"), gtk::IconSize::Dnd);
                    img.set_pixel_size(icon_size);
                    img
                }
            };
            icon_image.set_halign(Align::Center);
            icon_image.set_valign(Align::Center);
            icon_image.style_context().add_class("kanso-switcher-icon");

            vbox.pack_start(&preview_area, false, false, 0);
            vbox.pack_start(&icon_image, false, false, 0);
            event_box.add(&vbox);

            {
                let vbox_enter = vbox.clone();
                let d_enter = Rc::clone(ui_rc);
                event_box.connect_enter_notify_event(move |_, ev| {
                    if ev.detail() != NotifyType::Inferior {
                        set_event_window_pointer(ev.window().as_ref(), true);
                        set_item_hovered(&vbox_enter, true);
                        if let Ok(mut state) = d_enter.try_borrow_mut() {
                            state.hovered_view_id = Some(view_id);
                            state.caption_follows_hover = true;
                            state.update_caption();
                        }
                    }
                    glib::Propagation::Proceed
                });
            }
            {
                let vbox_leave = vbox.clone();
                let d_leave = Rc::clone(ui_rc);
                event_box.connect_leave_notify_event(move |_, ev| {
                    if ev.detail() != NotifyType::Inferior {
                        set_event_window_pointer(ev.window().as_ref(), false);
                        set_item_hovered(&vbox_leave, false);
                        if let Ok(mut state) = d_leave.try_borrow_mut() {
                            if state.hovered_view_id == Some(view_id) {
                                state.hovered_view_id = None;
                                state.caption_follows_hover = false;
                                state.update_caption();
                            }
                        }
                    }
                    glib::Propagation::Proceed
                });
            }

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
                            HorizontalSwitcher::close_window_by_id(&d, view_id);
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

            event_box.set_margin_start(if idx == 0 {
                0
            } else {
                self.config.card_spacing_px
            });
            event_box.show_all();
            self.row_box.pack_start(&event_box, false, false, 0);
            self.cards.push(CardWidgets {
                view_id: win.id,
                event_box,
                card_box: vbox,
                preview_area,
            });
        }
    }

    fn step_selection(&mut self, dir: StepDirection) {
        self.caption_follows_hover = false;
        if let Some(ref mut sess) = self.session {
            sess.step(dir);
        }
        self.sync_selection_ui();
    }

    fn update_caption(&self) {
        let Some(ref sess) = self.session else {
            return;
        };
        let target_win = if self.caption_follows_hover {
            self.hovered_view_id
                .and_then(|vid| sess.windows.iter().find(|w| w.id == vid))
                .or_else(|| sess.selected_window())
        } else {
            sess.selected_window()
        };
        if let Some(win) = target_win {
            let sanitized = win.display_title().replace(['\r', '\n', '\t'], " ");
            let mut text = self.caption_text.borrow_mut();
            if *text != sanitized {
                *text = sanitized;
                drop(text);
                self.caption_area.queue_draw();
            }
        }
    }

    fn scroll_selected_into_view(&self) {
        let Some(ref sess) = self.session else {
            return;
        };
        let sel = sess.selected;
        let hadj = self.scroll.hadjustment();
        let lower = hadj.lower();
        let page = hadj.page_size();
        let max_scroll = (hadj.upper() - page).max(lower);

        if max_scroll > lower {
            let target_x = if let Some(card) = self.cards.get(sel) {
                let alloc = card.event_box.allocation();
                if alloc.width() > 0 && page > 0.0 {
                    let card_left = f64::from(alloc.x());
                    let card_right = card_left + f64::from(alloc.width());
                    let card_center = (card_left + card_right) * 0.5;
                    if sel == 0 {
                        lower
                    } else if sel + 1 >= self.cards.len() {
                        max_scroll
                    } else {
                        (card_center - page * 0.5).clamp(lower, max_scroll)
                    }
                } else if let Some(ref layout) = self.layout {
                    scroll_offset_for_card(layout, sel).clamp(lower, max_scroll)
                } else {
                    lower
                }
            } else {
                lower
            };
            hadj.set_value(target_x);
        } else if let Some(ref layout) = self.layout {
            if layout.needs_scroll {
                hadj.set_value(scroll_offset_for_card(layout, sel));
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

        for (idx, card) in self.cards.iter().enumerate() {
            set_item_selected(&card.card_box, idx == sel);
        }
    }

    fn sync_selection_ui(&self) {
        self.sync_selection_styles();
        self.update_caption();
        // Updating overflow fades invalidates the entire viewport. When only
        // selection moves, GTK can repaint just the two affected items.
        let adjustment = self.scroll.hadjustment();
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
                self.row_box.remove(&item.area);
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
        let scrollbar_allowance = if needs_scroll { 18 } else { 0 };
        let card_height = self.config.preview_height_px + self.config.icon_size_px + 34;
        let scroll_height = card_height + scrollbar_allowance;

        let collapsing_extra: i32 = self.collapsing.iter().map(|c| c.current_slot_px).sum();
        let target_vp_w = if needs_scroll {
            layout.viewport_width
        } else {
            let min_vp_w = (MIN_STRIP_WIDTH_PX - FRAME_PADDING_X_PX).max(160);
            let max_no_scroll_vp_w = (layout.max_strip_width - FRAME_PADDING_X_PX).max(min_vp_w);
            animated_viewport_extent(
                layout.content_width,
                collapsing_extra,
                min_vp_w,
                max_no_scroll_vp_w,
            )
        };

        let target_size = (target_vp_w, scroll_height);
        if self.last_scroll_size != Some(target_size) {
            self.scroll.set_size_request(target_vp_w, scroll_height);
            self.last_scroll_size = Some(target_size);
            if !needs_scroll {
                self.window.resize(1, 1);
            }
        }
    }

    fn clamp_scroll_and_indicators(&self) {
        let hadj = self.scroll.hadjustment();
        let needs_scroll = self
            .layout
            .as_ref()
            .map(|l| l.needs_scroll)
            .unwrap_or(false);
        if !needs_scroll && self.collapsing.is_empty() {
            if (hadj.value() - hadj.lower()).abs() > 0.5 {
                hadj.set_value(hadj.lower());
            }
        } else {
            let max_scroll = (hadj.upper() - hadj.page_size()).max(hadj.lower());
            if hadj.value() > max_scroll {
                hadj.set_value(max_scroll);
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
            if needs_scroll {
                PolicyType::Automatic
            } else {
                PolicyType::Never
            },
            PolicyType::Never,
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
                    item.area
                        .set_size_request(sample.slot_px.max(1), item.fixed_height_px);
                }
                item.opacity.set(sample.opacity);
                item.area.queue_draw();
            }
        }

        for idx in finished_indices.into_iter().rev() {
            let item = self.collapsing.remove(idx);
            self.row_box.remove(&item.area);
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

        // Snapshot the closing card *without* selection/hover highlight and *before*
        // stopping live capture so its latest thumbnail stays crisp while fading out.
        let pos = this.cards.iter().position(|c| c.view_id == view_id);
        let snapshot = if animate_collapse {
            pos.and_then(|idx| {
                let card = &this.cards[idx];
                let ctx = card.card_box.style_context();
                ctx.remove_class("selected");
                ctx.remove_class("hovered");
                let scale = this.window.scale_factor().max(1);
                snapshot_widget(&card.card_box, scale)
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
            let card = this.cards.remove(idx);
            let box_idx = this
                .row_box
                .children()
                .iter()
                .position(|c| c == card.event_box.upcast_ref::<gtk::Widget>());
            this.row_box.remove(&card.event_box);

            let spacing = this.config.card_spacing_px;
            let item_offset_px = if idx == 0 {
                if let Some(new_first) = this.cards.first() {
                    new_first.event_box.set_margin_start(0);
                }
                0.0
            } else {
                f64::from(spacing)
            };

            if let Some((surface, snap_w, snap_h)) = snapshot {
                let full_slot_px = snap_w + spacing;
                let opacity = Rc::new(Cell::new(1.0_f64));
                let collapse_area = DrawingArea::new();
                collapse_area.set_halign(Align::Center);
                collapse_area.set_valign(Align::Center);
                collapse_area.set_size_request(full_slot_px.max(1), snap_h.max(1));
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
                        let draw_x = collapse_content_offset(full_f, aw, item_offset_px);
                        cr.save().ok();
                        cr.rectangle(0.0, 0.0, aw, ah);
                        cr.clip();
                        let _ = cr.set_source_surface(&surface, draw_x, 0.0);
                        let _ = cr.paint_with_alpha(alpha);
                        cr.restore().ok();
                        glib::Propagation::Stop
                    });
                }

                this.row_box.pack_start(&collapse_area, false, false, 0);
                if let Some(child_idx) = box_idx {
                    this.row_box.reorder_child(&collapse_area, child_idx as i32);
                }
                collapse_area.show();
                this.collapsing.push(CollapsingCard {
                    area: collapse_area,
                    full_slot_px,
                    current_slot_px: full_slot_px,
                    item_offset_px,
                    fixed_height_px: snap_h.max(1),
                    opacity,
                    started_at: Instant::now(),
                });
            }
        }
        if this.hovered_view_id == Some(view_id) {
            this.hovered_view_id = None;
            this.caption_follows_hover = false;
        }

        let prev_needs_scroll = this
            .layout
            .as_ref()
            .map(|l| l.needs_scroll)
            .unwrap_or(false);
        let new_layout = {
            let sess = this.session.as_ref().expect("non-empty session");
            compute_strip_layout(&sess.windows, this.monitor_width, &this.config)
        };

        let needs_scroll = new_layout.needs_scroll;
        let animating = animate_collapse && !this.collapsing.is_empty();
        this.scroll.set_policy(
            if needs_scroll {
                PolicyType::Automatic
            } else if animating {
                PolicyType::External
            } else {
                PolicyType::Never
            },
            PolicyType::Never,
        );

        let scrollbar_changed = this.has_scrollbar.replace(needs_scroll) != needs_scroll;
        if needs_scroll {
            this.left_nav_btn.show_all();
            this.right_nav_btn.show_all();
        } else {
            this.left_nav_btn.hide();
            this.right_nav_btn.hide();
        }

        this.layout = Some(new_layout);
        // Switch highlight and caption instantaneously to the next window before collapse progresses.
        this.sync_selection_styles();
        this.update_caption();
        if scrollbar_changed {
            this.caption_area.queue_draw();
        }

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
        let needs_scroll = self
            .layout
            .as_ref()
            .map(|l| l.needs_scroll)
            .unwrap_or(false);
        if !self.visible || !needs_scroll {
            let changed = self.fade_left.replace(false) || self.fade_right.replace(false);
            set_nav_indicator(&self.left_nav_btn, &self.left_count_label, Edge::Left, 0);
            set_nav_indicator(&self.right_nav_btn, &self.right_count_label, Edge::Right, 0);
            if changed {
                if let Some(vp) = self.scroll.child() {
                    vp.queue_draw();
                }
            }
            return;
        }

        let hadj = self.scroll.hadjustment();
        let page = hadj.page_size();
        let upper = hadj.upper();
        let (intervals, view_left, view_width, total_width): (Vec<(f64, f64)>, f64, f64, f64) =
            if page > 1.0
                && upper > page + 1.0
                && self
                    .cards
                    .iter()
                    .all(|c| c.event_box.allocation().width() > 0)
            {
                let ivs = self
                    .cards
                    .iter()
                    .map(|c| {
                        let a = c.event_box.allocation();
                        (f64::from(a.x()), f64::from(a.x() + a.width()))
                    })
                    .collect();
                (ivs, hadj.value(), page, upper)
            } else if let Some(ref layout) = self.layout {
                let ivs = layout
                    .cards
                    .iter()
                    .map(|c| (f64::from(c.x_offset), f64::from(c.x_offset + c.card_width)))
                    .collect();
                (
                    ivs,
                    hadj.value(),
                    f64::from(layout.viewport_width),
                    f64::from(layout.content_width),
                )
            } else {
                (Vec::new(), 0.0, 0.0, 0.0)
            };

        let (left_count, right_count) =
            compute_overflow_counts(&intervals, view_left, view_width, total_width);
        let next_fl = left_count > 0;
        let next_fr = right_count > 0;
        let fade_changed = self.fade_left.replace(next_fl) != next_fl
            || self.fade_right.replace(next_fr) != next_fr;

        set_nav_indicator(
            &self.left_nav_btn,
            &self.left_count_label,
            Edge::Left,
            left_count,
        );
        set_nav_indicator(
            &self.right_nav_btn,
            &self.right_count_label,
            Edge::Right,
            right_count,
        );

        if fade_changed {
            if let Some(vp) = self.scroll.child() {
                vp.queue_draw();
            }
        }
    }

    pub fn on_frame_ready(&self, view_id: i64) {
        if !self.visible {
            return;
        }
        for card in &self.cards {
            if card.view_id == view_id {
                card.preview_area.queue_draw();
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
        self.caption_follows_hover = false;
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

fn draw_rounded_preview(
    area: &DrawingArea,
    cr: &cairo::Context,
    view_id: i64,
    radius: f64,
    is_light: bool,
    placeholder_icon: Option<&Pixbuf>,
) {
    let aw = f64::from(area.allocated_width());
    let ah = f64::from(area.allocated_height());
    if aw <= 1.0 || ah <= 1.0 {
        return;
    }

    let _ = cr.save();
    cairo_rounded_rect(cr, 0.0, 0.0, aw, ah, radius);
    cr.clip();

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
            let box_aspect = aw / ah;
            let src_aspect = sw / sh;
            let aspect_diff = (src_aspect / box_aspect - 1.0).abs();

            let scale = if aspect_diff <= 0.22 {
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
            let _ = cr.paint();
        }
    } else if let Some(pb) = placeholder_icon {
        let pw = f64::from(pb.width());
        let ph = f64::from(pb.height());
        let ox = ((aw - pw) * 0.5).floor();
        let oy = ((ah - ph) * 0.5).floor();
        gtk::gdk::prelude::GdkContextExt::set_source_pixbuf(cr, pb, ox, oy);
        let _ = cr.paint_with_alpha(0.65);
    }

    let _ = cr.restore();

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

#[cfg(test)]
pub(crate) fn assert_horizontal_switcher_gtk_invariants() {
    use kanso_switcher_core::model::{WindowEntry, WindowGeometry};

    let paths = KansoSwitcherPaths::new(None);
    let wf_ipc = Rc::new(RefCell::new(WayfireIpcClient::new()));
    let cfg = SwitcherConfig::default();
    let ui = HorizontalSwitcher::new(paths, wf_ipc, cfg.clone(), ThemeMode::Dark);
    let icon_index = DesktopIconIndex::default();
    let mut icon_cache = IconCache::new();
    let windows: Vec<WindowEntry> = (1..=3)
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
            minimized: id == 3,
            sticky: false,
            fullscreen: false,
            wset_index: 1,
            icon_name: None,
        })
        .collect();
    let session = SwitcherSession::open(windows, StepDirection::Next, false).unwrap();
    HorizontalSwitcher::present_session(
        &ui,
        session,
        cfg,
        ThemeMode::Dark,
        &icon_index,
        &mut icon_cache,
        1920,
        false,
    );

    {
        let mut s = ui.borrow_mut();
        assert_eq!(s.cards.len(), 3);
        assert_eq!(
            s.cards[0]
                .event_box
                .accessible()
                .and_then(|a| a.accessible_name())
                .as_deref(),
            Some("Window 1 — app-1")
        );
        assert_eq!(
            s.cards[2]
                .event_box
                .accessible()
                .and_then(|a| a.accessible_name())
                .as_deref(),
            Some("Window 3 — app-3 (minimized)")
        );
        assert!(s.caption_area.style_context().has_class("kanso-subtitle"));

        let no_mods = ModifierType::empty();
        s.window.set_direction(gtk::TextDirection::Ltr);
        // Observe the actual fill on consecutive taps without waiting for a fade.
        for (mods, from, to) in [(no_mods, 1, 2), (ModifierType::SHIFT_MASK, 2, 1)] {
            s.handle_key_press(keys::Tab, mods);
            crate::ui_common::assert_selection_fill(&s.cards[to].card_box, true);
            crate::ui_common::assert_selection_fill(&s.cards[from].card_box, false);
        }

        // LTR: Right advances selection (1 -> 2), Left moves backward (2 -> 1).
        assert_eq!(s.session.as_ref().unwrap().selected, 1);
        assert_eq!(
            s.handle_key_press(keys::Right, no_mods),
            glib::Propagation::Stop
        );
        assert_eq!(s.session.as_ref().unwrap().selected, 2);
        assert_eq!(
            s.handle_key_press(keys::Left, no_mods),
            glib::Propagation::Stop
        );
        assert_eq!(s.session.as_ref().unwrap().selected, 1);

        // RTL: Left advances selection (1 -> 2), Right moves backward (2 -> 1).
        s.window.set_direction(gtk::TextDirection::Rtl);
        assert_eq!(
            s.handle_key_press(keys::Left, no_mods),
            glib::Propagation::Stop
        );
        assert_eq!(s.session.as_ref().unwrap().selected, 2);
        assert_eq!(
            s.handle_key_press(keys::Right, no_mods),
            glib::Propagation::Stop
        );
        assert_eq!(s.session.as_ref().unwrap().selected, 1);

        // Keypad Home / End / Tab work cleanly.
        assert_eq!(
            s.handle_key_press(keys::KP_Home, no_mods),
            glib::Propagation::Stop
        );
        assert_eq!(s.session.as_ref().unwrap().selected, 0);
        assert_eq!(
            s.handle_key_press(keys::KP_End, no_mods),
            glib::Propagation::Stop
        );
        assert_eq!(s.session.as_ref().unwrap().selected, 2);
        assert_eq!(
            s.handle_key_press(keys::KP_Tab, ModifierType::SHIFT_MASK),
            glib::Propagation::Stop
        );
        assert_eq!(s.session.as_ref().unwrap().selected, 1);
        s.window.set_direction(gtk::TextDirection::Ltr);
    }

    // Reduced motion: closing a window skips the 200ms collapse animation and finishes immediately.
    let settings = gtk::Settings::default().unwrap();
    let prev_anim = settings.is_gtk_enable_animations();
    settings.set_gtk_enable_animations(false);
    HorizontalSwitcher::apply_closed_window(&ui, 2);
    {
        let s = ui.borrow();
        assert_eq!(s.cards.len(), 2);
        assert!(
            s.collapsing.is_empty(),
            "reduced motion must skip close collapse animation"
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
    fn horizontal_key_mapping_mirrors_arrows_in_rtl_and_supports_keypad() {
        let none = ModifierType::empty();
        let shift = ModifierType::SHIFT_MASK;
        let super_alt = ModifierType::SUPER_MASK | ModifierType::MOD1_MASK;
        let super_alt_shift = super_alt | ModifierType::SHIFT_MASK;

        assert_eq!(
            map_horizontal_key(keys::Right, none, false),
            Some(HorizontalKeyAction::Step(StepDirection::Next))
        );
        assert_eq!(
            map_horizontal_key(keys::Left, none, false),
            Some(HorizontalKeyAction::Step(StepDirection::Prev))
        );
        assert_eq!(
            map_horizontal_key(keys::Right, none, true),
            Some(HorizontalKeyAction::Step(StepDirection::Prev))
        );
        assert_eq!(
            map_horizontal_key(keys::Left, none, true),
            Some(HorizontalKeyAction::Step(StepDirection::Next))
        );
        assert_eq!(
            map_horizontal_key(keys::KP_Right, none, true),
            Some(HorizontalKeyAction::Step(StepDirection::Prev))
        );
        assert_eq!(
            map_horizontal_key(keys::KP_Left, none, true),
            Some(HorizontalKeyAction::Step(StepDirection::Next))
        );
        assert_eq!(
            map_horizontal_key(keys::KP_Up, none, false),
            Some(HorizontalKeyAction::Step(StepDirection::Prev))
        );
        assert_eq!(
            map_horizontal_key(keys::KP_Down, none, false),
            Some(HorizontalKeyAction::Step(StepDirection::Next))
        );
        assert_eq!(
            map_horizontal_key(keys::KP_Home, none, false),
            Some(HorizontalKeyAction::SelectFirst)
        );
        assert_eq!(
            map_horizontal_key(keys::KP_End, none, false),
            Some(HorizontalKeyAction::SelectLast)
        );
        assert_eq!(
            map_horizontal_key(keys::KP_Tab, none, false),
            Some(HorizontalKeyAction::Step(StepDirection::Next))
        );
        assert_eq!(
            map_horizontal_key(keys::KP_Tab, shift, false),
            Some(HorizontalKeyAction::Step(StepDirection::Prev))
        );
        assert_eq!(
            map_horizontal_key(keys::Tab, super_alt, false),
            Some(HorizontalKeyAction::SwitchToScale {
                all_workspaces: false
            })
        );
        assert_eq!(
            map_horizontal_key(keys::ISO_Left_Tab, super_alt_shift, false),
            Some(HorizontalKeyAction::SwitchToScale {
                all_workspaces: true
            })
        );
        assert_eq!(
            map_horizontal_key(keys::Escape, super_alt, false),
            Some(HorizontalKeyAction::SwitchToExpo)
        );
    }
}
