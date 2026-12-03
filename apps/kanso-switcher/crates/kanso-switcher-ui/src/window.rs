use crate::capture;
use crate::layer_shell::{self, Edge, KeyboardMode, Layer};
use crate::style::{create_provider, reload_provider};
use gtk::cairo::{self, Operator};
use gtk::gdk::keys::constants as keys;
use gtk::gdk::{Display, EventMask, EventScroll, ModifierType, NotifyType, ScrollDirection};
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::pango::{self, EllipsizeMode};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, CssProvider, DrawingArea, EventBox, IconLookupFlags, IconSize,
    IconTheme, Image, Label, Orientation, PolicyType, ReliefStyle, ScrolledWindow, Window,
    WindowType,
};
use kanso_switcher_core::config::{load_switcher_config, SwitcherConfig, WorkspaceFilter};
use kanso_switcher_core::icon::{fingerprint_app_dirs, DesktopIconIndex};
use kanso_switcher_core::ipc::{IpcRequest, IpcResponse};
use kanso_switcher_core::layout::{
    caption_target_baseline, compute_overflow_counts, compute_strip_layout, scroll_offset_for_card,
    StripLayout,
};
use kanso_switcher_core::model::{StepDirection, SwitcherSession};
use kanso_switcher_core::paths::{
    fingerprint_theme_files, read_theme_mode, KansoSwitcherPaths, ThemeMode,
};
use kanso_switcher_core::wayfire::WayfireIpc;
use std::cell::{Cell, RefCell};
use std::ffi::{c_int, c_void};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

struct CardWidgets {
    view_id: i64,
    event_box: EventBox,
    card_box: GtkBox,
    preview_area: DrawingArea,
    selected_flag: Rc<Cell<bool>>,
}

struct SwitcherDaemon {
    paths: KansoSwitcherPaths,
    config: SwitcherConfig,
    icon_index: DesktopIconIndex,
    apps_fingerprint: u64,
    theme_fingerprint: u64,
    theme_mode: ThemeMode,

    session: Option<SwitcherSession>,
    layout: Option<StripLayout>,
    cards: Vec<CardWidgets>,
    hovered_index: Option<usize>,
    caption_follows_hover: bool,
    visible: bool,
    opened_at: Option<Instant>,

