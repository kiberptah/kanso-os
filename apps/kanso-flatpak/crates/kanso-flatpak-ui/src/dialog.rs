//! Unified, minimalistic Acrylic GTK3 dialogs for installing Flatpak apps/links/repos
//! and uninstalling apps.
//!
//! Uses a single continuous window shell (Kanso-standard 38px CSD header with Cairo curved
//! top light bevel & flush top-right Minimize/Close buttons, persistent 72×72 icon badge,
//! smooth 60 FPS ease-out cubic size morphing inside a clipped `ScrolledWindow`, and a
//! bottom action bar that glides with the morphing bottom edge) paired with
//! `WayfireCenterPivot` so the window opens at true screen center and pivots smoothly
//! around its current center (respecting user drags) on every morph.

use crate::style::install_css;
use gtk::cairo::{Context as CairoContext, FillRule};
use gtk::gdk::keys::constants as keys;
use gtk::gdk::prelude::GdkContextExt;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib::{self, ControlFlow, Propagation};
use gtk::pango::{EllipsizeMode, WrapMode};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, CheckButton, DrawingArea, EventBox, GestureDrag, HeaderBar,
    IconSize, Image, Label, Orientation, PolicyType, ProgressBar, ReliefStyle, ScrolledWindow,
    ShadowType, TextView, Viewport, Window, WindowPosition, WindowType,
};
use kanso_flatpak_core::format::{format_bytes, LoadedIcon};
use kanso_flatpak_core::manager::{
    find_installed_app, launch_flatpak_app_detached, CancelHandle, InstallScope, InstalledApp,
    ProgressUpdate,
};
use kanso_flatpak_core::paths::KansoFlatpakPaths;
use kanso_flatpak_core::permissions::{PermissionRisk, SandboxSummary};
use kanso_flatpak_core::target::{
    execute_install, execute_uninstall, initial_hint_for_input, inspect_target, InspectOptions,
    InspectedApp, InspectedRepo, InspectedTarget, TargetKind,
};
use kanso_flatpak_core::wayfire_pivot::{PixdecorChromeMetrics, WayfireCenterPivot};
use kanso_taskbar::{Activity, State};
use kanso_ui::{self as ui, Action};
use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::io::Write;
use std::rc::Rc;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use tempfile::Builder;
const INSTALLER_ICON: &str = "system-software-install";

const OUTER_MARGIN_TOP: i32 = 16;
const OUTER_MARGIN_BOTTOM: i32 = 20;
const OUTER_MARGIN_H: i32 = 22;
const OUTER_SPACING: i32 = 14;
const ACTION_ROW_MARGIN_TOP: i32 = 4;
const MORPH_DURATION_MS: f64 = 240.0;
/// Full revolution period (seconds) for the inspection `view-refresh-symbolic` (`arrow_sync`) spinner.
/// Driven by `add_tick_callback` using `GdkFrameClock::frame_time()` so angular velocity stays
/// identical on 60 Hz, 120 Hz, 144 Hz, and 240 Hz monitors.
const SYNC_SPIN_PERIOD_SECS: f64 = 1.25;

enum WorkerMessage {
    Progress(ProgressUpdate),
    Done(Result<String, String>),
}

struct ActiveOperation {
    handle: Arc<CancelHandle>,
    cancel_btn: Option<Button>,
}

impl ActiveOperation {
    fn trigger_cancel(&self) {
        if let Some(ref btn) = self.cancel_btn {
            btn.set_sensitive(false);
            btn.set_label("Cancelling…");
        }
        self.handle.cancel();
    }
}

type ActiveCancelSlot = Rc<RefCell<Option<ActiveOperation>>>;

/// Persistent single-window UI shell whose header, body, and action bar update in-place
/// and smoothly morph in size around the window's true center at 60 FPS.
#[derive(Clone)]
struct UnifiedDialogShell {
    activity: Activity,
    window: Window,
    titlebar: HeaderBar,
    _titlebar_drag_guards: Rc<Vec<GestureDrag>>,
    chrome: PixdecorChromeMetrics,
    min_width: i32,
    content_scroller: ScrolledWindow,
    content_box: GtkBox,
    icon_slot: GtkBox,
    title_lbl: Label,
    subtitle_lbl: Label,
    trust_row: GtkBox,
    meta_primary_lbl: Label,
    meta_subtle_lbl: Label,
    meta_row: GtkBox,
    body_box: GtkBox,
    action_row: GtkBox,
    current_content_size: Rc<Cell<(i32, i32)>>,
    morph_generation: Rc<Cell<u64>>,
    pivot: Option<Arc<WayfireCenterPivot>>,
}

impl UnifiedDialogShell {
    fn new(
        window_title: &str,
        min_width: i32,
        icon_size: i32,
        compact_badge: bool,
        chrome: PixdecorChromeMetrics,
        pivot: Option<Arc<WayfireCenterPivot>>,
    ) -> Self {
        let (window, titlebar, drag_guards) = build_kanso_dialog_window(window_title, chrome);

        let outer_box = GtkBox::new(Orientation::Vertical, OUTER_SPACING);
        outer_box.set_margin_top(OUTER_MARGIN_TOP);
        outer_box.set_margin_bottom(OUTER_MARGIN_BOTTOM);
        outer_box.set_margin_start(OUTER_MARGIN_H);
        outer_box.set_margin_end(OUTER_MARGIN_H);
        outer_box.style_context().add_class("kanso-flatpak-root");

        // Content box lives inside a scrollbar-free External ScrolledWindow so we can smoothly
        // animate `(w, h)` across any intermediate size without GTK snapping to full child height.
        let content_box = GtkBox::new(Orientation::Vertical, 14);
        content_box.set_valign(Align::Start);
        content_box.style_context().add_class("kanso-flatpak-root");

        let header = GtkBox::new(Orientation::Horizontal, if compact_badge { 14 } else { 16 });
        header.set_valign(Align::Start);

        let icon_badge = GtkBox::new(Orientation::Vertical, 0);
        icon_badge.set_valign(Align::Start);
        icon_badge.style_context().add_class(if compact_badge {
            "ku-app-icon-compact"
        } else {
            "ku-app-icon"
        });

        let icon_slot = GtkBox::new(Orientation::Vertical, 0);
        icon_slot.set_size_request(icon_size, icon_size);
        icon_slot.set_halign(Align::Center);
        icon_slot.set_valign(Align::Center);
        icon_badge.pack_start(&icon_slot, true, true, 0);

        let text_col = GtkBox::new(Orientation::Vertical, 4);
        text_col.set_hexpand(true);
        text_col.set_valign(Align::Start);

        let title_lbl = Label::new(None);
        title_lbl.set_halign(Align::Start);
        title_lbl.set_xalign(0.0);
        title_lbl.set_line_wrap(true);
        title_lbl.set_line_wrap_mode(WrapMode::WordChar);
        title_lbl.set_max_width_chars(34);
        title_lbl.style_context().add_class("kanso-title-4");

        let subtitle_lbl = Label::new(None);
        subtitle_lbl.set_halign(Align::Start);
        subtitle_lbl.set_xalign(0.0);
        subtitle_lbl.set_line_wrap(true);
        subtitle_lbl.set_line_wrap_mode(WrapMode::WordChar);
        subtitle_lbl.set_max_width_chars(44);
        subtitle_lbl.style_context().add_class("kanso-body");
        subtitle_lbl.style_context().add_class("ku-muted");
        subtitle_lbl.set_no_show_all(true);

        let trust_row = GtkBox::new(Orientation::Horizontal, 8);
        trust_row.set_margin_top(2);
        trust_row.set_no_show_all(true);

        let meta_row = GtkBox::new(Orientation::Horizontal, 6);
        meta_row.set_halign(Align::Fill);
        meta_row.set_margin_top(2);
        meta_row.set_no_show_all(true);

        let meta_primary_lbl = Label::new(None);
        meta_primary_lbl.set_halign(Align::Start);
        meta_primary_lbl.style_context().add_class("kanso-caption");
        meta_primary_lbl.set_no_show_all(true);

        let meta_subtle_lbl = Label::new(None);
        meta_subtle_lbl.set_halign(Align::Start);
        meta_subtle_lbl.set_xalign(0.0);
        meta_subtle_lbl.set_hexpand(true);
        meta_subtle_lbl.set_ellipsize(EllipsizeMode::Middle);
        meta_subtle_lbl.set_max_width_chars(38);
        meta_subtle_lbl.style_context().add_class("kanso-caption");
        meta_subtle_lbl.style_context().add_class("ku-muted");
        meta_subtle_lbl.set_no_show_all(true);

        meta_row.pack_start(&meta_primary_lbl, false, false, 0);
        meta_row.pack_start(&meta_subtle_lbl, true, true, 0);

        text_col.pack_start(&title_lbl, false, false, 0);
        text_col.pack_start(&subtitle_lbl, false, false, 0);
        text_col.pack_start(&trust_row, false, false, 0);
        text_col.pack_start(&meta_row, false, false, 0);

        header.pack_start(&icon_badge, false, false, 0);
        header.pack_start(&text_col, true, true, 0);

        let body_box = GtkBox::new(Orientation::Vertical, 12);

        content_box.pack_start(&header, false, false, 0);
        content_box.pack_start(&body_box, false, false, 0);

        let viewport = Viewport::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        viewport.set_shadow_type(ShadowType::None);
        viewport.add(&content_box);

        let content_scroller = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        ui::attach_scrollbars(&content_scroller);
        content_scroller.set_shadow_type(ShadowType::None);
        content_scroller.set_policy(PolicyType::External, PolicyType::External);
        content_scroller.set_propagate_natural_width(false);
        content_scroller.set_propagate_natural_height(false);
        content_scroller
            .style_context()
            .add_class("kanso-flatpak-scroller");
        content_scroller.add(&viewport);

        // Action row stays outside the scroller so buttons glide smoothly with the bottom edge!
        let action_row = GtkBox::new(Orientation::Horizontal, 8);
        action_row.set_margin_top(ACTION_ROW_MARGIN_TOP);

        outer_box.pack_start(&content_scroller, true, true, 0);
        outer_box.pack_start(&action_row, false, false, 0);

        window.add(&outer_box);

        Self {
            activity: Activity::new("kanso-flatpak"),
            window,
            titlebar,
            _titlebar_drag_guards: Rc::new(drag_guards),
            chrome,
            min_width,
            content_scroller,
            content_box,
            icon_slot,
            title_lbl,
            subtitle_lbl,
            trust_row,
            meta_primary_lbl,
            meta_subtle_lbl,
            meta_row,
            body_box,
            action_row,
            current_content_size: Rc::new(Cell::new((min_width - 2 * OUTER_MARGIN_H, 120))),
            morph_generation: Rc::new(Cell::new(0)),
            pivot,
        }
    }

    fn set_icon<W: IsA<gtk::Widget>>(&self, widget: W) {
        clear_box(&self.icon_slot);
        widget.set_halign(Align::Center);
        widget.set_valign(Align::Center);
        self.icon_slot.pack_start(&widget, true, true, 0);
        widget.show();
    }

    fn set_title_text(&self, text: &str) {
        self.title_lbl.set_text(text);
    }

    fn set_subtitle(&self, text: Option<&str>) {
        if let Some(s) = text.filter(|t| !t.trim().is_empty()) {
            self.subtitle_lbl.set_text(s);
            self.subtitle_lbl.show();
        } else {
            self.subtitle_lbl.hide();
        }
    }

