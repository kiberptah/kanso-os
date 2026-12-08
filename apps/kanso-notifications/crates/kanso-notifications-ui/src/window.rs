use crate::activation::mint_activation_token;
use crate::dbus::NotificationBus;
use crate::layer_shell::{self, Edge, KeyboardMode};
use crate::style::{create_provider, reload_provider};
use crate::wayfire::start_wayfire_monitor;
use gtk::cairo::{Context, Operator, RectangleInt, Region};
use gtk::gdk::{Display, EventMask, Monitor, NotifyType};
use gtk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
use gtk::gio::{Cancellable, File, FileMonitor, FileMonitorFlags};
use gtk::glib;
use gtk::pango::{EllipsizeMode, WrapMode};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, CssProvider, DrawingArea, Entry, EventBox, IconSize, IconTheme,
    Image, Label, Orientation, PolicyType, ProgressBar, ReliefStyle, Revealer,
    RevealerTransitionType, ScrolledWindow, Separator, Window, WindowType,
};
use kanso_notifications_core::config::NotificationsConfig;
use kanso_notifications_core::desktop::DesktopAppIndex;
use kanso_notifications_core::ipc::{send_sibling_hide, DndCommand, IpcRequest, IpcResponse};
use kanso_notifications_core::model::{
    format_relative_time, CloseReason, IncomingNotification, NotificationImage, NotificationRecord,
    NotificationStore, RawImageData, StateSnapshot, Urgency, DEFAULT_ACTION_KEY,
};
use kanso_notifications_core::paths::KansoNotificationPaths;
use kanso_notifications_core::taskbar::{
    load_taskbar_hints, load_widget_anchor_hint, resolve_aligned_anchor_geometry,
    resolve_anchor_geometry, resolve_toast_anchor_geometry, AnchorGeometry, SurfaceRect,
    ToastAnchorGeometry, WidgetAnchorHint,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FALLBACK_MONITOR_HEIGHT_PX: i32 = 1080;
const HEADER_OVERHEAD_PX: i32 = 88;
const BODY_EXPAND_CHAR_THRESHOLD: usize = 170;

#[derive(Debug, Clone)]
enum CenterNavItem {
    Single(u32),
    CollapsedGroup { group_key: String },
}

struct ToastTimerEntry {
    source_id: Option<glib::SourceId>,
    hovered: bool,
    typing: bool,
    remaining_ms: u32,
    started_at_ms: u64,
}

struct DaemonState {
    paths: KansoNotificationPaths,
    config: NotificationsConfig,
    desktop_index: DesktopAppIndex,
    store: NotificationStore,
    bus: Option<Rc<NotificationBus>>,

    // Geometry & Styling
    anchor: AnchorGeometry,
    toast_anchor: ToastAnchorGeometry,
    widget_hint: Option<WidgetAnchorHint>,
    provider: CssProvider,
    last_center_output: Option<String>,
    focused_output: Option<String>,
    last_backdrop_input_shape: Option<(i32, i32, SurfaceRect)>,

    // Windows
    backdrop: Window,
    center_window: Window,
    toast_window: Window,

    // Center Widgets
    center_count_pill: Label,
    center_dnd_btn: Button,
    center_clear_btn: Button,
    inhibit_banner: GtkBox,
    inhibit_label: Label,
    inhibit_resume_btn: Button,
    center_scroll: ScrolledWindow,
    center_feed: GtkBox,
    center_empty_box: GtkBox,
    center_empty_icon: Image,
    center_empty_title: Label,
    center_empty_sub: Label,
    center_empty_dnd_btn: Button,

    // Center selection & expand state
    expanded_bodies: HashSet<u32>,
    nav_items: Vec<CenterNavItem>,
    selected_nav: Option<usize>,

    // Toast stack state
    toast_stack_box: GtkBox,
    toast_timers: HashMap<u32, ToastTimerEntry>,
    toast_cards: HashMap<u32, GtkBox>,
    toast_reply_focused_count: usize,

    // IPC watch subscribers & file monitors
    watchers: Vec<UnixStream>,
    last_published_state: Option<StateSnapshot>,
    reload_timer: Option<glib::SourceId>,
    _monitors: Vec<FileMonitor>,
    _wayfire_src: Option<glib::SourceId>,
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn set_css_class(widget: &impl IsA<gtk::Widget>, class_name: &str, active: bool) {
    let ctx = widget.style_context();
    if active {
        ctx.add_class(class_name);
    } else {
        ctx.remove_class(class_name);
    }
}

fn apply_rgba_visual(window: &Window) {
    if let Some(screen) = gtk::prelude::WidgetExt::screen(window) {
        if let Some(visual) = screen.rgba_visual() {
            window.set_visual(Some(&visual));
        }
    }
}

fn find_monitor_by_name(name: &str) -> Option<Monitor> {
    let display = Display::default()?;
    let n = display.n_monitors();
    for i in 0..n {
        if let Some(mon) = display.monitor(i) {
            if mon.model().is_some_and(|m| m.as_str() == name) {
                return Some(mon);
            }
        }
    }
    None
}

fn active_monitor_height(output_name: Option<&str>) -> i32 {
    if let Some(name) = output_name {
        if let Some(mon) = find_monitor_by_name(name) {
            let h = mon.geometry().height();
            if h > 200 {
                return h;
            }
        }
    }
    if let Some(display) = Display::default() {
        if let Some(mon) = display.primary_monitor().or_else(|| display.monitor(0)) {
            let h = mon.geometry().height();
            if h > 200 {
                return h;
            }
        }
    }
    FALLBACK_MONITOR_HEIGHT_PX
}

fn resolve_gtk_icon_name(preferred: &str) -> String {
    let theme = IconTheme::default();
    let trimmed = preferred.trim();
    if !trimmed.is_empty() {
        if let Some(ref t) = theme {
            if t.has_icon(trimmed) {
                return trimmed.to_string();
            }
            let lower = trimmed.to_ascii_lowercase();
            if t.has_icon(&lower) {
                return lower;
            }
        } else {
            return trimmed.to_string();
        }
    }
    "preferences-system-notifications-symbolic".to_string()
}

fn decode_raw_pixbuf(raw: &RawImageData) -> Option<Pixbuf> {
    let bytes = glib::Bytes::from(&raw.data);
    Some(Pixbuf::from_bytes(
        &bytes,
        Colorspace::Rgb,
        raw.has_alpha,
        raw.bits_per_sample,
        raw.width,
        raw.height,
        raw.rowstride,
    ))
}

fn load_notification_pixbuf(rec: &NotificationRecord) -> Option<Pixbuf> {
    if let Some(ref img) = rec.hints.image {
        match img {
            NotificationImage::Raw(raw) => {
                if let Some(pb) = decode_raw_pixbuf(raw) {
                    return Some(pb);
                }
            }
            NotificationImage::FilePath(path) => {
                if let Ok(pb) = Pixbuf::from_file(path) {
                    return Some(pb);
                }
            }
            NotificationImage::IconName(name) => {
                if let Some(theme) = IconTheme::default() {
                    if let Ok(Some(pb)) =
                        theme.load_icon(name, 44, gtk::IconLookupFlags::FORCE_SIZE)
                    {
                        return Some(pb);
                    }
                }
            }
        }
    }
    if rec.app_icon.starts_with('/') {
        if let Ok(pb) = Pixbuf::from_file(&rec.app_icon) {
            return Some(pb);
        }
    }
    None
}

fn is_wide_preview_pixbuf(pb: &Pixbuf) -> bool {
    let w = pb.width();
    let h = pb.height();
    w >= 120 && h >= 64 && (w as f64 / h as f64) > 1.28
}

fn draw_rounded_rect_path(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let deg = std::f64::consts::PI / 180.0;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -90.0 * deg, 0.0 * deg);
    cr.arc(x + w - r, y + h - r, r, 0.0 * deg, 90.0 * deg);
    cr.arc(x + r, y + h - r, r, 90.0 * deg, 180.0 * deg);
    cr.arc(x + r, y + r, r, 180.0 * deg, 270.0 * deg);
    cr.close_path();
}

/// Renders a Pixbuf inside a rounded-corner `DrawingArea` (aspect-fill for avatars,
/// aspect-fit for wide preview banners).
fn build_rounded_pixbuf_widget(
    pb: &Pixbuf,
    target_w: i32,
    target_h: i32,
    radius: f64,
    aspect_fill: bool,
) -> DrawingArea {
    let src_w = pb.width().max(1) as f64;
    let src_h = pb.height().max(1) as f64;

    let (draw_w, draw_h, scaled) = if aspect_fill {
        let scale = (target_w as f64 / src_w).max(target_h as f64 / src_h);
        let sw = (src_w * scale).round().max(1.0) as i32;
        let sh = (src_h * scale).round().max(1.0) as i32;
        let s = pb
            .scale_simple(sw, sh, InterpType::Bilinear)
            .unwrap_or_else(|| pb.clone());
        (target_w, target_h, s)
    } else {
        let scale = (target_w as f64 / src_w)
            .min(target_h as f64 / src_h)
            .min(1.0);
        let sw = (src_w * scale).round().max(1.0) as i32;
        let sh = (src_h * scale).round().max(1.0) as i32;
        let s = pb
            .scale_simple(sw, sh, InterpType::Bilinear)
            .unwrap_or_else(|| pb.clone());
        (sw, sh, s)
    };

    let area = DrawingArea::new();
    area.set_size_request(draw_w, draw_h);
    area.set_halign(if aspect_fill {
        Align::Start
    } else {
        Align::Center
    });
    area.set_valign(Align::Start);

    area.connect_draw(move |_, cr| {
        draw_rounded_rect_path(cr, 0.0, 0.0, f64::from(draw_w), f64::from(draw_h), radius);
        cr.clip();
        let ox = f64::from(draw_w - scaled.width()) * 0.5;
        let oy = f64::from(draw_h - scaled.height()) * 0.5;
        cr.set_source_pixbuf(&scaled, ox, oy);
        let _ = cr.paint();
        glib::Propagation::Proceed
    });
    area
}

fn spawn_open_uri_with_token(uri: &str, token: Option<&str>) {
    let mut cmd = Command::new("xdg-open");
    cmd.arg(uri)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(tok) = token {
        if !tok.is_empty() {
            cmd.env("XDG_ACTIVATION_TOKEN", tok);
            cmd.env("DESKTOP_STARTUP_ID", tok);
        }
    }
    let _ = cmd.spawn();
}

impl DaemonState {
    fn emit_closed_list(&self, closed: &[(u32, CloseReason)]) {
        if let Some(ref bus) = self.bus {
            for &(id, reason) in closed {
                bus.emit_closed(id, reason);
            }
        }
    }

    fn publish_state(&mut self) {
        let snap = self.store.state_snapshot();
        if self.last_published_state.as_ref() == Some(&snap) {
            return;
        }
        self.last_published_state = Some(snap.clone());

        if let Ok(json_line) = serde_json::to_string(&snap) {
            // 1. Atomic write to $XDG_RUNTIME_DIR/kanso-notifications-state.json for sfwbar
            let state_path = self.paths.state_file_path();
            if let Some(parent) = state_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let tmp_path = state_path.with_extension("json.tmp");
            if fs::write(&tmp_path, format!("{json_line}\n")).is_ok() {
                let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
                let _ = fs::rename(&tmp_path, &state_path);
            }

            // 2. Push NDJSON line to any connected `kanso-notifications watch` streams
            self.watchers.retain_mut(|stream| {
                writeln!(stream, "{json_line}").is_ok() && stream.flush().is_ok()
            });
        }
    }

    fn cancel_toast_timer(&mut self, id: u32) {
        if let Some(entry) = self.toast_timers.get_mut(&id) {
            if let Some(src) = entry.source_id.take() {
                src.remove();
            }
        }
    }

    fn clear_all_toast_timers(&mut self) {
        for (_, mut entry) in self.toast_timers.drain() {
            if let Some(src) = entry.source_id.take() {
                src.remove();
            }
        }
        self.toast_reply_focused_count = 0;
    }

    fn update_toast_keyboard_mode(&self) {
        if !layer_shell::is_supported() {
            return;
        }
        let mode = if self.toast_reply_focused_count > 0 {
            KeyboardMode::OnDemand
        } else {
            KeyboardMode::None
        };
        layer_shell::set_keyboard_mode(&self.toast_window, mode);
    }

    fn update_center_max_height(&self) {
        let output = self
            .last_center_output
            .as_deref()
            .or(self.focused_output.as_deref());
        let mon_h = active_monitor_height(output);
        let max_h = ((f64::from(mon_h) * self.config.center_max_height_ratio) as i32
            - HEADER_OVERHEAD_PX)
            .clamp(220, 920);
        self.center_scroll.set_max_content_height(max_h);
    }

    fn current_center_size(&self) -> (i32, i32) {
        let (_, nat) = self.center_window.preferred_size();
        let alloc_w = self.center_window.allocated_width();
        let alloc_h = self.center_window.allocated_height();
        let min_w = self.config.center_width_px;
        let w = if alloc_w > 1 {
            alloc_w
        } else {
            nat.width.max(min_w)
        };
        let h = if alloc_h > 1 {
            alloc_h
        } else {
            nat.height.max(140)
        };
        (w.max(min_w), h.max(1))
    }

    fn apply_anchors(&mut self, force_css: bool) {
        let hints = load_taskbar_hints(&self.paths);
        let (w, h) = self.current_center_size();
        let new_anchor = resolve_aligned_anchor_geometry(&hints, self.widget_hint.as_ref(), w, h);
        let new_toast_anchor = resolve_toast_anchor_geometry(
            &hints,
            self.config.toast_corner,
            self.config.toast_margin_px,
        );

        let frame_changed = new_anchor.edge != self.anchor.edge
            || new_anchor.corner_radii != self.anchor.corner_radii
            || new_anchor.border_widths != self.anchor.border_widths
            || new_anchor.bevel_side != self.anchor.bevel_side;

        if force_css || frame_changed {
            self.anchor = new_anchor;
            reload_provider(&self.provider, &self.paths, &self.anchor);
            if layer_shell::is_supported() {
                layer_shell::set_layer(
                    &self.backdrop,
                    layer_shell::surface_layer_to_layer(self.anchor.layer),
                );
                layer_shell::apply_anchor_geometry(&self.center_window, &self.anchor);
            }
            self.last_backdrop_input_shape = None;
        } else if new_anchor != self.anchor {
            self.anchor = new_anchor;
            if layer_shell::is_supported() {
                layer_shell::apply_anchor_geometry(&self.center_window, &self.anchor);
            }
            self.last_backdrop_input_shape = None;
        }

        if new_toast_anchor != self.toast_anchor || force_css {
            self.toast_anchor = new_toast_anchor;
            if layer_shell::is_supported() {
                layer_shell::apply_toast_anchor_geometry(&self.toast_window, &self.toast_anchor);
            }
        }
    }

    fn update_backdrop_input_region(&mut self, force: bool) {
        let backdrop_w = self.backdrop.allocated_width();
        let backdrop_h = self.backdrop.allocated_height();
        let win_w = self
            .center_window
            .allocated_width()
            .max(self.config.center_width_px);
        let win_h = self.center_window.allocated_height().max(1);
        let Some(cutout) = self
            .anchor
            .backdrop_cutout_rect(backdrop_w, backdrop_h, win_w, win_h)
        else {
            return;
        };

        let key = (backdrop_w, backdrop_h, cutout);
        if !force && self.last_backdrop_input_shape == Some(key) {
            return;
        }

        let region = Region::create_rectangle(&RectangleInt::new(0, 0, backdrop_w, backdrop_h));
        let _ = region.subtract_rectangle(&RectangleInt::new(
            cutout.x,
            cutout.y,
            cutout.width,
            cutout.height,
        ));
        self.backdrop.input_shape_combine_region(Some(&region));
        self.last_backdrop_input_shape = Some(key);
        if self.backdrop.is_mapped() {
            self.backdrop.queue_draw();
        }
    }

    fn update_toast_input_region(&self) {
        if !self.toast_window.is_mapped() {
            return;
        }
        let region = Region::create();
        for child in self.toast_stack_box.children() {
            if !child.is_visible() {
                continue;
            }
            let alloc = child.allocation();
            if alloc.width() > 0 && alloc.height() > 0 {
                let _ = region.union_rectangle(&RectangleInt::new(
                    alloc.x(),
                    alloc.y(),
                    alloc.width(),
                    alloc.height(),
                ));
            }
        }
        self.toast_window.input_shape_combine_region(Some(&region));
    }

    fn sync_center_header_and_banners(&self) {
        let snap = self.store.state_snapshot();

        if snap.total_count > 0 {
            self.center_count_pill
                .set_text(&snap.total_count.to_string());
            self.center_count_pill.show();
        } else {
            self.center_count_pill.hide();
        }

        set_css_class(&self.center_dnd_btn, "active", snap.dnd);
        self.center_dnd_btn.set_tooltip_text(Some(if snap.dnd {
            "Do Not Disturb is on (press D to turn off)"
        } else {
            "Turn on Do Not Disturb (press D)"
        }));
        self.center_clear_btn.set_sensitive(snap.total_count > 0);

        if snap.inhibited {
            let joined = snap.inhibit_reasons.join(" · ");
            self.inhibit_label
                .set_text(&format!("Popups paused — {joined}"));
            // Show manual Resume button whenever an external inhibitor (like screen-share) is held.
            let has_external = snap.inhibit_reasons.iter().any(|r| r != "Fullscreen app");
            if has_external {
                self.inhibit_resume_btn.show();
            } else {
                self.inhibit_resume_btn.hide();
            }
            self.inhibit_banner.show();
        } else {
            self.inhibit_banner.hide();
        }

        if snap.total_count == 0 {
            if snap.dnd {
                self.center_empty_icon
                    .set_from_icon_name(Some("notifications-disabled-symbolic"), IconSize::Dialog);
                self.center_empty_title.set_text("Do Not Disturb is on");
                self.center_empty_sub
                    .set_text("Non-critical popups are silenced and collected here.");
                self.center_empty_dnd_btn.show();
            } else {
                self.center_empty_icon.set_from_icon_name(
                    Some("preferences-system-notifications-symbolic"),
                    IconSize::Dialog,
                );
                self.center_empty_title.set_text("You're all caught up");
                self.center_empty_sub
                    .set_text("No notifications right now.");
                self.center_empty_dnd_btn.hide();
            }
            self.center_empty_box.show();
            self.center_scroll.hide();
        } else {
            self.center_empty_box.hide();
            self.center_scroll.show();
        }
    }

    fn show_center(state_rc: &Rc<RefCell<Self>>, output: Option<&str>) {
        // Mutual exclusion with sibling Kanso shell popups (fire-and-forget)
        {
            let s = state_rc.borrow();
            send_sibling_hide(&s.paths.launcher_socket_path());
            send_sibling_hide(&s.paths.volume_socket_path());
        }

        {
            let mut s = state_rc.borrow_mut();
            s.clear_all_toast_timers();
            s.toast_cards.clear();
            for child in s.toast_stack_box.children() {
                s.toast_stack_box.remove(&child);
            }
            s.toast_window.hide();
            s.update_toast_keyboard_mode();

            s.store.set_center_visible(true);
            s.selected_nav = None;
            s.widget_hint = load_widget_anchor_hint(&s.paths);

            let effective_output = output
                .map(str::to_owned)
                .or_else(|| s.widget_hint.as_ref().and_then(|h| h.output.clone()))
                .or_else(|| s.focused_output.clone());
            if layer_shell::is_supported() {
                if effective_output != s.last_center_output {
                    let monitor = effective_output.as_deref().and_then(find_monitor_by_name);
                    layer_shell::set_monitor(&s.backdrop, monitor.as_ref());
                    layer_shell::set_monitor(&s.center_window, monitor.as_ref());
                    s.last_center_output = effective_output;
                }
                layer_shell::set_keyboard_mode(&s.center_window, KeyboardMode::OnDemand);
            }
            s.update_center_max_height();
        }

        rebuild_center_feed(state_rc);

        let (backdrop_win, center_win, center_w) = {
            let mut s = state_rc.borrow_mut();
            s.sync_center_header_and_banners();
            s.apply_anchors(false);
            s.last_backdrop_input_shape = None;
            (
                s.backdrop.clone(),
                s.center_window.clone(),
                s.config.center_width_px,
            )
        };
        center_win.resize(center_w, 1);
        backdrop_win.show_all();
        center_win.show_all();
        center_win.present();
        {
            let mut s = state_rc.borrow_mut();
            s.sync_center_header_and_banners();
            s.apply_anchors(false);
            s.update_backdrop_input_region(true);
            s.publish_state();
        }
    }

    fn hide_center(&mut self) {
        if !self.store.is_center_visible() {
            return;
        }
        if layer_shell::is_supported() {
            layer_shell::set_keyboard_mode(&self.center_window, KeyboardMode::None);
        }
        self.center_window.hide();
        self.backdrop.hide();
        self.store.set_center_visible(false);
        self.selected_nav = None;
        self.last_backdrop_input_shape = None;
        self.publish_state();
    }

    fn status_response(&self, include_list: bool) -> IpcResponse {
        IpcResponse {
            ok: true,
            state: self.store.state_snapshot(),
            notifications: if include_list {
                Some(
                    self.store
                        .all_records_newest_first()
                        .into_iter()
                        .map(NotificationRecord::to_summary_dto)
                        .collect(),
                )
            } else {
                None
            },
            message: None,
        }
    }
}

fn schedule_toast_expiry(state_rc: &Rc<RefCell<DaemonState>>, id: u32, timeout_ms: u32) {
    if timeout_ms == 0 {
        // Persistent toast (e.g. critical or expire_timeout == 0)
        state_rc.borrow_mut().toast_timers.insert(
            id,
            ToastTimerEntry {
                source_id: None,
                hovered: false,
                typing: false,
                remaining_ms: 0,
                started_at_ms: now_epoch_ms(),
            },
        );
        return;
    }

    state_rc.borrow_mut().cancel_toast_timer(id);
    let weak = Rc::downgrade(state_rc);
    let src_id =
        glib::timeout_add_local_once(Duration::from_millis(u64::from(timeout_ms)), move || {
            let Some(rc) = weak.upgrade() else {
                return;
            };
            let closed = {
                let mut s = rc.borrow_mut();
                if let Some(entry) = s.toast_timers.get_mut(&id) {
                    entry.source_id = None;
                    if entry.hovered || entry.typing {
                        return;
                    }
                }
                s.toast_timers.remove(&id);
                s.store.dismiss_toast_to_center(id, CloseReason::Expired)
            };
            if let Some(c) = closed {
                rc.borrow().emit_closed_list(&[c]);
            }
            sync_toast_window(&rc);
            if rc.borrow().store.is_center_visible() {
                rebuild_center_feed(&rc);
            }
            rc.borrow_mut().publish_state();
        });

    let mut s = state_rc.borrow_mut();
    let (hovered, typing) = s
        .toast_timers
        .get(&id)
        .map_or((false, false), |e| (e.hovered, e.typing));
    s.toast_timers.insert(
        id,
        ToastTimerEntry {
            source_id: Some(src_id),
            hovered,
            typing,
            remaining_ms: timeout_ms,
            started_at_ms: now_epoch_ms(),
        },
    );
}

fn pause_toast_timer(
    state_rc: &Rc<RefCell<DaemonState>>,
    id: u32,
    hovered: Option<bool>,
    typing: Option<bool>,
) {
    let mut s = state_rc.borrow_mut();
    let Some(entry) = s.toast_timers.get_mut(&id) else {
        return;
    };
    if let Some(h) = hovered {
        entry.hovered = h;
    }
    if let Some(t) = typing {
        entry.typing = t;
    }
    if (entry.hovered || entry.typing) && entry.remaining_ms > 0 {
        if let Some(src) = entry.source_id.take() {
            src.remove();
            let elapsed = now_epoch_ms().saturating_sub(entry.started_at_ms) as u32;
            entry.remaining_ms = entry.remaining_ms.saturating_sub(elapsed);
        }
    }
}

fn resume_toast_timer_if_idle(
    state_rc: &Rc<RefCell<DaemonState>>,
    id: u32,
    hovered: Option<bool>,
    typing: Option<bool>,
) {
    let reschedule_ms = {
        let mut s = state_rc.borrow_mut();
        let grace = s.config.hover_resume_grace_ms;
        let Some(entry) = s.toast_timers.get_mut(&id) else {
            return;
        };
        if let Some(h) = hovered {
            entry.hovered = h;
        }
        if let Some(t) = typing {
            entry.typing = t;
        }
        if entry.hovered || entry.typing {
            return;
        }
        if entry.remaining_ms == 0 {
            return;
        }
        if entry.source_id.is_some() {
            return;
        }
        Some(entry.remaining_ms.max(grace))
    };
    if let Some(ms) = reschedule_ms {
        schedule_toast_expiry(state_rc, id, ms);
    }
}

fn invoke_notification_action(
    state_rc: &Rc<RefCell<DaemonState>>,
    id: u32,
    action_key: &str,
    from_toast: bool,
) {
    let (token, app_id, bus, closed, hide_center_after) = {
        let mut s = state_rc.borrow_mut();
        let rec = match s.store.get(id) {
            Some(r) => r.clone(),
            None => return,
        };
        let src_win = if from_toast {
            &s.toast_window
        } else {
            &s.center_window
        };
        let app_id = rec
            .hints
            .desktop_entry
            .clone()
            .filter(|v| !v.is_empty())
            .or_else(|| (!rec.app_name.is_empty()).then(|| rec.app_name.clone()));
        let token = mint_activation_token(src_win, app_id.as_deref());
        let bus = s.bus.clone();
        s.cancel_toast_timer(id);
        s.toast_timers.remove(&id);
        let closed = s.store.complete_action(id, from_toast);
        let hide_center_after = !from_toast && s.store.is_center_visible();
        (token, app_id, bus, closed, hide_center_after)
    };
    let _ = app_id;

    // Emit ActivationToken BEFORE ActionInvoked (and BEFORE hiding surface) per freedesktop spec.
    if let Some(ref b) = bus {
        if let Some(ref tok) = token {
            b.emit_activation_token(id, tok);
        }
        b.emit_action_invoked(id, action_key);
        if let Some(c) = closed {
            b.emit_closed(c.0, c.1);
        }
    }

    if hide_center_after {
        state_rc.borrow_mut().hide_center();
    } else if from_toast {
        sync_toast_window(state_rc);
    } else {
        rebuild_center_feed(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

fn submit_inline_reply(
    state_rc: &Rc<RefCell<DaemonState>>,
    id: u32,
    reply_text: &str,
    from_toast: bool,
) {
    let text = reply_text.trim();
    if text.is_empty() {
        return;
    }

    let (bus, closed) = {
        let mut s = state_rc.borrow_mut();
        if from_toast && s.toast_reply_focused_count > 0 {
            s.toast_reply_focused_count = 0;
            s.update_toast_keyboard_mode();
        }
        s.cancel_toast_timer(id);
        s.toast_timers.remove(&id);
        let bus = s.bus.clone();
        let closed = s.store.complete_action(id, from_toast);
        (bus, closed)
    };

    if let Some(ref b) = bus {
        b.emit_replied(id, text);
        if let Some(c) = closed {
            b.emit_closed(c.0, c.1);
        }
    }

    if from_toast {
        sync_toast_window(state_rc);
    } else {
        rebuild_center_feed(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

fn dismiss_toast_card(state_rc: &Rc<RefCell<DaemonState>>, id: u32) {
    let closed = {
        let mut s = state_rc.borrow_mut();
        s.cancel_toast_timer(id);
        s.toast_timers.remove(&id);
        s.store.dismiss_toast_to_center(id, CloseReason::Dismissed)
    };
    if let Some(c) = closed {
        state_rc.borrow().emit_closed_list(&[c]);
    }
    sync_toast_window(state_rc);
    if state_rc.borrow().store.is_center_visible() {
        rebuild_center_feed(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

fn delete_notification_card(state_rc: &Rc<RefCell<DaemonState>>, id: u32) {
    let closed = {
        let mut s = state_rc.borrow_mut();
        s.cancel_toast_timer(id);
        s.toast_timers.remove(&id);
        s.expanded_bodies.remove(&id);
        s.store.delete_notification(id, CloseReason::Dismissed)
    };
    if let Some(c) = closed {
        state_rc.borrow().emit_closed_list(&[c]);
    }
    sync_toast_window(state_rc);
    if state_rc.borrow().store.is_center_visible() {
        rebuild_center_feed(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

fn build_notification_card(
    state_rc: &Rc<RefCell<DaemonState>>,
    rec: &NotificationRecord,
    is_toast: bool,
    collapsed_more_count: Option<(String, usize)>,
    selected: bool,
) -> GtkBox {
    let id = rec.id;
    let has_default_action = rec.has_default_action;
    let card_width = if is_toast {
        state_rc.borrow().config.toast_width_px
    } else {
        state_rc.borrow().config.center_width_px - 24
    };

    let outer = GtkBox::new(Orientation::Vertical, 0);
    outer.set_size_request(card_width, -1);

    let event_box = EventBox::new();
    event_box.set_above_child(false);
    event_box.add_events(
        EventMask::BUTTON_PRESS_MASK | EventMask::ENTER_NOTIFY_MASK | EventMask::LEAVE_NOTIFY_MASK,
    );

    let card = GtkBox::new(Orientation::Vertical, 6);
    card.style_context().add_class(if is_toast {
        "kanso-notif-toast-card"
    } else {
        "kanso-notif-card"
    });
    match rec.hints.urgency {
        Urgency::Low => card.style_context().add_class("low"),
        Urgency::Critical => card.style_context().add_class("critical"),
        Urgency::Normal => {}
    }
    if selected {
        card.style_context().add_class("selected");
    }

    // 1. Compact Header Strip: [app icon] [app name] [urgent tag] --- [relative time] [X]
    let header = GtkBox::new(Orientation::Horizontal, 6);
    let icon_name = resolve_gtk_icon_name(&rec.app_icon);
    let app_icon_img = Image::from_icon_name(Some(&icon_name), IconSize::Menu);
    app_icon_img.set_pixel_size(15);
    app_icon_img.set_valign(Align::Center);

    let app_label = Label::new(Some(&rec.display_app_name));
    app_label.set_halign(Align::Start);
    app_label.set_xalign(0.0);
    app_label.set_ellipsize(EllipsizeMode::End);
    app_label.style_context().add_class("kanso-micro-strong");
    app_label.style_context().add_class("kanso-notif-app-name");

    header.pack_start(&app_icon_img, false, false, 0);
    header.pack_start(&app_label, false, false, 0);

    if rec.hints.urgency == Urgency::Critical {
        let urgent_tag = Label::new(Some("Urgent"));
        urgent_tag.style_context().add_class("kanso-overline");
        urgent_tag
            .style_context()
            .add_class("kanso-notif-urgent-tag");
        header.pack_start(&urgent_tag, false, false, 2);
    }

    let spacer = GtkBox::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    header.pack_start(&spacer, true, true, 0);

    let time_str = if is_toast {
        "now".to_string()
    } else {
        format_relative_time(rec.updated_epoch_ms, now_epoch_ms())
    };
    let time_label = Label::new(Some(&time_str));
    time_label.style_context().add_class("kanso-micro");
    time_label.style_context().add_class("kanso-notif-time");
    header.pack_start(&time_label, false, false, 2);

    let close_btn = Button::new();
    close_btn.set_relief(ReliefStyle::None);
    close_btn.set_focus_on_click(false);
    close_btn.style_context().add_class("kanso-notif-close-btn");
    let close_icon = Image::from_icon_name(Some("window-close-symbolic"), IconSize::Menu);
    close_icon.set_pixel_size(13);
    close_btn.set_image(Some(&close_icon));
    close_btn.set_tooltip_text(Some(if is_toast {
        "Dismiss to Notification Center (middle-click card to delete)"
    } else if collapsed_more_count.is_some() {
        "Clear all notifications from this app"
    } else {
        "Dismiss notification"
    }));
    {
        let rc = state_rc.clone();
        let group_to_clear = collapsed_more_count.as_ref().map(|(k, _)| k.clone());
        close_btn.connect_clicked(move |_| {
            if is_toast {
                // Decision 1A: X on floating toast dismisses to Notification Center
                dismiss_toast_card(&rc, id);
            } else if let Some(ref gk) = group_to_clear {
                let closed = rc.borrow_mut().store.clear_group(gk);
                rc.borrow().emit_closed_list(&closed);
                rebuild_center_feed(&rc);
                rc.borrow_mut().publish_state();
            } else {
                delete_notification_card(&rc, id);
            }
        });
    }
    header.pack_end(&close_btn, false, false, 0);
    card.pack_start(&header, false, false, 0);

    // 2. Main Content Row: [optional 44x44 avatar] + [summary + body]
    let pixbuf = load_notification_pixbuf(rec);
    let wide_preview = pixbuf.as_ref().is_some_and(is_wide_preview_pixbuf);

    let content_row = GtkBox::new(Orientation::Horizontal, 10);
    if let Some(ref pb) = pixbuf {
        if !wide_preview {
            let avatar = build_rounded_pixbuf_widget(pb, 44, 44, 10.0, true);
            content_row.pack_start(&avatar, false, false, 0);
        }
    }

    let text_col = GtkBox::new(Orientation::Vertical, 3);
    text_col.set_hexpand(true);

    if !rec.summary.is_empty() {
        let summary_lbl = Label::new(Some(&rec.summary));
        summary_lbl.set_halign(Align::Start);
        summary_lbl.set_xalign(0.0);
        summary_lbl.set_line_wrap(true);
        summary_lbl.set_line_wrap_mode(WrapMode::WordChar);
        summary_lbl.set_lines(2);
        summary_lbl.set_ellipsize(EllipsizeMode::End);
        summary_lbl.set_max_width_chars(38);
        summary_lbl.style_context().add_class("kanso-body-strong");
        summary_lbl.style_context().add_class("kanso-notif-summary");
        text_col.pack_start(&summary_lbl, false, false, 0);
    }

    if !rec.body_markup.is_empty() {
        let is_expanded = !is_toast && state_rc.borrow().expanded_bodies.contains(&id);
        let body_lbl = Label::new(None);
        body_lbl.set_markup(&rec.body_markup);
        body_lbl.set_halign(Align::Start);
        body_lbl.set_xalign(0.0);
        body_lbl.set_line_wrap(true);
        body_lbl.set_line_wrap_mode(WrapMode::WordChar);
        body_lbl.set_max_width_chars(40);
        body_lbl.set_track_visited_links(false);
        if !is_expanded {
            body_lbl.set_lines(if is_toast { 4 } else { 3 });
            body_lbl.set_ellipsize(EllipsizeMode::End);
        }
        body_lbl.style_context().add_class("kanso-caption");
        body_lbl.style_context().add_class("kanso-notif-body");
        {
            let rc = state_rc.clone();
            body_lbl.connect_activate_link(move |_, uri| {
                let tok = {
                    let s = rc.borrow();
                    let win = if is_toast {
                        &s.toast_window
                    } else {
                        &s.center_window
                    };
                    mint_activation_token(win, None)
                };
                spawn_open_uri_with_token(uri, tok.as_deref());
                glib::Propagation::Stop
            });
        }
        text_col.pack_start(&body_lbl, false, false, 0);

        let is_long = rec.body_plain.chars().count() > BODY_EXPAND_CHAR_THRESHOLD
            || rec.body_plain.lines().count() > 3;
        if !is_toast && is_long {
            let toggle_btn = Button::with_label(if is_expanded {
                "Show less"
            } else {
                "Show more"
            });
            toggle_btn.set_relief(ReliefStyle::None);
            toggle_btn.set_focus_on_click(false);
            toggle_btn.set_halign(Align::Start);
            toggle_btn.style_context().add_class("kanso-micro-strong");
            toggle_btn
                .style_context()
                .add_class("kanso-notif-expand-btn");
            let rc = state_rc.clone();
            toggle_btn.connect_clicked(move |_| {
                {
                    let mut s = rc.borrow_mut();
                    if !s.expanded_bodies.remove(&id) {
                        s.expanded_bodies.insert(id);
                    }
                }
                rebuild_center_feed(&rc);
            });
            text_col.pack_start(&toggle_btn, false, false, 0);
        }
    }

    content_row.pack_start(&text_col, true, true, 0);
    card.pack_start(&content_row, false, false, 0);

    // 3. Optional Wide Rich Image Preview (e.g. screenshot / photo attachment)
    if wide_preview {
        if let Some(ref pb) = pixbuf {
            let preview =
                build_rounded_pixbuf_widget(pb, (card_width - 28).max(160), 156, 8.0, false);
            card.pack_start(&preview, false, false, 2);
        }
    }

    // 4. Optional Progress Bar (`value` 0..100 hint)
    if let Some(val) = rec.hints.value {
        let bar = ProgressBar::new();
        bar.set_fraction(f64::from(val.clamp(0, 100)) / 100.0);
        bar.style_context().add_class("kanso-notif-progress");
        card.pack_start(&bar, false, false, 2);
    }

    // 5. Optional Inline Reply Field (Decision 6: v1!)
    if let Some(ref placeholder) = rec.inline_reply_label {
        let reply_row = GtkBox::new(Orientation::Horizontal, 6);
        let entry = Entry::new();
        entry.set_hexpand(true);
        entry.set_placeholder_text(Some(placeholder));
        entry.style_context().add_class("kanso-caption");
        entry.style_context().add_class("kanso-notif-reply-entry");

        let send_btn = Button::with_label("Send");
        send_btn.set_focus_on_click(false);
        send_btn.style_context().add_class("kanso-caption-strong");
        send_btn.style_context().add_class("kanso-notif-reply-send");

        if is_toast {
            {
                let rc = state_rc.clone();
                entry.connect_focus_in_event(move |_, _| {
                    {
                        let mut s = rc.borrow_mut();
                        s.toast_reply_focused_count = s.toast_reply_focused_count.saturating_add(1);
                        s.update_toast_keyboard_mode();
                    }
                    pause_toast_timer(&rc, id, None, Some(true));
                    glib::Propagation::Proceed
                });
            }
            {
                let rc = state_rc.clone();
                entry.connect_button_press_event(move |e, _| {
                    {
                        let mut s = rc.borrow_mut();
                        if s.toast_reply_focused_count == 0 {
                            s.toast_reply_focused_count = 1;
                            s.update_toast_keyboard_mode();
                        }
                    }
                    pause_toast_timer(&rc, id, None, Some(true));
                    e.grab_focus();
                    glib::Propagation::Proceed
                });
            }
            {
                let rc = state_rc.clone();
                entry.connect_focus_out_event(move |_, _| {
                    {
                        let mut s = rc.borrow_mut();
                        s.toast_reply_focused_count = s.toast_reply_focused_count.saturating_sub(1);
                        s.update_toast_keyboard_mode();
                    }
                    resume_toast_timer_if_idle(&rc, id, None, Some(false));
                    glib::Propagation::Proceed
                });
            }
        }

        {
            let rc = state_rc.clone();
            entry.connect_key_press_event(move |e, ev| {
                if ev.keyval() == gtk::gdk::keys::constants::Escape {
                    e.set_text("");
                    if is_toast {
                        let mut s = rc.borrow_mut();
                        s.toast_reply_focused_count = 0;
                        s.update_toast_keyboard_mode();
                    } else {
                        rc.borrow().center_window.set_focus(gtk::Widget::NONE);
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        {
            let rc = state_rc.clone();
            entry.connect_activate(move |e| {
                let txt = e.text().to_string();
                submit_inline_reply(&rc, id, &txt, is_toast);
            });
        }
        {
            let rc = state_rc.clone();
            let entry_clone = entry.clone();
            send_btn.connect_clicked(move |_| {
                let txt = entry_clone.text().to_string();
                submit_inline_reply(&rc, id, &txt, is_toast);
            });
        }

        reply_row.pack_start(&entry, true, true, 0);
        reply_row.pack_end(&send_btn, false, false, 0);
        card.pack_start(&reply_row, false, false, 2);
    }

    // 6. Optional Action Pill Buttons
    let visible_actions = rec.visible_actions();
    if !visible_actions.is_empty() {
        let actions_row = GtkBox::new(Orientation::Horizontal, 6);
        actions_row.set_homogeneous(visible_actions.len() <= 3);
        for act in visible_actions.into_iter().take(4) {
            let btn = Button::with_label(&act.label);
            btn.set_focus_on_click(false);
            btn.style_context().add_class("kanso-caption-strong");
            btn.style_context().add_class("kanso-notif-action-btn");
            let rc = state_rc.clone();
            let key = act.key.clone();
            btn.connect_clicked(move |_| {
                invoke_notification_action(&rc, id, &key, is_toast);
            });
            actions_row.pack_start(&btn, true, true, 0);
        }
        card.pack_start(&actions_row, false, false, 2);
    }

    // 7. Collapsed App Group Expand Row (only in Center when 2+ items from same app)
    if let Some((ref group_key, more_count)) = collapsed_more_count {
        let expand_btn = Button::new();
        expand_btn.set_relief(ReliefStyle::None);
        expand_btn.set_focus_on_click(false);
        expand_btn.set_halign(Align::Start);
        expand_btn
            .style_context()
            .add_class("kanso-notif-expand-btn");
        expand_btn
            .style_context()
            .add_class("kanso-notif-group-expand-row");
        let lbl = Label::new(Some(&format!(
            "▾ {more_count} more from {}",
            rec.display_app_name
        )));
        lbl.style_context().add_class("kanso-micro-strong");
        expand_btn.add(&lbl);
        let rc = state_rc.clone();
        let gk = group_key.clone();
        expand_btn.connect_clicked(move |_| {
            rc.borrow_mut().store.toggle_group_expanded(&gk);
            rebuild_center_feed(&rc);
        });
        card.pack_start(&expand_btn, false, false, 0);
    }

    event_box.add(&card);

    // Card-level pointer interactions
    {
        let rc = state_rc.clone();
        let group_expand_key = collapsed_more_count.as_ref().map(|(k, _)| k.clone());
        event_box.connect_button_press_event(move |_, ev| {
            match ev.button() {
                1 => {
                    if let Some(ref gk) = group_expand_key {
                        rc.borrow_mut().store.toggle_group_expanded(gk);
                        rebuild_center_feed(&rc);
                        return glib::Propagation::Stop;
                    }
                    if has_default_action {
                        invoke_notification_action(&rc, id, DEFAULT_ACTION_KEY, is_toast);
                        return glib::Propagation::Stop;
                    }
                    if is_toast {
                        // Clicking a toast without a default action dismisses it to Center
                        dismiss_toast_card(&rc, id);
                        return glib::Propagation::Stop;
                    }
                }
                2 => {
                    // Decision 1A: Middle-click permanently deletes (both toast and center)
                    if let Some(ref gk) = group_expand_key {
                        let closed = rc.borrow_mut().store.clear_group(gk);
                        rc.borrow().emit_closed_list(&closed);
                        rebuild_center_feed(&rc);
                        rc.borrow_mut().publish_state();
                    } else {
                        delete_notification_card(&rc, id);
                    }
                    return glib::Propagation::Stop;
                }
                3 if is_toast => {
                    // Right-click on floating toast dismisses to Notification Center
                    dismiss_toast_card(&rc, id);
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
            glib::Propagation::Proceed
        });
    }

    // Hover-to-pause on floating toasts (ignoring NotifyType::Inferior child widget crossings)
    if is_toast {
        {
            let rc = state_rc.clone();
            event_box.connect_enter_notify_event(move |_, ev| {
                if ev.detail() != NotifyType::Inferior {
                    pause_toast_timer(&rc, id, Some(true), None);
                }
                glib::Propagation::Proceed
            });
        }
        {
            let rc = state_rc.clone();
            event_box.connect_leave_notify_event(move |_, ev| {
                if ev.detail() != NotifyType::Inferior {
                    resume_toast_timer_if_idle(&rc, id, Some(false), None);
                }
                glib::Propagation::Proceed
            });
        }
    }

    outer.pack_start(&event_box, false, false, 0);

    // Subtle stacked-card depth peek underneath collapsed app groups
    if collapsed_more_count.is_some() {
        let peek = GtkBox::new(Orientation::Horizontal, 0);
        peek.style_context().add_class("kanso-notif-group-peek");
        outer.pack_start(&peek, false, false, 0);
    }

    outer
}

fn rebuild_center_feed(state_rc: &Rc<RefCell<DaemonState>>) {
    let (groups, records_snapshot, selected_nav, center_width) = {
        let s = state_rc.borrow();
        let groups = s.store.build_center_groups();
        let mut map = HashMap::new();
        for g in &groups {
            for &id in &g.ids {
                if let Some(rec) = s.store.get(id) {
                    map.insert(id, rec.clone());
                }
            }
        }
        (groups, map, s.selected_nav, s.config.center_width_px)
    };

    let feed = state_rc.borrow().center_feed.clone();
    for child in feed.children() {
        feed.remove(&child);
    }

    let mut nav_items = Vec::new();

    for group in groups {
        if group.ids.len() == 1 {
            let id = group.ids[0];
            if let Some(rec) = records_snapshot.get(&id) {
                let nav_idx = nav_items.len();
                nav_items.push(CenterNavItem::Single(id));
                let card = build_notification_card(
                    state_rc,
                    rec,
                    false,
                    None,
                    selected_nav == Some(nav_idx),
                );
                feed.pack_start(&card, false, false, 0);
            }
        } else if !group.expanded {
            let latest_id = group.ids[0];
            let more_count = group.ids.len() - 1;
            if let Some(rec) = records_snapshot.get(&latest_id) {
                let nav_idx = nav_items.len();
                nav_items.push(CenterNavItem::CollapsedGroup {
                    group_key: group.group_key.clone(),
                });
                let card = build_notification_card(
                    state_rc,
                    rec,
                    false,
                    Some((group.group_key.clone(), more_count)),
                    selected_nav == Some(nav_idx),
                );
                feed.pack_start(&card, false, false, 0);
            }
        } else {
            // Expanded group: compact header + individual cards
            let group_box = GtkBox::new(Orientation::Vertical, 6);

            let gh = GtkBox::new(Orientation::Horizontal, 6);
            gh.style_context().add_class("kanso-notif-group-header");
            let icon_name = resolve_gtk_icon_name(&group.app_icon);
            let icon = Image::from_icon_name(Some(&icon_name), IconSize::Menu);
            icon.set_pixel_size(14);
            let title = Label::new(Some(&format!(
                "{} · {}",
                group.display_app_name,
                group.ids.len()
            )));
            title.set_halign(Align::Start);
            title.set_hexpand(true);
            title.style_context().add_class("kanso-micro-strong");
            title.style_context().add_class("kanso-notif-app-name");

            let collapse_btn = Button::new();
            collapse_btn.set_relief(ReliefStyle::None);
            collapse_btn.set_focus_on_click(false);
            collapse_btn
                .style_context()
                .add_class("kanso-notif-mini-btn");
            collapse_btn.set_tooltip_text(Some("Collapse group"));
            let up_icon = Image::from_icon_name(Some("pan-up-symbolic"), IconSize::Menu);
            up_icon.set_pixel_size(13);
            collapse_btn.set_image(Some(&up_icon));
            {
                let rc = state_rc.clone();
                let gk = group.group_key.clone();
                collapse_btn.connect_clicked(move |_| {
                    rc.borrow_mut().store.toggle_group_expanded(&gk);
                    rebuild_center_feed(&rc);
                });
            }

            let clear_grp_btn = Button::new();
            clear_grp_btn.set_relief(ReliefStyle::None);
            clear_grp_btn.set_focus_on_click(false);
            clear_grp_btn
                .style_context()
                .add_class("kanso-notif-mini-btn");
            clear_grp_btn.set_tooltip_text(Some("Clear all notifications from this app"));
            let x_icon = Image::from_icon_name(Some("window-close-symbolic"), IconSize::Menu);
            x_icon.set_pixel_size(13);
            clear_grp_btn.set_image(Some(&x_icon));
            {
                let rc = state_rc.clone();
                let gk = group.group_key.clone();
                clear_grp_btn.connect_clicked(move |_| {
                    let closed = rc.borrow_mut().store.clear_group(&gk);
                    rc.borrow().emit_closed_list(&closed);
                    rebuild_center_feed(&rc);
                    rc.borrow_mut().publish_state();
                });
            }

            gh.pack_start(&icon, false, false, 0);
            gh.pack_start(&title, true, true, 0);
            gh.pack_end(&clear_grp_btn, false, false, 0);
            gh.pack_end(&collapse_btn, false, false, 0);
            group_box.pack_start(&gh, false, false, 0);

            for id in group.ids {
                if let Some(rec) = records_snapshot.get(&id) {
                    let nav_idx = nav_items.len();
                    nav_items.push(CenterNavItem::Single(id));
                    let card = build_notification_card(
                        state_rc,
                        rec,
                        false,
                        None,
                        selected_nav == Some(nav_idx),
                    );
                    group_box.pack_start(&card, false, false, 0);
                }
            }
            feed.pack_start(&group_box, false, false, 0);
        }
    }

    feed.show_all();

    {
        let mut s = state_rc.borrow_mut();
        s.nav_items = nav_items;
        if let Some(idx) = s.selected_nav {
            if s.nav_items.is_empty() {
                s.selected_nav = None;
            } else if idx >= s.nav_items.len() {
                s.selected_nav = Some(s.nav_items.len() - 1);
            }
        }
        s.sync_center_header_and_banners();
        if s.store.is_center_visible() {
            // Shrink/grow adaptive card cleanly to its new natural height
            s.center_window.resize(center_width, 1);
            s.apply_anchors(false);
            s.update_backdrop_input_region(false);
        }
    }
}

fn sync_toast_window(state_rc: &Rc<RefCell<DaemonState>>) {
    let (visible_ids, overflow_count, newest_at_bottom, toast_width, focused_mon, follow_mon) = {
        let s = state_rc.borrow();
        (
            s.store.visible_toast_ids(),
            s.store.overflow_toast_count(),
            s.toast_anchor.newest_at_bottom,
            s.config.toast_width_px,
            s.focused_output.clone(),
            s.config.follow_focused_monitor,
        )
    };

    if visible_ids.is_empty() {
        let mut s = state_rc.borrow_mut();
        s.toast_cards.clear();
        for child in s.toast_stack_box.children() {
            s.toast_stack_box.remove(&child);
        }
        s.toast_reply_focused_count = 0;
        s.update_toast_keyboard_mode();
        s.toast_window.hide();
        s.toast_window.resize(toast_width, 1);
        return;
    }

    // Snapshot records to render
    let records: Vec<NotificationRecord> = {
        let s = state_rc.borrow();
        let mut list: Vec<NotificationRecord> = visible_ids
            .iter()
            .filter_map(|id| s.store.get(*id).cloned())
            .collect();
        // visible_ids is newest-first. When newest_at_bottom is true (Decision 3A),
        // pack older toasts at the top and newest toast at the bottom nearest the taskbar.
        if newest_at_bottom {
            list.reverse();
        }
        list
    };

    let stack_box = state_rc.borrow().toast_stack_box.clone();
    for child in stack_box.children() {
        stack_box.remove(&child);
    }

    let overflow_btn = if overflow_count > 0 {
        let btn = Button::with_label(&format!("+{overflow_count} more in Notifications"));
        btn.set_focus_on_click(false);
        btn.set_halign(if state_rc.borrow().toast_anchor.anchor_right {
            Align::End
        } else {
            Align::Start
        });
        btn.style_context().add_class("kanso-micro-strong");
        btn.style_context().add_class("kanso-notif-overflow-btn");
        let rc = state_rc.clone();
        btn.connect_clicked(move |_| {
            DaemonState::show_center(&rc, None);
        });
        Some(btn)
    } else {
        None
    };

    if newest_at_bottom {
        if let Some(ref btn) = overflow_btn {
            stack_box.pack_start(btn, false, false, 0);
        }
    }

    let mut new_cards = HashMap::new();
    let newest_id = visible_ids.first().copied();
    let transition = if newest_at_bottom {
        RevealerTransitionType::SlideUp
    } else {
        RevealerTransitionType::SlideDown
    };

    for rec in &records {
        let id = rec.id;
        let card = build_notification_card(state_rc, rec, true, None, false);
        let revealer = Revealer::new();
        revealer.set_transition_type(transition);
        revealer.set_transition_duration(180);
        revealer.add(&card);

        // Animate freshly arrived newest toast; keep already-visible cards revealed immediately.
        let already_shown = state_rc.borrow().toast_cards.contains_key(&id);
        if !already_shown && Some(id) == newest_id {
            revealer.set_reveal_child(false);
            let rev_clone = revealer.clone();
            glib::idle_add_local_once(move || {
                rev_clone.set_reveal_child(true);
            });
        } else {
            revealer.set_reveal_child(true);
        }

        stack_box.pack_start(&revealer, false, false, 0);
        new_cards.insert(id, card);
    }

    if !newest_at_bottom {
        if let Some(ref btn) = overflow_btn {
            stack_box.pack_start(btn, false, false, 0);
        }
    }

    let toast_win = {
        let mut s = state_rc.borrow_mut();
        s.toast_cards = new_cards;
        if layer_shell::is_supported() {
            if follow_mon {
                let mon = focused_mon.as_deref().and_then(find_monitor_by_name);
                layer_shell::set_monitor(&s.toast_window, mon.as_ref());
            }
            layer_shell::apply_toast_anchor_geometry(&s.toast_window, &s.toast_anchor);
            s.update_toast_keyboard_mode();
        }
        s.toast_window.clone()
    };
    toast_win.resize(toast_width, 1);
    toast_win.show_all();

    let weak = Rc::downgrade(state_rc);
    glib::idle_add_local_once(move || {
        if let Some(rc) = weak.upgrade() {
            rc.borrow().update_toast_input_region();
        }
    });
}

fn handle_incoming_notification(
    state_rc: &Rc<RefCell<DaemonState>>,
    mut incoming: IncomingNotification,
) -> u32 {
    let outcome = {
        let mut s = state_rc.borrow_mut();
        if let Some(meta) = s
            .desktop_index
            .lookup(incoming.hints.desktop_entry.as_deref(), &incoming.app_name)
        {
            if incoming.resolved_app_name.is_none() {
                incoming.resolved_app_name = Some(meta.name.clone());
            }
            if incoming.resolved_app_icon.is_none() {
                incoming.resolved_app_icon = meta.icon.clone();
            }
        }
        s.store.notify(incoming, now_epoch_ms())
    };

    if !outcome.closed_ids.is_empty() {
        state_rc.borrow().emit_closed_list(&outcome.closed_ids);
    }

    if outcome.show_toast {
        schedule_toast_expiry(state_rc, outcome.id, outcome.timeout_ms);
        sync_toast_window(state_rc);
    } else if state_rc.borrow().store.is_center_visible() {
        rebuild_center_feed(state_rc);
    }

    state_rc.borrow_mut().publish_state();
    outcome.id
}

fn handle_close_notification_call(state_rc: &Rc<RefCell<DaemonState>>, id: u32) {
    let closed = {
        let mut s = state_rc.borrow_mut();
        s.cancel_toast_timer(id);
        s.toast_timers.remove(&id);
        s.expanded_bodies.remove(&id);
        s.store.delete_notification(id, CloseReason::ClosedByCall)
    };
    if let Some(c) = closed {
        state_rc.borrow().emit_closed_list(&[c]);
    }
    sync_toast_window(state_rc);
    if state_rc.borrow().store.is_center_visible() {
        rebuild_center_feed(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

fn handle_ipc_connection(state_rc: &Rc<RefCell<DaemonState>>, mut stream: UnixStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let Ok(reader_stream) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(reader_stream);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }

    let req: IpcRequest = match serde_json::from_str(line.trim()) {
        Ok(r) => r,
        Err(err) => {
            let resp = IpcResponse {
                ok: false,
                state: state_rc.borrow().store.state_snapshot(),
                notifications: None,
                message: Some(format!("invalid request: {err}")),
            };
            let _ = writeln!(
                stream,
                "{}",
                serde_json::to_string(&resp).unwrap_or_default()
            );
            return;
        }
    };

    if matches!(req, IpcRequest::Watch) {
        let snap = state_rc.borrow().store.state_snapshot();
        if let Ok(json_line) = serde_json::to_string(&snap) {
            if writeln!(stream, "{json_line}").is_ok() && stream.flush().is_ok() {
                let _ = stream.set_nonblocking(true);
                state_rc.borrow_mut().watchers.push(stream);
            }
        }
        return;
    }

    let mut should_quit = false;
    let resp = match req {
        IpcRequest::Toggle { output } => {
            let currently_visible = state_rc.borrow().store.is_center_visible();
            if currently_visible {
                state_rc.borrow_mut().hide_center();
            } else {
                DaemonState::show_center(state_rc, output.as_deref());
            }
            state_rc.borrow().status_response(false)
        }
        IpcRequest::Show { output } => {
            DaemonState::show_center(state_rc, output.as_deref());
            state_rc.borrow().status_response(false)
        }
        IpcRequest::Hide => {
            state_rc.borrow_mut().hide_center();
            state_rc.borrow().status_response(false)
        }
        IpcRequest::Dnd { mode } => {
            {
                let mut s = state_rc.borrow_mut();
                match mode {
                    DndCommand::On => s.store.set_dnd(true),
                    DndCommand::Off => s.store.set_dnd(false),
                    DndCommand::Toggle => {
                        s.store.toggle_dnd();
                    }
                    DndCommand::Status => {}
                }
                s.sync_center_header_and_banners();
                s.publish_state();
            }
            state_rc.borrow().status_response(false)
        }
        IpcRequest::Clear { app } => {
            let closed = {
                let mut s = state_rc.borrow_mut();
                if let Some(ref name) = app {
                    s.store.clear_group(name)
                } else {
                    s.clear_all_toast_timers();
                    s.expanded_bodies.clear();
                    s.store.clear_all()
                }
            };
            state_rc.borrow().emit_closed_list(&closed);
            sync_toast_window(state_rc);
            if state_rc.borrow().store.is_center_visible() {
                rebuild_center_feed(state_rc);
            }
            state_rc.borrow_mut().publish_state();
            state_rc.borrow().status_response(false)
        }
        IpcRequest::Inhibit { id, reason } => {
            {
                let mut s = state_rc.borrow_mut();
                s.store
                    .inhibit(&id, reason.as_deref().unwrap_or(id.as_str()));
                s.sync_center_header_and_banners();
                s.publish_state();
            }
            state_rc.borrow().status_response(false)
        }
        IpcRequest::Uninhibit { id, all } => {
            {
                let mut s = state_rc.borrow_mut();
                s.store.uninhibit(&id, all);
                s.sync_center_header_and_banners();
                s.publish_state();
            }
            state_rc.borrow().status_response(false)
        }
        IpcRequest::ClearInhibitors => {
            {
                let mut s = state_rc.borrow_mut();
                s.store.clear_inhibitors();
                s.sync_center_header_and_banners();
                s.publish_state();
            }
            state_rc.borrow().status_response(false)
        }
        IpcRequest::Reload => {
            {
                let mut s = state_rc.borrow_mut();
                let new_cfg = NotificationsConfig::load(&s.paths);
                s.config = new_cfg.clone();
                s.store.update_config(new_cfg);
                s.desktop_index = DesktopAppIndex::load_default(&s.paths.home);
                s.widget_hint = load_widget_anchor_hint(&s.paths);
                s.update_center_max_height();
                s.apply_anchors(true);
                if s.store.is_center_visible() {
                    s.update_backdrop_input_region(true);
                }
                s.publish_state();
            }
            sync_toast_window(state_rc);
            state_rc.borrow().status_response(false)
        }
        IpcRequest::Status => state_rc.borrow().status_response(false),
        IpcRequest::List => state_rc.borrow().status_response(true),
        IpcRequest::Watch => unreachable!(),
        IpcRequest::Quit => {
            should_quit = true;
            state_rc.borrow().status_response(false)
        }
    };

    if let Ok(payload) = serde_json::to_string(&resp) {
        let _ = writeln!(stream, "{payload}");
        let _ = stream.flush();
    }

    if should_quit {
        gtk::main_quit();
    }
}

fn bind_ipc_socket(paths: &KansoNotificationPaths) -> Result<UnixListener, String> {
    let sock_path = paths.socket_path();
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("create socket parent dir {}: {e}", parent.display()))?;
    }
    if sock_path.exists() {
        let _ = fs::remove_file(&sock_path);
    }
    let listener = UnixListener::bind(&sock_path)
        .map_err(|e| format!("bind IPC socket {}: {e}", sock_path.display()))?;
    let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("set socket nonblocking: {e}"))?;
    Ok(listener)
}

fn attach_config_monitors(state: &Rc<RefCell<DaemonState>>) -> Vec<FileMonitor> {
    let dirs = {
        let s = state.borrow();
        vec![
            s.paths.kanso_dir(),
            s.paths.sfwbar_dir(),
            s.paths.gtk3_dir(),
        ]
    };
    let mut monitors = Vec::new();
    for dir in dirs {
        if !dir.exists() {
            continue;
        }
        let gfile = File::for_path(&dir);
        if let Ok(mon) = gfile.monitor_directory(FileMonitorFlags::NONE, Cancellable::NONE) {
            let weak = Rc::downgrade(state);
            mon.connect_changed(move |_, file, _, _| {
                let Some(name) = file.basename().and_then(|b| b.to_str().map(str::to_owned)) else {
                    return;
                };
                let interesting = matches!(
                    name.as_str(),
                    "tokens.css"
                        | "tokens-dark.css"
                        | "tokens-light.css"
                        | "typography.css"
                        | "theme-state"
                        | "notifications.json"
                        | "sfwbar.config"
                        | "settings.ini"
                );
                if !interesting {
                    return;
                }
                let Some(rc) = weak.upgrade() else {
                    return;
                };
                let mut s = rc.borrow_mut();
                if let Some(old) = s.reload_timer.take() {
                    old.remove();
                }
                let weak2 = Rc::downgrade(&rc);
                s.reload_timer = Some(glib::timeout_add_local_once(
                    Duration::from_millis(120),
                    move || {
                        if let Some(rc2) = weak2.upgrade() {
                            {
                                let mut s2 = rc2.borrow_mut();
                                s2.reload_timer = None;
                                let new_cfg = NotificationsConfig::load(&s2.paths);
                                s2.config = new_cfg.clone();
                                s2.store.update_config(new_cfg);
                                s2.widget_hint = load_widget_anchor_hint(&s2.paths);
                                s2.update_center_max_height();
                                s2.apply_anchors(true);
                                if s2.store.is_center_visible() {
                                    s2.update_backdrop_input_region(true);
                                }
                                s2.sync_center_header_and_banners();
                                s2.publish_state();
                            }
                            sync_toast_window(&rc2);
                        }
                    },
                ));
            });
            monitors.push(mon);
        }
    }
    monitors
}

pub fn run_daemon(paths: KansoNotificationPaths, show_on_start: bool) -> Result<(), String> {
    gtk::init().map_err(|e| format!("failed to initialize GTK3: {e}"))?;

    let config = NotificationsConfig::load(&paths);
    let hints = load_taskbar_hints(&paths);
    let widget_hint = load_widget_anchor_hint(&paths);
    let anchor = resolve_anchor_geometry(&hints);
    let toast_anchor =
        resolve_toast_anchor_geometry(&hints, config.toast_corner, config.toast_margin_px);
    let provider = create_provider(&paths, &anchor);
    let desktop_index = DesktopAppIndex::load_default(&paths.home);

    // 1. Transparent click-outside backdrop window
    let backdrop = Window::new(WindowType::Toplevel);
    backdrop.set_decorated(false);
    backdrop.set_resizable(false);
    backdrop.set_skip_taskbar_hint(true);
    backdrop.set_skip_pager_hint(true);
    backdrop.set_app_paintable(true);
    backdrop.style_context().add_class("kanso-notif-backdrop");
    apply_rgba_visual(&backdrop);
    backdrop.add_events(EventMask::BUTTON_PRESS_MASK);
    backdrop.connect_draw(|_, cr| {
        cr.set_operator(Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        glib::Propagation::Proceed
    });

    if layer_shell::is_supported() {
        layer_shell::init_for_window(&backdrop);
        layer_shell::set_namespace(&backdrop, "kanso-notifications-backdrop");
        layer_shell::set_layer(&backdrop, layer_shell::surface_layer_to_layer(anchor.layer));
        layer_shell::set_exclusive_zone(&backdrop, 0);
        layer_shell::set_keyboard_mode(&backdrop, KeyboardMode::None);
        layer_shell::set_anchor(&backdrop, Edge::Left, true);
        layer_shell::set_anchor(&backdrop, Edge::Right, true);
        layer_shell::set_anchor(&backdrop, Edge::Top, true);
        layer_shell::set_anchor(&backdrop, Edge::Bottom, true);
    }

    // 2. Notification Center window (Adaptive floating card — Decision 2A)
    let center_window = Window::new(WindowType::Toplevel);
    center_window.set_title("Notifications");
    center_window.set_decorated(false);
    center_window.set_resizable(false);
    center_window.set_skip_taskbar_hint(true);
    center_window.set_skip_pager_hint(true);
    center_window.set_app_paintable(true);
    center_window.set_size_request(config.center_width_px, -1);
    center_window
        .style_context()
        .add_class("kanso-notif-center-window");
    apply_rgba_visual(&center_window);
    center_window.connect_draw(|_, cr| {
        cr.set_operator(Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        glib::Propagation::Proceed
    });

    if layer_shell::is_supported() {
        layer_shell::init_for_window(&center_window);
        layer_shell::set_namespace(&center_window, "kanso-notifications");
        layer_shell::apply_anchor_geometry(&center_window, &anchor);
        layer_shell::set_keyboard_mode(&center_window, KeyboardMode::None);
    }

    // Build Center frame & layout (NO MPRIS — Decision 4)
    let center_frame = GtkBox::new(Orientation::Vertical, 0);
    center_frame.set_size_request(config.center_width_px, -1);
    center_frame
        .style_context()
        .add_class("kanso-notif-center-frame");

    // Sticky Single-Row Header
    let header_bar = GtkBox::new(Orientation::Horizontal, 8);
    header_bar.style_context().add_class("kanso-notif-header");

    let title_lbl = Label::new(Some("Notifications"));
    title_lbl.set_halign(Align::Start);
    title_lbl.style_context().add_class("kanso-heading");
    title_lbl.style_context().add_class("kanso-notif-title");

    let center_count_pill = Label::new(Some("0"));
    center_count_pill
        .style_context()
        .add_class("kanso-micro-strong");
    center_count_pill
        .style_context()
        .add_class("kanso-notif-count-pill");
    center_count_pill.set_valign(Align::Center);

    let header_spacer = GtkBox::new(Orientation::Horizontal, 0);
    header_spacer.set_hexpand(true);

    let center_dnd_btn = Button::new();
    center_dnd_btn.set_focus_on_click(false);
    center_dnd_btn
        .style_context()
        .add_class("kanso-notif-dnd-btn");
    let dnd_inner = GtkBox::new(Orientation::Horizontal, 5);
    let dnd_icon = Image::from_icon_name(Some("notifications-disabled-symbolic"), IconSize::Menu);
    dnd_icon.set_pixel_size(14);
    let dnd_lbl = Label::new(Some("DND"));
    dnd_lbl.style_context().add_class("kanso-micro-strong");
    dnd_inner.pack_start(&dnd_icon, false, false, 0);
    dnd_inner.pack_start(&dnd_lbl, false, false, 0);
    center_dnd_btn.add(&dnd_inner);

    let center_clear_btn = Button::with_label("Clear All");
    center_clear_btn.set_focus_on_click(false);
    center_clear_btn
        .style_context()
        .add_class("kanso-micro-strong");
    center_clear_btn
        .style_context()
        .add_class("kanso-notif-clear-btn");

    header_bar.pack_start(&title_lbl, false, false, 0);
    header_bar.pack_start(&center_count_pill, false, false, 0);
    header_bar.pack_start(&header_spacer, true, true, 0);
    header_bar.pack_end(&center_clear_btn, false, false, 0);
    header_bar.pack_end(&center_dnd_btn, false, false, 0);

    let header_sep = Separator::new(Orientation::Horizontal);
    header_sep.style_context().add_class("kanso-notif-divider");

    // Conditional Auto-Paused Inhibitor Banner
    let inhibit_banner = GtkBox::new(Orientation::Horizontal, 8);
    inhibit_banner
        .style_context()
        .add_class("kanso-notif-inhibit-banner");
    let inhibit_icon =
        Image::from_icon_name(Some("notifications-disabled-symbolic"), IconSize::Menu);
    inhibit_icon.set_pixel_size(14);
    let inhibit_label = Label::new(Some("Popups paused"));
    inhibit_label.set_halign(Align::Start);
    inhibit_label.set_xalign(0.0);
    inhibit_label.set_hexpand(true);
    inhibit_label.set_ellipsize(EllipsizeMode::End);
    inhibit_label
        .style_context()
        .add_class("kanso-micro-medium");
    inhibit_label
        .style_context()
        .add_class("kanso-notif-inhibit-label");
    let inhibit_resume_btn = Button::with_label("Resume");
    inhibit_resume_btn.set_focus_on_click(false);
    inhibit_resume_btn
        .style_context()
        .add_class("kanso-micro-strong");
    inhibit_resume_btn
        .style_context()
        .add_class("kanso-notif-resume-btn");
    inhibit_banner.pack_start(&inhibit_icon, false, false, 0);
    inhibit_banner.pack_start(&inhibit_label, true, true, 0);
    inhibit_banner.pack_end(&inhibit_resume_btn, false, false, 0);

    // Scrollable Feed (Adaptive height via propagate_natural_height)
    let center_scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    center_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    center_scroll.set_propagate_natural_height(true);
    center_scroll.set_max_content_height(640);
    center_scroll.set_overlay_scrolling(true);
    center_scroll
        .style_context()
        .add_class("kanso-notif-scroll");

    let center_feed = GtkBox::new(Orientation::Vertical, 8);
    center_feed.style_context().add_class("kanso-notif-feed");
    center_scroll.add(&center_feed);

    // Calm Empty State
    let center_empty_box = GtkBox::new(Orientation::Vertical, 6);
    center_empty_box.set_halign(Align::Center);
    center_empty_box.set_valign(Align::Center);
    center_empty_box
        .style_context()
        .add_class("kanso-notif-empty-box");
    let center_empty_icon = Image::from_icon_name(
        Some("preferences-system-notifications-symbolic"),
        IconSize::Dialog,
    );
    center_empty_icon.set_pixel_size(32);
    center_empty_icon
        .style_context()
        .add_class("kanso-notif-empty-icon");
    let center_empty_title = Label::new(Some("You're all caught up"));
    center_empty_title
        .style_context()
        .add_class("kanso-body-strong");
    center_empty_title
        .style_context()
        .add_class("kanso-notif-empty-title");
    let center_empty_sub = Label::new(Some("No notifications right now."));
    center_empty_sub.style_context().add_class("kanso-caption");
    center_empty_sub
        .style_context()
        .add_class("kanso-notif-empty-sub");
    let center_empty_dnd_btn = Button::with_label("Turn off Do Not Disturb");
    center_empty_dnd_btn.set_focus_on_click(false);
    center_empty_dnd_btn.set_halign(Align::Center);
    center_empty_dnd_btn
        .style_context()
        .add_class("kanso-caption-strong");
    center_empty_dnd_btn
        .style_context()
        .add_class("kanso-notif-dnd-btn");

    center_empty_box.pack_start(&center_empty_icon, false, false, 0);
    center_empty_box.pack_start(&center_empty_title, false, false, 2);
    center_empty_box.pack_start(&center_empty_sub, false, false, 0);
    center_empty_box.pack_start(&center_empty_dnd_btn, false, false, 6);

    center_frame.pack_start(&header_bar, false, false, 0);
    center_frame.pack_start(&header_sep, false, false, 0);
    center_frame.pack_start(&inhibit_banner, false, false, 0);
    center_frame.pack_start(&center_scroll, true, true, 0);
    center_frame.pack_start(&center_empty_box, true, true, 0);
    center_window.add(&center_frame);

    // 3. Floating Toast Stack Window (`Layer::Overlay`, Decision 3A BottomRight default)
    let toast_window = Window::new(WindowType::Toplevel);
    toast_window.set_title("Kanso Notifications Toasts");
    toast_window.set_decorated(false);
    toast_window.set_resizable(false);
    toast_window.set_skip_taskbar_hint(true);
    toast_window.set_skip_pager_hint(true);
    toast_window.set_app_paintable(true);
    toast_window.set_size_request(config.toast_width_px, -1);
    toast_window
        .style_context()
        .add_class("kanso-notif-toast-window");
    apply_rgba_visual(&toast_window);
    toast_window.connect_draw(|_, cr| {
        cr.set_operator(Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        glib::Propagation::Proceed
    });

    if layer_shell::is_supported() {
        layer_shell::init_for_window(&toast_window);
        layer_shell::set_namespace(&toast_window, "kanso-notifications-toasts");
        layer_shell::apply_toast_anchor_geometry(&toast_window, &toast_anchor);
        layer_shell::set_keyboard_mode(&toast_window, KeyboardMode::None);
    }

    let toast_stack_box = GtkBox::new(Orientation::Vertical, 8);
    toast_stack_box
        .style_context()
        .add_class("kanso-notif-toast-stack");
    toast_window.add(&toast_stack_box);

    let store = NotificationStore::new(config.clone());
    let state = Rc::new(RefCell::new(DaemonState {
        paths: paths.clone(),
        config,
        desktop_index,
        store,
        bus: None,
        anchor,
        toast_anchor,
        widget_hint,
        provider,
        last_center_output: None,
        focused_output: None,
        last_backdrop_input_shape: None,
        backdrop: backdrop.clone(),
        center_window: center_window.clone(),
        toast_window: toast_window.clone(),
        center_count_pill,
        center_dnd_btn: center_dnd_btn.clone(),
        center_clear_btn: center_clear_btn.clone(),
        inhibit_banner,
        inhibit_label,
        inhibit_resume_btn: inhibit_resume_btn.clone(),
        center_scroll,
        center_feed,
        center_empty_box,
        center_empty_icon,
        center_empty_title,
        center_empty_sub,
        center_empty_dnd_btn: center_empty_dnd_btn.clone(),
        expanded_bodies: HashSet::new(),
        nav_items: Vec::new(),
        selected_nav: None,
        toast_stack_box: toast_stack_box.clone(),
        toast_timers: HashMap::new(),
        toast_cards: HashMap::new(),
        toast_reply_focused_count: 0,
        watchers: Vec::new(),
        last_published_state: None,
        reload_timer: None,
        _monitors: Vec::new(),
        _wayfire_src: None,
    }));

    // Wire Center header & banner buttons
    {
        let rc = state.clone();
        center_dnd_btn.connect_clicked(move |_| {
            let mut s = rc.borrow_mut();
            s.store.toggle_dnd();
            s.sync_center_header_and_banners();
            s.publish_state();
        });
    }
    {
        let rc = state.clone();
        center_empty_dnd_btn.connect_clicked(move |_| {
            let mut s = rc.borrow_mut();
            s.store.set_dnd(false);
            s.sync_center_header_and_banners();
            s.publish_state();
        });
    }
    {
        let rc = state.clone();
        center_clear_btn.connect_clicked(move |_| {
            let closed = {
                let mut s = rc.borrow_mut();
                s.clear_all_toast_timers();
                s.expanded_bodies.clear();
                s.store.clear_all()
            };
            rc.borrow().emit_closed_list(&closed);
            rebuild_center_feed(&rc);
            rc.borrow_mut().publish_state();
        });
    }
    {
        let rc = state.clone();
        inhibit_resume_btn.connect_clicked(move |_| {
            let mut s = rc.borrow_mut();
            s.store.clear_inhibitors();
            s.sync_center_header_and_banners();
            s.publish_state();
        });
    }

    // Wire click-outside backdrop dismissal
    {
        let rc = state.clone();
        backdrop.connect_button_press_event(move |_, _| {
            rc.borrow_mut().hide_center();
            glib::Propagation::Stop
        });
    }
    {
        let rc = state.clone();
        backdrop.connect_size_allocate(move |_, _| {
            if let Ok(mut s) = rc.try_borrow_mut() {
                if s.store.is_center_visible() {
                    s.update_backdrop_input_region(false);
                }
            }
        });
    }
    {
        let rc = state.clone();
        center_window.connect_size_allocate(move |_, _| {
            if let Ok(mut s) = rc.try_borrow_mut() {
                if s.store.is_center_visible() {
                    s.apply_anchors(false);
                    s.update_backdrop_input_region(false);
                }
            }
        });
    }
    {
        let rc = state.clone();
        toast_stack_box.connect_size_allocate(move |_, _| {
            if let Ok(s) = rc.try_borrow() {
                s.update_toast_input_region();
            }
        });
    }

    // Center keyboard navigation
    {
        let rc = state.clone();
        center_window.connect_key_press_event(move |win, ev| {
            use gtk::gdk::keys::constants as keys;
            use gtk::gdk::ModifierType;

            // If an inline-reply Entry has keyboard focus, let it receive keys normally.
            let focus_is_entry = win.focused_widget().is_some_and(|w| w.is::<Entry>());
            if focus_is_entry {
                return glib::Propagation::Proceed;
            }

            let key = ev.keyval();
            let mods = ev.state();
            if key == keys::Escape {
                rc.borrow_mut().hide_center();
                return glib::Propagation::Stop;
            }
            if key == keys::Down || key == keys::j {
                {
                    let mut s = rc.borrow_mut();
                    let len = s.nav_items.len();
                    if len > 0 {
                        s.selected_nav = Some(match s.selected_nav {
                            None => 0,
                            Some(i) => (i + 1) % len,
                        });
                    }
                }
                rebuild_center_feed(&rc);
                return glib::Propagation::Stop;
            }
            if key == keys::Up || key == keys::k {
                {
                    let mut s = rc.borrow_mut();
                    let len = s.nav_items.len();
                    if len > 0 {
                        s.selected_nav = Some(match s.selected_nav {
                            None => len - 1,
                            Some(0) => len - 1,
                            Some(i) => i - 1,
                        });
                    }
                }
                rebuild_center_feed(&rc);
                return glib::Propagation::Stop;
            }
            if key == keys::Return || key == keys::KP_Enter {
                let item = {
                    let s = rc.borrow();
                    s.selected_nav.and_then(|i| s.nav_items.get(i).cloned())
                };
                if let Some(item) = item {
                    match item {
                        CenterNavItem::Single(id) => {
                            let has_def = rc
                                .borrow()
                                .store
                                .get(id)
                                .is_some_and(|r| r.has_default_action);
                            if has_def {
                                invoke_notification_action(&rc, id, DEFAULT_ACTION_KEY, false);
                            }
                        }
                        CenterNavItem::CollapsedGroup { group_key } => {
                            rc.borrow_mut().store.toggle_group_expanded(&group_key);
                            rebuild_center_feed(&rc);
                        }
                    }
                    return glib::Propagation::Stop;
                }
            }
            if key == keys::Delete || key == keys::BackSpace {
                let item = {
                    let s = rc.borrow();
                    s.selected_nav.and_then(|i| s.nav_items.get(i).cloned())
                };
                if let Some(item) = item {
                    match item {
                        CenterNavItem::Single(id) => delete_notification_card(&rc, id),
                        CenterNavItem::CollapsedGroup { group_key } => {
                            let closed = rc.borrow_mut().store.clear_group(&group_key);
                            rc.borrow().emit_closed_list(&closed);
                            rebuild_center_feed(&rc);
                            rc.borrow_mut().publish_state();
                        }
                    }
                    return glib::Propagation::Stop;
                }
            }
            if key == keys::d && !mods.contains(ModifierType::CONTROL_MASK) {
                let mut s = rc.borrow_mut();
                s.store.toggle_dnd();
                s.sync_center_header_and_banners();
                s.publish_state();
                return glib::Propagation::Stop;
            }
            if (key == keys::C || key == keys::c)
                && mods.contains(ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK)
            {
                let closed = {
                    let mut s = rc.borrow_mut();
                    s.clear_all_toast_timers();
                    s.expanded_bodies.clear();
                    s.store.clear_all()
                };
                rc.borrow().emit_closed_list(&closed);
                rebuild_center_feed(&rc);
                rc.borrow_mut().publish_state();
                return glib::Propagation::Stop;
            }

            glib::Propagation::Proceed
        });
    }

    // Start D-Bus org.freedesktop.Notifications server on the GLib main loop
    let bus = {
        let rc_notify = state.clone();
        let rc_close = state.clone();
        Rc::new(NotificationBus::start(
            move |incoming| handle_incoming_notification(&rc_notify, incoming),
            move |id| handle_close_notification_call(&rc_close, id),
        ))
    };
    state.borrow_mut().bus = Some(bus);

    // Start event-driven Wayfire IPC monitor (Fullscreen Auto-DND + focused monitor)
    let wf_src = {
        let weak = Rc::downgrade(&state);
        start_wayfire_monitor(move |wf_state| {
            let Some(rc) = weak.upgrade() else {
                return;
            };
            let mut s = rc.borrow_mut();
            s.focused_output = wf_state.focused_output;
            if s.store.set_fullscreen_active(wf_state.fullscreen_active) {
                s.sync_center_header_and_banners();
                s.publish_state();
            }
        })
    };
    state.borrow_mut()._wayfire_src = wf_src;

    // Bind Unix IPC socket and attach GLib non-blocking FD watch
    let listener = bind_ipc_socket(&paths)?;
    let listener_fd = listener.as_raw_fd();
    let ipc_rc = state.clone();
    let _ipc_src = glib::unix_fd_add_local(listener_fd, glib::IOCondition::IN, move |_, _| {
        while let Ok((stream, _)) = listener.accept() {
            handle_ipc_connection(&ipc_rc, stream);
        }
        glib::ControlFlow::Continue
    });

    // Attach inotify config/theme monitors
    let monitors = attach_config_monitors(&state);
    state.borrow_mut()._monitors = monitors;

    // Publish initial clean state immediately for sfwbar
    state.borrow_mut().publish_state();

    // Prevent GTK from leaving stale socket on clean exit
    let sock_cleanup = paths.socket_path();

    if show_on_start {
        let rc = state.clone();
        glib::idle_add_local_once(move || {
            DaemonState::show_center(&rc, None);
        });
    }

    // Handle SIGTERM / SIGINT cleanly so socket is removed on exit
    let shutdown_flag = Rc::new(Cell::new(false));
    let _sigterm = glib::unix_signal_add_local(libc::SIGTERM, {
        let flag = shutdown_flag.clone();
        move || {
            if !flag.replace(true) {
                gtk::main_quit();
            }
            glib::ControlFlow::Break
        }
    });
    let _sigint = glib::unix_signal_add_local(libc::SIGINT, {
        let flag = shutdown_flag.clone();
        move || {
            if !flag.replace(true) {
                gtk::main_quit();
            }
            glib::ControlFlow::Break
        }
    });

    gtk::main();

    let _ = fs::remove_file(sock_cleanup);
    Ok(())
}