    provider: CssProvider,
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

impl SwitcherDaemon {
    fn new(paths: KansoSwitcherPaths) -> Rc<RefCell<Self>> {
        let config = load_switcher_config(&paths);
        let app_dirs = paths.application_dirs();
        let apps_fingerprint = fingerprint_app_dirs(&app_dirs);
        let theme_fingerprint = fingerprint_theme_files(&paths);
        let icon_index = DesktopIconIndex::build(&app_dirs);
        let theme_mode = read_theme_mode(&paths);

        let provider = create_provider(&paths);
        let layer_supported = layer_shell::is_supported();

        // Transparent fullscreen backdrop on Overlay layer for click-outside-to-cancel
        // and global mouse-wheel scrolling anywhere on screen while the switcher is open.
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

        // Centered horizontal switcher strip on Overlay layer with Exclusive keyboard focus.
        let window = Window::new(WindowType::Toplevel);
        window.set_title("Kanso Switcher");
        window.set_decorated(false);
        window.set_resizable(false);
        window.set_skip_taskbar_hint(true);
        window.set_skip_pager_hint(true);
        window.set_app_paintable(true);
        window.style_context().add_class("kanso-switcher-window");
        apply_rgba_visual(&window);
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
            // Unanchored on all four edges -> compositor centers surface on active output.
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
        scroll.set_overlay_scrolling(false);
        scroll.set_propagate_natural_height(true);
        scroll.set_propagate_natural_width(false);
        scroll.add_events(
            EventMask::BUTTON_PRESS_MASK | EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK,
        );
        scroll.style_context().add_class("kanso-switcher-scroll");

        let row_box = GtkBox::new(Orientation::Horizontal, config.card_spacing_px);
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
                // GtkViewport's bin_window translation (-hadj.value) is applied automatically
                // by ContainerExt::propagate_draw.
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

        let (left_nav_btn, left_count_label) = build_nav_button("go-previous-symbolic", true);
        let (right_nav_btn, right_count_label) = build_nav_button("go-next-symbolic", false);

        let strip_hbox = GtkBox::new(Orientation::Horizontal, 8);
        strip_hbox.set_valign(Align::Center);
        strip_hbox.pack_start(&left_nav_btn, false, false, 0);
        strip_hbox.pack_start(&scroll, false, false, 0);
        strip_hbox.pack_start(&right_nav_btn, false, false, 0);

        // Fixed-height custom DrawingArea renders the single-line caption locked to the
        // primary UI font's baseline. This prevents fallback fonts with oversized logical
        // ascent/descent (e.g. Tibetan, hieroglyphs, combining marks) from resizing the
        // switcher or pushing/clipping regular Latin text out of the caption band.
        let has_scrollbar = Rc::new(Cell::new(false));
        let caption_text = Rc::new(RefCell::new(String::new()));
        let caption_area = DrawingArea::new();
        caption_area.set_hexpand(true);
        caption_area.set_vexpand(false);
        caption_area.set_size_request(1, 52);
        caption_area.add_events(
            EventMask::BUTTON_PRESS_MASK | EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK,
        );
        caption_area.style_context().add_class("title-4");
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

                // Reference baseline strictly from the primary UI font ("Ag") so mixed-script
                // fallback font line-gaps never shift or clip regular characters.
                let ref_layout = area.create_pango_layout(Some("Ag"));
                let (_ref_ink, ref_log) = ref_layout.pixel_extents();
                let ref_h = f64::from(ref_log.height().max(1));
                let ref_baseline = f64::from(ref_layout.baseline()) / f64::from(pango::SCALE);
                // When the horizontal scrollbar is visible, the slider's bottom edge sits 2px
                // above the bottom of the scroll container (slider vertical margin: 2px), and
                // the window's bottom edge sits 1px below `caption_area` (frame border-bottom: 1px).
                let top_above_area = if has_scrollbar_rc.get() { 2.0 } else { 0.0 };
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

        let daemon = Rc::new(RefCell::new(Self {
            paths,
            config,
            icon_index,
            apps_fingerprint,
            theme_fingerprint,
            theme_mode,
            session: None,
            layout: None,
            cards: Vec::new(),
            hovered_index: None,
            caption_follows_hover: false,
            visible: false,
            opened_at: None,
            provider,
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

        Self::connect_signals(&daemon);
        daemon
    }

    fn connect_signals(daemon: &Rc<RefCell<Self>>) {
        let (backdrop, window, scroll, caption_area, left_nav_btn, right_nav_btn) = {
            let s = daemon.borrow();
            (
                s.backdrop.clone(),
                s.window.clone(),
                s.scroll.clone(),
                s.caption_area.clone(),
                s.left_nav_btn.clone(),
                s.right_nav_btn.clone(),
            )
        };

        // Click outside cancels switcher without changing focus.
        {
            let d = Rc::clone(daemon);
            backdrop.connect_button_press_event(move |_, _| {
                if let Ok(mut state) = d.try_borrow_mut() {
                    state.cancel_and_hide();
                }
                glib::Propagation::Stop
            });
        }

        // Side scroll arrow buttons: left-click pages left/right, right-click cancels,
        // wheel scrolls the horizontal strip.
        for (btn, delta) in [(&left_nav_btn, -280.0_f64), (&right_nav_btn, 280.0_f64)] {
            let d_click = Rc::clone(daemon);
            btn.connect_clicked(move |_| {
                if let Ok(state) = d_click.try_borrow() {
                    state.scroll_by(delta);
                }
            });

            let d_rclick = Rc::clone(daemon);
            btn.connect_button_press_event(move |_, ev| {
                if ev.button() == 3 {
                    if let Ok(mut state) = d_rclick.try_borrow_mut() {
                        state.cancel_and_hide();
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });

            let d_scroll = Rc::clone(daemon);
            btn.connect_scroll_event(move |_, ev| {
                if let Ok(state) = d_scroll.try_borrow() {
                    return state.handle_scroll(ev);
                }
                glib::Propagation::Stop
            });
        }

        // Keep left/right arrow & hidden-card counts synced live as scroll offset changes.
        let hadj = scroll.hadjustment();
        {
            let d_adj = Rc::clone(daemon);
            hadj.connect_value_changed(move |_| {
                if let Ok(state) = d_adj.try_borrow() {
                    state.update_scroll_indicators();
                }
            });
        }
        {
            let d_adj = Rc::clone(daemon);
            hadj.connect_changed(move |_| {
                if let Ok(state) = d_adj.try_borrow() {
                    state.update_scroll_indicators();
                }
            });
        }

        // Right-click anywhere on the switcher strip or scroll viewport cancels without switching.
        {
            let d = Rc::clone(daemon);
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
            let d = Rc::clone(daemon);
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
            let d = Rc::clone(daemon);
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
            let d = Rc::clone(daemon);
            caption_area.connect_scroll_event(move |_, ev| {
                if let Ok(state) = d.try_borrow() {
                    return state.handle_scroll(ev);
                }
                glib::Propagation::Stop
            });
        }

        // Scroll anywhere on screen (backdrop, switcher strip, or scroll container)
        // scrolls the horizontal window list smoothly.
        {
            let d = Rc::clone(daemon);
            backdrop.connect_scroll_event(move |_, ev| {
                if let Ok(state) = d.try_borrow() {
                    return state.handle_scroll(ev);
                }
                glib::Propagation::Stop
            });
        }
        {
            let d = Rc::clone(daemon);
            window.connect_scroll_event(move |_, ev| {
                if let Ok(state) = d.try_borrow() {
                    return state.handle_scroll(ev);
                }
                glib::Propagation::Stop
            });
        }
        {
            let d = Rc::clone(daemon);
            scroll.connect_scroll_event(move |_, ev| {
                if let Ok(state) = d.try_borrow() {
                    return state.handle_scroll(ev);
                }
                glib::Propagation::Stop
            });
        }

        // Prevent window close from killing daemon.
        {
            let d = Rc::clone(daemon);
            window.connect_delete_event(move |_, _| {
                if let Ok(mut state) = d.try_borrow_mut() {
                    state.cancel_and_hide();
                }
                glib::Propagation::Stop
            });
        }

        // Keyboard navigation while overlay has exclusive focus.
        {
            let d = Rc::clone(daemon);
            window.connect_key_press_event(move |_, ev| {
                let key = ev.keyval();
                let shift = ev.state().contains(ModifierType::SHIFT_MASK);

                if let Ok(mut state) = d.try_borrow_mut() {
                    if !state.visible {
                        return glib::Propagation::Proceed;
                    }
                    match key {
                        keys::Escape => {
                            state.cancel_and_hide();
                            return glib::Propagation::Stop;
                        }
                        keys::Return | keys::KP_Enter | keys::space => {
                            state.commit_and_hide();
                            return glib::Propagation::Stop;
                        }
                        keys::Right | keys::KP_Right | keys::Down | keys::l => {
                            state.step_selection(StepDirection::Next);
                            return glib::Propagation::Stop;
                        }
                        keys::Left | keys::KP_Left | keys::Up | keys::h => {
                            state.step_selection(StepDirection::Prev);
                            return glib::Propagation::Stop;
                        }
                        keys::Tab => {
                            let dir = if shift {
                                StepDirection::Prev
                            } else {
                                StepDirection::Next
                            };
                            state.step_selection(dir);
                            return glib::Propagation::Stop;
                        }
                        keys::ISO_Left_Tab => {
                            state.step_selection(StepDirection::Prev);
                            return glib::Propagation::Stop;
                        }
                        keys::Home => {
                            state.caption_follows_hover = false;
                            if let Some(ref mut sess) = state.session {
                                sess.select_first();
                            }
                            state.sync_selection_ui();
                            return glib::Propagation::Stop;
                        }
                        keys::End => {
                            state.caption_follows_hover = false;
                            if let Some(ref mut sess) = state.session {
                                sess.select_last();
                            }
                            state.sync_selection_ui();
                            return glib::Propagation::Stop;
                        }
                        _ => {}
                    }
                }
                glib::Propagation::Proceed
            });
        }

        // Backup Alt key-release detection via GTK in addition to wl_keyboard listener.
        {
            let d = Rc::clone(daemon);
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

        // If focus unexpectedly leaves the overlay (e.g., lock screen or launcher), cancel cleanly.
        {
            let d = Rc::clone(daemon);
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

    fn reload(&mut self) {
        self.config = load_switcher_config(&self.paths);
        self.theme_mode = read_theme_mode(&self.paths);
        self.theme_fingerprint = fingerprint_theme_files(&self.paths);
        reload_provider(&self.provider, &self.paths);
        self.row_box.set_spacing(self.config.card_spacing_px);

        let app_dirs = self.paths.application_dirs();
        self.apps_fingerprint = fingerprint_app_dirs(&app_dirs);
        self.icon_index = DesktopIconIndex::build(&app_dirs);

        self.sync_caption_height();
        if self.visible {
            for card in &self.cards {
                card.preview_area.queue_draw();
            }
            self.caption_area.queue_draw();
        }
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

    fn refresh_if_stale(&mut self) {
        let current_mode = read_theme_mode(&self.paths);
        let current_theme_fp = fingerprint_theme_files(&self.paths);
        if current_mode != self.theme_mode || current_theme_fp != self.theme_fingerprint {
            self.theme_mode = current_mode;
            self.theme_fingerprint = current_theme_fp;
            reload_provider(&self.provider, &self.paths);
        }

        let app_dirs = self.paths.application_dirs();
        let fp = fingerprint_app_dirs(&app_dirs);
        if fp != self.apps_fingerprint {
            self.apps_fingerprint = fp;
            self.icon_index = DesktopIconIndex::build(&app_dirs);
        }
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

    fn handle_scroll(&self, ev: &EventScroll) -> glib::Propagation {
        if !self.visible {
            return glib::Propagation::Proceed;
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

    fn handle_open_or_step(
        daemon: &Rc<RefCell<Self>>,
        direction: StepDirection,
        hold_mode: bool,
        all_workspaces_override: Option<bool>,
    ) -> IpcResponse {
        {
            let mut state = daemon.borrow_mut();
            if state.visible {
                state.caption_follows_hover = false;
                if let Some(ref mut sess) = state.session {
                    if hold_mode {
                        sess.hold_mode = true;
                    }
                    sess.step(direction);
                }
                state.sync_selection_ui();
                let (count, sel) = state
                    .session
                    .as_ref()
                    .map(|s| (s.windows.len(), s.selected))
                    .unwrap_or((0, 0));
                return IpcResponse {
                    ok: true,
                    visible: true,
                    window_count: Some(count),
                    selected_index: Some(sel),
                    message: None,
                };
            }
        }

        // Currently hidden -> query Wayfire IPC for fresh MRU window list.
        let (filter, include_minimized, wf_socket) = {
            let mut state = daemon.borrow_mut();
            state.config = load_switcher_config(&state.paths);
            state.refresh_if_stale();
            let filter = match all_workspaces_override {
                Some(true) => WorkspaceFilter::All,
                Some(false) => WorkspaceFilter::Current,
                None => state.config.workspace_filter,
            };
            (
                filter,
                state.config.include_minimized,
                state.paths.wayfire_socket(),
            )
        };

        let Some(sock_path) = wf_socket else {
            return IpcResponse::err("Wayfire IPC socket not found");
        };

        let query_res = WayfireIpc::connect(&sock_path)
            .and_then(|mut ipc| ipc.query_windows(filter, include_minimized));
        let (focused_output, mut windows) = match query_res {
            Ok(pair) => pair,
            Err(err) => return IpcResponse::err(err),
        };

        if windows.is_empty() {
            return IpcResponse {
                ok: true,
                visible: false,
                window_count: Some(0),
                selected_index: None,
                message: None,
            };
        }

        let monitor_width = focused_output
            .as_ref()
            .map(|o| o.width.round() as i32)
            .filter(|&w| w > 0)
            .unwrap_or(1920);

        // Resolve .desktop icon hints for every window.
        {
            let state = daemon.borrow();
            for win in &mut windows {
                win.icon_name = state.icon_index.resolve_icon(&win.app_id);
            }
        }

        let Some(session) = SwitcherSession::open(windows, direction, hold_mode) else {
            return IpcResponse::ok(false);
        };

        let count = session.windows.len();
        let selected = session.selected;

        {
            let mut state = daemon.borrow_mut();
            state.present_session(daemon, session, monitor_width);
        }

        IpcResponse {
            ok: true,
            visible: true,
            window_count: Some(count),
            selected_index: Some(selected),
            message: None,
        }
    }

    fn present_session(
        &mut self,
        daemon_rc: &Rc<RefCell<Self>>,
        session: SwitcherSession,
        monitor_width: i32,
    ) {
        capture::stop_all_captures();

        // Bind Wayfire views to Wayland ext_foreign_toplevel handles for live previews.
        capture::bind_windows(&session.windows);

        let layout = compute_strip_layout(&session.windows, monitor_width, &self.config);
        self.rebuild_cards(daemon_rc, &session, &layout);

        let scale_factor = self.window.scale_factor().max(1);
        let interval_ms = self.config.capture_interval_ms();
        if capture::capture_available() {
            for (win, card_geo) in session.windows.iter().zip(layout.cards.iter()) {
                let target_w = card_geo.preview_width * scale_factor;
                let target_h = card_geo.preview_height * scale_factor;
                capture::start_capture(win.id, target_w, target_h, interval_ms);
            }
        }

        // Size horizontal scroll viewport cleanly to fit row (or cap at monitor ratio).
        let scrollbar_allowance = if layout.needs_scroll { 18 } else { 0 };
        let card_height = self.config.preview_height_px + self.config.icon_size_px + 34;
        self.scroll
            .set_size_request(layout.viewport_width, card_height + scrollbar_allowance);
        self.scroll.set_policy(
            if layout.needs_scroll {
                PolicyType::Automatic
            } else {
                PolicyType::Never
            },
            PolicyType::Never,
        );

        let needs_scroll = layout.needs_scroll;
        self.has_scrollbar.set(needs_scroll);
        self.sync_caption_height();
        self.caption_area
            .set_visible(self.config.show_selected_title);
        self.session = Some(session);
        self.layout = Some(layout);
        self.hovered_index = None;
        self.caption_follows_hover = false;
        self.visible = true;
        self.opened_at = Some(Instant::now());

        if layer_shell::is_supported() {
            // None -> Wayfire places both surfaces on the active focused output.
            layer_shell::set_monitor(&self.backdrop, None);
            layer_shell::set_monitor(&self.window, None);
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::Exclusive);
        }

        self.sync_selection_ui();

        self.backdrop.show_all();
        self.window.resize(1, 1);
        self.window.show_all();
        if !needs_scroll {
            self.left_nav_btn.hide();
            self.right_nav_btn.hide();
        }
        if !self.config.show_selected_title {
            self.caption_area.hide();
        }
        self.update_scroll_indicators();
        self.window.present();
        capture::set_watched_window(&self.window);

        // Re-align scroll & side overflow counts once GTK completes initial layout allocation
        // (ensures opening directly on the last card via Alt+Shift+Tab brings it 100% into view).
        let d_post = Rc::downgrade(daemon_rc);
        glib::idle_add_local_once(move || {
            if let Some(d) = d_post.upgrade() {
                if let Ok(state) = d.try_borrow() {
                    if state.visible {
                        state.scroll_selected_into_view();
                        state.update_scroll_indicators();
                    }
                }
            }
        });
    }

    fn rebuild_cards(
        &mut self,
        daemon_rc: &Rc<RefCell<Self>>,
        session: &SwitcherSession,
        layout: &StripLayout,
    ) {
        for child in self.row_box.children() {
            self.row_box.remove(&child);
        }
        self.cards.clear();
        self.row_box.set_spacing(self.config.card_spacing_px);

        let icon_theme = IconTheme::default();
        let icon_size = self.config.icon_size_px;
        let corner_radius = f64::from(self.config.preview_corner_radius_px);
        let is_light = self.theme_mode == ThemeMode::Light;

        for (idx, (win, card_geo)) in session.windows.iter().zip(layout.cards.iter()).enumerate() {
            let is_selected = idx == session.selected;
            let selected_flag = Rc::new(Cell::new(is_selected));
            let hovered_flag = Rc::new(Cell::new(false));

            // Use an InputOnly overlay window ABOVE child widgets (`set_above_child(true)`)
            // so DrawingArea's own GdkWindow never swallows clicks, hover, or scroll events.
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

            let vbox = GtkBox::new(Orientation::Vertical, 8);
            vbox.set_halign(Align::Center);
            vbox.set_valign(Align::Center);
            vbox.style_context().add_class("kanso-switcher-card");
            if is_selected {
                vbox.style_context().add_class("selected");
            }
            if win.minimized {
                vbox.style_context().add_class("minimized");
            }

            // Resolve crisp app icon Pixbuf (used both underneath AND as placeholder before first frame).
            let candidates = self.icon_index.icon_candidates(&win.app_id);
            let icon_pb = load_icon_pixbuf(&candidates, icon_theme.as_ref(), icon_size);
            let placeholder_pb = load_icon_pixbuf(&candidates, icon_theme.as_ref(), 48);

            // Top: live rounded-corner window preview DrawingArea.
            let preview_area = DrawingArea::new();
            preview_area.set_size_request(card_geo.preview_width, card_geo.preview_height);
            preview_area.set_halign(Align::Center);
            preview_area.set_valign(Align::Center);

            let view_id = win.id;
            let sel_for_draw = Rc::clone(&selected_flag);
            let hov_for_draw = Rc::clone(&hovered_flag);
            preview_area.connect_draw(move |area, cr| {
                draw_rounded_preview(
                    area,
                    cr,
                    view_id,
                    corner_radius,
                    sel_for_draw.get(),
                    hov_for_draw.get(),
                    is_light,
                    placeholder_pb.as_ref(),
                );
                glib::Propagation::Stop
            });

            // Underneath: centered app icon.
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

            // Subtle colorless hover highlight alongside the active accent selection,
            // overriding the bottom title caption while the pointer hovers this card.
            {
                let vbox_enter = vbox.clone();
                let preview_enter = preview_area.clone();
                let hov_enter = Rc::clone(&hovered_flag);
                let d_enter = Rc::clone(daemon_rc);
                event_box.connect_enter_notify_event(move |_, ev| {
                    if ev.detail() != NotifyType::Inferior {
                        hov_enter.set(true);
                        vbox_enter.style_context().add_class("hovered");
                        preview_enter.queue_draw();
                        if let Ok(mut state) = d_enter.try_borrow_mut() {
                            state.hovered_index = Some(idx);
                            state.caption_follows_hover = true;
                            state.update_caption();
                        }
                    }
                    glib::Propagation::Proceed
                });
            }
            {
                let vbox_leave = vbox.clone();
                let preview_leave = preview_area.clone();
                let hov_leave = Rc::clone(&hovered_flag);
                let d_leave = Rc::clone(daemon_rc);
                event_box.connect_leave_notify_event(move |_, ev| {
                    if ev.detail() != NotifyType::Inferior {
                        hov_leave.set(false);
                        vbox_leave.style_context().remove_class("hovered");
                        preview_leave.queue_draw();
                        if let Ok(mut state) = d_leave.try_borrow_mut() {
                            if state.hovered_index == Some(idx) {
                                state.hovered_index = None;
                                state.caption_follows_hover = false;
                                state.update_caption();
                            }
                        }
                    }
                    glib::Propagation::Proceed
                });
            }

            // Forward scroll events over cards directly to the horizontal strip.
            {
                let d_scroll = Rc::clone(daemon_rc);
                event_box.connect_scroll_event(move |_, ev| {
                    if let Ok(state) = d_scroll.try_borrow() {
                        return state.handle_scroll(ev);
                    }
                    glib::Propagation::Stop
                });
            }

            // Left-click anywhere on a card switches to that window; right-click cancels.
            let d_click = Rc::clone(daemon_rc);
            event_box.connect_button_press_event(move |_, ev| match ev.button() {
                1 => {
                    if let Ok(mut state) = d_click.try_borrow_mut() {
                        if let Some(ref mut sess) = state.session {
                            sess.select(idx);
                        }
                        state.commit_and_hide();
                    }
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

            self.row_box.pack_start(&event_box, false, false, 0);
            self.cards.push(CardWidgets {
                view_id: win.id,
                event_box,
                card_box: vbox,
                preview_area,
                selected_flag,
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
        let target_idx = if self.caption_follows_hover {
            self.hovered_index.unwrap_or(sess.selected)
        } else {
            sess.selected
        };
        if let Some(win) = sess
            .windows
            .get(target_idx)
            .or_else(|| sess.selected_window())
        {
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

    fn sync_selection_ui(&self) {
        let Some(ref sess) = self.session else {
            return;
        };
        let sel = sess.selected;

        for (idx, card) in self.cards.iter().enumerate() {
            let is_sel = idx == sel;
            card.selected_flag.set(is_sel);
            let ctx = card.card_box.style_context();
            if is_sel {
                ctx.add_class("selected");
            } else {
                ctx.remove_class("selected");
            }
            card.preview_area.queue_draw();
        }

        self.update_caption();
        self.scroll_selected_into_view();
        self.update_scroll_indicators();
    }

    fn update_scroll_indicators(&self) {
        let needs_scroll = self
            .layout
            .as_ref()
            .map(|l| l.needs_scroll)
            .unwrap_or(false);
        if !self.visible || !needs_scroll {
            let changed = self.fade_left.replace(false) || self.fade_right.replace(false);
            set_nav_indicator(&self.left_nav_btn, &self.left_count_label, 0);
            set_nav_indicator(&self.right_nav_btn, &self.right_count_label, 0);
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

        set_nav_indicator(&self.left_nav_btn, &self.left_count_label, left_count);
        set_nav_indicator(&self.right_nav_btn, &self.right_count_label, right_count);

        if fade_changed {
            if let Some(vp) = self.scroll.child() {
                vp.queue_draw();
            }
        }
    }

    fn on_frame_ready(&self, view_id: i64) {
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

    fn on_kb_enter(&mut self, alt_held: bool) {
        if !self.visible {
            return;
        }
        let hold_mode = self.session.as_ref().map(|s| s.hold_mode).unwrap_or(false);
        if hold_mode && !alt_held {
            // Fast Alt+Tab tap: Alt was already released before wl_keyboard.enter arrived.
            self.commit_and_hide();
        }
    }

    fn on_alt_released(&mut self) {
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

        // Sync Wayland display so Wayfire unmaps the exclusive-keyboard overlay BEFORE
        // we send `window-rules/focus-view` over Wayfire IPC.
        if let Some(disp) = Display::default() {
            disp.sync();
        }

        if let Some((view_id, was_minimized)) = target {
            if let Some(sock) = self.paths.wayfire_socket() {
                if let Ok(mut ipc) = WayfireIpc::connect(&sock) {
                    if let Err(err) = ipc.activate_window(view_id, was_minimized) {
                        eprintln!("[kanso-switcher] {err}");
                    }
                }
            }
        }
    }

    fn cancel_and_hide(&mut self) {
        self.hide_surfaces();
    }

    fn hide_surfaces(&mut self) {
        capture::stop_all_captures();
        self.visible = false;
        self.opened_at = None;
        self.session = None;
        self.layout = None;
        self.hovered_index = None;
        self.caption_follows_hover = false;
        self.window.hide();
        self.backdrop.hide();
    }
}

/* ---------------- C -> Rust Wayland callbacks ---------------- */

struct CallbackCtx {
    daemon: Weak<RefCell<SwitcherDaemon>>,
}

extern "C" fn on_wl_kb_enter(alt_held: c_int, user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let ctx = unsafe { &*(user_data as *const CallbackCtx) };
    let weak = ctx.daemon.clone();
    let held = alt_held != 0;
    glib::idle_add_local_once(move || {
        if let Some(d) = weak.upgrade() {
            if let Ok(mut state) = d.try_borrow_mut() {
                state.on_kb_enter(held);
            }
        }
    });
}

extern "C" fn on_wl_alt_release(user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let ctx = unsafe { &*(user_data as *const CallbackCtx) };
    let weak = ctx.daemon.clone();
    glib::idle_add_local_once(move || {
        if let Some(d) = weak.upgrade() {
            if let Ok(mut state) = d.try_borrow_mut() {
                state.on_alt_released();
            }
        }
    });
}

extern "C" fn on_wl_frame_ready(view_id: i64, user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let ctx = unsafe { &*(user_data as *const CallbackCtx) };
    let weak = ctx.daemon.clone();
    glib::idle_add_local_once(move || {
        if let Some(d) = weak.upgrade() {
            if let Ok(state) = d.try_borrow() {
                state.on_frame_ready(view_id);
            }
        }
    });
}

/* ---------------- Drawing & Icon Helpers ---------------- */

fn build_nav_button(icon_name: &str, arrow_first: bool) -> (Button, Label) {
    let btn = Button::new();
    btn.set_relief(ReliefStyle::None);
    btn.set_can_focus(false);
    btn.set_valign(Align::Center);
    btn.set_halign(Align::Center);
    btn.add_events(
        EventMask::BUTTON_PRESS_MASK | EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK,
    );
    btn.style_context().add_class("kanso-switcher-nav-btn");
    btn.style_context().add_class("empty");
    btn.set_sensitive(false);

    let hbox = GtkBox::new(Orientation::Horizontal, 6);
    hbox.set_halign(Align::Center);
    hbox.set_valign(Align::Center);

    let icon = Image::from_icon_name(Some(icon_name), IconSize::Dialog);
    icon.set_pixel_size(44);
    icon.set_valign(Align::Center);

    let count_label = Label::new(None);
    count_label.set_valign(Align::Center);
    count_label
        .style_context()
        .add_class("kanso-switcher-nav-count");

    if arrow_first {
        hbox.pack_start(&icon, false, false, 0);
        hbox.pack_start(&count_label, false, false, 0);
    } else {
        hbox.pack_start(&count_label, false, false, 0);
        hbox.pack_start(&icon, false, false, 0);
    }
    btn.add(&hbox);

    (btn, count_label)
}

fn set_nav_indicator(btn: &Button, count_label: &Label, count: usize) {
    let ctx = btn.style_context();
    if count > 0 {
        count_label.set_text(&count.to_string());
        ctx.remove_class("empty");
        btn.set_sensitive(true);
    } else {
        count_label.set_text("");
        ctx.add_class("empty");
        btn.set_sensitive(false);
    }
}

fn cairo_rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.clamp(0.0, (w.min(h)) * 0.5);
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, pi * 0.5);
    cr.arc(x + r, y + h - r, r, pi * 0.5, pi);
    cr.arc(x + r, y + r, r, pi, 1.5 * pi);
    cr.close_path();
}

fn lookup_accent_rgba(area: &DrawingArea) -> (f64, f64, f64) {
    let ctx = area.style_context();
    for name in ["kanso_accent", "accent_bg_color", "theme_selected_bg_color"] {
        if let Some(rgba) = ctx.lookup_color(name) {
            return (rgba.red(), rgba.green(), rgba.blue());
        }
    }
    (0.208, 0.518, 0.894)
}

#[allow(clippy::too_many_arguments)]
fn draw_rounded_preview(
    area: &DrawingArea,
    cr: &cairo::Context,
    view_id: i64,
    radius: f64,
    selected: bool,
    hovered: bool,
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

    // Subtle backing so translucent Acrylic windows stay crisp and readable.
    if is_light {
        cr.set_source_rgba(0.88, 0.90, 0.93, 0.58);
    } else {
        cr.set_source_rgba(0.07, 0.07, 0.08, 0.52);
    }
    let _ = cr.paint();

    if let Some(thumb) = capture::get_cached_thumb(view_id) {
        let sw = f64::from(thumb.width());
        let sh = f64::from(thumb.height());
        if sw > 0.0 && sh > 0.0 {
            let box_aspect = aw / ah;
            let src_aspect = sw / sh;
            let aspect_diff = (src_aspect / box_aspect - 1.0).abs();

            // Fill edge-to-edge right into the rounded corners for matching aspect windows;
            // gracefully letterbox extreme ratios (e.g. ultra-thin dialogs) without cropping.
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

    // Crisp hairline contour around the rounded preview.
    let inset = if selected { 0.75 } else { 0.5 };
    cairo_rounded_rect(
        cr,
        inset,
        inset,
        aw - inset * 2.0,
        ah - inset * 2.0,
        (radius - inset).max(0.0),
    );
    if selected {
        let (ar, ag, ab) = lookup_accent_rgba(area);
        cr.set_source_rgba(ar, ag, ab, 0.90);
        cr.set_line_width(1.5);
    } else if hovered {
        if is_light {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.24);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.24);
        }
        cr.set_line_width(1.0);
    } else if is_light {
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.14);
        cr.set_line_width(1.0);
    } else {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.14);
        cr.set_line_width(1.0);
    }
    let _ = cr.stroke();
}

fn load_icon_pixbuf(candidates: &[String], theme: Option<&IconTheme>, size: i32) -> Option<Pixbuf> {
    for spec in candidates {
        let p = Path::new(spec);
        if p.is_absolute() && p.is_file() {
            if let Ok(pb) = Pixbuf::from_file_at_scale(p, size, size, true) {
                return Some(pb);
            }
        }
        if let Some(theme) = theme {
            if let Ok(Some(pb)) = theme.load_icon(spec, size, IconLookupFlags::FORCE_SIZE) {
                return Some(pb);
            }
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                if stem != spec {
                    if let Ok(Some(pb)) = theme.load_icon(stem, size, IconLookupFlags::FORCE_SIZE) {
                        return Some(pb);
                    }
                }
            }
        }
    }

    if let Some(theme) = theme {
        for fallback in [
            "application-x-executable",
            "window",
            "preferences-system-windows",
        ] {
            if let Ok(Some(pb)) = theme.load_icon(fallback, size, IconLookupFlags::FORCE_SIZE) {
                return Some(pb);
            }
        }
    }
    None
}

fn apply_rgba_visual(window: &Window) {
    if let Some(screen) = gtk::prelude::WidgetExt::screen(window) {
        if let Some(visual) = screen.rgba_visual() {
            window.set_visual(Some(&visual));
        }
    }
}

/* ---------------- Resident Daemon Entry Point ---------------- */

struct IncomingIpc {
    req: IpcRequest,
    reply_tx: mpsc::Sender<IpcResponse>,
}

pub fn run_daemon(paths: KansoSwitcherPaths, show_on_start: bool) -> Result<(), String> {
    gtk::init().map_err(|e| format!("failed to initialize GTK3: {e}"))?;

    let sock_path = paths.socket_path();
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create socket dir {}: {e}", parent.display()))?;
    }

    // If another daemon is already healthy on this socket, exit cleanly.
    if kanso_switcher_core::ipc::send_request(&sock_path, &IpcRequest::Status).is_ok() {
        return Ok(());
    }
    if sock_path.exists() {
        let _ = fs::remove_file(&sock_path);
    }

    let listener = UnixListener::bind(&sock_path)
        .map_err(|e| format!("failed to bind IPC socket {}: {e}", sock_path.display()))?;
    let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));

    let daemon = SwitcherDaemon::new(paths.clone());

    // Initialize shared Wayland registry (wl_keyboard + ext-image-copy-capture-v1).
    let cb_ctx = Box::into_raw(Box::new(CallbackCtx {
        daemon: Rc::downgrade(&daemon),
    }));
    let _wl_ok = capture::init(
        on_wl_kb_enter,
        on_wl_alt_release,
        on_wl_frame_ready,
        cb_ctx as *mut c_void,
    );

    let (ipc_tx, ipc_rx) = mpsc::channel::<IncomingIpc>();
    let sock_for_cleanup = sock_path.clone();

    thread::spawn(move || {
        for stream_res in listener.incoming() {
            let Ok(mut stream) = stream_res else {
                continue;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(1000)));

            let mut line = String::new();
            let read_ok = {
                let mut reader = BufReader::new(&stream);
                reader.read_line(&mut line).is_ok()
            };
            if !read_ok || line.trim().is_empty() {
                continue;
            }

            let req = match serde_json::from_str::<IpcRequest>(line.trim()) {
                Ok(r) => r,
                Err(err) => {
                    let resp = IpcResponse::err(format!("invalid request: {err}"));
                    if let Ok(mut raw) = serde_json::to_string(&resp) {
                        raw.push('\n');
                        let _ = stream.write_all(raw.as_bytes());
                    }
                    continue;
                }
            };

            let is_quit = matches!(req, IpcRequest::Quit);
            let (reply_tx, reply_rx) = mpsc::channel();
            if ipc_tx.send(IncomingIpc { req, reply_tx }).is_err() {
                break;
            }

            let resp = reply_rx
                .recv_timeout(Duration::from_millis(1500))
                .unwrap_or_else(|_| IpcResponse::err("daemon main loop timed out"));
            if let Ok(mut raw) = serde_json::to_string(&resp) {
                raw.push('\n');
                let _ = stream.write_all(raw.as_bytes());
                let _ = stream.flush();
            }

            if is_quit {
                break;
            }
        }
    });

    // Poll IPC channel on GTK main loop with low-latency tick (10ms).
    let d_ipc = Rc::clone(&daemon);
    glib::timeout_add_local(Duration::from_millis(10), move || {
        while let Ok(msg) = ipc_rx.try_recv() {
            let resp = match msg.req {
                IpcRequest::Next { all_workspaces } => SwitcherDaemon::handle_open_or_step(
                    &d_ipc,
                    StepDirection::Next,
                    true,
                    all_workspaces,
                ),
                IpcRequest::Prev { all_workspaces } => SwitcherDaemon::handle_open_or_step(
                    &d_ipc,
                    StepDirection::Prev,
                    true,
                    all_workspaces,
                ),
                IpcRequest::Show { all_workspaces } => SwitcherDaemon::handle_open_or_step(
                    &d_ipc,
                    StepDirection::Next,
                    false,
                    all_workspaces,
                ),
                IpcRequest::Hide => {
                    d_ipc.borrow_mut().cancel_and_hide();
                    IpcResponse::ok(false)
                }
                IpcRequest::Reload => {
                    d_ipc.borrow_mut().reload();
                    let vis = d_ipc.borrow().visible;
                    IpcResponse::ok(vis)
                }
                IpcRequest::Status => {
                    let s = d_ipc.borrow();
                    IpcResponse {
                        ok: true,
                        visible: s.visible,
                        window_count: s.session.as_ref().map(|sess| sess.windows.len()),
                        selected_index: s.session.as_ref().map(|sess| sess.selected),
                        message: None,
                    }
                }
                IpcRequest::Quit => {
                    d_ipc.borrow_mut().cancel_and_hide();
                    let _ = msg.reply_tx.send(IpcResponse::ok(false));
                    gtk::main_quit();
                    return glib::ControlFlow::Break;
                }
            };
            let _ = msg.reply_tx.send(resp);
        }
        glib::ControlFlow::Continue
    });

    if show_on_start {
        let d_show = Rc::clone(&daemon);
        glib::idle_add_local_once(move || {
            let _ = SwitcherDaemon::handle_open_or_step(&d_show, StepDirection::Next, false, None);
        });
    }

    gtk::main();

    capture::shutdown();
    unsafe {
        drop(Box::from_raw(cb_ctx));
    }
    let _ = fs::remove_file(&sock_for_cleanup);
    Ok(())
}