    fn set_trust_row(&self, verified_label: Option<&str>, developer: Option<&str>) {
        clear_box(&self.trust_row);
        if verified_label.is_none() && developer.is_none() {
            self.trust_row.hide();
            return;
        }
        if let Some(v_text) = verified_label {
            let pill = GtkBox::new(Orientation::Horizontal, 4);
            pill.style_context()
                .add_class("kanso-flatpak-verified-badge");
            let check = Image::from_icon_name(Some("object-select-symbolic"), IconSize::Menu);
            check.set_pixel_size(12);
            check
                .style_context()
                .add_class("kanso-flatpak-verified-icon");
            let v_lbl = Label::new(Some(v_text));
            v_lbl.set_ellipsize(EllipsizeMode::End);
            v_lbl.set_max_width_chars(28);
            v_lbl.style_context().add_class("kanso-micro-strong");
            pill.pack_start(&check, false, false, 0);
            pill.pack_start(&v_lbl, false, false, 0);
            self.trust_row.pack_start(&pill, false, false, 0);
        }
        if let Some(dev) = developer {
            let dev_lbl = Label::new(Some(dev));
            dev_lbl.set_halign(Align::Start);
            dev_lbl.set_ellipsize(EllipsizeMode::End);
            dev_lbl.set_max_width_chars(24);
            dev_lbl.style_context().add_class("kanso-caption");
            dev_lbl.style_context().add_class("ku-muted");
            self.trust_row.pack_start(&dev_lbl, false, false, 0);
        }
        for child in self.trust_row.children() {
            child.show_all();
        }
        self.trust_row.show();
    }

    fn set_meta(&self, primary: Option<&str>, subtle: Option<&str>) {
        let has_primary = primary.is_some_and(|s| !s.trim().is_empty());
        let has_subtle = subtle.is_some_and(|s| !s.trim().is_empty());
        if !has_primary && !has_subtle {
            self.meta_row.hide();
            return;
        }
        if let Some(p) = primary.filter(|s| !s.trim().is_empty()) {
            self.meta_primary_lbl.set_text(p);
            self.meta_primary_lbl.show();
        } else {
            self.meta_primary_lbl.hide();
        }
        if let Some(s) = subtle.filter(|s| !s.trim().is_empty()) {
            let formatted = if has_primary {
                format!("·  {s}")
            } else {
                s.to_string()
            };
            self.meta_subtle_lbl.set_text(&formatted);
            self.meta_subtle_lbl.show();
        } else {
            self.meta_subtle_lbl.hide();
        }
        self.meta_row.show();
    }

    /// Returns the maximum content-scroller height that keeps the entire dialog safely inside
    /// the active monitor workarea (with breathing margin).
    fn max_content_height(&self, action_h: i32) -> i32 {
        let title_h = self
            .titlebar
            .preferred_height()
            .1
            .max(self.chrome.title_height);
        let chrome_overhead =
            title_h + OUTER_MARGIN_TOP + OUTER_SPACING + action_h + OUTER_MARGIN_BOTTOM + 96;

        let monitor_h = gtk::prelude::WidgetExt::window(&self.window)
            .and_then(|gdk_win| {
                let display = gdk_win.display();
                display.monitor_at_window(&gdk_win)
            })
            .or_else(|| {
                gtk::gdk::Display::default()
                    .and_then(|d| d.primary_monitor().or_else(|| d.monitor(0)))
            })
            .map(|m| m.workarea().height())
            .unwrap_or(900);

        (monitor_h - chrome_overhead).max(260)
    }

    /// Resets the content scroller back to top (used when switching dialog phases).
    fn reset_scroll(&self) {
        self.content_scroller.vadjustment().set_value(0.0);
    }

    /// Measures natural `(content_w, clamped_content_h, action_h, overflows_height)` for current children.
    fn measure_natural_content_size(&self) -> (i32, i32, i32, bool) {
        let min_cw = (self.min_width - 2 * OUTER_MARGIN_H).max(280);
        let (_, nat_cw) = self.content_box.preferred_width();
        let (_, action_w) = self.action_row.preferred_width();
        let cw = nat_cw.max(action_w).max(min_cw);
        let (_, nat_ch) = self.content_box.preferred_height_for_width(cw);
        let (_, action_h) = self.action_row.preferred_height_for_width(cw);
        let action_h = action_h.max(32);
        let max_ch = self.max_content_height(action_h);
        let raw_ch = nat_ch.max(64);
        let overflows = raw_ch > max_ch;
        // Keep the measured content width when the vertical rail appears.
        let rail = if overflows {
            self.content_scroller
                .vscrollbar()
                .unwrap()
                .preferred_width()
                .1
        } else {
            0
        };
        (cw + rail, raw_ch.min(max_ch), action_h, overflows)
    }

    /// Returns `(gtk_w, gtk_h, wayfire_w, wayfire_h)` where `gtk_h` is the exact body height
    /// passed to `window.resize()` (GTK3 adds the CSD titlebar height on top), and `wayfire_h`
    /// is the full decorated frame height (`gtk_h + titlebar_h`) used by Wayfire IPC.
    /// Note: `action_h` from `action_row.preferred_height_for_width()` already includes
    /// `ACTION_ROW_MARGIN_TOP`, so we must not add it a second time.
    fn compute_frame_sizes(&self, cw: i32, ch: i32, action_h: i32) -> (i32, i32, i32, i32) {
        let w = cw + 2 * OUTER_MARGIN_H;
        let gtk_h = OUTER_MARGIN_TOP + ch + OUTER_SPACING + action_h + OUTER_MARGIN_BOTTOM;
        let title_h = self
            .titlebar
            .preferred_height()
            .1
            .max(self.chrome.title_height);
        (w, gtk_h, w, gtk_h + title_h)
    }

    /// Applies initial exact size before first `show_all()` (no animation on map).
    /// Intentionally avoids `set_default_size(w, h)` because GTK3 treats `default_size` as a
    /// non-shrinkable floor on `resizable = false` windows, which would block shrinking when
    /// collapsing `Details & Permissions` or morphing from Confirm -> Progress -> Done.
    fn snap_initial_size(&self) {
        let (cw, ch, action_h, overflows) = self.measure_natural_content_size();
        self.current_content_size.set((cw, ch));
        self.content_scroller.set_policy(
            PolicyType::External,
            if overflows {
                PolicyType::Automatic
            } else {
                PolicyType::External
            },
        );
        self.content_scroller.set_size_request(cw, ch);
        let (gtk_w, gtk_h, _, _) = self.compute_frame_sizes(cw, ch, action_h);
        self.window.resize(gtk_w, gtk_h);
    }

    /// Smoothly morphs the window size at 60 FPS (ease-out cubic) pivoting around its current
    /// center via `WayfireCenterPivot`, while optionally fading in updated `body_box` content.
    fn morph_to_natural_size(&self, fade_body: bool) {
        let (target_cw, target_ch, action_h, overflows) = self.measure_natural_content_size();
        let (start_cw, start_ch) = self.current_content_size.get();

        let gen = self.morph_generation.get().wrapping_add(1);
        self.morph_generation.set(gen);

        let final_vpolicy = if overflows {
            PolicyType::Automatic
        } else {
            PolicyType::External
        };

        if !animations_enabled(&self.window)
            || ((target_cw - start_cw).abs() <= 1 && (target_ch - start_ch).abs() <= 1)
        {
            self.current_content_size.set((target_cw, target_ch));
            self.content_scroller
                .set_policy(PolicyType::External, final_vpolicy);
            self.content_scroller.set_size_request(target_cw, target_ch);
            let (gtk_w, gtk_h, wf_w, wf_h) =
                self.compute_frame_sizes(target_cw, target_ch, action_h);
            if let Some(ref p) = self.pivot {
                p.pivot_to_size(wf_w, wf_h);
            }
            self.window.resize(gtk_w, gtk_h);
            self.body_box.set_opacity(1.0);
            return;
        }

        // Keep scrollbars hidden during the morph so intermediate frames never flash a scrollbar
        self.content_scroller
            .set_policy(PolicyType::External, PolicyType::External);

        if fade_body {
            self.body_box.set_opacity(0.0);
        }

        let start_time = Instant::now();
        let shell_anim = self.clone();

        glib::timeout_add_local(Duration::from_millis(16), move || {
            if shell_anim.morph_generation.get() != gen {
                return ControlFlow::Break;
            }
            if !animations_enabled(&shell_anim.window) {
                shell_anim.current_content_size.set((target_cw, target_ch));
                let (gtk_w, gtk_h, wf_w, wf_h) =
                    shell_anim.compute_frame_sizes(target_cw, target_ch, action_h);
                if let Some(ref p) = shell_anim.pivot {
                    p.pivot_to_size(wf_w, wf_h);
                }
                shell_anim
                    .content_scroller
                    .set_size_request(target_cw, target_ch);
                shell_anim.window.resize(gtk_w, gtk_h);
                shell_anim
                    .content_scroller
                    .set_policy(PolicyType::External, final_vpolicy);
                shell_anim.body_box.set_opacity(1.0);
                return ControlFlow::Break;
            }
            let elapsed_ms = start_time.elapsed().as_secs_f64() * 1000.0;
            let progress = (elapsed_ms / MORPH_DURATION_MS).clamp(0.0, 1.0);
            // Smooth ease-out cubic curve
            let ease = 1.0 - (1.0 - progress).powi(3);

            let cw = (start_cw as f64 + (target_cw - start_cw) as f64 * ease).round() as i32;
            let ch = (start_ch as f64 + (target_ch - start_ch) as f64 * ease).round() as i32;
            shell_anim.current_content_size.set((cw, ch));

            let (gtk_w, gtk_h, wf_w, wf_h) = shell_anim.compute_frame_sizes(cw, ch, action_h);
            if let Some(ref p) = shell_anim.pivot {
                p.pivot_to_size(wf_w, wf_h);
            }
            shell_anim.content_scroller.set_size_request(cw, ch);
            shell_anim.window.resize(gtk_w, gtk_h);

            if fade_body {
                let alpha = ((progress - 0.12) / 0.88).clamp(0.0, 1.0);
                shell_anim.body_box.set_opacity(alpha);
            }

            if progress >= 1.0 {
                shell_anim
                    .content_scroller
                    .set_policy(PolicyType::External, final_vpolicy);
                shell_anim.body_box.set_opacity(1.0);
                ControlFlow::Break
            } else {
                ControlFlow::Continue
            }
        });
    }
}

/// Runs the unified single-window Acrylic GTK3 install flow for any Flatpak file or link:
/// Inspecting -> smooth 60 FPS morph -> Confirmation -> Progress -> Complete (Open) / Error.
pub fn show_open_flow(paths: &KansoFlatpakPaths, raw_input: &str) -> Result<bool, String> {
    init_gtk_app()?;
    let chrome = PixdecorChromeMetrics::load(paths);
    let _provider = install_css(paths, chrome);
    let pivot = WayfireCenterPivot::start_for_current_process("kanso-flatpak");

    let shell = UnifiedDialogShell::new("Flatpak Installer", 500, 72, false, chrome, pivot);
    let active_cancel: ActiveCancelSlot = Rc::new(RefCell::new(None));
    let succeeded = Rc::new(Cell::new(false));

    // Populate frame 1 immediately with zero-network inferred title/subtitle and always show the
    // VSync-driven rotating `arrow_sync` (`view-refresh-symbolic`) icon while inspecting.
    let hint = initial_hint_for_input(paths, raw_input);
    shell.activity.set(State::Busy);
    shell.set_icon(build_rotating_sync_icon(72));
    shell.set_title_text(&hint.title);
    shell.set_subtitle(Some(&hint.subtitle));
    shell.set_trust_row(None, None);
    shell.set_meta(None, Some(&hint.meta_subtle));

    let loading_bar = ui::styled(ProgressBar::new(), "ku-progress");
    loading_bar.set_pulse_step(0.18);
    shell.body_box.pack_start(&loading_bar, false, false, 0);

    let cancel_btn = ui::button("Cancel", Action::Secondary);
    {
        let win = shell.window.clone();
        cancel_btn.connect_clicked(move |_| win.close());
    }
    shell.action_row.pack_start(&cancel_btn, false, false, 0);

    attach_window_lifecycle(&shell.window, &active_cancel);

    shell.window.show_all();
    shell.snap_initial_size();
    shell.window.present();

    // Spawn inspection worker thread
    let (inspect_tx, inspect_rx) = mpsc::channel::<Result<InspectedTarget, String>>();
    {
        let paths_bg = paths.clone();
        let input_bg = raw_input.to_string();
        std::thread::spawn(move || {
            let res = inspect_target(&paths_bg, &input_bg, InspectOptions { offline: false });
            let _ = inspect_tx.send(res);
        });
    }

    // Morph the exact same window smoothly in-place once inspection completes
    {
        let shell_ui = shell.clone();
        let cancel_ui = Rc::clone(&active_cancel);
        let ok_ui = Rc::clone(&succeeded);
        let was_pulsing = Cell::new(false);
        glib::timeout_add_local(Duration::from_millis(75), move || {
            match inspect_rx.try_recv() {
                Ok(Ok(target)) => {
                    let target_rc = Rc::new(RefCell::new(Some(target)));
                    populate_confirm_state(
                        &shell_ui,
                        target_rc,
                        Rc::clone(&cancel_ui),
                        Rc::clone(&ok_ui),
                        true,
                        false,
                    );
                    ControlFlow::Break
                }
                Ok(Err(err)) => {
                    populate_error_state(&shell_ui, "Cannot open Flatpak", &err, None, true);
                    ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => {
                    if animations_enabled(&loading_bar) {
                        was_pulsing.set(true);
                        loading_bar.pulse();
                    } else if was_pulsing.replace(false) {
                        loading_bar.set_fraction(0.0);
                    }
                    ControlFlow::Continue
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    populate_error_state(
                        &shell_ui,
                        "Cannot open Flatpak",
                        "Inspection stopped unexpectedly.",
                        None,
                        true,
                    );
                    ControlFlow::Break
                }
            }
        });
    }

    gtk::main();

    Ok(succeeded.get())
}

/// Runs the unified Acrylic GTK3 uninstall confirmation + live progress dialog.
pub fn show_uninstall_flow(
    paths: &KansoFlatpakPaths,
    app_id: &str,
    scope_filter: Option<InstallScope>,
) -> Result<bool, String> {
    init_gtk_app()?;
    let chrome = PixdecorChromeMetrics::load(paths);
    let _provider = install_css(paths, chrome);

    let Some(app) = find_installed_app(app_id, scope_filter) else {
        present_error(
            chrome,
            "Flatpak not found",
            &format!("No installed Flatpak application matching '{app_id}' was found."),
        );
        return Ok(false);
    };

    show_uninstall_dialog_for_app(paths, chrome, app, false)
}

fn show_uninstall_dialog_for_app(
    paths: &KansoFlatpakPaths,
    chrome: PixdecorChromeMetrics,
    app: InstalledApp,
    demo_mode: bool,
) -> Result<bool, String> {
    let pivot = WayfireCenterPivot::start_for_current_process("kanso-flatpak");

    let shell = UnifiedDialogShell::new("Uninstall Flatpak", 460, 44, true, chrome, pivot);
    let active_cancel: ActiveCancelSlot = Rc::new(RefCell::new(None));
    let uninstalled = Rc::new(Cell::new(false));

    let icon_path = paths.find_exported_icon(&app.app_id);
    shell.set_icon(build_icon_for_installed(
        icon_path.as_deref(),
        44,
        "edit-delete-symbolic",
    ));
    shell.set_title_text(&format!("Uninstall “{}”?", app.name));
    shell.set_subtitle(Some(
        "This removes the Flatpak application and its launcher entry.",
    ));
    shell.set_trust_row(None, None);
    shell.set_meta(None, None);

    // Detail card: App ID + installation scope & size
    let card = GtkBox::new(Orientation::Vertical, 4);
    card.style_context().add_class("ku-detail");

    let key_lbl = Label::new(Some("Application ID"));
    key_lbl.set_halign(Align::Start);
    key_lbl.style_context().add_class("kanso-caption-heading");
    key_lbl.style_context().add_class("ku-muted");

    let val_lbl = Label::new(Some(&app.app_id));
    val_lbl.set_halign(Align::Start);
    val_lbl.set_xalign(0.0);
    val_lbl.set_ellipsize(EllipsizeMode::Middle);
    val_lbl.set_max_width_chars(46);
    val_lbl.style_context().add_class("kanso-caption");
    val_lbl.style_context().add_class("kanso-monospace");

    let mut meta_parts = vec![app.scope.display_label().to_string()];
    if !app.origin.is_empty() {
        meta_parts.push(app.origin.clone());
    }
    if let Some(ref sz) = app.installed_size {
        meta_parts.push(sz.clone());
    }
    let meta_lbl = Label::new(Some(&meta_parts.join("  ·  ")));
    meta_lbl.set_halign(Align::Start);
    meta_lbl.style_context().add_class("kanso-caption");
    meta_lbl.style_context().add_class("ku-muted");

    card.pack_start(&key_lbl, false, false, 0);
    card.pack_start(&val_lbl, false, false, 0);
    card.pack_start(&meta_lbl, false, false, 0);
    shell.body_box.pack_start(&card, false, false, 0);

    // Optional delete-data checkbox (unchecked by default)
    let data_dir = paths.user_app_data_dir(&app.app_id);
    let delete_data_chk = ui::checkbox("Also delete app data (~/.var/app)");
    delete_data_chk.set_active(false);
    delete_data_chk.set_halign(Align::Start);
    delete_data_chk.set_tooltip_text(Some(&format!(
        "Permanently deletes user settings and caches stored in {}.",
        data_dir.display()
    )));
    shell.body_box.pack_start(&delete_data_chk, false, false, 0);

    let cancel_btn = ui::button("Cancel", Action::Secondary);
    {
        let win = shell.window.clone();
        cancel_btn.connect_clicked(move |_| win.close());
    }

    let remove_btn = ui::button("Uninstall", Action::Destructive);

    shell.action_row.pack_end(&remove_btn, false, false, 0);
    shell.action_row.pack_end(&cancel_btn, false, false, 0);
    cancel_btn.set_can_default(true);
    shell.window.set_default(Some(&cancel_btn));

    {
        let shell_ui = shell.clone();
        let cancel_ref = Rc::clone(&active_cancel);
        let done_flag = Rc::clone(&uninstalled);
        let chk = delete_data_chk.clone();
        let app_clone = app.clone();

        remove_btn.connect_clicked(move |_| {
            let delete_data = chk.is_active();
            let handle = CancelHandle::new();

            shell_ui.set_title_text(&format!("Uninstalling {}…", app_clone.name));
            shell_ui.set_subtitle(Some("Removing Flatpak application and launcher entry."));
            let (bar, status_lbl, cancel_btn) = populate_progress_state(&shell_ui, &handle);
            *cancel_ref.borrow_mut() = Some(ActiveOperation {
                handle: Arc::clone(&handle),
                cancel_btn: Some(cancel_btn),
            });

            let (tx, rx) = mpsc::channel::<WorkerMessage>();
            let app_id_bg = app_clone.app_id.clone();
            let scope_bg = app_clone.scope;
            let handle_bg = Arc::clone(&handle);

            std::thread::spawn(move || {
                let res = if demo_mode {
                    simulate_demo_progress(&handle_bg, "Uninstalling", &app_id_bg, |upd| {
                        let _ = tx.send(WorkerMessage::Progress(upd));
                    })
                } else {
                    execute_uninstall(&app_id_bg, scope_bg, delete_data, &handle_bg, |upd| {
                        let _ = tx.send(WorkerMessage::Progress(upd));
                    })
                };
                let _ = tx.send(WorkerMessage::Done(res));
            });

            let shell_poll = shell_ui.clone();
            let cancel_poll = Rc::clone(&cancel_ref);
            let done_poll = Rc::clone(&done_flag);
            let log_lines: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
            let had_fraction = Rc::new(Cell::new(false));
            let was_pulsing = Cell::new(false);

            glib::timeout_add_local(Duration::from_millis(60), move || {
                let mut finished = false;
                loop {
                    match rx.try_recv() {
                        Ok(WorkerMessage::Progress(upd)) => {
                            shell_poll
                                .activity
                                .set(upd.fraction.map_or(State::Busy, State::Progress));
                            status_lbl.set_text(&upd.status);
                            if let Some(frac) = upd.fraction {
                                had_fraction.set(true);
                                was_pulsing.set(false);
                                bar.set_fraction(frac);
                            }
                            if let Some(line) = upd.log_line {
                                let mut logs = log_lines.borrow_mut();
                                if logs.len() >= 150 {
                                    logs.remove(0);
                                }
                                logs.push(line);
                            }
                        }
                        Ok(WorkerMessage::Done(result)) => {
                            *cancel_poll.borrow_mut() = None;
                            finished = true;
                            match result {
                                Ok(_) => {
                                    done_poll.set(true);
                                    shell_poll.activity.set(State::Success);
                                    shell_poll.action_row.set_sensitive(false);
                                    shell_poll.set_title_text("Uninstalled");
                                    status_lbl.set_text("Uninstalled");
                                    let window = shell_poll.window.clone();
                                    glib::timeout_add_local_once(
                                        Duration::from_millis(650),
                                        move || window.close(),
                                    );
                                }
                                Err(err) => {
                                    if handle.is_cancelled() {
                                        shell_poll.window.close();
                                    } else {
                                        let log_text = log_lines.borrow().join("\n");
                                        populate_error_state(
                                            &shell_poll,
                                            "Uninstall failed",
                                            &err,
                                            (!log_text.is_empty()).then_some(log_text.as_str()),
                                            true,
                                        );
                                    }
                                }
                            }
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            *cancel_poll.borrow_mut() = None;
                            populate_error_state(
                                &shell_poll,
                                "Transaction stopped",
                                "The worker stopped unexpectedly.",
                                None,
                                true,
                            );
                            finished = true;
                            break;
                        }
                    }
                }
                if finished {
                    ControlFlow::Break
                } else {
                    if !had_fraction.get() {
                        if animations_enabled(&bar) {
                            was_pulsing.set(true);
                            bar.pulse();
                        } else if was_pulsing.replace(false) {
                            bar.set_fraction(0.0);
                        }
                    }
                    ControlFlow::Continue
                }
            });
        });
    }

    attach_window_lifecycle(&shell.window, &active_cancel);

    shell.window.show_all();
    shell.snap_initial_size();
    shell.window.present();
    cancel_btn.grab_focus();
    gtk::main();

    Ok(uninstalled.get())
}

fn present_error(chrome: PixdecorChromeMetrics, title_text: &str, detail: &str) {
    let pivot = WayfireCenterPivot::start_for_current_process("kanso-flatpak");
    let shell = UnifiedDialogShell::new("Flatpak Error", 440, 44, true, chrome, pivot);
    let active_cancel: ActiveCancelSlot = Rc::new(RefCell::new(None));
    populate_error_state(&shell, title_text, detail, None, false);
    attach_window_lifecycle(&shell.window, &active_cancel);

    shell.window.show_all();
    shell.snap_initial_size();
    shell.window.present();
    gtk::main();
}

/// Interactive preview dialog for local styling checks (`kanso-flatpak demo --mode ...`).
pub fn show_demo_dialog(paths: &KansoFlatpakPaths, mode: &str) -> Result<(), String> {
    init_gtk_app()?;
    let chrome = PixdecorChromeMetrics::load(paths);
    let _provider = install_css(paths, chrome);

    match mode {
        "uninstall" => {
            let fake = InstalledApp {
                app_id: "org.telegram.desktop".to_string(),
                name: "Telegram".to_string(),
                version: Some("7.5".to_string()),
                branch: "stable".to_string(),
                origin: "flathub".to_string(),
                scope: InstallScope::System,
                installed_size: Some("278.6 MB".to_string()),
                comment: Some("New era of messaging".to_string()),
                runtime: Some("org.gnome.Platform/x86_64/51".to_string()),
            };
            let _ = show_uninstall_dialog_for_app(paths, chrome, fake, true)?;
            Ok(())
        }
        "inspecting" => {
            let pivot = WayfireCenterPivot::start_for_current_process("kanso-flatpak");
            let shell = UnifiedDialogShell::new("Flatpak Installer", 500, 72, false, chrome, pivot);
            let cancel_ref: ActiveCancelSlot = Rc::new(RefCell::new(None));

            shell.activity.set(State::Busy);
            shell.set_icon(build_rotating_sync_icon(72));
            shell.set_title_text("Discord");
            shell.set_subtitle(Some("Fetching details from Flathub…"));
            shell.set_trust_row(None, None);
            shell.set_meta(None, Some("com.discordapp.Discord.flatpakref  ·  Flathub"));

            let loading_bar = ui::styled(ProgressBar::new(), "ku-progress");
            loading_bar.set_pulse_step(0.18);
            shell.body_box.pack_start(&loading_bar, false, false, 0);

            let cancel_btn = ui::button("Cancel", Action::Secondary);
            {
                let win = shell.window.clone();
                cancel_btn.connect_clicked(move |_| win.close());
            }
            shell.action_row.pack_start(&cancel_btn, false, false, 0);

            attach_window_lifecycle(&shell.window, &cancel_ref);
            shell.window.show_all();
            shell.snap_initial_size();
            shell.window.present();

            let was_pulsing = Cell::new(false);
            glib::timeout_add_local(Duration::from_millis(75), move || {
                if animations_enabled(&loading_bar) {
                    was_pulsing.set(true);
                    loading_bar.pulse();
                } else if was_pulsing.replace(false) {
                    loading_bar.set_fraction(0.0);
                }
                ControlFlow::Continue
            });
            gtk::main();
            Ok(())
        }
        "error" => {
            present_error(
                chrome,
                "Cannot open Flatpak link",
                "Insecure flatpak+http:// links are blocked for security. Use flatpak+https:// instead.",
            );
            Ok(())
        }
        other => {
            let pivot = WayfireCenterPivot::start_for_current_process("kanso-flatpak");
            let shell = UnifiedDialogShell::new("Flatpak Installer", 500, 72, false, chrome, pivot);
            let cancel_ref: ActiveCancelSlot = Rc::new(RefCell::new(None));
            let ok_flag = Rc::new(Cell::new(false));
            let target_rc = Rc::new(RefCell::new(Some(build_demo_target(other))));

            populate_confirm_state(
                &shell,
                target_rc,
                Rc::clone(&cancel_ref),
                ok_flag,
                false,
                true,
            );
            attach_window_lifecycle(&shell.window, &cancel_ref);

            shell.window.show_all();
            shell.snap_initial_size();
            shell.window.present();
            gtk::main();
            Ok(())
        }
    }
}

fn populate_confirm_state(
    shell: &UnifiedDialogShell,
    target_rc: Rc<RefCell<Option<InspectedTarget>>>,
    active_cancel: ActiveCancelSlot,
    succeeded: Rc<Cell<bool>>,
    animate: bool,
    demo_mode: bool,
) {
    shell.activity.set(State::Idle);
    let borrow = target_rc.borrow();
    let Some(target) = borrow.as_ref() else {
        return;
    };

    match target {
        InspectedTarget::App(app) => {
            populate_app_confirm_state(
                shell,
                app,
                Rc::clone(&target_rc),
                active_cancel,
                succeeded,
                animate,
                demo_mode,
            );
        }
        InspectedTarget::Repo(repo) => {
            populate_repo_confirm_state(
                shell,
                repo,
                Rc::clone(&target_rc),
                active_cancel,
                succeeded,
                animate,
                demo_mode,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn populate_app_confirm_state(
    shell: &UnifiedDialogShell,
    app: &InspectedApp,
    target_rc: Rc<RefCell<Option<InspectedTarget>>>,
    active_cancel: ActiveCancelSlot,
    succeeded: Rc<Cell<bool>>,
    animate: bool,
    demo_mode: bool,
) {
    shell.reset_scroll();
    let is_installed = app.existing_install.is_some();
    let same_version = app.existing_install.as_ref().is_some_and(|ex| {
        matches!((ex.version.as_deref(), app.version.as_deref()), (Some(a), Some(b)) if a == b)
    });

    shell.set_icon(build_icon_widget(app.icon.as_ref(), 72, INSTALLER_ICON));
    let title_text = match app.version.as_deref().filter(|v| !v.trim().is_empty()) {
        Some(ver) => format!("{}  v{}", app.display_name, ver.trim_start_matches('v')),
        None => app.display_name.clone(),
    };
    shell.set_title_text(&title_text);
    shell.set_subtitle(
        app.summary
            .as_deref()
            .filter(|s| !s.trim().is_empty() && !s.eq_ignore_ascii_case(&app.display_name)),
    );
    shell.set_trust_row(
        app.verification.as_ref().map(|v| v.label.as_str()),
        app.developer_name.as_deref(),
    );

    let primary_meta = app
        .download_size
        .as_deref()
        .map(|s| format!("{s} download"))
        .or_else(|| {
            app.installed_size
                .as_deref()
                .map(|s| format!("{s} installed"))
        })
        .or_else(|| app.bundle_file_size_bytes.map(format_bytes))
        .unwrap_or_else(|| app.remote_name.clone());

    let mut subtle_parts: Vec<String> = Vec::new();
    if app.download_size.is_some() {
        if let Some(ref inst) = app.installed_size {
            subtle_parts.push(format!("{inst} installed"));
        }
    }
    if primary_meta != app.remote_name {
        subtle_parts.push(app.remote_name.clone());
    }
    subtle_parts.push(app.kind.label().to_string());
    let subtle_joined = subtle_parts.join("  ·  ");
    shell.set_meta(Some(&primary_meta), Some(&subtle_joined));

    clear_box(&shell.body_box);

    if let Some(ref ex) = app.existing_install {
        let info_box = GtkBox::new(Orientation::Horizontal, 8);
        info_box.style_context().add_class("ku-notice");
        let info_icon = Image::from_icon_name(Some("dialog-information-symbolic"), IconSize::Menu);

        let ver_note = ex
            .version
            .as_deref()
            .map(|v| format!(" v{}", v.trim_start_matches('v')))
            .unwrap_or_default();
        let info_text = if same_version {
            format!(
                "Already installed ({}, {}) and up to date.",
                ver_note.trim(),
                ex.scope.label()
            )
        } else {
            format!(
                "Already installed ({}{}). Updating keeps your app data and launcher pins.",
                ex.scope.label(),
                if ver_note.is_empty() {
                    String::new()
                } else {
                    format!(",{ver_note}")
                }
            )
        };
        let info_lbl = Label::new(Some(&info_text));
        info_lbl.set_halign(Align::Start);
        info_lbl.set_xalign(0.0);
        info_lbl.set_line_wrap(true);
        info_lbl.set_max_width_chars(44);
        info_lbl.style_context().add_class("kanso-body");
        info_box.pack_start(&info_icon, false, false, 0);
        info_box.pack_start(&info_lbl, true, true, 0);
        shell.body_box.pack_start(&info_box, false, false, 0);
    }

    if !app.sandbox.is_empty() {
        let row = build_sandbox_headline_row(&app.sandbox);
        shell.body_box.pack_start(&row, false, false, 0);
    }

    let expander = ui::settings::disclosure("Details & Permissions", &build_app_details_card(app));
    {
        let shell_exp = shell.clone();
        expander.connect_expanded_notify(move |_| {
            let s = shell_exp.clone();
            glib::idle_add_local_once(move || {
                s.morph_to_natural_size(false);
            });
        });
    }
    shell.body_box.pack_start(&expander, false, false, 0);

    let user_only_chk = ui::checkbox("Install for current user only");
    user_only_chk.set_active(app.preferred_scope == InstallScope::User);
    user_only_chk.set_halign(Align::Start);
    user_only_chk.set_tooltip_text(Some(
        "Unchecked installs system-wide (/var/lib/flatpak); checked installs only for your user account (~/.local/share/flatpak).",
    ));
    if !is_installed {
        shell.body_box.pack_start(&user_only_chk, false, false, 0);
    }
    shell.body_box.show_all();

    clear_box(&shell.action_row);

    let cancel_btn = ui::button("Cancel", Action::Secondary);
    {
        let win = shell.window.clone();
        cancel_btn.connect_clicked(move |_| win.close());
    }
    shell.action_row.pack_start(&cancel_btn, false, false, 0);

    let existing_scope = app.existing_install.as_ref().map(|e| e.scope);
    let app_id_launch = app.app_id.clone();
    let app_branch_launch = app.branch.clone();
    let display_name_str = app.display_name.clone();
    let is_runtime = app.is_runtime;

    let default_focus_btn: Button;

    if is_installed {
        let action_btn = ui::button(
            if same_version { "Reinstall" } else { "Update" },
            if is_runtime || !same_version {
                Action::Primary
            } else {
                Action::Secondary
            },
        );
        action_btn.set_tooltip_text(Some(if same_version {
            "Re-downloads and reinstalls this Flatpak while keeping user data."
        } else {
            "Updates this Flatpak and its runtimes to the latest version."
        }));

        if is_runtime {
            action_btn.set_can_default(true);
            shell.action_row.pack_end(&action_btn, false, false, 0);
            shell.window.set_default(Some(&action_btn));
            default_focus_btn = action_btn.clone();
        } else {
            let launch_btn = ui::button(
                "Launch",
                if same_version {
                    Action::Primary
                } else {
                    Action::Secondary
                },
            );
            launch_btn
                .set_tooltip_text(Some("Launch the currently installed version immediately."));
            {
                let shell_err = shell.clone();
                let id = app_id_launch.clone();
                let br = app_branch_launch.clone();
                let sc = existing_scope;
                let ok = Rc::clone(&succeeded);
                launch_btn.connect_clicked(move |_| {
                    if demo_mode {
                        ok.set(true);
                        shell_err.window.close();
                        return;
                    }
                    match launch_flatpak_app_detached(&id, Some(&br), sc) {
                        Ok(()) => {
                            ok.set(true);
                            shell_err.window.close();
                        }
                        Err(err) => {
                            populate_error_state(&shell_err, "Launch failed", &err, None, true);
                        }
                    }
                });
            }

            if same_version {
                launch_btn.set_can_default(true);
                shell.action_row.pack_end(&launch_btn, false, false, 0);
                shell.action_row.pack_end(&action_btn, false, false, 0);
                shell.window.set_default(Some(&launch_btn));
                default_focus_btn = launch_btn;
            } else {
                action_btn.set_can_default(true);
                shell.action_row.pack_end(&action_btn, false, false, 0);
                shell.action_row.pack_end(&launch_btn, false, false, 0);
                shell.window.set_default(Some(&action_btn));
                default_focus_btn = action_btn.clone();
            }
        }

        wire_install_button(
            &action_btn,
            shell,
            target_rc,
            active_cancel,
            succeeded,
            existing_scope,
            None,
            same_version,
            app_id_launch,
            app_branch_launch,
            display_name_str,
            if same_version {
                "Reinstalling"
            } else {
                "Updating"
            },
            if same_version {
                "Reinstalled"
            } else {
                "Updated"
            },
            !is_runtime,
            demo_mode,
        );
    } else {
        let install_btn = ui::button("Install", Action::Primary);
        install_btn.set_tooltip_text(Some(
            "Installs this Flatpak app and any required runtimes, then adds it to Kanso Launcher.",
        ));
        install_btn.set_can_default(true);
        shell.action_row.pack_end(&install_btn, false, false, 0);
        shell.window.set_default(Some(&install_btn));
        default_focus_btn = install_btn.clone();

        wire_install_button(
            &install_btn,
            shell,
            target_rc,
            active_cancel,
            succeeded,
            None,
            Some(user_only_chk),
            false,
            app_id_launch,
            app_branch_launch,
            display_name_str,
            "Installing",
            "Installed",
            !is_runtime,
            demo_mode,
        );
    }

    shell.action_row.show_all();
    if animate {
        shell.morph_to_natural_size(true);
    }
    default_focus_btn.grab_focus();
}

fn populate_repo_confirm_state(
    shell: &UnifiedDialogShell,
    repo: &InspectedRepo,
    target_rc: Rc<RefCell<Option<InspectedTarget>>>,
    active_cancel: ActiveCancelSlot,
    succeeded: Rc<Cell<bool>>,
    animate: bool,
    demo_mode: bool,
) {
    shell.reset_scroll();
    shell.set_icon(build_icon_widget(
        repo.icon.as_ref(),
        72,
        "folder-remote-symbolic",
    ));
    shell.set_title_text(&repo.title);
    shell.set_subtitle(repo.comment.as_deref().or(repo.description.as_deref()));
    shell.set_trust_row(None, None);
    shell.set_meta(
        Some(if repo.has_gpg_key {
            "GPG Signed"
        } else {
            "Unsigned"
        }),
        Some(&format!("{}  ·  {}", repo.remote_name, repo.kind.label())),
    );

    clear_box(&shell.body_box);

    let card = GtkBox::new(Orientation::Vertical, 4);
    card.style_context().add_class("ku-detail");
    let key_lbl = Label::new(Some("Repository URL"));
    key_lbl.set_halign(Align::Start);
    key_lbl.style_context().add_class("kanso-caption-heading");
    key_lbl.style_context().add_class("ku-muted");

    let url_lbl = Label::new(Some(&repo.url));
    url_lbl.set_halign(Align::Start);
    url_lbl.set_xalign(0.0);
    url_lbl.set_ellipsize(EllipsizeMode::Middle);
    url_lbl.set_max_width_chars(48);
    url_lbl.style_context().add_class("kanso-caption");
    url_lbl.style_context().add_class("kanso-monospace");
    card.pack_start(&key_lbl, false, false, 0);
    card.pack_start(&url_lbl, false, false, 0);
    shell.body_box.pack_start(&card, false, false, 0);

    if !repo.configured_scopes.is_empty() {
        let info_box = GtkBox::new(Orientation::Horizontal, 8);
        info_box.style_context().add_class("ku-notice");
        let info_icon = Image::from_icon_name(Some("dialog-information-symbolic"), IconSize::Menu);
        let scope_names: Vec<&str> = repo.configured_scopes.iter().map(|s| s.label()).collect();
        let info_lbl = Label::new(Some(&format!(
            "Already configured ({}).",
            scope_names.join(", ")
        )));
        info_lbl.set_halign(Align::Start);
        info_lbl.style_context().add_class("kanso-body");
        info_box.pack_start(&info_icon, false, false, 0);
        info_box.pack_start(&info_lbl, true, true, 0);
        shell.body_box.pack_start(&info_box, false, false, 0);
    }

    let user_only_chk = ui::checkbox("Add for current user only");
    user_only_chk.set_active(repo.preferred_scope == InstallScope::User);
    user_only_chk.set_halign(Align::Start);
    shell.body_box.pack_start(&user_only_chk, false, false, 0);
    shell.body_box.show_all();

    clear_box(&shell.action_row);

    let cancel_btn = ui::button("Cancel", Action::Secondary);
    {
        let win = shell.window.clone();
        cancel_btn.connect_clicked(move |_| win.close());
    }

    let add_btn = ui::button("Add Repository", Action::Primary);
    add_btn.set_can_default(true);

    shell.action_row.pack_start(&cancel_btn, false, false, 0);
    shell.action_row.pack_end(&add_btn, false, false, 0);
    shell.window.set_default(Some(&add_btn));

    wire_install_button(
        &add_btn,
        shell,
        target_rc,
        active_cancel,
        succeeded,
        None,
        Some(user_only_chk),
        false,
        repo.remote_name.clone(),
        String::new(),
        repo.title.clone(),
        "Adding",
        "Added repository",
        false,
        demo_mode,
    );

    shell.action_row.show_all();
    if animate {
        shell.morph_to_natural_size(true);
    }
    add_btn.grab_focus();
}

#[allow(clippy::too_many_arguments)]
fn wire_install_button(
    btn: &Button,
    shell: &UnifiedDialogShell,
    target_rc: Rc<RefCell<Option<InspectedTarget>>>,
    active_cancel: ActiveCancelSlot,
    succeeded: Rc<Cell<bool>>,
    fixed_scope: Option<InstallScope>,
    user_chk: Option<CheckButton>,
    reinstall: bool,
    app_id: String,
    branch: String,
    display_name: String,
    verb_ing: &'static str,
    verb_done: &'static str,
    can_launch: bool,
    demo_mode: bool,
) {
    let shell_ui = shell.clone();
    btn.connect_clicked(move |_| {
        let Some(target) = target_rc.borrow_mut().take() else {
            return;
        };
        let scope = fixed_scope.unwrap_or_else(|| {
            if user_chk.as_ref().is_some_and(|c| c.is_active()) {
                InstallScope::User
            } else {
                InstallScope::System
            }
        });

        let handle = CancelHandle::new();
        let (bar, status_lbl, cancel_btn) = populate_progress_state(&shell_ui, &handle);
        *active_cancel.borrow_mut() = Some(ActiveOperation {
            handle: Arc::clone(&handle),
            cancel_btn: Some(cancel_btn),
        });

        let (tx, rx) = mpsc::channel::<WorkerMessage>();
        let handle_bg = Arc::clone(&handle);
        let name_bg = display_name.clone();
        std::thread::spawn(move || {
            let res = if demo_mode {
                simulate_demo_progress(&handle_bg, verb_ing, &name_bg, |upd| {
                    let _ = tx.send(WorkerMessage::Progress(upd));
                })
            } else {
                execute_install(&target, scope, reinstall, &handle_bg, |upd| {
                    let _ = tx.send(WorkerMessage::Progress(upd));
                })
            };
            drop(target);
            let _ = tx.send(WorkerMessage::Done(res));
        });

        let shell_poll = shell_ui.clone();
        let cancel_poll = Rc::clone(&active_cancel);
        let ok_poll = Rc::clone(&succeeded);
        let app_id_done = app_id.clone();
        let branch_done = branch.clone();
        let name_done = display_name.clone();
        let log_lines: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let had_fraction = Rc::new(Cell::new(false));
        let was_pulsing = Cell::new(false);

        glib::timeout_add_local(Duration::from_millis(60), move || {
            let mut finished = false;
            loop {
                match rx.try_recv() {
                    Ok(WorkerMessage::Progress(upd)) => {
                        shell_poll
                            .activity
                            .set(upd.fraction.map_or(State::Busy, State::Progress));
                        status_lbl.set_text(&upd.status);
                        if let Some(frac) = upd.fraction {
                            had_fraction.set(true);
                            was_pulsing.set(false);
                            bar.set_fraction(frac);
                        }
                        if let Some(line) = upd.log_line {
                            let mut logs = log_lines.borrow_mut();
                            if logs.len() >= 150 {
                                logs.remove(0);
                            }
                            logs.push(line);
                        }
                    }
                    Ok(WorkerMessage::Done(result)) => {
                        *cancel_poll.borrow_mut() = None;
                        finished = true;
                        match result {
                            Ok(_) => {
                                ok_poll.set(true);
                                populate_done_state(
                                    &shell_poll,
                                    &format!("{verb_done} {name_done}"),
                                    if can_launch {
                                        "Ready to launch and available in Kanso Launcher."
                                    } else {
                                        "The Flatpak repository is now configured."
                                    },
                                    can_launch.then_some((
                                        app_id_done.clone(),
                                        branch_done.clone(),
                                        scope,
                                    )),
                                    demo_mode,
                                );
                            }
                            Err(err) => {
                                if handle.is_cancelled() {
                                    shell_poll.window.close();
                                } else {
                                    let log_text = log_lines.borrow().join("\n");
                                    populate_error_state(
                                        &shell_poll,
                                        &format!("{verb_ing} failed"),
                                        &err,
                                        (!log_text.is_empty()).then_some(log_text.as_str()),
                                        true,
                                    );
                                }
                            }
                        }
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        *cancel_poll.borrow_mut() = None;
                        populate_error_state(
                            &shell_poll,
                            "Transaction stopped",
                            "The worker stopped unexpectedly.",
                            None,
                            true,
                        );
                        finished = true;
                        break;
                    }
                }
            }
            if finished {
                ControlFlow::Break
            } else {
                if !had_fraction.get() {
                    if animations_enabled(&bar) {
                        was_pulsing.set(true);
                        bar.pulse();
                    } else if was_pulsing.replace(false) {
                        bar.set_fraction(0.0);
                    }
                }
                ControlFlow::Continue
            }
        });
    });
}

fn simulate_demo_progress<F>(
    cancel: &CancelHandle,
    verb_ing: &str,
    label: &str,
    mut on_progress: F,
) -> Result<String, String>
where
    F: FnMut(ProgressUpdate),
{
    for step in 0..=20 {
        if cancel.is_cancelled() {
            return Err("Operation cancelled.".to_string());
        }
        let pct = step * 5;
        on_progress(ProgressUpdate {
            fraction: Some(pct as f64 / 100.0),
            status: format!("{verb_ing} {label}… {pct}% (demo)"),
            log_line: None,
        });
        std::thread::sleep(Duration::from_millis(75));
    }
    Ok(String::new())
}

fn populate_progress_state(
    shell: &UnifiedDialogShell,
    cancel_handle: &Arc<CancelHandle>,
) -> (ProgressBar, Label, Button) {
    shell.activity.set(State::Busy);
    shell.reset_scroll();
    clear_box(&shell.body_box);
    clear_box(&shell.action_row);

    let card = GtkBox::new(Orientation::Vertical, 8);
    card.style_context().add_class("ku-detail");

    let status_lbl = Label::new(Some("Preparing transaction…"));
    status_lbl.set_halign(Align::Start);
    status_lbl.set_xalign(0.0);
    status_lbl.set_ellipsize(EllipsizeMode::End);
    status_lbl.set_max_width_chars(46);
    status_lbl.style_context().add_class("kanso-body-medium");

    let bar = ui::styled(ProgressBar::new(), "ku-progress");
    bar.set_pulse_step(0.16);

    card.pack_start(&status_lbl, false, false, 0);
    card.pack_start(&bar, false, false, 0);
    shell.body_box.pack_start(&card, false, false, 0);
    shell.body_box.show_all();

    let cancel_btn = ui::button("Cancelling…", Action::Secondary);
    {
        let h = Arc::clone(cancel_handle);
        cancel_btn.connect_clicked(move |b| {
            b.set_sensitive(false);
            b.set_label("Cancelling…");
            h.cancel();
        });
    }
    shell.action_row.pack_end(&cancel_btn, false, false, 0);
    shell.action_row.show_all();
    // Reserve the wider busy label's width so relabeling to "Cancelling…" never shifts layout.
    let (_, cancelling_w) = cancel_btn.preferred_width();
    cancel_btn.set_size_request(cancelling_w, -1);
    cancel_btn.set_label("Cancel");
    shell.morph_to_natural_size(true);

    (bar, status_lbl, cancel_btn)
}

fn populate_done_state(
    shell: &UnifiedDialogShell,
    done_headline: &str,
    done_detail: &str,
    launch_spec: Option<(String, String, InstallScope)>,
    demo_mode: bool,
) {
    shell.activity.set(State::Success);
    shell.reset_scroll();
    clear_box(&shell.body_box);
    clear_box(&shell.action_row);

    let info_box = GtkBox::new(Orientation::Horizontal, 10);
    info_box.style_context().add_class("ku-notice");
    let ok_icon = Image::from_icon_name(Some("object-select-symbolic"), IconSize::Menu);

    let col = GtkBox::new(Orientation::Vertical, 2);
    let head_lbl = Label::new(Some(done_headline));
    head_lbl.set_halign(Align::Start);
    head_lbl.set_xalign(0.0);
    head_lbl.style_context().add_class("kanso-body-medium");

    let sub_lbl = Label::new(Some(done_detail));
    sub_lbl.set_halign(Align::Start);
    sub_lbl.set_xalign(0.0);
    sub_lbl.set_line_wrap(true);
    sub_lbl.set_max_width_chars(44);
    sub_lbl.style_context().add_class("kanso-body");
    sub_lbl.style_context().add_class("ku-muted");

    col.pack_start(&head_lbl, false, false, 0);
    col.pack_start(&sub_lbl, false, false, 0);
    info_box.pack_start(&ok_icon, false, false, 0);
    info_box.pack_start(&col, true, true, 0);
    shell.body_box.pack_start(&info_box, false, false, 0);
    shell.body_box.show_all();

    if let Some((app_id, branch, scope)) = launch_spec {
        let close_btn = ui::button("Close", Action::Secondary);
        {
            let win = shell.window.clone();
            close_btn.connect_clicked(move |_| win.close());
        }

        let open_btn = ui::button("Open", Action::Primary);
        open_btn.set_can_default(true);
        {
            let shell_open = shell.clone();
            open_btn.connect_clicked(move |_| {
                if demo_mode {
                    shell_open.window.close();
                    return;
                }
                match launch_flatpak_app_detached(&app_id, Some(&branch), Some(scope)) {
                    Ok(()) => shell_open.window.close(),
                    Err(err) => {
                        populate_error_state(&shell_open, "Launch failed", &err, None, true);
                    }
                }
            });
        }
        shell.action_row.pack_end(&open_btn, false, false, 0);
        shell.action_row.pack_end(&close_btn, false, false, 0);
        shell.window.set_default(Some(&open_btn));
        shell.action_row.show_all();
        shell.morph_to_natural_size(true);
        open_btn.grab_focus();
    } else {
        let done_btn = ui::button("Done", Action::Primary);
        done_btn.set_can_default(true);
        {
            let win = shell.window.clone();
            done_btn.connect_clicked(move |_| win.close());
        }
        shell.action_row.pack_end(&done_btn, false, false, 0);
        shell.window.set_default(Some(&done_btn));
        shell.action_row.show_all();
        shell.morph_to_natural_size(true);
        done_btn.grab_focus();
    }
}

fn populate_error_state(
    shell: &UnifiedDialogShell,
    title_text: &str,
    detail: &str,
    log_output: Option<&str>,
    animate: bool,
) {
    shell.activity.set(State::Error);
    shell.reset_scroll();
    let err_icon = Image::from_icon_name(Some("dialog-error-symbolic"), IconSize::Dialog);
    err_icon.set_pixel_size(36);
    err_icon.style_context().add_class("ku-error");
    shell.set_icon(err_icon);
    shell.set_title_text(title_text);
    shell.set_subtitle(Some(detail));
    shell.set_trust_row(None, None);
    shell.set_meta(None, None);

    clear_box(&shell.body_box);
    clear_box(&shell.action_row);

    if let Some(log) = log_output.filter(|s| !s.trim().is_empty()) {
        let scroller = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroller.set_policy(PolicyType::Automatic, PolicyType::Automatic);
        scroller.set_min_content_height(110);
        let tv = TextView::new();
        tv.set_editable(false);
        tv.set_cursor_visible(false);
        tv.set_wrap_mode(gtk::WrapMode::WordChar);
        tv.style_context().add_class("kanso-flatpak-log");
        tv.style_context().add_class("kanso-monospace");
        tv.style_context().add_class("kanso-caption");
        if let Some(buf) = tv.buffer() {
            buf.set_text(log);
        }
        scroller.add(&tv);
        ui::style_scroll(&scroller);
        let exp = ui::settings::disclosure("Technical Details", &scroller);
        {
            let shell_exp = shell.clone();
            exp.connect_expanded_notify(move |_| {
                let s = shell_exp.clone();
                glib::idle_add_local_once(move || {
                    s.morph_to_natural_size(false);
                });
            });
        }
        shell.body_box.pack_start(&exp, false, false, 0);
    }
    shell.body_box.show_all();

    let ok_btn = ui::button("Close", Action::Primary);
    ok_btn.set_can_default(true);
    {
        let win = shell.window.clone();
        ok_btn.connect_clicked(move |_| win.close());
    }
    shell.action_row.pack_end(&ok_btn, false, false, 0);
    shell.window.set_default(Some(&ok_btn));
    shell.action_row.show_all();
    if animate {
        shell.morph_to_natural_size(true);
    }
    ok_btn.grab_focus();
}

fn build_sandbox_headline_row(sandbox: &SandboxSummary) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    let (box_class, icon_name, icon_class) = match sandbox.overall_risk {
        Some(PermissionRisk::High) => ("ku-alert", "security-low-symbolic", None),
        Some(PermissionRisk::Safe) | None => (
            "ku-detail",
            "security-high-symbolic",
            Some("kanso-flatpak-sandbox-safe-icon"),
        ),
        Some(PermissionRisk::Notice) => ("ku-detail", "security-medium-symbolic", Some("ku-muted")),
    };

    row.style_context().add_class(box_class);
    let icon = Image::from_icon_name(Some(icon_name), IconSize::Menu);
    if let Some(cls) = icon_class {
        icon.style_context().add_class(cls);
    }

    let lbl = Label::new(Some(&sandbox.headline));
    lbl.set_halign(Align::Start);
    lbl.set_xalign(0.0);
    lbl.set_ellipsize(EllipsizeMode::End);
    lbl.set_max_width_chars(46);
    lbl.style_context().add_class("kanso-body");

    row.pack_start(&icon, false, false, 0);
    row.pack_start(&lbl, true, true, 0);
    row
}

fn build_app_details_card(app: &InspectedApp) -> GtkBox {
    let card = GtkBox::new(Orientation::Vertical, 6);
    card.style_context().add_class("ku-detail");

    let add_kv = |k: &str, v: &str, mono: bool| {
        let row = GtkBox::new(Orientation::Horizontal, 8);
        let key = Label::new(Some(k));
        key.set_halign(Align::Start);
        key.set_xalign(0.0);
        key.set_width_chars(11);
        key.style_context().add_class("kanso-caption-heading");
        key.style_context().add_class("ku-muted");

        let val = Label::new(Some(v));
        val.set_halign(Align::Start);
        val.set_xalign(0.0);
        val.set_hexpand(true);
        val.set_ellipsize(EllipsizeMode::Middle);
        val.set_max_width_chars(38);
        val.style_context().add_class("kanso-caption");
        if mono {
            val.style_context().add_class("kanso-monospace");
        }

        row.pack_start(&key, false, false, 0);
        row.pack_start(&val, true, true, 0);
        card.pack_start(&row, false, false, 0);
    };

    add_kv("App ID", &app.app_id, true);
    add_kv("Remote", &app.remote_name, false);
    add_kv("Branch", &app.branch, true);
    if let Some(ref rt) = app.runtime {
        add_kv("Runtime", rt, true);
    }
    if let Some(ref lic) = app.license {
        add_kv("License", lic, false);
    }
    if let Some(ref url) = app.remote_url {
        add_kv("Source", url, true);
    }

    if !app.sandbox.is_empty() {
        let perm_hdr = Label::new(Some("Permissions"));
        perm_hdr.set_halign(Align::Start);
        perm_hdr.set_margin_top(4);
        perm_hdr.style_context().add_class("kanso-caption-heading");
        perm_hdr.style_context().add_class("ku-muted");
        card.pack_start(&perm_hdr, false, false, 0);

        for item in &app.sandbox.items {
            let prow = GtkBox::new(Orientation::Horizontal, 6);
            let bullet = Label::new(Some("•"));
            bullet.style_context().add_class("kanso-caption-strong");
            bullet.style_context().add_class(match item.risk {
                PermissionRisk::High => "ku-error",
                PermissionRisk::Notice => "ku-muted",
                PermissionRisk::Safe => "kanso-flatpak-sandbox-safe-icon",
            });

            let plbl = Label::new(Some(&format!("{} — {}", item.label, item.detail)));
            plbl.set_halign(Align::Start);
            plbl.set_xalign(0.0);
            plbl.set_line_wrap(true);
            plbl.set_max_width_chars(44);
            plbl.style_context().add_class("kanso-caption");
            if item.risk == PermissionRisk::High {
                plbl.style_context().add_class("ku-error");
            }

            prow.pack_start(&bullet, false, false, 0);
            prow.pack_start(&plbl, true, true, 0);
            card.pack_start(&prow, false, false, 0);
        }
    }

    card
}

fn build_demo_target(mode: &str) -> InspectedTarget {
    use kanso_flatpak_core::flathub::FlathubVerification;
    use kanso_flatpak_core::permissions::analyze_permissions_ini;
    use kanso_flatpak_core::target::AppInstallSource;
    use std::path::PathBuf;

    if mode == "repo" {
        return InspectedTarget::Repo(Box::new(InspectedRepo {
            kind: TargetKind::FlatpakRepoFile,
            raw_input: "flathub-beta.flatpakrepo".to_string(),
            source_label: "flathub-beta.flatpakrepo".to_string(),
            remote_name: "flathub-beta".to_string(),
            title: "Flathub Beta".to_string(),
            url: "https://dl.flathub.org/beta-repo/".to_string(),
            homepage: Some("https://flathub.org/".to_string()),
            comment: Some("Beta builds of Flatpak applications from Flathub".to_string()),
            description: None,
            default_branch: Some("beta".to_string()),
            has_gpg_key: true,
            configured_scopes: Vec::new(),
            preferred_scope: InstallScope::System,
            icon: None,
            repo_file_path: PathBuf::from("/tmp/flathub-beta.flatpakrepo"),
            temp_guard: None,
        }));
    }

    let existing = match mode {
        "installed" => Some(InstalledApp {
            app_id: "com.discordapp.Discord".to_string(),
            name: "Discord".to_string(),
            version: Some("1.0.172".to_string()),
            branch: "stable".to_string(),
            origin: "flathub".to_string(),
            scope: InstallScope::System,
            installed_size: Some("599.1 MB".to_string()),
            comment: Some("Talk, play, hang out".to_string()),
            runtime: Some("org.freedesktop.Platform/x86_64/26.08".to_string()),
        }),
        "update" => Some(InstalledApp {
            app_id: "com.discordapp.Discord".to_string(),
            name: "Discord".to_string(),
            version: Some("1.0.168".to_string()),
            branch: "stable".to_string(),
            origin: "flathub".to_string(),
            scope: InstallScope::System,
            installed_size: Some("585.0 MB".to_string()),
            comment: Some("Talk, play, hang out".to_string()),
            runtime: Some("org.freedesktop.Platform/x86_64/26.08".to_string()),
        }),
        _ => None,
    };

    let sandbox = analyze_permissions_ini(
        "[Context]\nshared=ipc;network;\nsockets=wayland;fallback-x11;pulseaudio;\ndevices=all;\nfilesystems=xdg-run/pipewire-0;\n",
    );

    InspectedTarget::App(Box::new(InspectedApp {
        kind: TargetKind::FlatpakHttpsRef,
        raw_input:
            "flatpak+https://dl.flathub.org/repo/appstream/com.discordapp.Discord.flatpakref"
                .to_string(),
        source_label: "com.discordapp.Discord.flatpakref".to_string(),
        app_id: "com.discordapp.Discord".to_string(),
        display_name: "Discord".to_string(),
        version: Some("1.0.172".to_string()),
        branch: "stable".to_string(),
        summary: Some("Talk, play, hang out".to_string()),
        developer_name: Some("Discord Inc.".to_string()),
        license: Some("Proprietary".to_string()),
        homepage: Some("https://discord.com".to_string()),
        remote_name: "flathub".to_string(),
        remote_url: Some("https://dl.flathub.org/repo/".to_string()),
        remote_configured: true,
        verification: Some(FlathubVerification {
            verified: true,
            label: "Verified · discordapp.com".to_string(),
        }),
        download_size: Some("253.4 MB".to_string()),
        installed_size: Some("599.1 MB".to_string()),
        bundle_file_size_bytes: None,
        runtime: Some("org.freedesktop.Platform/x86_64/26.08".to_string()),
        is_runtime: false,
        has_gpg_key: true,
        sandbox,
        existing_install: existing,
        preferred_scope: InstallScope::System,
        icon: None,
        install_source: AppInstallSource::RemoteRef {
            remote: "flathub".to_string(),
            app_id: "com.discordapp.Discord".to_string(),
            branch: Some("stable".to_string()),
        },
        temp_guard: None,
    }))
}

fn attach_window_lifecycle(window: &Window, active_cancel: &ActiveCancelSlot) {
    {
        let cancel_ref = Rc::clone(active_cancel);
        let win = window.clone();
        window.connect_key_press_event(move |_, ev| {
            if ev.keyval() == keys::Escape {
                if let Some(op) = cancel_ref.borrow().as_ref() {
                    op.trigger_cancel();
                } else {
                    win.close();
                }
                Propagation::Stop
            } else {
                Propagation::Proceed
            }
        });
    }
    {
        let cancel_ref = Rc::clone(active_cancel);
        window.connect_destroy(move |_| {
            if let Some(op) = cancel_ref.borrow().as_ref() {
                op.handle.cancel();
            }
            gtk::main_quit();
        });
    }
}

fn clear_box(container: &GtkBox) {
    for child in container.children() {
        container.remove(&child);
    }
}

fn init_gtk_app() -> Result<(), String> {
    glib::set_prgname(Some("kanso-flatpak"));
    glib::set_application_name("Kanso Flatpak Installer");
    gtk::init().map_err(|e| format!("failed to initialize GTK3 display: {e}"))
}

fn build_kanso_dialog_window(
    title: &str,
    chrome: PixdecorChromeMetrics,
) -> (Window, HeaderBar, Vec<GestureDrag>) {
    let window = Window::new(WindowType::Toplevel);
    ui::foundation::bind_window(&window);
    window.set_title(title);
    window.set_role("kanso-flatpak");
    window.set_position(WindowPosition::Center);
    window.set_resizable(false);
    window.set_icon_name(Some(INSTALLER_ICON));
    window.style_context().add_class("ku-prompt");
    window.style_context().add_class("kanso-flatpak-window");

    // Kanso-standard 38px CSD HeaderBar (mounted DIRECTLY as window titlebar with zero Overlay /
    // DrawingArea so native Minimize/Close clicks, hovers, tooltips, and titlebar dragging work):
    // - Centered `.kanso-window-title`
    // - `@kanso_bg` + curved Cairo top specular light bevel drawn in `header_bar.connect_draw`
    //   right before GTK draws the children (`title_lbl`, `min_btn`, `close_btn`) cleanly on top
    // - Flush top-right Minimize (46×35) + Close (51×35, 19px corner radius) buttons, zero Maximize
    let header_bar = HeaderBar::new();
    header_bar.set_show_close_button(false);
    header_bar.set_spacing(0);
    header_bar
        .style_context()
        .add_class("kanso-flatpak-titlebar");

    let title_lbl = Label::new(Some(title));
    title_lbl.style_context().add_class("kanso-window-title");
    title_lbl.style_context().add_class("kanso-win-title");
    header_bar.set_custom_title(Some(&title_lbl));

    let btn_box = GtkBox::new(Orientation::Horizontal, 0);
    btn_box.set_valign(Align::Fill);
    btn_box.style_context().add_class("kanso-win-btn-box");

    let min_btn = ui::styled(Button::new(), "kanso-win-btn kanso-win-min");
    min_btn.set_relief(ReliefStyle::None);
    min_btn.set_can_focus(false);
    min_btn.set_tooltip_text(Some("Minimize"));
    if let Some(accessible) = min_btn.accessible() {
        accessible.set_name("Minimize");
    }
    let min_icon = Image::from_icon_name(Some("window-minimize-symbolic"), IconSize::Menu);
    min_icon.set_pixel_size(18);
    min_btn.add(&min_icon);
    {
        let win = window.clone();
        min_btn.connect_clicked(move |_| win.iconify());
    }

    let close_btn = ui::styled(Button::new(), "kanso-win-btn kanso-win-close");
    close_btn.set_relief(ReliefStyle::None);
    close_btn.set_can_focus(false);
    close_btn.set_tooltip_text(Some("Close"));
    if let Some(accessible) = close_btn.accessible() {
        accessible.set_name("Close");
    }
    let close_icon = Image::from_icon_name(Some("window-close-symbolic"), IconSize::Menu);
    close_icon.set_pixel_size(18);
    close_btn.add(&close_icon);
    {
        let win = window.clone();
        close_btn.connect_clicked(move |_| win.close());
    }

    btn_box.pack_start(&min_btn, false, false, 0);
    btn_box.pack_start(&close_btn, false, false, 0);

    // Prevent GTK3's capture-phase `GtkWindow` titlebar drag gesture from stealing pointer
    // presses that start on Minimize/Close (or their bevel/edge insets) and initiating a
    // window move drag. Attaching a passive `GestureDrag` makes GTK3's internal
    // `_gtk_widget_consumes_motion()` return true, denying the window drag while leaving
    // `GtkButton`'s native press/hover/cancel/click behavior intact.
    let btn_guard = EventBox::new();
    btn_guard.set_visible_window(false);
    btn_guard.set_above_child(false);
    btn_guard.set_valign(Align::Fill);
    btn_guard.add(&btn_box);

    let drag_guards = vec![
        GestureDrag::new(&min_btn),
        GestureDrag::new(&close_btn),
        GestureDrag::new(&btn_guard),
    ];

    header_bar.pack_end(&btn_guard);

    {
        let win_weak = window.downgrade();
        header_bar.connect_draw(move |hb, cr| {
            let active = win_weak.upgrade().is_some_and(|w| w.is_active());
            draw_pixdecor_header_bg_and_bevel(hb, cr, chrome, active);
            Propagation::Proceed
        });
    }

    {
        let hb_weak = header_bar.downgrade();
        window.connect_is_active_notify(move |_| {
            if let Some(hb) = hb_weak.upgrade() {
                hb.queue_draw();
            }
        });
    }

    window.set_titlebar(Some(&header_bar));

    if let Some(screen) = gtk::prelude::WidgetExt::screen(&window) {
        if let Some(visual) = screen.rgba_visual() {
            window.set_visual(Some(&visual));
        }
    }
    (window, header_bar, drag_guards)
}

/// Paints the CSD HeaderBar's rounded `@kanso_bg` surface (live Light/Dark + opacity token)
/// followed immediately by Kanso's curved inset top-edge specular light bevel analytically
/// matching `pixdecor`'s `top-light-bevel.patch` GLSL shader (`in_pad - in_shifted`).
fn draw_pixdecor_header_bg_and_bevel(
    header_bar: &HeaderBar,
    cr: &CairoContext,
    chrome: PixdecorChromeMetrics,
    active: bool,
) {
    let w = header_bar.allocated_width() as f64;
    let h = header_bar.allocated_height() as f64;
    if w <= 2.0 || h <= 2.0 {
        return;
    }

    // 1. Paint exact live `@kanso_bg` across the rounded top headerbar area
    let ctx = header_bar.style_context();
    let bg = ctx
        .lookup_color("kanso_bg")
        .or_else(|| ctx.lookup_color("window_bg_color"))
        .or_else(|| ctx.lookup_color("theme_bg_color"))
        .unwrap_or_else(|| gtk::gdk::RGBA::new(0.5, 0.5, 0.5, 0.5));
    let outer_r = (chrome.rounded_corner_radius as f64).min(w * 0.5);
    let _ = cr.save();
    trace_top_rounded_rect(cr, 0.0, 0.0, w, h, outer_r);
    cr.set_source_rgba(bg.red(), bg.green(), bg.blue(), bg.alpha());
    let _ = cr.fill();
    let _ = cr.restore();

    // 2. Paint curved specular top light bevel strictly inside the 1px outer outline
    let bevel_w = chrome.top_bevel_width;
    let bevel_token = if active {
        "kanso_top_bevel"
    } else {
        "kanso_top_bevel_inactive"
    };
    let (br, bg_c, bb, ba) = if let Some(rgba) = ctx.lookup_color(bevel_token) {
        (rgba.red(), rgba.green(), rgba.blue(), rgba.alpha())
    } else {
        let fallback = if active {
            chrome.top_bevel_color
        } else {
            chrome.inactive_top_bevel_color
        };
        (fallback.r, fallback.g, fallback.b, fallback.a)
    };
    if bevel_w <= 0.001 || ba <= 0.001 {
        return;
    }

    let inset = chrome.outline_width.max(0.0);
    let inner_w = w - 2.0 * inset;
    if inner_w <= 2.0 {
        return;
    }

    let r = chrome.inner_corner_radius().min(inner_w * 0.5);
    let ext_h = h + r + bevel_w + 32.0;

    let _ = cr.save();
    // Clip strictly to the inner rounded top arch (`A`)
    trace_top_rounded_rect(cr, inset, inset, inner_w, ext_h, r);
    cr.clip();

    // Even-odd fill of `A` XOR `B` (shifted down by `bevel_w`), clipped to `A` == exact `A \ B`!
    trace_top_rounded_rect(cr, inset, inset, inner_w, ext_h, r);
    trace_top_rounded_rect(cr, inset, inset + bevel_w, inner_w, ext_h, r);
    cr.set_fill_rule(FillRule::EvenOdd);
    cr.set_source_rgba(br, bg_c, bb, ba);
    let _ = cr.fill();
    let _ = cr.restore();
}

fn trace_top_rounded_rect(cr: &CairoContext, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.clamp(0.0, (w * 0.5).min(h * 0.5));
    cr.new_sub_path();
    cr.move_to(x, y + h);
    cr.line_to(x, y + r);
    if r > 0.0 {
        cr.arc(x + r, y + r, r, PI, 1.5 * PI);
    }
    cr.line_to(x + w - r, y);
    if r > 0.0 {
        cr.arc(x + w - r, y + r, r, -0.5 * PI, 0.0);
    }
    cr.line_to(x + w, y + h);
    cr.close_path();
}

fn animations_enabled(widget: &impl IsA<gtk::Widget>) -> bool {
    widget
        .settings()
        .or_else(gtk::Settings::default)
        .is_none_or(|s| s.is_gtk_enable_animations())
}

type SyncIconCacheKey = (i32, (u16, u16, u16, u16), String);

fn lookup_sync_icon_color(widget: &DrawingArea) -> gtk::gdk::RGBA {
    let ctx = widget.style_context();
    ctx.lookup_color("kanso_accent_text")
        .or_else(|| ctx.lookup_color("kanso_accent"))
        .unwrap_or_else(|| ctx.color(widget.state_flags()))
}

fn sync_icon_cache_key(
    widget: &DrawingArea,
    scale: i32,
    color: &gtk::gdk::RGBA,
) -> SyncIconCacheKey {
    let rgba_key = (
        (color.red().clamp(0.0, 1.0) * 65535.0).round() as u16,
        (color.green().clamp(0.0, 1.0) * 65535.0).round() as u16,
        (color.blue().clamp(0.0, 1.0) * 65535.0).round() as u16,
        (color.alpha().clamp(0.0, 1.0) * 65535.0).round() as u16,
    );
    let icon_theme = widget
        .settings()
        .or_else(gtk::Settings::default)
        .and_then(|s| s.gtk_icon_theme_name())
        .map(|s| s.to_string())
        .unwrap_or_default();
    (scale, rgba_key, icon_theme)
}

fn start_sync_spin(area: &DrawingArea, angle: &Rc<Cell<f64>>, spinning: &Rc<Cell<bool>>) {
    if spinning.get() || !animations_enabled(area) {
        return;
    }
    spinning.set(true);
    let start_us: Rc<Cell<Option<i64>>> = Rc::new(Cell::new(None));
    let angle_tick = Rc::clone(angle);
    let spinning_tick = Rc::clone(spinning);
    area.add_tick_callback(move |widget, frame_clock| {
        if widget.parent().is_none() || !animations_enabled(widget) {
            spinning_tick.set(false);
            angle_tick.set(0.0);
            widget.queue_draw();
            return ControlFlow::Break;
        }
        let now_us = frame_clock.frame_time();
        let origin = match start_us.get() {
            Some(s) => s,
            None => {
                start_us.set(Some(now_us));
                now_us
            }
        };
        let elapsed_secs = ((now_us - origin).max(0) as f64) / 1_000_000.0;
        let theta = ((elapsed_secs / SYNC_SPIN_PERIOD_SECS) * 2.0 * PI) % (2.0 * PI);
        angle_tick.set(theta);
        widget.queue_draw();
        ControlFlow::Continue
    });
}

/// Builds a VSync-driven (`GdkFrameClock`) clockwise-rotating `view-refresh-symbolic`
/// (`arrow_sync.svg`) widget tinted with `@kanso_accent_text`. Angular speed (`SYNC_SPIN_PERIOD_SECS`)
/// is strictly time-based so rotation feels identical at 60 Hz, 120 Hz, 144 Hz, and 240 Hz,
/// and renders statically when `gtk-enable-animations` is false.
fn build_rotating_sync_icon(size_px: i32) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_size_request(size_px, size_px);
    area.set_can_focus(false);
    area.set_halign(Align::Center);
    area.set_valign(Align::Center);

    let glyph_px = ((size_px * 2 / 3) & !1).max(24);
    let angle = Rc::new(Cell::new(0.0_f64));
    let spinning = Rc::new(Cell::new(false));
    let cached_pb: Rc<RefCell<Option<(SyncIconCacheKey, Pixbuf)>>> = Rc::new(RefCell::new(None));

    {
        let angle_draw = Rc::clone(&angle);
        let cache = Rc::clone(&cached_pb);
        area.connect_draw(move |widget, cr| {
            let scale = widget.scale_factor().max(1);
            let color = lookup_sync_icon_color(widget);
            let key = sync_icon_cache_key(widget, scale, &color);
            let mut cache_ref = cache.borrow_mut();
            let needs_reload = cache_ref.as_ref().is_none_or(|(k, _)| *k != key);
            if needs_reload {
                *cache_ref =
                    load_tinted_symbolic_pixbuf("view-refresh-symbolic", glyph_px, scale, &color)
                        .map(|pb| (key, pb));
            }
            let Some((_, ref pb)) = *cache_ref else {
                return Propagation::Proceed;
            };

            let w = widget.allocated_width() as f64;
            let h = widget.allocated_height() as f64;
            let _ = cr.save();
            cr.translate(w * 0.5, h * 0.5);
            cr.rotate(angle_draw.get());
            cr.scale(1.0 / scale as f64, 1.0 / scale as f64);
            cr.set_source_pixbuf(pb, -(pb.width() as f64) * 0.5, -(pb.height() as f64) * 0.5);
            let _ = cr.paint();
            let _ = cr.restore();
            Propagation::Proceed
        });
    }

    area.connect_style_updated(|w| w.queue_draw());
    start_sync_spin(&area, &angle, &spinning);

    if let Some(settings) = gtk::Settings::default() {
        let area_weak = area.downgrade();
        let angle_notify = Rc::clone(&angle);
        let spinning_notify = Rc::clone(&spinning);
        let sig_id = settings.connect_gtk_enable_animations_notify(move |s| {
            let Some(area) = area_weak.upgrade() else {
                return;
            };
            if s.is_gtk_enable_animations() {
                start_sync_spin(&area, &angle_notify, &spinning_notify);
            } else {
                angle_notify.set(0.0);
                area.queue_draw();
            }
        });
        let sig_cell = Rc::new(RefCell::new(Some(sig_id)));
        area.connect_destroy(move |_| {
            if let Some(id) = sig_cell.borrow_mut().take() {
                settings.disconnect(id);
            }
        });
    }

    area
}

fn load_tinted_symbolic_pixbuf(
    icon_name: &str,
    glyph_px: i32,
    scale: i32,
    color: &gtk::gdk::RGBA,
) -> Option<Pixbuf> {
    let theme = gtk::IconTheme::default()?;
    let info = theme.lookup_icon_for_scale(
        icon_name,
        glyph_px,
        scale,
        gtk::IconLookupFlags::FORCE_SYMBOLIC | gtk::IconLookupFlags::FORCE_SIZE,
    )?;
    let (pb, _) = info.load_symbolic(color, None, None, None).ok()?;
    Some(pb)
}

fn build_icon_widget(loaded: Option<&LoadedIcon>, size_px: i32, fallback_icon: &str) -> Image {
    if let Some(icon) = loaded {
        if let Ok(mut tmp) = Builder::new()
            .prefix("kanso-flatpak-preview-")
            .suffix(&format!(".{}", icon.format.extension()))
            .tempfile()
        {
            if tmp.write_all(&icon.bytes).is_ok() && tmp.flush().is_ok() {
                if let Ok(pb) = Pixbuf::from_file_at_scale(tmp.path(), size_px, size_px, true) {
                    return Image::from_pixbuf(Some(&pb));
                }
            }
        }
    }
    fallback_icon_image(fallback_icon, size_px)
}

fn build_icon_for_installed(
    exported_path: Option<&std::path::Path>,
    size_px: i32,
    fallback_icon: &str,
) -> Image {
    if let Some(p) = exported_path.filter(|p| p.is_file()) {
        if let Ok(pb) = Pixbuf::from_file_at_scale(p, size_px, size_px, true) {
            return Image::from_pixbuf(Some(&pb));
        }
    }
    fallback_icon_image(fallback_icon, size_px)
}

fn fallback_icon_image(name: &str, size_px: i32) -> Image {
    let img = Image::from_icon_name(Some(name), IconSize::Dialog);
    img.set_pixel_size((size_px * 2 / 3).max(24));
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn confirmation_roles_match_the_default_action() {
        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let chrome = PixdecorChromeMetrics::default();
        let _provider = install_css(&KansoFlatpakPaths::from_env(), chrome);
        for (mode, expected) in [
            ("install", "Install"),
            ("installed", "Launch"),
            ("update", "Update"),
            ("repo", "Add Repository"),
        ] {
            let shell = UnifiedDialogShell::new("Preview", 500, 72, false, chrome, None);
            assert!(!shell.content_scroller.is_overlay_scrolling());
            populate_confirm_state(
                &shell,
                Rc::new(RefCell::new(Some(build_demo_target(mode)))),
                Rc::new(RefCell::new(None)),
                Rc::new(Cell::new(false)),
                false,
                true,
            );
            let default = shell
                .window
                .default_widget()
                .unwrap()
                .downcast::<Button>()
                .unwrap();
            assert_eq!(default.label().as_deref(), Some(expected));
            for button in shell.action_row.children() {
                let role = if button == default {
                    "ku-primary"
                } else {
                    "ku-secondary"
                };
                assert!(button.style_context().has_class(role), "{mode}: {role}");
            }
            shell.window.close();
        }

        // Verify reduced motion, Cancel width reservation, and header button accessible names.
        let settings = gtk::Settings::default().unwrap();
        settings.set_gtk_enable_animations(false);
        let shell = UnifiedDialogShell::new("Preview", 500, 72, false, chrome, None);
        shell.set_icon(build_rotating_sync_icon(72));
        shell.window.show_all();
        shell.snap_initial_size();

        let handle = CancelHandle::new();
        let (_bar, _status, cancel_btn) = populate_progress_state(&shell, &handle);
        assert_eq!(cancel_btn.label().as_deref(), Some("Cancel"));
        let (_, cancel_w) = cancel_btn.preferred_width();
        cancel_btn.set_label("Cancelling…");
        let (_, cancelling_w) = cancel_btn.preferred_width();
        assert_eq!(
            cancel_w, cancelling_w,
            "Cancel must reserve the width of Cancelling… to prevent layout shift"
        );
        assert_eq!(shell.body_box.opacity(), 1.0);

        let mut btn_names = Vec::new();
        fn collect_button_names(container: &gtk::Container, out: &mut Vec<String>) {
            for child in container.children() {
                if let Some(btn) = child.downcast_ref::<Button>() {
                    if let Some(name) = btn.accessible().and_then(|a| a.accessible_name()) {
                        out.push(name.to_string());
                    }
                } else if let Some(inner) = child.downcast_ref::<gtk::Container>() {
                    collect_button_names(inner, out);
                }
            }
        }
        collect_button_names(shell.titlebar.upcast_ref(), &mut btn_names);
        assert!(btn_names.contains(&"Minimize".to_string()));
        assert!(btn_names.contains(&"Close".to_string()));
        shell.window.close();
    }
}
