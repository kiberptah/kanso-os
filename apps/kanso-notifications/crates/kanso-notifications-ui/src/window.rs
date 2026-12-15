use crate::activation::mint_activation_token;
use crate::dbus::NotificationBus;
use crate::extrude::{apply_extruded_classes, ExtrudeAnimator, ExtrudeSeam};
use crate::layer_shell::{self, Edge, KeyboardMode};
use crate::style::{create_provider, reload_provider};
use crate::wayfire::{query_layer_surface_cursor_pos, start_wayfire_monitor};
use gtk::cairo::{Context, Operator, RectangleInt, Region};
use gtk::gdk::{Cursor, Display, EventMask, Monitor, NotifyType};
use gtk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
use gtk::gio::{Cancellable, File, FileMonitor, FileMonitorFlags};
use gtk::glib;
use gtk::pango::{EllipsizeMode, WrapMode};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DrawingArea, Entry, EventBox, IconSize, IconTheme, Image, Label,
    Orientation, Overlay, PolicyType, ProgressBar, Revealer, RevealerTransitionType,
    ScrolledWindow, Separator, StateFlags, Window, WindowType,
};
use kanso_notifications_core::config::NotificationsConfig;
use kanso_notifications_core::desktop::DesktopAppIndex;
use kanso_notifications_core::history::{
    load_persisted_history, prune_orphaned_thumbnails, remove_thumbnails_for_ids,
    save_persisted_history,
};
use kanso_notifications_core::ipc::{send_sibling_hide, DndCommand, IpcRequest, IpcResponse};
use kanso_notifications_core::model::{
    format_relative_time, CloseReason, IncomingNotification, NotificationImage, NotificationRecord,
    NotificationStore, RawImageData, RemovalOutcome, StateSnapshot, Urgency, DEFAULT_ACTION_KEY,
};
use kanso_notifications_core::paths::KansoNotificationPaths;
use kanso_notifications_core::taskbar::{
    load_taskbar_hints, load_widget_anchor_hint, resolve_aligned_anchor_geometry,
    resolve_anchor_geometry, resolve_toast_anchor_geometry, AnchorGeometry, ExtrudedSurfaceState,
    SurfaceRect, TaskbarEdge, TaskbarHints, ToastAnchorGeometry, WidgetAnchorHint,
};
use kanso_ui::{self as ui, Action};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const FALLBACK_MONITOR_HEIGHT_PX: i32 = 1080;
const HEADER_OVERHEAD_PX: i32 = 144;
const BODY_EXPAND_CHAR_THRESHOLD: usize = 170;
const PERSIST_DEBOUNCE_MS: u64 = 250;
const CENTER_TOOLTIP_DELAY_MS: u64 = 600;
const UNDO_BAR_TIMEOUT_MS: u64 = 4000;
const CENTER_TICK_INTERVAL_SECS: u32 = 30;
const TOAST_HOVER_GUARD_INTERVAL_MS: u64 = 250;
const GROUP_CHILD_INDENT_PX: i32 = 14;
const GROUP_REVEAL_DURATION_MS: u32 = 267;
const CENTER_RESIZE_DURATION_MS: u32 = 240;
const UNDO_RESIZE_DURATION_MS: u32 = 213;
const TOAST_EXPIRY_RING_SIZE_PX: i32 = 12;

fn ease_out_cubic(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CenterViewMode {
    Active,
    Archive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CenterNavItem {
    Single(u32),
    GroupHeader { group_key: String },
    GroupToggle { group_key: String },
    Archived(u32),
}

enum FeedEntry {
    Single {
        item: CenterNavItem,
        card: GtkBox,
    },
    Group {
        group_key: String,
        more_count: usize,
        header_card: GtkBox,
        header_chevron: Image,
        first_id: u32,
        first_card: GtkBox,
        rest_revealer: Revealer,
        rest_box: GtkBox,
        rest_items: Vec<(u32, GtkBox)>,
        toggle_card: GtkBox,
        toggle_icon: Image,
        toggle_label: Label,
    },
}

struct ToastTimerEntry {
    source_id: Option<glib::SourceId>,
    hovered: bool,
    typing: bool,
    total_ms: u32,
    remaining_ms: u32,
    started_at: Instant,
}

struct DaemonState {
    paths: KansoNotificationPaths,
    config: NotificationsConfig,
    desktop_index: DesktopAppIndex,
    store: NotificationStore,
    bus: Option<Rc<NotificationBus>>,

    // Geometry & Styling
    taskbar_hints: TaskbarHints,
    anchor: AnchorGeometry,
    toast_anchor: ToastAnchorGeometry,
    widget_hint: Option<WidgetAnchorHint>,
    provider: kanso_ui::foundation::LiveStyle,
    last_center_output: Option<String>,
    focused_output: Option<String>,
    last_backdrop_input_shape: Option<(i32, i32, SurfaceRect)>,
    center_scroll_max_h: i32,
    height_anim_id: Option<gtk::TickCallbackId>,

    // Windows
    backdrop: Window,
    center_window: Window,
    toast_window: Window,

    // Center Widgets & View Mode
    view_mode: CenterViewMode,
    center_frame: GtkBox,
    center_tooltip_lbl: Label,
    tooltip_timer: Option<glib::SourceId>,
    center_back_btn: Button,
    center_title_lbl: Label,
    center_count_pill: Label,
    center_archive_btn: Button,
    center_archive_count_lbl: Label,
    center_footer_sep: Separator,
    center_footer: GtkBox,
    center_footer_archive_row: GtkBox,
    center_dnd_btn: Button,
    center_dnd_icon: Image,
    center_dnd_lbl: Label,
    center_clear_btn: Button,
    center_delete_all_btn: Button,
    inhibit_banner: GtkBox,
    inhibit_label: Label,
    inhibit_resume_btn: Button,
    undo_bar: GtkBox,
    undo_label: Label,
    undo_bar_timer: Option<glib::SourceId>,
    center_scroll: ScrolledWindow,
    center_feed: GtkBox,
    center_empty_host: GtkBox,
    center_empty_icon: Image,
    center_empty_title: Label,
    center_empty_sub: Label,

    // Center selection, expand, new-at-open, & live timestamp state
    expanded_bodies: HashSet<u32>,
    session_new_ids: HashSet<u32>,
    feed_entries: Vec<FeedEntry>,
    nav_items: Vec<CenterNavItem>,
    nav_cards: Vec<GtkBox>,
    live_time_labels: Vec<(u64, Label)>,
    selected_nav: Option<usize>,
    center_tick_timer: Option<glib::SourceId>,

    // Toast stack state
    toast_stack_box: GtkBox,
    toast_tooltip_lbl: Label,
    toast_tooltip_timer: Option<glib::SourceId>,
    toast_hover_guard_timer: Option<glib::SourceId>,
    in_toast_hover_guard: bool,
    toast_timers: HashMap<u32, ToastTimerEntry>,
    toast_cards: HashMap<u32, GtkBox>,
    toast_reply_focused_ids: HashSet<u32>,

    // IPC watch subscribers, persistence debounce, & file monitors
    watchers: Vec<UnixStream>,
    last_published_state: Option<StateSnapshot>,
    last_extruded_state: Option<ExtrudedSurfaceState>,
    extrude_anim: Rc<ExtrudeAnimator>,
    self_weak: Weak<RefCell<DaemonState>>,
    persist_timer: Option<glib::SourceId>,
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

/// Keep the overlay tooltip in this layer surface, including when a toast
/// overlaps the taskbar. The shared icon still supplies its accessible name.
fn card_icon(symbol: &str, description: &str, toast: bool) -> Button {
    let (button, image) = ui::icon_button_with_image(symbol, description);
    image.set_pixel_size(13);
    button.set_tooltip_text(None);
    button.set_focus_on_click(false);
    button.set_can_focus(!toast);
    button.style_context().add_class("kanso-notif-mini-btn");
    button
}

fn compact_action(action: Action) -> Button {
    let button = ui::action_button(Button::new(), action);
    button.style_context().add_class("ku-compact");
    button.set_focus_on_click(false);
    button
}

fn card_action(text: &str, toast: bool) -> Button {
    let button = compact_action(Action::Secondary);
    button.set_can_focus(!toast);
    let label = ui::label(text, "kanso-caption-strong");
    label.set_ellipsize(EllipsizeMode::End);
    label.set_max_width_chars(1);
    label.set_hexpand(true);
    label.set_halign(Align::Fill);
    label.set_xalign(0.5);
    button.add(&label);
    button
}

fn reply_controls(placeholder: &str, toast: bool) -> (Entry, Button) {
    let entry = ui::entry();
    entry.set_width_chars(1);
    entry.set_hexpand(true);
    entry.set_placeholder_text(Some(placeholder));
    if let Some(accessible) = entry.accessible() {
        accessible.set_name(placeholder);
    }
    let send = ui::button("Send", Action::Primary);
    send.set_focus_on_click(false);
    send.set_can_focus(!toast);
    (entry, send)
}

fn reset_window_cursor(window: &Window) {
    if let Some(gdk_win) = window.window() {
        gdk_win.set_cursor(None);
    }
}

fn set_widget_cursor<W: WidgetExt>(widget: &W, name: Option<&str>) {
    if let Some(gdk_win) = widget.window() {
        let cursor = name.and_then(|n| Cursor::from_name(&gdk_win.display(), n));
        gdk_win.set_cursor(cursor.as_ref());
    }
}

/// Event boxes own nested targets such as links, progress and action buttons.
/// Keep the card cursor on the parent while crossing child GDK windows.
fn attach_pointer_cursor(widget: &EventBox) {
    widget.add_events(EventMask::ENTER_NOTIFY_MASK | EventMask::LEAVE_NOTIFY_MASK);
    widget.connect_enter_notify_event(|w, _| {
        set_widget_cursor(w, w.is_sensitive().then_some("pointer"));
        glib::Propagation::Proceed
    });
    widget.connect_leave_notify_event(|w, ev| {
        if ev.detail() != NotifyType::Inferior {
            set_widget_cursor(w, None);
        }
        glib::Propagation::Proceed
    });
    widget.connect_state_flags_changed(|w, _| {
        let flags = w.state_flags();
        if flags.contains(StateFlags::PRELIGHT) {
            set_widget_cursor(w, w.is_sensitive().then_some("pointer"));
        }
    });
    widget.connect_hide(|w| {
        set_widget_cursor(w, None);
    });
    widget.connect_unmap(|w| {
        set_widget_cursor(w, None);
    });
}

fn is_pointer_inside_card_bounds(
    x: f64,
    y: f64,
    card_x: i32,
    card_y: i32,
    card_w: i32,
    card_h: i32,
) -> bool {
    card_w > 0
        && card_h > 0
        && x >= f64::from(card_x)
        && y >= f64::from(card_y)
        && x < f64::from(card_x + card_w)
        && y < f64::from(card_y + card_h)
}

fn should_treat_leave_as_exit(
    detail: NotifyType,
    pointer_x: f64,
    pointer_y: f64,
    width: i32,
    height: i32,
) -> bool {
    detail != NotifyType::Inferior
        || !is_pointer_inside_card_bounds(pointer_x, pointer_y, 0, 0, width, height)
}

fn compute_paused_remaining_ms(remaining_ms: u32, elapsed_ms: u64) -> u32 {
    if remaining_ms == 0 {
        return 0;
    }
    let elapsed = elapsed_ms.min(u64::from(u32::MAX)) as u32;
    // Never drain a timed toast to 0, which is reserved for sticky (timeout_ms == 0) toasts.
    remaining_ms.saturating_sub(elapsed).max(1)
}

fn compute_resumed_toast_timeout_ms(total_ms: u32, remaining_ms: u32) -> Option<u32> {
    (total_ms > 0 && remaining_ms > 0).then_some(total_ms)
}

fn compute_toast_expiry_fraction(
    total_ms: u32,
    remaining_ms: u32,
    elapsed_ms: u64,
    paused: bool,
) -> Option<f64> {
    if total_ms == 0 || remaining_ms == 0 {
        return None;
    }
    let effective_remaining = if paused {
        f64::from(remaining_ms)
    } else {
        (f64::from(remaining_ms) - elapsed_ms as f64).max(0.0)
    };
    Some((effective_remaining / f64::from(total_ms)).clamp(0.0, 1.0))
}

fn build_toast_expiry_indicator(state_rc: &Rc<RefCell<DaemonState>>, id: u32) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_size_request(TOAST_EXPIRY_RING_SIZE_PX, TOAST_EXPIRY_RING_SIZE_PX);
    area.set_halign(Align::Center);
    area.set_valign(Align::Center);
    area.style_context().add_class("kanso-notif-expiry-ring");

    {
        let weak_rc = Rc::downgrade(state_rc);
        area.connect_draw(move |widget, cr| {
            let (fraction, paused) = weak_rc
                .upgrade()
                .and_then(|rc| {
                    rc.try_borrow().ok().and_then(|s| {
                        s.toast_timers.get(&id).map(|entry| {
                            let paused = entry.hovered || entry.typing;
                            let elapsed = entry.started_at.elapsed().as_millis() as u64;
                            let frac = compute_toast_expiry_fraction(
                                entry.total_ms,
                                entry.remaining_ms,
                                elapsed,
                                paused,
                            )
                            .unwrap_or(0.0);
                            (frac, paused)
                        })
                    })
                })
                .unwrap_or((0.0, false));

            let alloc = widget.allocation();
            let w = f64::from(alloc.width().max(1));
            let h = f64::from(alloc.height().max(1));
            let cx = w * 0.5;
            let cy = h * 0.5;
            let stroke = 1.6;
            let radius = (w.min(h) * 0.5 - stroke * 0.5 - 0.5).max(1.0);
            let ctx = widget.style_context();

            let track_rgba = ctx
                .lookup_color("kanso_border_hi")
                .unwrap_or_else(|| ctx.color(StateFlags::NORMAL));
            cr.set_line_width(stroke);
            cr.set_line_cap(gtk::cairo::LineCap::Round);
            cr.set_source_rgba(
                track_rgba.red(),
                track_rgba.green(),
                track_rgba.blue(),
                track_rgba.alpha(),
            );
            cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
            let _ = cr.stroke();

            if fraction > 0.001 {
                let fg = ctx.color(StateFlags::NORMAL);
                let alpha = if paused {
                    fg.alpha() * 0.55
                } else {
                    fg.alpha()
                };
                cr.set_source_rgba(fg.red(), fg.green(), fg.blue(), alpha);
                let end_angle = -std::f64::consts::FRAC_PI_2 + std::f64::consts::TAU;
                let start_angle = end_angle - std::f64::consts::TAU * fraction;
                cr.new_sub_path();
                cr.arc(cx, cy, radius, start_angle, end_angle);
                let _ = cr.stroke();
            }

            glib::Propagation::Proceed
        });
    }

    let last_drawn_paused = Cell::new(false);
    let weak_rc = Rc::downgrade(state_rc);
    area.add_tick_callback(move |widget, _| {
        let Some(rc) = weak_rc.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let state = match rc.try_borrow() {
            Ok(s) => match s.toast_timers.get(&id) {
                Some(entry) if entry.total_ms > 0 => Some(entry.hovered || entry.typing),
                _ => None,
            },
            Err(_) => return glib::ControlFlow::Continue,
        };
        let Some(paused) = state else {
            return glib::ControlFlow::Break;
        };
        if !paused || !last_drawn_paused.get() {
            last_drawn_paused.set(paused);
            widget.queue_draw();
        }
        glib::ControlFlow::Continue
    });

    area
}

/// Returns the toast IDs currently marked `hovered == true` that are no longer
/// under the pointer and must have hover cleared + expiry resumed.
fn stale_hovered_toast_ids(
    hovered_ids: &[u32],
    pointer_in_toast_window: Option<(f64, f64)>,
    card_rects: &HashMap<u32, (i32, i32, i32, i32)>,
) -> Vec<u32> {
    let Some((px, py)) = pointer_in_toast_window else {
        return hovered_ids.to_vec();
    };
    hovered_ids
        .iter()
        .copied()
        .filter(|id| match card_rects.get(id) {
            Some(&(cx, cy, cw, ch)) => !is_pointer_inside_card_bounds(px, py, cx, cy, cw, ch),
            None => true,
        })
        .collect()
}

/// Clears both our explicit `.hovered` CSS class and GTK3's internal `PRELIGHT` (`:hover`)
/// state flag so a notification card can never stay visually stuck highlighted.
fn clear_card_hover_visuals(card: &GtkBox) {
    card.style_context().remove_class("hovered");
    card.unset_state_flags(StateFlags::PRELIGHT);
}

/// Queries GDK's Wayland/X11 pointer focus for a toplevel window without compositor IPC.
fn window_gdk_pointer_pos(window: &Window) -> Option<(f64, f64)> {
    if !window.is_mapped() {
        return None;
    }
    let top_gdk = window.window()?;
    let display = top_gdk.display();
    let seat = display.default_seat()?;
    let pointer = seat.pointer()?;
    let (focused_opt, _, _) = pointer.window_at_position_double();
    let focused = focused_opt?;
    if focused.toplevel() != top_gdk {
        return None;
    }
    let (_, px, py, _) = top_gdk.device_position_double(&pointer);
    let alloc = window.allocation();
    if !is_pointer_inside_card_bounds(px, py, 0, 0, alloc.width(), alloc.height()) {
        return None;
    }
    Some((px, py))
}

/// Queries the authoritative pointer position inside `toast_window`.
///
/// Checks GDK's Wayland/X11 `wl_pointer` focus first (O(1), zero IPC when the pointer is
/// already known to be elsewhere), and when GDK still claims pointer focus on `toast_window`,
/// cross-checks Wayfire's real hardware cursor position against the mapped
/// `kanso-notifications-toasts` layer-shell geometry so stale `wl_pointer` state can never
/// leave a toast permanently stuck hovered/paused.
fn toast_window_pointer_pos(toast_window: &Window) -> Option<(f64, f64)> {
    let gdk_pos = window_gdk_pointer_pos(toast_window)?;
    let alloc = toast_window.allocation();
    match query_layer_surface_cursor_pos("kanso-notifications-toasts") {
        Some(None) => None,
        Some(Some((wx, wy))) => {
            is_pointer_inside_card_bounds(wx, wy, 0, 0, alloc.width(), alloc.height())
                .then_some((wx, wy))
        }
        None => Some(gdk_pos),
    }
}

/// Tracks pointer crossing on a wrapping `EventBox` and toggles the `.hovered` CSS class
/// on `target` (needed in GTK3 because `GtkBox` containers do not set `:hover`/`PRELIGHT`).
fn attach_hover_class(event_box: &EventBox, target: &GtkBox) {
    event_box.add_events(EventMask::ENTER_NOTIFY_MASK | EventMask::LEAVE_NOTIFY_MASK);
    {
        let target_enter = target.clone();
        event_box.connect_enter_notify_event(move |_, _| {
            target_enter.style_context().add_class("hovered");
            glib::Propagation::Proceed
        });
    }
    {
        let target_leave = target.clone();
        event_box.connect_leave_notify_event(move |w, ev| {
            let (px, py) = ev.position();
            let left_toplevel = w
                .toplevel()
                .and_then(|t| t.downcast::<Window>().ok())
                .is_some_and(|win| window_gdk_pointer_pos(&win).is_none());
            if left_toplevel
                || should_treat_leave_as_exit(
                    ev.detail(),
                    px,
                    py,
                    w.allocated_width(),
                    w.allocated_height(),
                )
            {
                clear_card_hover_visuals(&target_leave);
            }
            glib::Propagation::Proceed
        });
    }
    {
        let target_clear = target.clone();
        event_box.connect_hide(move |_| {
            clear_card_hover_visuals(&target_clear);
        });
    }
    {
        let target_clear = target.clone();
        event_box.connect_unmap(move |_| {
            clear_card_hover_visuals(&target_clear);
        });
    }
}

/// Attaches a strictly in-window `GtkOverlay` hover tooltip pill to a Notification Center
/// widget so tooltips are mathematically clamped inside `center_frame` and can never clip
/// underneath `sfwbar` on any taskbar edge or compositor layer.
fn attach_center_tooltip<W, F>(state_rc: &Rc<RefCell<DaemonState>>, widget: &W, text_fn: F)
where
    W: WidgetExt + Clone + 'static,
    F: Fn(&DaemonState) -> Option<String> + 'static,
{
    widget.add_events(
        EventMask::ENTER_NOTIFY_MASK | EventMask::LEAVE_NOTIFY_MASK | EventMask::BUTTON_PRESS_MASK,
    );
    let text_fn = Rc::new(text_fn);
    {
        let rc = state_rc.clone();
        let anchor = widget.clone();
        let tf = text_fn.clone();
        widget.connect_enter_notify_event(move |w, _| {
            if !w.is_sensitive() {
                return glib::Propagation::Proceed;
            }
            let text = {
                let mut s = rc.borrow_mut();
                s.hide_center_tooltip();
                tf(&s)
            };
            let Some(text) = text else {
                return glib::Propagation::Proceed;
            };
            let weak_rc = Rc::downgrade(&rc);
            let anchor_clone = anchor.clone();
            let src = glib::timeout_add_local_once(
                Duration::from_millis(CENTER_TOOLTIP_DELAY_MS),
                move || {
                    let Some(rc2) = weak_rc.upgrade() else {
                        return;
                    };
                    let mut s = rc2.borrow_mut();
                    s.tooltip_timer = None;
                    if !s.store.is_center_visible()
                        || !anchor_clone.is_mapped()
                        || !anchor_clone.is_sensitive()
                    {
                        return;
                    }
                    let Some((bx, by)) = anchor_clone.translate_coordinates(&s.center_frame, 0, 0)
                    else {
                        return;
                    };
                    s.center_tooltip_lbl.set_margin_start(0);
                    s.center_tooltip_lbl.set_margin_top(0);
                    s.center_tooltip_lbl.set_text(&text);
                    s.center_tooltip_lbl.show();
                    let (_, nat) = s.center_tooltip_lbl.preferred_size();
                    let (lw, lh) = s
                        .center_tooltip_lbl
                        .layout()
                        .map_or((0, 0), |l| l.pixel_size());
                    let tip_w = nat.width.max(lw + 22).max(24);
                    let tip_h = nat.height.max(lh + 10).max(20);
                    let bw = anchor_clone.allocated_width().max(1);
                    let bh = anchor_clone.allocated_height().max(1);
                    let fw = s
                        .center_frame
                        .allocated_width()
                        .max(s.config.center_width_px);
                    let fh = s.center_frame.allocated_height().max(1);

                    let margin_x = (bx + (bw - tip_w) / 2).clamp(8, (fw - tip_w - 8).max(8));
                    let below_y = by + bh + 6;
                    let margin_y = if below_y + tip_h <= fh - 8 {
                        below_y
                    } else {
                        (by - tip_h - 6).max(8)
                    };
                    s.center_tooltip_lbl.set_margin_start(margin_x);
                    s.center_tooltip_lbl.set_margin_top(margin_y);
                },
            );
            rc.borrow_mut().tooltip_timer = Some(src);
            glib::Propagation::Proceed
        });
    }
    {
        let rc = state_rc.clone();
        widget.connect_leave_notify_event(move |_, ev| {
            if ev.detail() != NotifyType::Inferior {
                if let Ok(mut s) = rc.try_borrow_mut() {
                    s.hide_center_tooltip();
                }
            }
            glib::Propagation::Proceed
        });
    }
    {
        let rc = state_rc.clone();
        widget.connect_button_press_event(move |_, _| {
            if let Ok(mut s) = rc.try_borrow_mut() {
                s.hide_center_tooltip();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let rc = state_rc.clone();
        widget.connect_hide(move |_| {
            if let Ok(mut s) = rc.try_borrow_mut() {
                s.hide_center_tooltip();
            }
        });
    }
    {
        let rc = state_rc.clone();
        widget.connect_unmap(move |_| {
            if let Ok(mut s) = rc.try_borrow_mut() {
                s.hide_center_tooltip();
            }
        });
    }
}

/// Attaches a strictly in-window `GtkOverlay` hover tooltip pill to a Floating Toast button
/// (placed cleanly inward/left of `✕`) so no native `xdg_popup` can ever slip beneath `sfwbar`.
fn attach_toast_tooltip<W>(state_rc: &Rc<RefCell<DaemonState>>, widget: &W, text: &'static str)
where
    W: WidgetExt + Clone + 'static,
{
    widget.add_events(
        EventMask::ENTER_NOTIFY_MASK | EventMask::LEAVE_NOTIFY_MASK | EventMask::BUTTON_PRESS_MASK,
    );
    {
        let rc = state_rc.clone();
        let anchor = widget.clone();
        widget.connect_enter_notify_event(move |w, _| {
            if !w.is_sensitive() {
                return glib::Propagation::Proceed;
            }
            rc.borrow_mut().hide_toast_tooltip();
            let weak_rc = Rc::downgrade(&rc);
            let anchor_clone = anchor.clone();
            let src = glib::timeout_add_local_once(
                Duration::from_millis(CENTER_TOOLTIP_DELAY_MS),
                move || {
                    let Some(rc2) = weak_rc.upgrade() else {
                        return;
                    };
                    let mut s = rc2.borrow_mut();
                    s.toast_tooltip_timer = None;
                    if !anchor_clone.is_mapped() || !anchor_clone.is_sensitive() {
                        return;
                    }
                    let Some((bx, by)) =
                        anchor_clone.translate_coordinates(&s.toast_stack_box, 0, 0)
                    else {
                        return;
                    };
                    s.toast_tooltip_lbl.set_margin_start(0);
                    s.toast_tooltip_lbl.set_margin_top(0);
                    s.toast_tooltip_lbl.set_text(text);
                    s.toast_tooltip_lbl.show();
                    let (_, nat) = s.toast_tooltip_lbl.preferred_size();
                    let (lw, lh) = s
                        .toast_tooltip_lbl
                        .layout()
                        .map_or((0, 0), |l| l.pixel_size());
                    let tip_w = nat.width.max(lw + 22).max(24);
                    let tip_h = nat.height.max(lh + 10).max(20);
                    let bh = anchor_clone.allocated_height().max(1);
                    let fw = s
                        .toast_stack_box
                        .allocated_width()
                        .max(s.config.toast_width_px);
                    let fh = s.toast_stack_box.allocated_height().max(1);

                    // Prefer placing neatly to the left of the close button so it stays inside the toast.
                    let margin_x = (bx - tip_w - 6).clamp(8, (fw - tip_w - 8).max(8));
                    let margin_y = (by + (bh - tip_h) / 2).clamp(6, (fh - tip_h - 6).max(6));
                    s.toast_tooltip_lbl.set_margin_start(margin_x);
                    s.toast_tooltip_lbl.set_margin_top(margin_y);
                },
            );
            rc.borrow_mut().toast_tooltip_timer = Some(src);
            glib::Propagation::Proceed
        });
    }
    {
        let rc = state_rc.clone();
        widget.connect_leave_notify_event(move |_, ev| {
            if ev.detail() != NotifyType::Inferior {
                if let Ok(mut s) = rc.try_borrow_mut() {
                    s.hide_toast_tooltip();
                }
            }
            glib::Propagation::Proceed
        });
    }
    {
        let rc = state_rc.clone();
        widget.connect_button_press_event(move |_, _| {
            if let Ok(mut s) = rc.try_borrow_mut() {
                s.hide_toast_tooltip();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let rc = state_rc.clone();
        widget.connect_hide(move |_| {
            if let Ok(mut s) = rc.try_borrow_mut() {
                s.hide_toast_tooltip();
            }
        });
    }
    {
        let rc = state_rc.clone();
        widget.connect_unmap(move |_| {
            if let Ok(mut s) = rc.try_borrow_mut() {
                s.hide_toast_tooltip();
            }
        });
    }
}

fn resolve_gtk_icon_name(preferred: &str) -> String {
    let theme = IconTheme::default();
    let trimmed = preferred.trim();
    if !trimmed.is_empty() {
        let stripped = trimmed
            .strip_suffix(".svg")
            .or_else(|| trimmed.strip_suffix(".png"))
            .or_else(|| trimmed.strip_suffix(".xpm"))
            .unwrap_or(trimmed);
        if let Some(ref t) = theme {
            for cand in [
                trimmed,
                stripped,
                &trimmed.to_ascii_lowercase(),
                &stripped.to_ascii_lowercase(),
            ] {
                if !cand.is_empty() && t.has_icon(cand) {
                    return cand.to_string();
                }
            }
        } else {
            return stripped.to_string();
        }
    }
    "preferences-system-notifications-symbolic".to_string()
}

const MAX_NOTIFICATION_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
const MAX_NOTIFICATION_PIXBUF_DIM: i32 = 512;

fn resolve_local_file_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("file://") {
        Some(
            glib::filename_from_uri(trimmed)
                .ok()
                .map(|(p, _)| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| rest.to_string()),
        )
    } else if trimmed.starts_with('/') {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn load_bounded_pixbuf_from_file(
    path: &str,
    max_w: i32,
    max_h: i32,
    allow_upscale: bool,
) -> Option<Pixbuf> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_NOTIFICATION_IMAGE_BYTES {
        return None;
    }
    let (req_w, req_h) = match Pixbuf::file_info(path) {
        Some((_, w, h)) if w > 0 && h > 0 => {
            if allow_upscale {
                (max_w, max_h)
            } else {
                (w.min(max_w), h.min(max_h))
            }
        }
        Some(_) => return None,
        None => (max_w, max_h),
    };
    Pixbuf::from_file_at_scale(path, req_w, req_h, true).ok()
}

fn build_app_icon_image(preferred: &str, pixel_size: i32) -> Image {
    let trimmed = preferred.trim();
    if let Some(path) = resolve_local_file_path(trimmed) {
        if let Some(pb) = load_bounded_pixbuf_from_file(&path, pixel_size, pixel_size, true) {
            let img = Image::from_pixbuf(Some(&pb));
            img.set_valign(Align::Center);
            return img;
        }
    }

    let icon_name = resolve_gtk_icon_name(trimmed);
    let img = Image::from_icon_name(Some(&icon_name), IconSize::Menu);
    img.set_pixel_size(pixel_size);
    img.set_valign(Align::Center);
    img
}

fn decode_raw_pixbuf(raw: &RawImageData) -> Option<Pixbuf> {
    if !raw.is_valid() {
        return None;
    }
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

fn ensure_thumbs_dir(paths: &KansoNotificationPaths) -> Option<()> {
    let dir = paths.thumbs_dir();
    fs::create_dir_all(&dir).ok()?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    Some(())
}

fn save_private_png(pb: &Pixbuf, dest: &std::path::Path) -> Option<String> {
    pb.savev(dest, "png", &[]).ok()?;
    let _ = fs::set_permissions(dest, fs::Permissions::from_mode(0o600));
    Some(dest.to_string_lossy().into_owned())
}

/// Caches a tiny 44x44 center-cropped PNG avatar thumbnail (used by persisted history).
fn cache_raw_avatar_thumbnail(
    paths: &KansoNotificationPaths,
    id: u32,
    pb: &Pixbuf,
) -> Option<String> {
    let src_w = pb.width().max(1) as f64;
    let src_h = pb.height().max(1) as f64;
    let target = 44;
    let scale = (f64::from(target) / src_w).max(f64::from(target) / src_h);
    let sw = (src_w * scale).round().max(f64::from(target)) as i32;
    let sh = (src_h * scale).round().max(f64::from(target)) as i32;
    let scaled = pb.scale_simple(sw, sh, InterpType::Bilinear)?;
    let ox = ((sw - target) / 2).max(0);
    let oy = ((sh - target) / 2).max(0);
    let cropped = scaled.new_subpixbuf(ox, oy, target.min(sw), target.min(sh));

    ensure_thumbs_dir(paths)?;
    save_private_png(&cropped, &paths.thumb_path(id))
}

/// Computes the size that fits `w`x`h` within `max`x`max`, preserving aspect ratio and
/// never upscaling. Degenerate inputs are clamped to at least 1px.
fn bounded_preview_size(w: i32, h: i32, max: i32) -> (i32, i32) {
    let w = w.max(1);
    let h = h.max(1);
    let max = max.max(1);
    if w <= max && h <= max {
        return (w, h);
    }
    let scale = (f64::from(max) / f64::from(w)).min(f64::from(max) / f64::from(h));
    let bw = (f64::from(w) * scale).round().clamp(1.0, f64::from(max)) as i32;
    let bh = (f64::from(h) * scale).round().clamp(1.0, f64::from(max)) as i32;
    (bw, bh)
}

/// Caches a bounded (<= 512px, aspect-preserving, no upscaling) PNG preview so wide
/// image previews and HiDPI avatars keep their detail without retaining raw buffers in RAM.
fn cache_raw_bounded_preview(
    paths: &KansoNotificationPaths,
    id: u32,
    pb: &Pixbuf,
) -> Option<String> {
    let (bw, bh) = bounded_preview_size(pb.width(), pb.height(), MAX_NOTIFICATION_PIXBUF_DIM);
    let scaled = if (bw, bh) == (pb.width(), pb.height()) {
        pb.clone()
    } else {
        pb.scale_simple(bw, bh, InterpType::Bilinear)?
    };
    ensure_thumbs_dir(paths)?;
    save_private_png(&scaled, &paths.preview_path(id))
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
                if let Some(pb) = load_bounded_pixbuf_from_file(
                    path,
                    MAX_NOTIFICATION_PIXBUF_DIM,
                    MAX_NOTIFICATION_PIXBUF_DIM,
                    false,
                ) {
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
    if let Some(ref thumb) = rec.thumbnail_path {
        if let Some(pb) = load_bounded_pixbuf_from_file(
            thumb,
            MAX_NOTIFICATION_PIXBUF_DIM,
            MAX_NOTIFICATION_PIXBUF_DIM,
            false,
        ) {
            return Some(pb);
        }
    }
    if let Some(path) = resolve_local_file_path(&rec.app_icon) {
        if let Some(pb) = load_bounded_pixbuf_from_file(
            &path,
            MAX_NOTIFICATION_PIXBUF_DIM,
            MAX_NOTIFICATION_PIXBUF_DIM,
            false,
        ) {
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

fn reap_child_async(mut child: std::process::Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

fn sanitize_desktop_id(raw: &str) -> Option<&str> {
    let clean = raw.trim().strip_suffix(".desktop").unwrap_or(raw.trim());
    if clean.is_empty()
        || clean.starts_with('-')
        || clean.contains('/')
        || clean.contains('\\')
        || clean.contains("..")
        || clean.contains('\0')
    {
        return None;
    }
    Some(clean)
}

/// Builds the `xdg-open` argv (excluding the program name) for a notification link.
///
/// `xdg-open` (xdg-utils) rejects `--` as an "unexpected option", so no separator is
/// passed; instead, anything that could be parsed as an option (leading `-`) is refused.
fn xdg_open_args(uri: &str) -> Option<Vec<&str>> {
    let trimmed = uri.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.contains('\0') {
        return None;
    }
    Some(vec![trimmed])
}

/// Builds the `gtk-launch` argv (excluding the program name). GOption strips `--`.
fn gtk_launch_args(desktop_id: &str) -> Option<Vec<&str>> {
    let clean = sanitize_desktop_id(desktop_id)?;
    Some(vec!["--", clean])
}

fn spawn_open_uri_with_token(uri: &str, token: Option<&str>) {
    let Some(args) = xdg_open_args(uri) else {
        return;
    };
    let mut cmd = Command::new("xdg-open");
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(tok) = token {
        if !tok.is_empty() {
            cmd.env("XDG_ACTIVATION_TOKEN", tok);
            cmd.env("DESKTOP_STARTUP_ID", tok);
        }
    }
    if let Ok(child) = cmd.spawn() {
        reap_child_async(child);
    }
}

fn spawn_desktop_app_with_token(desktop_id: &str, token: Option<&str>) {
    let Some(args) = gtk_launch_args(desktop_id) else {
        return;
    };
    let mut cmd = Command::new("gtk-launch");
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(tok) = token {
        if !tok.is_empty() {
            cmd.env("XDG_ACTIVATION_TOKEN", tok);
            cmd.env("DESKTOP_STARTUP_ID", tok);
        }
    }
    if let Ok(child) = cmd.spawn() {
        reap_child_async(child);
    }
}

impl DaemonState {
    fn emit_closed_list(&self, closed: &[(u32, CloseReason)]) {
        if let Some(ref bus) = self.bus {
            for &(id, reason) in closed {
                bus.emit_closed(id, reason);
            }
        }
    }

    fn handle_removal_outcome(&self, outcome: &RemovalOutcome) {
        self.emit_closed_list(&outcome.closed_dbus);
        if !outcome.permanently_removed.is_empty() {
            remove_thumbnails_for_ids(&self.paths, &outcome.permanently_removed);
        }
    }

    fn flush_persist_history(&mut self) {
        if let Some(src) = self.persist_timer.take() {
            src.remove();
        }
        if let Err(err) = save_persisted_history(&self.paths, &self.store, now_epoch_ms()) {
            eprintln!("[WARN] kanso-notifications failed to save history: {err}");
        }
    }

    fn publish_extruded_state(&mut self, visible: bool, size_override: Option<(i32, i32)>) {
        let extruded = visible && self.anchor.is_extruded();
        let (start, end) = if extruded {
            let (w, h) = size_override.unwrap_or_else(|| self.current_center_size());
            let fallback_axis = match self.anchor.edge {
                TaskbarEdge::Bottom | TaskbarEdge::Top => self.backdrop.allocated_width(),
                TaskbarEdge::Left | TaskbarEdge::Right => self.backdrop.allocated_height(),
            };
            self.anchor
                .bar_gap_span(w, h, self.widget_hint.as_ref(), fallback_axis)
                .unwrap_or((0, 0))
        } else {
            (0, 0)
        };
        let state = ExtrudedSurfaceState {
            visible,
            extruded: extruded && end - start > 2,
            output: self
                .last_center_output
                .clone()
                .or_else(|| self.widget_hint.as_ref().and_then(|h| h.output.clone())),
            edge: self.anchor.edge,
            start,
            end,
        };
        if self.last_extruded_state.as_ref() == Some(&state) {
            return;
        }
        self.last_extruded_state = Some(state.clone());

        if let Ok(json_line) = serde_json::to_string(&state) {
            let path = self.paths.extruded_state_file_path();
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, format!("{json_line}\n")).is_ok() {
                let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
                let _ = fs::rename(&tmp, &path);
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
            let state_path = self.paths.state_file_path();
            if let Some(parent) = state_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let tmp_path = state_path.with_extension("json.tmp");
            if fs::write(&tmp_path, format!("{json_line}\n")).is_ok() {
                let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
                let _ = fs::rename(&tmp_path, &state_path);
            }

            self.watchers.retain_mut(|stream| {
                writeln!(stream, "{json_line}").is_ok() && stream.flush().is_ok()
            });
        }
    }

    fn hide_center_tooltip(&mut self) {
        if let Some(src) = self.tooltip_timer.take() {
            src.remove();
        }
        self.center_tooltip_lbl.hide();
    }

    fn hide_toast_tooltip(&mut self) {
        if let Some(src) = self.toast_tooltip_timer.take() {
            src.remove();
        }
        self.toast_tooltip_lbl.hide();
    }

    fn hide_undo_bar(&mut self) {
        if let Some(src) = self.undo_bar_timer.take() {
            src.remove();
        }
        self.undo_bar.hide();
    }

    fn stop_center_tick_timer(&mut self) {
        if let Some(src) = self.center_tick_timer.take() {
            src.remove();
        }
    }

    fn sync_nav_from_feed_entries(&mut self) {
        let prev_item = self
            .selected_nav
            .and_then(|idx| self.nav_items.get(idx).cloned());
        for card in &self.nav_cards {
            set_css_class(card, "selected", false);
        }

        let mut items = Vec::new();
        let mut cards = Vec::new();
        for entry in &self.feed_entries {
            match entry {
                FeedEntry::Single { item, card } => {
                    items.push(item.clone());
                    cards.push(card.clone());
                }
                FeedEntry::Group {
                    group_key,
                    header_card,
                    first_id,
                    first_card,
                    rest_items,
                    toggle_card,
                    ..
                } => {
                    items.push(CenterNavItem::GroupHeader {
                        group_key: group_key.clone(),
                    });
                    cards.push(header_card.clone());
                    items.push(CenterNavItem::Single(*first_id));
                    cards.push(first_card.clone());
                    if self.store.is_group_expanded(group_key) {
                        for (id, card) in rest_items {
                            items.push(CenterNavItem::Single(*id));
                            cards.push(card.clone());
                        }
                    }
                    items.push(CenterNavItem::GroupToggle {
                        group_key: group_key.clone(),
                    });
                    cards.push(toggle_card.clone());
                }
            }
        }

        self.nav_items = items;
        self.nav_cards = cards;

        if self.nav_items.is_empty() {
            self.selected_nav = None;
            return;
        }

        if let Some(prev) = prev_item {
            if let Some(pos) = self.nav_items.iter().position(|it| it == &prev) {
                self.selected_nav = Some(pos);
            } else if let Some(idx) = self.selected_nav {
                self.selected_nav = Some(idx.min(self.nav_items.len() - 1));
            }
        } else if let Some(idx) = self.selected_nav {
            self.selected_nav = Some(idx.min(self.nav_items.len() - 1));
        }

        if let Some(idx) = self.selected_nav {
            if let Some(card) = self.nav_cards.get(idx) {
                set_css_class(card, "selected", true);
            }
        }
    }

    fn update_selected_nav_in_place(&mut self, next: Option<usize>) {
        if let Some(old_idx) = self.selected_nav {
            if let Some(card) = self.nav_cards.get(old_idx) {
                set_css_class(card, "selected", false);
            }
        }
        self.selected_nav = next;
        if let Some(new_idx) = next {
            if let Some(card) = self.nav_cards.get(new_idx) {
                set_css_class(card, "selected", true);
                if let Some((_, y)) = card.translate_coordinates(&self.center_feed, 0, 0) {
                    let card_h = card.allocated_height().max(1);
                    let vadj = self.center_scroll.vadjustment();
                    let page = vadj.page_size();
                    let cur = vadj.value();
                    let top = f64::from(y);
                    let bottom = f64::from(y + card_h);
                    if top < cur {
                        vadj.set_value((top - 8.0).max(vadj.lower()));
                    } else if bottom > cur + page {
                        let target = bottom - page + 8.0;
                        vadj.set_value(target.min((vadj.upper() - page).max(vadj.lower())));
                    }
                }
            }
        }
    }

    fn has_any_toast_hover(&self) -> bool {
        self.toast_timers.values().any(|e| e.hovered)
            || self
                .toast_cards
                .values()
                .any(|c| c.style_context().has_class("hovered"))
    }

    fn clear_center_cards_hover(&self) {
        for card in &self.nav_cards {
            clear_card_hover_visuals(card);
        }
    }

    fn stop_toast_hover_guard(&mut self) {
        if self.in_toast_hover_guard {
            return;
        }
        if let Some(src) = self.toast_hover_guard_timer.take() {
            src.remove();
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
        self.stop_toast_hover_guard();
        for (_, mut entry) in self.toast_timers.drain() {
            if let Some(src) = entry.source_id.take() {
                src.remove();
            }
        }
        self.toast_reply_focused_ids.clear();
        self.update_toast_keyboard_mode();
    }

    fn prune_stale_ui_state(&mut self) {
        let store = &self.store;
        self.toast_timers.retain(|id, entry| {
            if store.get(*id).is_some_and(|r| r.toast_visible) {
                true
            } else {
                if let Some(src) = entry.source_id.take() {
                    src.remove();
                }
                false
            }
        });
        let live_ids = store.all_live_ids();
        self.expanded_bodies.retain(|id| live_ids.contains(id));
        self.toast_reply_focused_ids
            .retain(|id| self.toast_timers.contains_key(id));
        self.update_toast_keyboard_mode();
        if !self.has_any_toast_hover() {
            self.stop_toast_hover_guard();
        }
    }

    fn update_toast_keyboard_mode(&self) {
        if !layer_shell::is_supported() {
            return;
        }
        let mode = if !self.toast_reply_focused_ids.is_empty() {
            KeyboardMode::OnDemand
        } else {
            KeyboardMode::None
        };
        layer_shell::set_keyboard_mode(&self.toast_window, mode);
    }

    fn stop_center_height_anim(&mut self) {
        if let Some(id) = self.height_anim_id.take() {
            id.remove();
        }
        self.center_empty_host.set_size_request(-1, -1);
    }

    fn center_body_width(&self) -> i32 {
        let center_w = self.config.center_width_px.max(260);
        let horiz_border = self.anchor.border_widths[1] + self.anchor.border_widths[3];
        (center_w - horiz_border).max(260)
    }

    fn desired_scroll_height(&self) -> i32 {
        let body_w = self.center_body_width();
        let feed_h = self.center_feed.preferred_height_for_width(body_w).1;
        if feed_h > self.center_scroll_max_h {
            set_css_class(&self.center_feed, "scrolling", true);
            self.center_scroll_max_h
        } else {
            set_css_class(&self.center_feed, "scrolling", false);
            feed_h.max(1)
        }
    }

    fn sync_center_scroll_height(&self) {
        if self.center_scroll.is_visible() {
            lock_scroll_height(&self.center_scroll, self.desired_scroll_height());
        } else {
            self.center_scroll.set_min_content_height(-1);
            self.center_scroll
                .set_max_content_height(self.center_scroll_max_h);
        }
    }

    fn update_center_max_height(&mut self) {
        let output = self
            .last_center_output
            .as_deref()
            .or(self.focused_output.as_deref());
        let mon_h = active_monitor_height(output);
        let max_h = ((f64::from(mon_h) * self.config.center_max_height_ratio) as i32
            - HEADER_OVERHEAD_PX)
            .clamp(220, 920);
        self.center_scroll_max_h = max_h;
        let scroll_w = (self.config.center_width_px - 2).max(260);
        self.center_scroll
            .set_min_content_width((scroll_w - 14).max(246));
        self.center_scroll.set_max_content_width(scroll_w);
        self.center_scroll.set_size_request(scroll_w, -1);
        if self.height_anim_id.is_none() {
            self.sync_center_scroll_height();
        }
    }

    fn current_center_size(&self) -> (i32, i32) {
        let fixed_w = self.config.center_width_px.max(260);
        let nat_h = self.center_window.preferred_height_for_width(fixed_w).1;
        let alloc_h = self.center_window.allocated_height();
        let h = if alloc_h > 1 { alloc_h } else { nat_h.max(140) };
        (fixed_w, h.max(1))
    }

    fn apply_anchors(&mut self, force_css: bool) {
        if force_css {
            self.taskbar_hints = load_taskbar_hints(&self.paths);
        }
        let (w, h) = self.current_center_size();
        let new_anchor =
            resolve_aligned_anchor_geometry(&self.taskbar_hints, self.widget_hint.as_ref(), w, h);
        let new_toast_anchor = resolve_toast_anchor_geometry(
            &self.taskbar_hints,
            self.config.toast_corner,
            self.config.toast_margin_px,
        );

        let frame_changed = new_anchor.edge != self.anchor.edge
            || new_anchor.corner_radii != self.anchor.corner_radii
            || new_anchor.border_widths != self.anchor.border_widths
            || new_anchor.bevel_side != self.anchor.bevel_side;

        if force_css || frame_changed {
            self.anchor = new_anchor;
            apply_extruded_classes(
                self.center_frame.upcast_ref(),
                &self.center_window,
                ExtrudeSeam::from(self.anchor.edge),
                self.anchor.is_extruded(),
                !self.anchor.is_extruded(),
            );
            reload_provider(&self.provider, &self.anchor);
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
        if !region.is_empty() {
            self.toast_window.input_shape_combine_region(Some(&region));
        }
    }

    fn sync_center_header_and_banners(&self) {
        let snap = self.store.state_snapshot();
        let archive_enabled = self.config.archive_enabled;

        match self.view_mode {
            CenterViewMode::Active => {
                self.center_back_btn.hide();
                self.center_title_lbl.set_text("Notifications");
                if snap.total_count > 0 {
                    self.center_count_pill
                        .set_text(&snap.total_count.to_string());
                    self.center_count_pill.show();
                } else {
                    self.center_count_pill.hide();
                }

                self.center_dnd_btn.show_all();
                set_css_class(&self.center_dnd_btn, "active", snap.dnd);
                if snap.dnd {
                    self.center_dnd_icon.set_from_icon_name(
                        Some("notifications-disabled-symbolic"),
                        IconSize::Menu,
                    );
                    self.center_dnd_lbl.set_text("Muted");
                } else {
                    self.center_dnd_icon.set_from_icon_name(
                        Some("preferences-system-notifications-symbolic"),
                        IconSize::Menu,
                    );
                    self.center_dnd_lbl.set_text("Mute");
                }

                self.center_clear_btn.show();
                self.center_clear_btn.set_sensitive(snap.total_count > 0);
                self.center_delete_all_btn.hide();

                if archive_enabled {
                    self.center_footer_sep.show();
                    self.center_footer.show();
                    self.center_footer_archive_row.hide();
                    self.center_archive_btn.show_all();
                    if snap.archive_count > 0 {
                        self.center_archive_count_lbl
                            .set_text(&snap.archive_count.to_string());
                        self.center_archive_count_lbl.show();
                    } else {
                        self.center_archive_count_lbl.hide();
                    }
                    set_css_class(&self.center_archive_btn, "active", false);
                } else {
                    self.center_footer_sep.hide();
                    self.center_footer.hide();
                }

                if snap.inhibited {
                    let joined = snap.inhibit_reasons.join(" · ");
                    self.inhibit_label
                        .set_text(&format!("Popups paused — {joined}"));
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
                        self.center_empty_icon.set_from_icon_name(
                            Some("notifications-disabled-symbolic"),
                            IconSize::Dialog,
                        );
                        self.center_empty_title.set_text("Notifications muted");
                        self.center_empty_sub
                            .set_text("Non-critical popups are silenced and collected here.");
                    } else {
                        self.center_empty_icon.set_from_icon_name(
                            Some("preferences-system-notifications-symbolic"),
                            IconSize::Dialog,
                        );
                        self.center_empty_title.set_text("You're all caught up");
                        self.center_empty_sub
                            .set_text("No notifications right now.");
                    }
                    self.center_empty_host.show_all();
                    self.center_scroll.hide();
                } else {
                    self.center_empty_host.hide();
                    self.center_scroll.show();
                }
            }
            CenterViewMode::Archive => {
                self.center_back_btn.show_all();
                self.center_title_lbl.set_text("Archive");
                if snap.archive_count > 0 {
                    self.center_count_pill
                        .set_text(&snap.archive_count.to_string());
                    self.center_count_pill.show();
                } else {
                    self.center_count_pill.hide();
                }

                self.center_dnd_btn.hide();
                self.center_clear_btn.hide();
                self.center_delete_all_btn.show();
                self.center_delete_all_btn
                    .set_sensitive(snap.archive_count > 0);
                self.inhibit_banner.hide();
                self.center_footer_sep.show();
                self.center_footer.show();
                self.center_archive_btn.hide();
                self.center_footer_archive_row.show_all();

                if snap.archive_count == 0 {
                    self.center_empty_icon.set_from_icon_name(
                        Some("document-open-recent-symbolic"),
                        IconSize::Dialog,
                    );
                    self.center_empty_title.set_text("Session archive is empty");
                    self.center_empty_sub
                        .set_text("Dismissed notifications appear here until you log out.");
                    self.center_empty_host.show_all();
                    self.center_scroll.hide();
                } else {
                    self.center_empty_host.hide();
                    self.center_scroll.show();
                }
            }
        }
    }

    fn show_center(state_rc: &Rc<RefCell<Self>>, output: Option<&str>) {
        {
            let s = state_rc.borrow();
            send_sibling_hide(&s.paths.launcher_socket_path());
            send_sibling_hide(&s.paths.volume_socket_path());
            send_sibling_hide(&s.paths.calendar_socket_path());
        }

        let removal = {
            let mut s = state_rc.borrow_mut();
            s.clear_all_toast_timers();
            s.hide_toast_tooltip();
            s.toast_cards.clear();
            for child in s.toast_stack_box.children() {
                s.toast_stack_box.remove(&child);
            }
            s.toast_window.hide();
            s.update_toast_keyboard_mode();

            // Always reset to Active view on open so users never get stuck in Archive.
            s.stop_center_height_anim();
            s.view_mode = CenterViewMode::Active;
            s.hide_undo_bar();
            s.session_new_ids = s.store.unread_active_ids();
            let removal = s.store.set_center_visible(true, now_epoch_ms());
            s.selected_nav = None;
            s.taskbar_hints = load_taskbar_hints(&s.paths);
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
            removal
        };

        state_rc.borrow().handle_removal_outcome(&removal);
        schedule_persist_history(state_rc);
        rebuild_center_feed(state_rc);

        let (backdrop_win, center_win, center_w) = {
            let mut s = state_rc.borrow_mut();
            s.sync_center_header_and_banners();
            s.sync_center_scroll_height();
            s.apply_anchors(false);
            s.last_backdrop_input_shape = None;
            let (cw, ch) = s.current_center_size();
            s.publish_extruded_state(true, Some((cw, ch)));
            s.extrude_anim.open(ExtrudeSeam::from(s.anchor.edge));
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
            s.sync_center_scroll_height();
            s.apply_anchors(false);
            s.update_backdrop_input_region(true);
            s.publish_extruded_state(true, None);
            s.publish_state();
        }
        start_center_tick_timer(state_rc);
    }

    fn finish_hide_center(&mut self) {
        self.extrude_anim.cancel();
        self.publish_extruded_state(false, None);
        self.center_window.hide();
        self.backdrop.hide();
        self.view_mode = CenterViewMode::Active;
        self.session_new_ids.clear();
        self.selected_nav = None;
        self.last_backdrop_input_shape = None;
        self.publish_state();
    }

    fn hide_center_immediately(&mut self) {
        self.stop_center_height_anim();
        self.stop_center_tick_timer();
        if layer_shell::is_supported() {
            layer_shell::set_keyboard_mode(&self.center_window, KeyboardMode::None);
        }
        self.hide_center_tooltip();
        self.hide_undo_bar();
        reset_window_cursor(&self.center_window);
        let _ = self.store.set_center_visible(false, now_epoch_ms());
        self.finish_hide_center();
    }

    fn hide_center(&mut self) {
        if !self.store.is_center_visible() {
            return;
        }
        self.stop_center_height_anim();
        self.stop_center_tick_timer();
        if layer_shell::is_supported() {
            layer_shell::set_keyboard_mode(&self.center_window, KeyboardMode::None);
        }
        self.hide_center_tooltip();
        self.hide_undo_bar();
        reset_window_cursor(&self.center_window);
        self.backdrop.hide();
        let _ = self.store.set_center_visible(false, now_epoch_ms());
        self.last_backdrop_input_shape = None;
        self.publish_state();

        if self.center_window.is_visible() && self.center_window.is_mapped() {
            let weak = self.self_weak.clone();
            self.extrude_anim
                .close(ExtrudeSeam::from(self.anchor.edge), move |opened| {
                    if !opened {
                        if let Some(rc) = weak.upgrade() {
                            let mut s = rc.borrow_mut();
                            if !s.store.is_center_visible() {
                                s.finish_hide_center();
                            }
                        }
                    }
                });
        } else {
            self.finish_hide_center();
        }
    }

    fn status_response(&self, include_list: bool, archived_list: bool) -> IpcResponse {
        let notifications = if include_list {
            Some(if archived_list {
                self.store
                    .archived_records_newest_first()
                    .into_iter()
                    .map(|r| r.to_summary_dto(true))
                    .collect()
            } else {
                self.store
                    .all_records_newest_first()
                    .into_iter()
                    .map(|r| r.to_summary_dto(false))
                    .collect()
            })
        } else {
            None
        };
        IpcResponse {
            ok: true,
            state: self.store.state_snapshot(),
            notifications,
            message: None,
        }
    }
}

fn schedule_persist_history(state_rc: &Rc<RefCell<DaemonState>>) {
    let mut s = state_rc.borrow_mut();
    if let Some(old) = s.persist_timer.take() {
        old.remove();
    }
    let weak = Rc::downgrade(state_rc);
    s.persist_timer = Some(glib::timeout_add_local_once(
        Duration::from_millis(PERSIST_DEBOUNCE_MS),
        move || {
            if let Some(rc) = weak.upgrade() {
                rc.borrow_mut().flush_persist_history();
            }
        },
    ));
}

fn show_undo_bar(state_rc: &Rc<RefCell<DaemonState>>, archived_count: usize) {
    if archived_count == 0 {
        return;
    }
    let from_win_h = {
        let mut s = state_rc.borrow_mut();
        if !s.store.is_center_visible() || !s.config.archive_enabled || !s.store.can_undo() {
            return;
        }
        let prev_h = if s.center_window.is_mapped() {
            s.center_window.allocated_height()
        } else {
            0
        };
        if let Some(old) = s.undo_bar_timer.take() {
            old.remove();
        }
        let msg = if archived_count == 1 {
            "Moved to Archive".to_string()
        } else {
            format!("Archived {archived_count} notifications")
        };
        s.undo_label.set_text(&msg);
        s.undo_bar.show_all();
        let weak = Rc::downgrade(state_rc);
        s.undo_bar_timer = Some(glib::timeout_add_local_once(
            Duration::from_millis(UNDO_BAR_TIMEOUT_MS),
            move || {
                if let Some(rc) = weak.upgrade() {
                    let hide_from_h = {
                        let mut st = rc.borrow_mut();
                        st.undo_bar_timer = None;
                        let h = if st.store.is_center_visible() && st.center_window.is_mapped() {
                            st.center_window.allocated_height()
                        } else {
                            0
                        };
                        st.undo_bar.hide();
                        h
                    };
                    if hide_from_h > 1 {
                        animate_center_height(&rc, hide_from_h, None, UNDO_RESIZE_DURATION_MS);
                    }
                }
            },
        ));
        prev_h
    };
    if from_win_h > 1 {
        animate_center_height(state_rc, from_win_h, None, UNDO_RESIZE_DURATION_MS);
    }
}

fn lock_scroll_height(scroll: &ScrolledWindow, height: i32) {
    let h = height.max(1);
    scroll.set_min_content_height(-1);
    scroll.set_max_content_height(h);
    scroll.set_min_content_height(h);
}

/// Smoothly interpolates the Notification Center's window height on the monitor's VSync
/// frame clock using a cubic ease-out curve. Locks the scroll/empty body constraint during
/// the transition so GTK3 resizes the non-resizable layer-shell window cleanly frame by frame
/// with zero 1px resize fighting or disk I/O.
fn animate_center_height(
    state_rc: &Rc<RefCell<DaemonState>>,
    from_win_h: i32,
    feed_height_override: Option<i32>,
    duration_ms: u32,
) {
    let setup = {
        let mut s = state_rc.borrow_mut();
        s.stop_center_height_anim();
        if !s.store.is_center_visible() || !s.center_window.is_mapped() || from_win_h <= 1 {
            if s.store.is_center_visible() {
                s.sync_center_scroll_height();
                s.apply_anchors(false);
                s.update_backdrop_input_region(false);
            }
            return;
        }

        let center_w = s.config.center_width_px.max(260);
        let body_w = s.center_body_width();
        let scroll_mode = s.center_scroll.is_visible();
        let max_scroll_h = s.center_scroll_max_h;
        let (target_win_h, non_body_h, target_body_h, min_body_h) = if scroll_mode {
            let feed_h = feed_height_override
                .unwrap_or_else(|| s.center_feed.preferred_height_for_width(body_w).1);
            let target_body_h = feed_h.clamp(1, max_scroll_h);
            lock_scroll_height(&s.center_scroll, target_body_h);
            let win_h = s
                .center_window
                .preferred_height_for_width(center_w)
                .1
                .max(target_body_h);
            let non_body = (win_h - target_body_h).max(0);
            (win_h, non_body, target_body_h, 1)
        } else {
            let empty_h = s
                .center_empty_host
                .preferred_height_for_width(body_w)
                .1
                .max(1);
            let win_h = s
                .center_window
                .preferred_height_for_width(center_w)
                .1
                .max(empty_h);
            let non_body = (win_h - empty_h).max(0);
            (win_h, non_body, empty_h, empty_h)
        };

        if (target_win_h - from_win_h).abs() <= 1 || duration_ms == 0 {
            if scroll_mode {
                lock_scroll_height(&s.center_scroll, target_body_h);
            } else {
                s.center_scroll.set_min_content_height(-1);
                s.center_scroll.set_max_content_height(max_scroll_h);
                s.center_empty_host.set_size_request(-1, -1);
            }
            s.apply_anchors(false);
            s.update_backdrop_input_region(false);
            return;
        }

        // Lock frame 0 to the previous window height so GTK never flashes taller or snaps early.
        let init_body_h = if scroll_mode {
            (from_win_h - non_body_h).clamp(1, max_scroll_h)
        } else {
            (from_win_h - non_body_h).max(min_body_h)
        };
        if scroll_mode {
            lock_scroll_height(&s.center_scroll, init_body_h);
        } else {
            s.center_empty_host.set_size_request(-1, init_body_h);
        }

        (
            s.center_window.clone(),
            s.center_scroll.clone(),
            s.center_empty_host.clone(),
            scroll_mode,
            max_scroll_h,
            target_win_h,
            non_body_h,
            target_body_h,
            min_body_h,
            init_body_h,
        )
    };

    let (
        center_win,
        center_scroll,
        center_empty_host,
        scroll_mode,
        max_scroll_h,
        target_win_h,
        non_body_h,
        target_body_h,
        min_body_h,
        init_body_h,
    ) = setup;

    let weak = Rc::downgrade(state_rc);
    let duration_us = f64::from(duration_ms) * 1000.0;
    let start_us_cell = Cell::new(None::<i64>);
    let last_body_cell = Cell::new(init_body_h);

    let tick_id = center_win.add_tick_callback(move |_, clock| {
        let now_us = clock.frame_time();
        let start_us = match start_us_cell.get() {
            Some(v) => v,
            None => {
                start_us_cell.set(Some(now_us));
                now_us
            }
        };
        let elapsed_us = (now_us - start_us).max(0) as f64;
        let t = (elapsed_us / duration_us).clamp(0.0, 1.0);
        let ease = ease_out_cubic(t);
        let cur_win_h =
            (f64::from(from_win_h) + f64::from(target_win_h - from_win_h) * ease).round() as i32;
        let cur_body_h = if scroll_mode {
            (cur_win_h - non_body_h).clamp(1, max_scroll_h)
        } else {
            (cur_win_h - non_body_h).max(min_body_h)
        };

        if cur_body_h != last_body_cell.get() {
            last_body_cell.set(cur_body_h);
            if scroll_mode {
                lock_scroll_height(&center_scroll, cur_body_h);
            } else {
                center_empty_host.set_size_request(-1, cur_body_h);
            }
        }

        if t >= 1.0 {
            if let Some(rc) = weak.upgrade() {
                if let Ok(mut s) = rc.try_borrow_mut() {
                    s.height_anim_id = None;
                    if scroll_mode && s.center_scroll.is_visible() {
                        // Keep ScrolledWindow locked to the exact width-constrained feed height;
                        // GTK3's propagate_natural_height ignores width on GtkViewport and would
                        // snap the window taller by wrapping max_width_chars(1) labels vertically.
                        lock_scroll_height(&s.center_scroll, target_body_h);
                    } else {
                        s.center_scroll.set_min_content_height(-1);
                        s.center_scroll
                            .set_max_content_height(s.center_scroll_max_h);
                    }
                    s.center_empty_host.set_size_request(-1, -1);
                    if s.store.is_center_visible() {
                        s.apply_anchors(false);
                        s.update_backdrop_input_region(false);
                    }
                }
            }
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });

    state_rc.borrow_mut().height_anim_id = Some(tick_id);
}

fn start_center_tick_timer(state_rc: &Rc<RefCell<DaemonState>>) {
    let mut s = state_rc.borrow_mut();
    s.stop_center_tick_timer();
    let weak = Rc::downgrade(state_rc);
    s.center_tick_timer = Some(glib::timeout_add_seconds_local(
        CENTER_TICK_INTERVAL_SECS,
        move || {
            let Some(rc) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let (is_visible, expired_outcome) = {
                let mut st = rc.borrow_mut();
                if !st.store.is_center_visible() {
                    st.center_tick_timer = None;
                    return glib::ControlFlow::Break;
                }
                let now = now_epoch_ms();
                for (epoch_ms, lbl) in &st.live_time_labels {
                    lbl.set_text(&format_relative_time(*epoch_ms, now));
                }
                let outcome = st.store.prune_expired(now);
                (true, outcome)
            };
            if is_visible && !expired_outcome.permanently_removed.is_empty() {
                rc.borrow().handle_removal_outcome(&expired_outcome);
                schedule_persist_history(&rc);
                rebuild_center_feed(&rc);
                rc.borrow_mut().publish_state();
            }
            glib::ControlFlow::Continue
        },
    ));
}

fn schedule_toast_expiry(state_rc: &Rc<RefCell<DaemonState>>, id: u32, timeout_ms: u32) {
    if timeout_ms == 0 {
        state_rc.borrow_mut().toast_timers.insert(
            id,
            ToastTimerEntry {
                source_id: None,
                hovered: false,
                typing: false,
                total_ms: 0,
                remaining_ms: 0,
                started_at: Instant::now(),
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
            let outcome = {
                let mut s = rc.borrow_mut();
                if let Some(entry) = s.toast_timers.get_mut(&id) {
                    entry.source_id = None;
                    if entry.hovered || entry.typing {
                        return;
                    }
                }
                s.toast_timers.remove(&id);
                // Auto-timeout keeps non-transient notifications in Active Center (NOT Archive);
                // transient notifications move into Session Archive first.
                s.store
                    .dismiss_toast_to_center(id, CloseReason::Expired, now_epoch_ms())
            };
            rc.borrow().handle_removal_outcome(&outcome);
            sync_toast_window(&rc);
            if rc.borrow().store.is_center_visible() {
                rebuild_center_feed(&rc);
            }
            rc.borrow_mut().publish_state();
        });

    let mut s = state_rc.borrow_mut();
    s.toast_timers.insert(
        id,
        ToastTimerEntry {
            source_id: Some(src_id),
            hovered: false,
            typing: false,
            total_ms: timeout_ms,
            remaining_ms: timeout_ms,
            started_at: Instant::now(),
        },
    );
}

fn ensure_toast_hover_guard(state_rc: &Rc<RefCell<DaemonState>>) {
    let needs_timer = {
        let s = state_rc.borrow();
        s.toast_hover_guard_timer.is_none() && s.has_any_toast_hover()
    };
    if !needs_timer {
        return;
    }
    let weak = Rc::downgrade(state_rc);
    let src = glib::timeout_add_local(
        Duration::from_millis(TOAST_HOVER_GUARD_INTERVAL_MS),
        move || {
            let Some(rc) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            {
                if let Ok(mut s) = rc.try_borrow_mut() {
                    s.in_toast_hover_guard = true;
                }
            }
            reconcile_toast_hover(&rc);
            let mut s = rc.borrow_mut();
            s.in_toast_hover_guard = false;
            if s.has_any_toast_hover() {
                glib::ControlFlow::Continue
            } else {
                s.toast_hover_guard_timer = None;
                glib::ControlFlow::Break
            }
        },
    );
    state_rc.borrow_mut().toast_hover_guard_timer = Some(src);
}

/// Clears inline-reply focus/typing state across all floating toast cards and restores
/// `KeyboardMode::None` on `toast_window`.
fn clear_all_toast_typing(state_rc: &Rc<RefCell<DaemonState>>) {
    let typing_ids: Vec<u32> = {
        let Ok(mut s) = state_rc.try_borrow_mut() else {
            return;
        };
        s.toast_reply_focused_ids.clear();
        s.update_toast_keyboard_mode();
        s.toast_timers
            .iter()
            .filter_map(|(&id, e)| e.typing.then_some(id))
            .collect()
    };
    for id in typing_ids {
        resume_toast_timer_if_idle(state_rc, id, None, Some(false));
    }
}

/// Clears hover state (visual `.hovered` class, GTK `PRELIGHT`, tooltip, and paused hover
/// timers) across every floating toast card and resumes any timed toasts that are idle.
fn clear_all_toast_hover(state_rc: &Rc<RefCell<DaemonState>>) {
    let hovered_ids: Vec<u32> = {
        let Ok(mut s) = state_rc.try_borrow_mut() else {
            return;
        };
        s.hide_toast_tooltip();
        reset_window_cursor(&s.toast_window);
        for card in s.toast_cards.values() {
            clear_card_hover_visuals(card);
        }
        s.toast_timers
            .iter()
            .filter_map(|(&id, e)| e.hovered.then_some(id))
            .collect()
    };
    for id in hovered_ids {
        resume_toast_timer_if_idle(state_rc, id, Some(false), None);
    }
    if let Ok(mut s) = state_rc.try_borrow_mut() {
        if !s.has_any_toast_hover() {
            s.stop_toast_hover_guard();
        }
    }
}

/// Reconciles toast hover state against GDK + Wayfire's authoritative cursor focus so a
/// missed `leave-notify-event` or stale `wl_pointer` state (e.g. crossing child `GdkWindow`s
/// like a screenshot `GtkDrawingArea` preview, expiry ring, or `GtkButton`) can never leave a
/// toast permanently highlighted or paused on screen.
fn reconcile_toast_hover(state_rc: &Rc<RefCell<DaemonState>>) {
    let (stale_ids, pointer_present) = {
        let Ok(mut s) = state_rc.try_borrow_mut() else {
            return;
        };
        let pointer_pos = toast_window_pointer_pos(&s.toast_window);
        let mut rects: HashMap<u32, (i32, i32, i32, i32)> = HashMap::new();
        if pointer_pos.is_some() {
            for (&id, card) in &s.toast_cards {
                if !card.is_mapped() {
                    continue;
                }
                let w = card.allocated_width();
                let h = card.allocated_height();
                if w <= 1 || h <= 1 {
                    continue;
                }
                if let Some((cx, cy)) = card.translate_coordinates(&s.toast_window, 0, 0) {
                    rects.insert(id, (cx, cy, w, h));
                }
            }
        } else {
            s.hide_toast_tooltip();
            reset_window_cursor(&s.toast_window);
        }

        // Always sync visual `.hovered` + `PRELIGHT` on every card, even if `entry.hovered`
        // was already false.
        for (&id, card) in &s.toast_cards {
            let under_pointer = pointer_pos.is_some_and(|(px, py)| {
                rects.get(&id).is_some_and(|&(cx, cy, cw, ch)| {
                    is_pointer_inside_card_bounds(px, py, cx, cy, cw, ch)
                })
            });
            if !under_pointer {
                clear_card_hover_visuals(card);
            }
        }

        let hovered_ids: Vec<u32> = s
            .toast_timers
            .iter()
            .filter_map(|(&id, e)| e.hovered.then_some(id))
            .collect();
        if hovered_ids.is_empty() {
            if !s.has_any_toast_hover() {
                s.stop_toast_hover_guard();
            }
            return;
        }
        let stale = stale_hovered_toast_ids(&hovered_ids, pointer_pos, &rects);
        for &id in &stale {
            if let Some(card) = s.toast_cards.get(&id) {
                clear_card_hover_visuals(card);
            }
        }
        (stale, pointer_pos.is_some())
    };

    for id in stale_ids {
        resume_toast_timer_if_idle(state_rc, id, Some(false), None);
    }

    if !pointer_present {
        if let Ok(mut s) = state_rc.try_borrow_mut() {
            if !s.has_any_toast_hover() {
                s.stop_toast_hover_guard();
            }
        }
    }
}

fn pause_toast_timer(
    state_rc: &Rc<RefCell<DaemonState>>,
    id: u32,
    hovered: Option<bool>,
    typing: Option<bool>,
) {
    let should_guard = {
        let Ok(mut s) = state_rc.try_borrow_mut() else {
            return;
        };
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
                let elapsed_ms = entry.started_at.elapsed().as_millis() as u64;
                entry.remaining_ms = compute_paused_remaining_ms(entry.remaining_ms, elapsed_ms);
            }
        }
        entry.hovered
    };
    if should_guard {
        ensure_toast_hover_guard(state_rc);
    }
}

fn resume_toast_timer_if_idle(
    state_rc: &Rc<RefCell<DaemonState>>,
    id: u32,
    hovered: Option<bool>,
    typing: Option<bool>,
) {
    let reschedule_ms = {
        let Ok(mut s) = state_rc.try_borrow_mut() else {
            return;
        };
        let Some(entry) = s.toast_timers.get_mut(&id) else {
            return;
        };
        if let Some(h) = hovered {
            entry.hovered = h;
        }
        if let Some(t) = typing {
            entry.typing = t;
        }
        if !s.has_any_toast_hover() {
            s.stop_toast_hover_guard();
        }
        let Some(entry) = s.toast_timers.get(&id) else {
            return;
        };
        if entry.hovered || entry.typing {
            return;
        }
        if entry.source_id.is_some() {
            return;
        }
        compute_resumed_toast_timeout_ms(entry.total_ms, entry.remaining_ms)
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
    let (token, bus, outcome, hide_center_after) = {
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
        let outcome = if action_key == DEFAULT_ACTION_KEY {
            s.store
                .complete_default_action(id, from_toast, now_epoch_ms())
        } else {
            s.store.complete_action(id, from_toast, now_epoch_ms())
        };
        let hide_center_after = !from_toast && s.store.is_center_visible();
        (token, bus, outcome, hide_center_after)
    };

    if let Some(ref b) = bus {
        if let Some(ref tok) = token {
            b.emit_activation_token(id, tok);
        }
        b.emit_action_invoked(id, action_key);
    }
    state_rc.borrow().handle_removal_outcome(&outcome);
    schedule_persist_history(state_rc);

    if hide_center_after {
        state_rc.borrow_mut().hide_center();
    } else if from_toast {
        sync_toast_window(state_rc);
    } else {
        rebuild_center_feed(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

fn activate_restored_notification_app(state_rc: &Rc<RefCell<DaemonState>>, id: u32) {
    let (desktop_id, token) = {
        let s = state_rc.borrow();
        let Some(rec) = s.store.get(id) else {
            return;
        };
        let de = rec
            .hints
            .desktop_entry
            .clone()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                s.desktop_index
                    .lookup(rec.hints.desktop_entry.as_deref(), &rec.display_app_name)
                    .map(|m| m.desktop_id.clone())
            });
        let Some(desktop_id) = de else {
            return;
        };
        if sanitize_desktop_id(&desktop_id).is_none() {
            return;
        }
        let token = mint_activation_token(&s.center_window, Some(&desktop_id));
        (desktop_id, token)
    };

    spawn_desktop_app_with_token(&desktop_id, token.as_deref());
    state_rc.borrow_mut().hide_center();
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

    let (bus, outcome) = {
        let mut s = state_rc.borrow_mut();
        if from_toast && s.toast_reply_focused_ids.remove(&id) {
            s.update_toast_keyboard_mode();
        }
        s.cancel_toast_timer(id);
        s.toast_timers.remove(&id);
        let bus = s.bus.clone();
        let outcome = s.store.complete_action(id, from_toast, now_epoch_ms());
        (bus, outcome)
    };

    if let Some(ref b) = bus {
        b.emit_replied(id, text);
    }
    state_rc.borrow().handle_removal_outcome(&outcome);
    schedule_persist_history(state_rc);

    if from_toast {
        sync_toast_window(state_rc);
    } else {
        rebuild_center_feed(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

/// Dismisses a floating toast banner into Active Center (for non-transient)
/// or into Session Archive (for transient).
fn dismiss_toast_card(state_rc: &Rc<RefCell<DaemonState>>, id: u32) {
    let outcome = {
        let mut s = state_rc.borrow_mut();
        s.cancel_toast_timer(id);
        s.toast_timers.remove(&id);
        if s.toast_reply_focused_ids.remove(&id) {
            s.update_toast_keyboard_mode();
        }
        s.store
            .dismiss_toast_to_center(id, CloseReason::Dismissed, now_epoch_ms())
    };
    state_rc.borrow().handle_removal_outcome(&outcome);
    sync_toast_window(state_rc);
    if state_rc.borrow().store.is_center_visible() {
        rebuild_center_feed(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

/// Archives an active notification (floating toast Right/Middle-click, or Active Center
/// `✕` / Right-click / Middle-click) into Session Archive with undo support.
fn archive_notification_card(state_rc: &Rc<RefCell<DaemonState>>, id: u32) {
    let outcome = {
        let mut s = state_rc.borrow_mut();
        s.cancel_toast_timer(id);
        s.toast_timers.remove(&id);
        s.expanded_bodies.remove(&id);
        if s.toast_reply_focused_ids.remove(&id) {
            s.update_toast_keyboard_mode();
        }
        s.store
            .archive_notification(id, CloseReason::Dismissed, now_epoch_ms(), true)
    };
    state_rc.borrow().handle_removal_outcome(&outcome);
    schedule_persist_history(state_rc);
    sync_toast_window(state_rc);
    if state_rc.borrow().store.is_center_visible() {
        show_undo_bar(state_rc, outcome.archived_count);
        rebuild_center_feed(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

fn archive_group_cards(state_rc: &Rc<RefCell<DaemonState>>, group_key: &str) {
    let outcome = {
        let mut s = state_rc.borrow_mut();
        let outcome = s.store.archive_group(group_key, now_epoch_ms());
        s.prune_stale_ui_state();
        outcome
    };
    state_rc.borrow().handle_removal_outcome(&outcome);
    schedule_persist_history(state_rc);
    sync_toast_window(state_rc);
    if state_rc.borrow().store.is_center_visible() {
        show_undo_bar(state_rc, outcome.archived_count);
        rebuild_center_feed(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

fn delete_archived_card(state_rc: &Rc<RefCell<DaemonState>>, id: u32) {
    let removed = {
        let mut s = state_rc.borrow_mut();
        s.expanded_bodies.remove(&id);
        s.store.delete_from_archive(id)
    };
    if let Some(rid) = removed {
        remove_thumbnails_for_ids(&state_rc.borrow().paths, &[rid]);
    }
    if state_rc.borrow().store.is_center_visible() {
        rebuild_center_feed(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

fn restore_archived_card(state_rc: &Rc<RefCell<DaemonState>>, id: u32) {
    let ok = state_rc.borrow_mut().store.restore_from_archive(id);
    if !ok {
        return;
    }
    schedule_persist_history(state_rc);
    if state_rc.borrow().store.is_center_visible() {
        rebuild_center_feed(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

fn undo_last_archive_action(state_rc: &Rc<RefCell<DaemonState>>) {
    let restored = state_rc.borrow_mut().store.undo_last_archive();
    if restored.is_empty() {
        return;
    }
    {
        let mut s = state_rc.borrow_mut();
        s.view_mode = CenterViewMode::Active;
        s.hide_undo_bar();
    }
    schedule_persist_history(state_rc);
    if state_rc.borrow().store.is_center_visible() {
        rebuild_center_feed(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardSurface {
    Toast,
    ActiveCenter,
    ArchiveCenter,
}

fn build_notification_card(
    state_rc: &Rc<RefCell<DaemonState>>,
    rec: &NotificationRecord,
    surface: CardSurface,
    in_group: bool,
    selected: bool,
) -> (GtkBox, GtkBox, Option<(u64, Label)>) {
    let id = rec.id;
    let is_toast = surface == CardSurface::Toast;
    let is_archive = surface == CardSurface::ArchiveCenter;
    let has_default_action = !is_archive && !rec.restored_from_disk && rec.has_default_action;
    let is_restored_active = surface == CardSurface::ActiveCenter && rec.restored_from_disk;
    let is_clickable = has_default_action || is_restored_active;
    let is_new_this_open =
        surface == CardSurface::ActiveCenter && state_rc.borrow().session_new_ids.contains(&id);

    let card_width = if is_toast {
        state_rc.borrow().config.toast_width_px
    } else {
        let indent = if in_group { GROUP_CHILD_INDENT_PX } else { 0 };
        state_rc.borrow().config.center_width_px - 24 - indent
    };

    let outer = GtkBox::new(Orientation::Vertical, 0);
    if is_toast {
        outer.set_size_request(card_width, -1);
    } else {
        outer.set_hexpand(true);
        outer.set_halign(Align::Fill);
    }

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
    if is_archive {
        card.style_context().add_class("archived");
    } else {
        match rec.hints.urgency {
            Urgency::Low => card.style_context().add_class("low"),
            Urgency::Critical => card.style_context().add_class("critical"),
            Urgency::Normal => {}
        }
    }
    if selected {
        card.style_context().add_class("selected");
    }
    if is_clickable {
        card.style_context().add_class("clickable");
    }

    // 1. Compact Header Strip: [app icon] [app name] [urgent tag] --- [relative time] [↩?] [X]
    let header = GtkBox::new(Orientation::Horizontal, 6);
    let app_icon_img = build_app_icon_image(&rec.app_icon, 15);

    let app_label = Label::new(Some(&rec.display_app_name));
    app_label.set_halign(Align::Start);
    app_label.set_xalign(0.0);
    app_label.set_ellipsize(EllipsizeMode::End);
    if !is_toast {
        app_label.set_max_width_chars(1);
        app_label.set_hexpand(true);
        app_label.set_halign(Align::Fill);
    } else {
        app_label.set_max_width_chars(24);
    }
    app_label.style_context().add_class("kanso-micro-strong");
    app_label.style_context().add_class("kanso-notif-app-name");

    header.pack_start(&app_icon_img, false, false, 0);
    header.pack_start(&app_label, !is_toast, !is_toast, 0);

    if !is_archive && rec.hints.urgency == Urgency::Critical {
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

    if is_new_this_open {
        let dot = GtkBox::new(Orientation::Horizontal, 0);
        dot.set_size_request(6, 6);
        dot.set_valign(Align::Center);
        dot.style_context().add_class("kanso-notif-unread-dot");
        header.pack_start(&dot, false, false, 2);
    } else if is_restored_active {
        let earlier = Label::new(Some("Earlier ·"));
        earlier.style_context().add_class("kanso-micro");
        earlier
            .style_context()
            .add_class("kanso-notif-restored-tag");
        header.pack_start(&earlier, false, false, 1);
    }

    let time_str = if is_toast {
        "now".to_string()
    } else {
        format_relative_time(rec.updated_epoch_ms, now_epoch_ms())
    };
    let time_label = Label::new(Some(&time_str));
    time_label.style_context().add_class("kanso-micro");
    time_label.style_context().add_class("kanso-notif-time");
    header.pack_start(&time_label, false, false, 2);
    let time_tracker = (!is_toast).then_some((rec.updated_epoch_ms, time_label));

    if is_toast
        && state_rc
            .borrow()
            .toast_timers
            .get(&id)
            .is_some_and(|e| e.total_ms > 0)
    {
        let expiry_ring = build_toast_expiry_indicator(state_rc, id);
        header.pack_start(&expiry_ring, false, false, 0);
    }

    let close_tip: &'static str = match surface {
        CardSurface::Toast => "Hide banner to Notifications",
        CardSurface::ActiveCenter => "Move to Archive",
        CardSurface::ArchiveCenter => "Delete permanently",
    };
    let close_btn = card_icon("window-close-symbolic", close_tip, is_toast);
    if is_toast {
        attach_toast_tooltip(state_rc, &close_btn, close_tip);
    } else {
        attach_center_tooltip(state_rc, &close_btn, move |_| Some(close_tip.to_string()));
    }
    {
        let rc = state_rc.clone();
        close_btn.connect_clicked(move |_| match surface {
            CardSurface::Toast => dismiss_toast_card(&rc, id),
            CardSurface::ActiveCenter => archive_notification_card(&rc, id),
            CardSurface::ArchiveCenter => delete_archived_card(&rc, id),
        });
    }
    header.pack_end(&close_btn, false, false, 0);

    if is_archive {
        let restore_btn = card_icon("edit-undo-symbolic", "Restore to Notifications", false);
        attach_center_tooltip(state_rc, &restore_btn, |_| {
            Some("Restore to Notifications".to_string())
        });
        let rc = state_rc.clone();
        restore_btn.connect_clicked(move |_| {
            restore_archived_card(&rc, id);
        });
        header.pack_end(&restore_btn, false, false, 0);
    }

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
        summary_lbl.set_halign(if is_toast { Align::Start } else { Align::Fill });
        summary_lbl.set_hexpand(!is_toast);
        summary_lbl.set_xalign(0.0);
        summary_lbl.set_line_wrap(true);
        summary_lbl.set_line_wrap_mode(WrapMode::WordChar);
        summary_lbl.set_lines(2);
        summary_lbl.set_ellipsize(EllipsizeMode::End);
        summary_lbl.set_max_width_chars(if is_toast { 38 } else { 1 });
        summary_lbl.style_context().add_class("kanso-body-strong");
        summary_lbl.style_context().add_class("kanso-notif-summary");
        text_col.pack_start(&summary_lbl, false, false, 0);
    }

    if !rec.body_markup.is_empty() {
        let is_expanded = !is_toast && state_rc.borrow().expanded_bodies.contains(&id);
        let body_lbl = Label::new(None);
        body_lbl.set_markup(&rec.body_markup);
        body_lbl.set_halign(if is_toast { Align::Start } else { Align::Fill });
        body_lbl.set_hexpand(!is_toast);
        body_lbl.set_xalign(0.0);
        body_lbl.set_line_wrap(true);
        body_lbl.set_line_wrap_mode(WrapMode::WordChar);
        body_lbl.set_max_width_chars(if is_toast { 40 } else { 1 });
        body_lbl.set_track_visited_links(false);
        if is_toast {
            body_lbl.set_can_focus(false);
        }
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
            let toggle_btn = ui::button(
                if is_expanded {
                    "Show less"
                } else {
                    "Show more"
                },
                Action::Quiet,
            );
            toggle_btn.set_focus_on_click(false);
            toggle_btn.set_halign(Align::Start);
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

    // 3. Optional Wide Rich Image Preview
    if wide_preview {
        if let Some(ref pb) = pixbuf {
            let preview_w = if is_toast {
                (card_width - 28).max(160)
            } else {
                let indent = if in_group { GROUP_CHILD_INDENT_PX } else { 0 };
                (state_rc.borrow().config.center_width_px - 68 - indent).max(160)
            };
            let preview = build_rounded_pixbuf_widget(pb, preview_w, 156, 8.0, false);
            card.pack_start(&preview, false, false, 2);
        }
    }

    // 4. Optional Progress Bar (`value` 0..100 hint)
    if let Some(val) = rec.hints.value {
        let bar = ui::styled(ProgressBar::new(), "ku-progress");
        bar.set_fraction(f64::from(val.clamp(0, 100)) / 100.0);
        card.pack_start(&bar, false, false, 2);
    }

    // 5. Optional Inline Reply Field (live notifications only)
    if !is_archive && !rec.restored_from_disk {
        if let Some(ref placeholder) = rec.inline_reply_label {
            let reply_row = GtkBox::new(Orientation::Horizontal, 6);
            let (entry, send_btn) = reply_controls(placeholder, is_toast);

            if is_toast {
                {
                    let rc = state_rc.clone();
                    entry.connect_focus_in_event(move |_, _| {
                        {
                            let mut s = rc.borrow_mut();
                            if s.toast_reply_focused_ids.insert(id) {
                                s.update_toast_keyboard_mode();
                            }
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
                            if s.toast_reply_focused_ids.insert(id) {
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
                            if s.toast_reply_focused_ids.remove(&id) {
                                s.update_toast_keyboard_mode();
                            }
                        }
                        resume_toast_timer_if_idle(&rc, id, None, Some(false));
                        glib::Propagation::Proceed
                    });
                }
                {
                    let rc = state_rc.clone();
                    entry.connect_unmap(move |_| {
                        if let Ok(mut s) = rc.try_borrow_mut() {
                            if s.toast_reply_focused_ids.remove(&id) {
                                s.update_toast_keyboard_mode();
                            }
                        }
                        resume_toast_timer_if_idle(&rc, id, None, Some(false));
                    });
                }
            }

            {
                let rc = state_rc.clone();
                entry.connect_key_press_event(move |e, ev| {
                    if ev.keyval() == gtk::gdk::keys::constants::Escape {
                        e.set_text("");
                        if is_toast {
                            {
                                let mut s = rc.borrow_mut();
                                s.toast_reply_focused_ids.remove(&id);
                                s.update_toast_keyboard_mode();
                                s.toast_window.set_focus(gtk::Widget::NONE);
                            }
                            resume_toast_timer_if_idle(&rc, id, None, Some(false));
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
    }

    // 6. Optional Action Pill Buttons (live notifications only)
    let visible_actions = rec.visible_actions();
    if !visible_actions.is_empty() {
        let actions_row = GtkBox::new(Orientation::Horizontal, 6);
        actions_row.set_homogeneous(visible_actions.len() <= 3);
        for act in visible_actions.into_iter().take(4) {
            let btn = card_action(&act.label, is_toast);
            let rc = state_rc.clone();
            let key = act.key.clone();
            btn.connect_clicked(move |_| {
                invoke_notification_action(&rc, id, &key, is_toast);
            });
            actions_row.pack_start(&btn, true, true, 0);
        }
        card.pack_start(&actions_row, false, false, 2);
    }

    event_box.add(&card);
    if is_clickable {
        attach_pointer_cursor(&event_box);
    }

    // Unified pointer interactions across all contexts:
    // - Right-click (3) AND Middle-click (2) perform the exact same action (Archive)
    //   on both Floating Toasts and Active Center cards, and are safe no-ops in Archive view.
    {
        let rc = state_rc.clone();
        event_box.connect_button_press_event(move |_, ev| {
            match ev.button() {
                1 => {
                    if has_default_action {
                        invoke_notification_action(&rc, id, DEFAULT_ACTION_KEY, is_toast);
                        return glib::Propagation::Stop;
                    }
                    if is_restored_active {
                        activate_restored_notification_app(&rc, id);
                        return glib::Propagation::Stop;
                    }
                    if is_toast {
                        dismiss_toast_card(&rc, id);
                        return glib::Propagation::Stop;
                    }
                }
                2 | 3 => match surface {
                    CardSurface::Toast | CardSurface::ActiveCenter => {
                        archive_notification_card(&rc, id);
                        return glib::Propagation::Stop;
                    }
                    CardSurface::ArchiveCenter => {
                        // Safe no-op in Archive view so permanent delete always requires explicit X / Delete All.
                        return glib::Propagation::Stop;
                    }
                },
                _ => {}
            }
            glib::Propagation::Proceed
        });
    }

    attach_hover_class(&event_box, &card);

    if is_toast {
        {
            let rc = state_rc.clone();
            event_box.connect_enter_notify_event(move |_, _| {
                pause_toast_timer(&rc, id, Some(true), None);
                glib::Propagation::Proceed
            });
        }
        {
            let rc = state_rc.clone();
            let card_leave = card.clone();
            event_box.connect_leave_notify_event(move |w, ev| {
                let (px, py) = ev.position();
                let pointer_left_window = rc
                    .try_borrow()
                    .is_ok_and(|s| toast_window_pointer_pos(&s.toast_window).is_none());
                if pointer_left_window
                    || should_treat_leave_as_exit(
                        ev.detail(),
                        px,
                        py,
                        w.allocated_width(),
                        w.allocated_height(),
                    )
                {
                    clear_card_hover_visuals(&card_leave);
                    resume_toast_timer_if_idle(&rc, id, Some(false), None);
                }
                glib::Propagation::Proceed
            });
        }
        {
            let rc = state_rc.clone();
            event_box.connect_hide(move |_| {
                resume_toast_timer_if_idle(&rc, id, Some(false), None);
            });
        }
        {
            let rc = state_rc.clone();
            event_box.connect_unmap(move |_| {
                resume_toast_timer_if_idle(&rc, id, Some(false), None);
            });
        }
    }

    outer.pack_start(&event_box, false, false, 0);

    (outer, card, time_tracker)
}

/// Expands or collapses a grouped app section in place with a smooth `SlideDown`
/// revealer animation and VSync-synced cubic ease-out window height transition.
fn toggle_group_in_place(state_rc: &Rc<RefCell<DaemonState>>, group_key: &str) {
    let (expanded, revealer_opt, from_win_h, target_feed_h) = {
        let mut s = state_rc.borrow_mut();
        s.hide_center_tooltip();
        let prev_h = if s.store.is_center_visible() && s.center_window.is_mapped() {
            s.center_window.allocated_height()
        } else {
            0
        };
        let expanded = s.store.toggle_group_expanded(group_key);
        let mut rev = None;
        let mut target_feed = None;
        for entry in &s.feed_entries {
            if let FeedEntry::Group {
                group_key: gk,
                more_count,
                header_chevron,
                rest_revealer,
                rest_box,
                toggle_icon,
                toggle_label,
                ..
            } = entry
            {
                if gk == group_key {
                    let icon_name = if expanded {
                        "pan-up-symbolic"
                    } else {
                        "pan-down-symbolic"
                    };
                    header_chevron.set_from_icon_name(Some(icon_name), IconSize::Menu);
                    toggle_icon.set_from_icon_name(Some(icon_name), IconSize::Menu);
                    if expanded {
                        toggle_label.set_text("Show less");
                    } else {
                        toggle_label.set_text(&format!("+{more_count} more"));
                    }
                    let body_w = s.center_body_width();
                    let feed_w = s.center_feed.allocated_width().max(body_w);
                    let rev_w = rest_revealer.allocated_width().max((feed_w - 24).max(200));
                    let rev_cur_h = rest_revealer.preferred_height_for_width(rev_w).1;
                    let rev_target_h = if expanded {
                        rest_box.preferred_height_for_width(rev_w).1
                    } else {
                        0
                    };
                    let feed_cur_h = s.center_feed.preferred_height_for_width(feed_w).1;
                    target_feed = Some((feed_cur_h - rev_cur_h + rev_target_h).max(1));
                    rev = Some(rest_revealer.clone());
                    break;
                }
            }
        }
        s.sync_nav_from_feed_entries();
        (expanded, rev, prev_h, target_feed)
    };

    if let Some(revealer) = revealer_opt {
        revealer.set_reveal_child(expanded);
        animate_center_height(
            state_rc,
            from_win_h,
            target_feed_h,
            GROUP_REVEAL_DURATION_MS,
        );
    } else {
        rebuild_center_feed(state_rc);
    }
}

fn rebuild_center_feed(state_rc: &Rc<RefCell<DaemonState>>) {
    let (view_mode, from_win_h) = {
        let mut s = state_rc.borrow_mut();
        s.hide_center_tooltip();
        reset_window_cursor(&s.center_window);
        let prev_h = if s.store.is_center_visible() && s.center_window.is_mapped() {
            s.center_window.allocated_height()
        } else {
            0
        };
        (s.view_mode, prev_h)
    };

    let feed = state_rc.borrow().center_feed.clone();
    for child in feed.children() {
        feed.remove(&child);
    }

    let mut feed_entries = Vec::new();
    let mut live_time_labels = Vec::new();

    match view_mode {
        CenterViewMode::Active => {
            let (groups, records_snapshot) = {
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
                (groups, map)
            };

            for group in groups {
                if group.ids.len() == 1 {
                    let id = group.ids[0];
                    if let Some(rec) = records_snapshot.get(&id) {
                        let (outer, inner_card, time_tr) = build_notification_card(
                            state_rc,
                            rec,
                            CardSurface::ActiveCenter,
                            false,
                            false,
                        );
                        feed_entries.push(FeedEntry::Single {
                            item: CenterNavItem::Single(id),
                            card: inner_card,
                        });
                        if let Some(t) = time_tr {
                            live_time_labels.push(t);
                        }
                        feed.pack_start(&outer, false, false, 0);
                    }
                } else {
                    let Some(&first_id) = group.ids.first() else {
                        continue;
                    };
                    let Some(first_rec) = records_snapshot.get(&first_id) else {
                        continue;
                    };
                    let more_count = group.ids.len().saturating_sub(1);
                    let group_box = GtkBox::new(Orientation::Vertical, 0);
                    group_box.set_hexpand(true);
                    group_box.set_halign(Align::Fill);

                    // 1. Separate Group Header Bubble (app icon + name + count + chevron + close)
                    let header_event = EventBox::new();
                    header_event.set_above_child(false);
                    header_event.add_events(
                        EventMask::BUTTON_PRESS_MASK
                            | EventMask::ENTER_NOTIFY_MASK
                            | EventMask::LEAVE_NOTIFY_MASK,
                    );
                    attach_pointer_cursor(&header_event);

                    let header_card = GtkBox::new(Orientation::Horizontal, 8);
                    header_card.set_hexpand(true);
                    header_card.set_halign(Align::Fill);
                    header_card
                        .style_context()
                        .add_class("kanso-notif-group-header-bubble");

                    let icon = build_app_icon_image(&group.app_icon, 16);

                    let title = Label::new(Some(&group.display_app_name));
                    title.set_halign(Align::Fill);
                    title.set_xalign(0.0);
                    title.set_hexpand(true);
                    title.set_max_width_chars(1);
                    title.set_ellipsize(EllipsizeMode::End);
                    title.style_context().add_class("kanso-caption-strong");
                    title.style_context().add_class("kanso-notif-group-title");

                    let count_pill = Label::new(Some(&group.ids.len().to_string()));
                    count_pill.set_valign(Align::Center);
                    count_pill.style_context().add_class("kanso-overline");
                    count_pill
                        .style_context()
                        .add_class("kanso-notif-group-count-pill");

                    let chevron_name = if group.expanded {
                        "pan-up-symbolic"
                    } else {
                        "pan-down-symbolic"
                    };
                    let header_chevron = Image::from_icon_name(Some(chevron_name), IconSize::Menu);
                    header_chevron.set_pixel_size(14);
                    header_chevron.set_valign(Align::Center);
                    header_chevron
                        .style_context()
                        .add_class("kanso-notif-group-chevron");

                    let clear_grp_btn =
                        card_icon("window-close-symbolic", "Archive app group", false);
                    attach_center_tooltip(state_rc, &clear_grp_btn, |_| {
                        Some("Archive app group".to_string())
                    });
                    {
                        let rc = state_rc.clone();
                        let gk = group.group_key.clone();
                        clear_grp_btn.connect_clicked(move |_| {
                            archive_group_cards(&rc, &gk);
                        });
                    }

                    header_card.pack_start(&icon, false, false, 0);
                    header_card.pack_start(&title, true, true, 0);
                    header_card.pack_end(&clear_grp_btn, false, false, 0);
                    header_card.pack_end(&header_chevron, false, false, 2);
                    header_card.pack_end(&count_pill, false, false, 0);
                    header_event.add(&header_card);
                    attach_hover_class(&header_event, &header_card);
                    {
                        let gk = group.group_key.clone();
                        attach_center_tooltip(state_rc, &header_event, move |s| {
                            if s.store.is_group_expanded(&gk) {
                                Some("Show less".to_string())
                            } else {
                                Some(format!("Show +{more_count} more"))
                            }
                        });
                    }
                    {
                        let rc = state_rc.clone();
                        let gk = group.group_key.clone();
                        header_event.connect_button_press_event(move |_, ev| match ev.button() {
                            1 => {
                                toggle_group_in_place(&rc, &gk);
                                glib::Propagation::Stop
                            }
                            2 | 3 => {
                                archive_group_cards(&rc, &gk);
                                glib::Propagation::Stop
                            }
                            _ => glib::Propagation::Proceed,
                        });
                    }
                    group_box.pack_start(&header_event, false, false, 0);

                    // 2. Newest Notification Card (indented with left margin)
                    let (first_outer, first_card, first_time_tr) = build_notification_card(
                        state_rc,
                        first_rec,
                        CardSurface::ActiveCenter,
                        true,
                        false,
                    );
                    first_outer.set_margin_start(GROUP_CHILD_INDENT_PX);
                    first_outer.set_margin_top(6);
                    if let Some(t) = first_time_tr {
                        live_time_labels.push(t);
                    }
                    group_box.pack_start(&first_outer, false, false, 0);

                    // 3. Remaining Notifications inside Animated SlideDown Revealer (same left margin & spacing)
                    let rest_box = GtkBox::new(Orientation::Vertical, 6);
                    rest_box.set_hexpand(true);
                    rest_box.set_halign(Align::Fill);
                    rest_box.set_margin_start(GROUP_CHILD_INDENT_PX);
                    rest_box.set_margin_top(6);

                    let mut rest_items = Vec::new();
                    for &id in group.ids.iter().skip(1) {
                        if let Some(rec) = records_snapshot.get(&id) {
                            let (outer, inner_card, time_tr) = build_notification_card(
                                state_rc,
                                rec,
                                CardSurface::ActiveCenter,
                                true,
                                false,
                            );
                            if let Some(t) = time_tr {
                                live_time_labels.push(t);
                            }
                            rest_box.pack_start(&outer, false, false, 0);
                            rest_items.push((id, inner_card));
                        }
                    }

                    let rest_revealer = Revealer::new();
                    rest_revealer.set_transition_type(RevealerTransitionType::SlideDown);
                    rest_revealer.set_transition_duration(GROUP_REVEAL_DURATION_MS);
                    rest_revealer.set_reveal_child(group.expanded);
                    rest_revealer.add(&rest_box);
                    {
                        let weak = Rc::downgrade(state_rc);
                        rest_revealer.connect_child_revealed_notify(move |_| {
                            if let Some(rc) = weak.upgrade() {
                                if let Ok(s) = rc.try_borrow() {
                                    if s.height_anim_id.is_none() && s.store.is_center_visible() {
                                        s.sync_center_scroll_height();
                                    }
                                }
                            }
                        });
                    }
                    group_box.pack_start(&rest_revealer, false, false, 0);

                    // 4. Separate "+X more" / "Show less" Toggle Bubble (same left margin)
                    let toggle_event = EventBox::new();
                    toggle_event.set_above_child(false);
                    toggle_event.add_events(
                        EventMask::BUTTON_PRESS_MASK
                            | EventMask::ENTER_NOTIFY_MASK
                            | EventMask::LEAVE_NOTIFY_MASK,
                    );
                    toggle_event.set_margin_start(GROUP_CHILD_INDENT_PX);
                    toggle_event.set_margin_top(6);
                    attach_pointer_cursor(&toggle_event);

                    let toggle_card = GtkBox::new(Orientation::Horizontal, 0);
                    toggle_card.set_hexpand(true);
                    toggle_card.set_halign(Align::Fill);
                    toggle_card
                        .style_context()
                        .add_class("kanso-notif-group-toggle-bubble");

                    let toggle_inner = GtkBox::new(Orientation::Horizontal, 5);
                    toggle_inner.set_halign(Align::Center);
                    toggle_inner.set_hexpand(true);

                    let toggle_icon = Image::from_icon_name(Some(chevron_name), IconSize::Menu);
                    toggle_icon.set_pixel_size(13);
                    toggle_icon.set_valign(Align::Center);
                    toggle_icon
                        .style_context()
                        .add_class("kanso-notif-group-toggle-icon");

                    let toggle_text = if group.expanded {
                        "Show less".to_string()
                    } else {
                        format!("+{more_count} more")
                    };
                    let toggle_label = Label::new(Some(&toggle_text));
                    toggle_label.set_valign(Align::Center);
                    toggle_label.style_context().add_class("kanso-micro-strong");
                    toggle_label
                        .style_context()
                        .add_class("kanso-notif-group-toggle-label");

                    toggle_inner.pack_start(&toggle_icon, false, false, 0);
                    toggle_inner.pack_start(&toggle_label, false, false, 0);
                    toggle_card.pack_start(&toggle_inner, true, true, 0);
                    toggle_event.add(&toggle_card);
                    attach_hover_class(&toggle_event, &toggle_card);
                    {
                        let rc = state_rc.clone();
                        let gk = group.group_key.clone();
                        toggle_event.connect_button_press_event(move |_, ev| {
                            if ev.button() == 1 {
                                toggle_group_in_place(&rc, &gk);
                                return glib::Propagation::Stop;
                            }
                            glib::Propagation::Proceed
                        });
                    }
                    group_box.pack_start(&toggle_event, false, false, 0);

                    feed_entries.push(FeedEntry::Group {
                        group_key: group.group_key,
                        more_count,
                        header_card,
                        header_chevron,
                        first_id,
                        first_card,
                        rest_revealer,
                        rest_box,
                        rest_items,
                        toggle_card,
                        toggle_icon,
                        toggle_label,
                    });
                    feed.pack_start(&group_box, false, false, 0);
                }
            }
        }
        CenterViewMode::Archive => {
            let archived: Vec<NotificationRecord> = state_rc
                .borrow()
                .store
                .archived_records_newest_first()
                .into_iter()
                .cloned()
                .collect();

            for rec in &archived {
                let (outer, inner_card, time_tr) = build_notification_card(
                    state_rc,
                    rec,
                    CardSurface::ArchiveCenter,
                    false,
                    false,
                );
                feed_entries.push(FeedEntry::Single {
                    item: CenterNavItem::Archived(rec.id),
                    card: inner_card,
                });
                if let Some(t) = time_tr {
                    live_time_labels.push(t);
                }
                feed.pack_start(&outer, false, false, 0);
            }
        }
    }

    feed.show_all();

    let is_visible = {
        let mut s = state_rc.borrow_mut();
        s.feed_entries = feed_entries;
        s.live_time_labels = live_time_labels;
        s.sync_nav_from_feed_entries();
        s.sync_center_header_and_banners();
        s.store.is_center_visible()
    };
    if is_visible {
        animate_center_height(state_rc, from_win_h, None, CENTER_RESIZE_DURATION_MS);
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
        let toast_win = {
            let mut s = state_rc.borrow_mut();
            s.hide_toast_tooltip();
            s.toast_cards.clear();
            for child in s.toast_stack_box.children() {
                s.toast_stack_box.remove(&child);
            }
            s.toast_reply_focused_ids.clear();
            s.update_toast_keyboard_mode();
            reset_window_cursor(&s.toast_window);
            s.toast_window.clone()
        };
        toast_win.hide();
        toast_win.resize(toast_width, 1);
        return;
    }

    let records: Vec<NotificationRecord> = {
        let s = state_rc.borrow();
        let mut list: Vec<NotificationRecord> = visible_ids
            .iter()
            .filter_map(|id| s.store.get(*id).cloned())
            .collect();
        if newest_at_bottom {
            list.reverse();
        }
        list
    };

    // Clear hover & inline-reply focus state before tearing down existing toast widgets so
    // rebuilding the stack never leaves a destroyed EventBox/Entry stranded on a timer.
    clear_all_toast_hover(state_rc);
    clear_all_toast_typing(state_rc);
    let stack_box = state_rc.borrow().toast_stack_box.clone();
    for child in stack_box.children() {
        stack_box.remove(&child);
    }

    let overflow_btn = if overflow_count > 0 {
        let btn = ui::styled(
            Button::with_label(&format!("+{overflow_count} more in Notifications")),
            "kanso-notif-overflow-btn kanso-micro-strong",
        );
        btn.set_focus_on_click(false);
        btn.set_can_focus(false);
        btn.set_halign(if state_rc.borrow().toast_anchor.anchor_right {
            Align::End
        } else {
            Align::Start
        });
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
    let can_animate_newest = state_rc.borrow().toast_window.is_mapped() && records.len() > 1;
    let transition = if newest_at_bottom {
        RevealerTransitionType::SlideUp
    } else {
        RevealerTransitionType::SlideDown
    };

    for rec in &records {
        let id = rec.id;
        let (outer, inner_card, _) =
            build_notification_card(state_rc, rec, CardSurface::Toast, false, false);
        let revealer = Revealer::new();
        revealer.set_transition_type(transition);
        revealer.set_transition_duration(180);
        revealer.add(&outer);

        let already_shown = state_rc.borrow().toast_cards.contains_key(&id);
        // Only start collapsed when the layer-shell toast window is already mapped with
        // at least one other revealed card; starting collapsed on a hidden 0->1 surface
        // commits a 0-height buffer that never receives wl_surface.frame ticks on Wayland.
        if can_animate_newest && !already_shown && Some(id) == newest_id {
            revealer.set_reveal_child(false);
            let rev_clone = revealer.clone();
            glib::idle_add_local_once(move || {
                rev_clone.set_reveal_child(true);
            });
        } else {
            revealer.set_reveal_child(true);
        }

        stack_box.pack_start(&revealer, false, false, 0);
        new_cards.insert(id, inner_card);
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
            if let Ok(s) = rc.try_borrow() {
                s.update_toast_input_region();
            }
            reconcile_toast_hover(&rc);
        }
    });
}

fn handle_incoming_notification(
    state_rc: &Rc<RefCell<DaemonState>>,
    mut incoming: IncomingNotification,
) -> u32 {
    let now_ms = now_epoch_ms();
    let (target_id, paths_clone, persist_thumbs) = {
        let mut s = state_rc.borrow_mut();
        let expired = s.store.prune_expired(now_ms);
        if !expired.closed_dbus.is_empty() {
            s.emit_closed_list(&expired.closed_dbus);
        }
        if !expired.permanently_removed.is_empty() {
            remove_thumbnails_for_ids(&s.paths, &expired.permanently_removed);
        }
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
        (
            s.store.peek_target_id(&incoming),
            s.paths.clone(),
            s.config.persist_thumbnails,
        )
    };

    // Cache a bounded (<= 512px) PNG preview plus a tiny 44x44 avatar thumbnail (for
    // persisted history) on disk and replace `NotificationImage::Raw` with the preview path
    // before storing in `NotificationStore` so multi-MB raw buffers are not retained in RAM.
    let mut cached_thumb_path: Option<String> = None;
    if persist_thumbs && !incoming.hints.transient {
        let decoded = match incoming.hints.image {
            Some(NotificationImage::Raw(ref raw)) => decode_raw_pixbuf(raw),
            _ => None,
        };
        if let Some(pb) = decoded {
            cached_thumb_path = cache_raw_avatar_thumbnail(&paths_clone, target_id, &pb);
            let display_path = cache_raw_bounded_preview(&paths_clone, target_id, &pb)
                .or_else(|| cached_thumb_path.clone());
            if let Some(path) = display_path {
                incoming.hints.image = Some(NotificationImage::FilePath(path));
            }
        }
    }

    let outcome = {
        let mut s = state_rc.borrow_mut();
        let outcome = s.store.notify(incoming, now_ms);
        if let Some(thumb_path) = cached_thumb_path {
            s.store.set_thumbnail_path(outcome.id, thumb_path);
        }
        outcome
    };

    if !outcome.closed_ids.is_empty() {
        state_rc.borrow().emit_closed_list(&outcome.closed_ids);
    }
    if !outcome.evicted_ids.is_empty() {
        remove_thumbnails_for_ids(&paths_clone, &outcome.evicted_ids);
    }

    schedule_persist_history(state_rc);

    if outcome.show_toast {
        schedule_toast_expiry(state_rc, outcome.id, outcome.timeout_ms);
        sync_toast_window(state_rc);
    } else if state_rc.borrow().store.is_center_visible() {
        {
            let mut s = state_rc.borrow_mut();
            if s.store.get(outcome.id).is_some_and(|r| r.in_center) {
                s.session_new_ids.insert(outcome.id);
            }
        }
        rebuild_center_feed(state_rc);
    }

    state_rc.borrow_mut().publish_state();
    outcome.id
}

fn handle_close_notification_call(state_rc: &Rc<RefCell<DaemonState>>, id: u32) {
    // App-initiated CloseNotification(id) withdraws directly without cluttering Session Archive.
    let outcome = {
        let mut s = state_rc.borrow_mut();
        s.cancel_toast_timer(id);
        s.toast_timers.remove(&id);
        s.expanded_bodies.remove(&id);
        if s.toast_reply_focused_ids.remove(&id) {
            s.update_toast_keyboard_mode();
        }
        s.store.close_by_app_call(id)
    };
    state_rc.borrow().handle_removal_outcome(&outcome);
    schedule_persist_history(state_rc);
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
            state_rc.borrow().status_response(false, false)
        }
        IpcRequest::Show { output } => {
            DaemonState::show_center(state_rc, output.as_deref());
            state_rc.borrow().status_response(false, false)
        }
        IpcRequest::Hide => {
            state_rc.borrow_mut().hide_center();
            state_rc.borrow().status_response(false, false)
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
            state_rc.borrow().status_response(false, false)
        }
        IpcRequest::Clear { app, permanent } => {
            let outcome = {
                let mut s = state_rc.borrow_mut();
                if let Some(ref name) = app {
                    let outcome = if permanent {
                        s.store.clear_group_permanently(name)
                    } else {
                        s.store.archive_group(name, now_epoch_ms())
                    };
                    s.prune_stale_ui_state();
                    outcome
                } else {
                    s.clear_all_toast_timers();
                    s.expanded_bodies.clear();
                    if permanent {
                        s.store.clear_all_permanently()
                    } else {
                        s.store.archive_all(now_epoch_ms())
                    }
                }
            };
            state_rc.borrow().handle_removal_outcome(&outcome);
            schedule_persist_history(state_rc);
            sync_toast_window(state_rc);
            if state_rc.borrow().store.is_center_visible() {
                rebuild_center_feed(state_rc);
            }
            state_rc.borrow_mut().publish_state();
            state_rc.borrow().status_response(false, false)
        }
        IpcRequest::DismissToasts { app } => {
            let (dismissed_ids, outcome) = {
                let mut s = state_rc.borrow_mut();
                let (ids, outcome) = s.store.dismiss_toasts_to_center(
                    app.as_deref(),
                    CloseReason::Dismissed,
                    now_epoch_ms(),
                );
                for &id in &ids {
                    s.cancel_toast_timer(id);
                    s.toast_timers.remove(&id);
                }
                (ids, outcome)
            };
            let dismissed_count = dismissed_ids.len();
            if dismissed_count > 0 {
                state_rc.borrow().handle_removal_outcome(&outcome);
                sync_toast_window(state_rc);
                if let Some(display) = Display::default() {
                    display.flush();
                }
                if state_rc.borrow().store.is_center_visible() {
                    rebuild_center_feed(state_rc);
                }
                state_rc.borrow_mut().publish_state();
            }
            let mut resp = state_rc.borrow().status_response(false, false);
            resp.message = Some(dismissed_count.to_string());
            resp
        }
        IpcRequest::ArchiveList => state_rc.borrow().status_response(true, true),
        IpcRequest::ArchiveClear => {
            let removed = state_rc.borrow_mut().store.clear_archive();
            if !removed.is_empty() {
                remove_thumbnails_for_ids(&state_rc.borrow().paths, &removed);
            }
            if state_rc.borrow().store.is_center_visible() {
                rebuild_center_feed(state_rc);
            }
            state_rc.borrow_mut().publish_state();
            state_rc.borrow().status_response(false, false)
        }
        IpcRequest::ArchiveRestore { id } => {
            let restored = state_rc.borrow_mut().store.restore_from_archive(id);
            if restored {
                schedule_persist_history(state_rc);
                if state_rc.borrow().store.is_center_visible() {
                    rebuild_center_feed(state_rc);
                }
                state_rc.borrow_mut().publish_state();
                state_rc.borrow().status_response(false, false)
            } else {
                IpcResponse {
                    ok: false,
                    state: state_rc.borrow().store.state_snapshot(),
                    notifications: None,
                    message: Some(format!("archived notification {id} not found")),
                }
            }
        }
        IpcRequest::Undo => {
            undo_last_archive_action(state_rc);
            state_rc.borrow().status_response(false, false)
        }
        IpcRequest::Inhibit { id, reason } => {
            {
                let mut s = state_rc.borrow_mut();
                s.store
                    .inhibit(&id, reason.as_deref().unwrap_or(id.as_str()));
                s.sync_center_header_and_banners();
                s.publish_state();
            }
            state_rc.borrow().status_response(false, false)
        }
        IpcRequest::Uninhibit { id, all } => {
            {
                let mut s = state_rc.borrow_mut();
                s.store.uninhibit(&id, all);
                s.sync_center_header_and_banners();
                s.publish_state();
            }
            state_rc.borrow().status_response(false, false)
        }
        IpcRequest::ClearInhibitors => {
            {
                let mut s = state_rc.borrow_mut();
                s.store.clear_inhibitors();
                s.sync_center_header_and_banners();
                s.publish_state();
            }
            state_rc.borrow().status_response(false, false)
        }
        IpcRequest::Reload => {
            let outcome = {
                let mut s = state_rc.borrow_mut();
                let new_cfg = NotificationsConfig::load(&s.paths);
                s.config = new_cfg.clone();
                let outcome = s.store.update_config(new_cfg, now_epoch_ms());
                s.desktop_index = DesktopAppIndex::load_default(&s.paths.home);
                s.widget_hint = load_widget_anchor_hint(&s.paths);
                s.update_center_max_height();
                s.apply_anchors(true);
                if s.store.is_center_visible() {
                    s.update_backdrop_input_region(true);
                    s.publish_extruded_state(true, None);
                }
                s.sync_center_header_and_banners();
                s.publish_state();
                outcome
            };
            state_rc.borrow().handle_removal_outcome(&outcome);
            schedule_persist_history(state_rc);
            sync_toast_window(state_rc);
            state_rc.borrow().status_response(false, false)
        }
        IpcRequest::Status => state_rc.borrow().status_response(false, false),
        IpcRequest::List => state_rc.borrow().status_response(true, false),
        IpcRequest::Watch => unreachable!(),
        IpcRequest::Quit => {
            should_quit = true;
            state_rc.borrow().status_response(false, false)
        }
    };

    if let Ok(payload) = serde_json::to_string(&resp) {
        let _ = writeln!(stream, "{payload}");
        let _ = stream.flush();
    }

    if should_quit {
        state_rc.borrow_mut().flush_persist_history();
        gtk::main_quit();
    }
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
                // LiveStyle owns palette changes. Rebuild the feed only when
                // configuration, taskbar geometry or font and icon metrics change.
                let interesting = matches!(
                    name.as_str(),
                    "notifications.json" | "sfwbar.config" | "settings.ini"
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
                            let outcome = {
                                let mut s2 = rc2.borrow_mut();
                                s2.reload_timer = None;
                                let new_cfg = NotificationsConfig::load(&s2.paths);
                                s2.config = new_cfg.clone();
                                let outcome = s2.store.update_config(new_cfg, now_epoch_ms());
                                s2.widget_hint = load_widget_anchor_hint(&s2.paths);
                                s2.update_center_max_height();
                                s2.apply_anchors(true);
                                if s2.store.is_center_visible() {
                                    s2.update_backdrop_input_region(true);
                                }
                                s2.sync_center_header_and_banners();
                                s2.publish_state();
                                outcome
                            };
                            rc2.borrow().handle_removal_outcome(&outcome);
                            schedule_persist_history(&rc2);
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
    let (_socket_guard, listener) = kanso_ipc::bind_nonblocking(&paths.socket_path())
        .map_err(|e| format!("bind IPC socket: {e}"))?;
    gtk::init().map_err(|e| format!("failed to initialize GTK3: {e}"))?;

    let config = NotificationsConfig::load(&paths);
    let hints = load_taskbar_hints(&paths);
    let widget_hint = load_widget_anchor_hint(&paths);
    let anchor = resolve_anchor_geometry(&hints);
    let toast_anchor =
        resolve_toast_anchor_geometry(&hints, config.toast_corner, config.toast_margin_px);
    let provider = create_provider(&paths, &anchor);
    let desktop_index = DesktopAppIndex::load_default(&paths.home);

    // Hydrate persisted Active notifications (filtering 72h TTL & caps) and prune orphan thumbnails
    let mut store = NotificationStore::new(config.clone());
    if config.persist_history {
        let mut loaded = load_persisted_history(&paths);
        let mut icons_backfilled = false;
        for rec in &mut loaded {
            if rec.app_icon.trim().is_empty() {
                if let Some(meta) = desktop_index
                    .lookup(rec.hints.desktop_entry.as_deref(), &rec.app_name)
                    .or_else(|| {
                        desktop_index
                            .lookup(rec.hints.desktop_entry.as_deref(), &rec.display_app_name)
                    })
                {
                    if let Some(ref icon) = meta.icon {
                        if !icon.trim().is_empty() {
                            rec.app_icon = icon.clone();
                            icons_backfilled = true;
                        }
                    }
                }
            }
        }
        let had_empty_icons = loaded.iter().any(|r| r.app_icon.trim().is_empty());
        let pruned = store.hydrate_persisted(loaded, now_epoch_ms());
        let filled_by_hydrate = had_empty_icons
            && store
                .all_records_newest_first()
                .iter()
                .any(|r| !r.app_icon.trim().is_empty());
        prune_orphaned_thumbnails(&paths, &store.all_live_ids());
        if !pruned.is_empty() || icons_backfilled || filled_by_hydrate {
            let _ = save_persisted_history(&paths, &store, now_epoch_ms());
        }
    } else {
        prune_orphaned_thumbnails(&paths, &HashSet::new());
    }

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

    // 2. Notification Center window (Adaptive floating card)
    let center_window = Window::new(WindowType::Toplevel);
    ui::foundation::bind_window(&center_window);
    center_window.set_title("Notifications");
    center_window.set_decorated(false);
    center_window.set_resizable(false);
    center_window.set_skip_taskbar_hint(true);
    center_window.set_skip_pager_hint(true);
    center_window.set_app_paintable(true);
    center_window.set_size_request(config.center_width_px, -1);
    center_window.add_events(EventMask::LEAVE_NOTIFY_MASK);
    center_window
        .style_context()
        .add_class("kanso-notif-center-window");
    apply_rgba_visual(&center_window);

    if layer_shell::is_supported() {
        layer_shell::init_for_window(&center_window);
        layer_shell::set_namespace(&center_window, "kanso-notifications");
        layer_shell::apply_anchor_geometry(&center_window, &anchor);
        layer_shell::set_keyboard_mode(&center_window, KeyboardMode::None);
    }

    let center_frame = GtkBox::new(Orientation::Vertical, 0);
    center_frame.set_size_request(config.center_width_px, -1);
    center_frame
        .style_context()
        .add_class("kanso-notif-center-frame");
    let extrude_anim = ExtrudeAnimator::attach(&center_window, &center_frame);
    apply_extruded_classes(
        center_frame.upcast_ref(),
        &center_window,
        ExtrudeSeam::from(anchor.edge),
        anchor.is_extruded(),
        !anchor.is_extruded(),
    );

    // Sticky Single-Row Header (adapts cleanly between Active & Archive views)
    let header_bar = GtkBox::new(Orientation::Horizontal, 6);
    header_bar.style_context().add_class("kanso-notif-header");

    let center_back_btn = card_icon("go-previous-symbolic", "Back to Notifications", false);

    let center_title_lbl = Label::new(Some("Notifications"));
    center_title_lbl.set_halign(Align::Start);
    center_title_lbl.set_ellipsize(EllipsizeMode::End);
    center_title_lbl.style_context().add_class("kanso-heading");
    center_title_lbl
        .style_context()
        .add_class("kanso-notif-title");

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

    let center_dnd_btn = compact_action(Action::Quiet);
    center_dnd_btn
        .style_context()
        .add_class("kanso-notif-dnd-btn");
    let dnd_inner = GtkBox::new(Orientation::Horizontal, 5);
    dnd_inner.set_halign(Align::Center);
    let center_dnd_icon = Image::from_icon_name(
        Some("preferences-system-notifications-symbolic"),
        IconSize::Menu,
    );
    center_dnd_icon.set_pixel_size(14);
    let center_dnd_lbl = Label::new(Some("Mute"));
    center_dnd_lbl
        .style_context()
        .add_class("kanso-micro-strong");
    dnd_inner.pack_start(&center_dnd_icon, false, false, 0);
    dnd_inner.pack_start(&center_dnd_lbl, false, false, 0);
    center_dnd_btn.add(&dnd_inner);

    let center_clear_btn = compact_action(Action::Quiet);
    center_clear_btn.set_label("Clear All");
    let center_delete_all_btn = compact_action(Action::Destructive);
    center_delete_all_btn.set_label("Delete All");

    header_bar.pack_start(&center_back_btn, false, false, 0);
    header_bar.pack_start(&center_title_lbl, false, false, 0);
    header_bar.pack_start(&center_count_pill, false, false, 0);
    header_bar.pack_start(&header_spacer, true, true, 0);
    header_bar.pack_end(&center_delete_all_btn, false, false, 0);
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
    inhibit_label.set_halign(Align::Fill);
    inhibit_label.set_xalign(0.0);
    inhibit_label.set_hexpand(true);
    inhibit_label.set_max_width_chars(1);
    inhibit_label.set_ellipsize(EllipsizeMode::End);
    inhibit_label
        .style_context()
        .add_class("kanso-micro-medium");
    inhibit_label
        .style_context()
        .add_class("kanso-notif-inhibit-label");
    let inhibit_resume_btn = ui::button("Resume", Action::Quiet);
    inhibit_resume_btn.set_focus_on_click(false);
    inhibit_resume_btn.style_context().add_class("ku-compact");
    inhibit_banner.pack_start(&inhibit_icon, false, false, 0);
    inhibit_banner.pack_start(&inhibit_label, true, true, 0);
    inhibit_banner.pack_end(&inhibit_resume_btn, false, false, 0);

    // Inline Auto-Dismissing Undo Bar (discoverable Ctrl+Z after archiving cards / Clear All)
    let undo_bar = GtkBox::new(Orientation::Horizontal, 8);
    undo_bar.set_no_show_all(true);
    undo_bar.style_context().add_class("kanso-notif-undo-bar");
    let undo_label = Label::new(Some("Moved to Archive"));
    undo_label.set_halign(Align::Fill);
    undo_label.set_xalign(0.0);
    undo_label.set_hexpand(true);
    undo_label.set_max_width_chars(1);
    undo_label.set_ellipsize(EllipsizeMode::End);
    undo_label.style_context().add_class("kanso-micro-medium");
    undo_label
        .style_context()
        .add_class("kanso-notif-undo-label");
    let undo_btn = ui::button("Undo", Action::Quiet);
    undo_btn.set_focus_on_click(false);
    undo_btn.style_context().add_class("ku-compact");
    undo_bar.pack_start(&undo_label, true, true, 0);
    undo_bar.pack_end(&undo_btn, false, false, 0);

    // Scrollable Feed (Adaptive height only; width strictly locked to center_width_px)
    let scroll_inner_width = (config.center_width_px - 2).max(260);
    let center_scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    center_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    center_scroll.set_propagate_natural_width(false);
    center_scroll.set_min_content_width((scroll_inner_width - 14).max(246));
    center_scroll.set_max_content_width(scroll_inner_width);
    center_scroll.set_size_request(scroll_inner_width, -1);
    center_scroll.set_propagate_natural_height(false);
    center_scroll.set_max_content_height(640);
    ui::style_scroll(&center_scroll);
    center_scroll.set_hexpand(true);
    center_scroll.set_halign(Align::Fill);
    center_scroll
        .style_context()
        .add_class("kanso-notif-scroll");

    let center_feed = GtkBox::new(Orientation::Vertical, 8);
    center_feed.set_hexpand(true);
    center_feed.set_halign(Align::Fill);
    center_feed.style_context().add_class("kanso-notif-feed");
    center_scroll.add(&center_feed);

    // Calm Empty State (fills exact same fixed width as feed; only height adapts)
    let center_empty_host = GtkBox::new(Orientation::Vertical, 0);
    center_empty_host.set_hexpand(true);
    center_empty_host.set_halign(Align::Fill);

    let center_empty_box = GtkBox::new(Orientation::Vertical, 6);
    center_empty_box.set_hexpand(true);
    center_empty_box.set_halign(Align::Fill);
    center_empty_box.set_valign(Align::Center);
    center_empty_box
        .style_context()
        .add_class("kanso-notif-empty-box");
    let center_empty_icon = Image::from_icon_name(
        Some("preferences-system-notifications-symbolic"),
        IconSize::Dialog,
    );
    center_empty_icon.set_pixel_size(32);
    center_empty_icon.set_halign(Align::Center);
    center_empty_icon
        .style_context()
        .add_class("kanso-notif-empty-icon");
    let center_empty_title = Label::new(Some("You're all caught up"));
    center_empty_title.set_halign(Align::Center);
    center_empty_title
        .style_context()
        .add_class("kanso-body-strong");
    center_empty_title
        .style_context()
        .add_class("kanso-notif-empty-title");
    let center_empty_sub = Label::new(Some("No notifications right now."));
    center_empty_sub.set_halign(Align::Fill);
    center_empty_sub.set_xalign(0.5);
    center_empty_sub.set_justify(gtk::Justification::Center);
    center_empty_sub.set_line_wrap(true);
    center_empty_sub.set_max_width_chars(1);
    center_empty_sub.style_context().add_class("kanso-caption");
    center_empty_sub
        .style_context()
        .add_class("kanso-notif-empty-sub");
    center_empty_box.pack_start(&center_empty_icon, false, false, 0);
    center_empty_box.pack_start(&center_empty_title, false, false, 2);
    center_empty_box.pack_start(&center_empty_sub, false, false, 0);
    center_empty_host.pack_start(&center_empty_box, true, true, 0);

    // Persistent Bottom Footer (identical 3-zone structure across Active & Archive views)
    let center_footer_sep = Separator::new(Orientation::Horizontal);
    center_footer_sep
        .style_context()
        .add_class("kanso-notif-divider");

    let center_footer = GtkBox::new(Orientation::Horizontal, 0);
    center_footer.set_hexpand(true);
    center_footer.set_halign(Align::Fill);
    center_footer
        .style_context()
        .add_class("kanso-notif-footer");

    let center_archive_btn = compact_action(Action::Quiet);
    center_archive_btn.set_halign(Align::End);
    let archive_inner = GtkBox::new(Orientation::Horizontal, 6);
    archive_inner.set_halign(Align::Center);
    let archive_icon = Image::from_icon_name(Some("document-open-recent-symbolic"), IconSize::Menu);
    archive_icon.set_pixel_size(14);
    let archive_lbl = Label::new(Some("Archived"));
    archive_lbl.style_context().add_class("kanso-micro-strong");
    let center_archive_count_lbl = Label::new(Some("0"));
    center_archive_count_lbl
        .style_context()
        .add_class("kanso-micro-strong");
    center_archive_count_lbl
        .style_context()
        .add_class("kanso-notif-archive-pill");
    archive_inner.pack_start(&archive_icon, false, false, 0);
    archive_inner.pack_start(&archive_lbl, false, false, 0);
    archive_inner.pack_start(&center_archive_count_lbl, false, false, 0);
    center_archive_btn.add(&archive_inner);

    let center_footer_archive_row = GtkBox::new(Orientation::Horizontal, 8);
    center_footer_archive_row.set_hexpand(true);
    center_footer_archive_row.set_halign(Align::Fill);
    let footer_note = Label::new(Some("Archive gets cleared on log out"));
    footer_note.set_halign(Align::Fill);
    footer_note.set_xalign(0.0);
    footer_note.set_hexpand(true);
    footer_note.set_max_width_chars(1);
    footer_note.set_ellipsize(EllipsizeMode::End);
    footer_note.style_context().add_class("kanso-micro");
    footer_note
        .style_context()
        .add_class("kanso-notif-footer-note");
    let center_footer_back_btn = compact_action(Action::Quiet);
    let back_footer_inner = GtkBox::new(Orientation::Horizontal, 5);
    let back_footer_icon = Image::from_icon_name(Some("go-previous-symbolic"), IconSize::Menu);
    back_footer_icon.set_pixel_size(13);
    let back_footer_lbl = Label::new(Some("Notifications"));
    back_footer_lbl
        .style_context()
        .add_class("kanso-micro-strong");
    back_footer_inner.pack_start(&back_footer_icon, false, false, 0);
    back_footer_inner.pack_start(&back_footer_lbl, false, false, 0);
    center_footer_back_btn.add(&back_footer_inner);
    center_footer_archive_row.pack_start(&footer_note, true, true, 0);
    center_footer_archive_row.pack_end(&center_footer_back_btn, false, false, 0);

    center_footer.pack_end(&center_archive_btn, false, false, 0);
    center_footer.pack_start(&center_footer_archive_row, true, true, 0);

    center_frame.pack_start(&header_bar, false, false, 0);
    center_frame.pack_start(&header_sep, false, false, 0);
    center_frame.pack_start(&inhibit_banner, false, false, 0);
    center_frame.pack_start(&center_scroll, true, true, 0);
    center_frame.pack_start(&center_empty_host, true, true, 0);
    center_frame.pack_start(&undo_bar, false, false, 0);
    center_frame.pack_start(&center_footer_sep, false, false, 0);
    center_frame.pack_start(&center_footer, false, false, 0);

    // Wrap center_frame in a GtkOverlay so hover tooltips render strictly inside the window
    // bounds (pass-through, never creating an xdg_popup that could slip underneath sfwbar).
    let center_overlay = Overlay::new();
    center_overlay.add(&center_frame);

    let center_tooltip_lbl = Label::new(None);
    center_tooltip_lbl.set_halign(Align::Start);
    center_tooltip_lbl.set_valign(Align::Start);
    center_tooltip_lbl.set_no_show_all(true);
    center_tooltip_lbl
        .style_context()
        .add_class("kanso-micro-medium");
    center_tooltip_lbl
        .style_context()
        .add_class("kanso-notif-tooltip");
    center_overlay.add_overlay(&center_tooltip_lbl);
    center_overlay.set_overlay_pass_through(&center_tooltip_lbl, true);

    center_window.add(&center_overlay);

    // 3. Floating Toast Stack Window (`Layer::Overlay`)
    let toast_window = Window::new(WindowType::Toplevel);
    ui::foundation::bind_window(&toast_window);
    toast_window.set_title("Kanso Notifications Toasts");
    toast_window.set_decorated(false);
    toast_window.set_resizable(false);
    toast_window.set_skip_taskbar_hint(true);
    toast_window.set_skip_pager_hint(true);
    toast_window.set_app_paintable(true);
    toast_window.set_size_request(config.toast_width_px, -1);
    toast_window.add_events(
        EventMask::ENTER_NOTIFY_MASK | EventMask::LEAVE_NOTIFY_MASK | EventMask::FOCUS_CHANGE_MASK,
    );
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

    let toast_overlay = Overlay::new();
    toast_overlay.add(&toast_stack_box);

    let toast_tooltip_lbl = Label::new(None);
    toast_tooltip_lbl.set_halign(Align::Start);
    toast_tooltip_lbl.set_valign(Align::Start);
    toast_tooltip_lbl.set_no_show_all(true);
    toast_tooltip_lbl
        .style_context()
        .add_class("kanso-micro-medium");
    toast_tooltip_lbl
        .style_context()
        .add_class("kanso-notif-tooltip");
    toast_overlay.add_overlay(&toast_tooltip_lbl);
    toast_overlay.set_overlay_pass_through(&toast_tooltip_lbl, true);

    toast_window.add(&toast_overlay);

    let state = Rc::new(RefCell::new(DaemonState {
        paths: paths.clone(),
        config,
        desktop_index,
        store,
        bus: None,
        taskbar_hints: hints,
        anchor,
        toast_anchor,
        widget_hint,
        provider,
        last_center_output: None,
        focused_output: None,
        last_backdrop_input_shape: None,
        center_scroll_max_h: 640,
        height_anim_id: None,
        backdrop: backdrop.clone(),
        center_window: center_window.clone(),
        toast_window: toast_window.clone(),
        view_mode: CenterViewMode::Active,
        center_frame,
        center_tooltip_lbl,
        tooltip_timer: None,
        center_back_btn: center_back_btn.clone(),
        center_title_lbl,
        center_count_pill,
        center_archive_btn: center_archive_btn.clone(),
        center_archive_count_lbl,
        center_footer_sep,
        center_footer,
        center_footer_archive_row,
        center_dnd_btn: center_dnd_btn.clone(),
        center_dnd_icon,
        center_dnd_lbl,
        center_clear_btn: center_clear_btn.clone(),
        center_delete_all_btn: center_delete_all_btn.clone(),
        inhibit_banner,
        inhibit_label,
        inhibit_resume_btn: inhibit_resume_btn.clone(),
        undo_bar,
        undo_label,
        undo_bar_timer: None,
        center_scroll,
        center_feed,
        center_empty_host,
        center_empty_icon,
        center_empty_title,
        center_empty_sub,
        expanded_bodies: HashSet::new(),
        session_new_ids: HashSet::new(),
        feed_entries: Vec::new(),
        nav_items: Vec::new(),
        nav_cards: Vec::new(),
        live_time_labels: Vec::new(),
        selected_nav: None,
        center_tick_timer: None,
        toast_stack_box: toast_stack_box.clone(),
        toast_tooltip_lbl,
        toast_tooltip_timer: None,
        toast_hover_guard_timer: None,
        in_toast_hover_guard: false,
        toast_timers: HashMap::new(),
        toast_cards: HashMap::new(),
        toast_reply_focused_ids: HashSet::new(),
        watchers: Vec::new(),
        last_published_state: None,
        last_extruded_state: None,
        extrude_anim,
        self_weak: Weak::new(),
        persist_timer: None,
        reload_timer: None,
        _monitors: Vec::new(),
        _wayfire_src: None,
    }));

    state.borrow_mut().self_weak = Rc::downgrade(&state);

    // Wire Center header, footer, and navigation buttons + strictly in-window hover tooltips
    attach_center_tooltip(&state, &center_back_btn, |_| {
        Some("Back to Notifications (Esc)".to_string())
    });
    attach_center_tooltip(&state, &center_footer_back_btn, |_| {
        Some("Back to Notifications (Esc)".to_string())
    });
    attach_center_tooltip(&state, &center_dnd_btn, |s| {
        Some(if s.store.is_dnd() {
            "Unmute notifications (D)".to_string()
        } else {
            "Mute notifications (D)".to_string()
        })
    });
    attach_center_tooltip(&state, &center_clear_btn, |_| {
        Some("Archive all notifications".to_string())
    });
    attach_center_tooltip(&state, &center_delete_all_btn, |_| {
        Some("Delete all archived".to_string())
    });
    attach_center_tooltip(&state, &center_archive_btn, |s| {
        let count = s.store.archive_len();
        Some(if count > 0 {
            format!("{count} dismissed this session (Tab / A)")
        } else {
            "Session Archive (Tab / A)".to_string()
        })
    });
    {
        let rc = state.clone();
        center_archive_btn.connect_clicked(move |_| {
            {
                let mut s = rc.borrow_mut();
                s.view_mode = CenterViewMode::Archive;
                s.selected_nav = None;
                s.hide_undo_bar();
            }
            rebuild_center_feed(&rc);
        });
    }
    {
        let rc = state.clone();
        center_back_btn.connect_clicked(move |_| {
            {
                let mut s = rc.borrow_mut();
                s.view_mode = CenterViewMode::Active;
                s.selected_nav = None;
            }
            rebuild_center_feed(&rc);
        });
    }
    {
        let rc = state.clone();
        center_footer_back_btn.connect_clicked(move |_| {
            {
                let mut s = rc.borrow_mut();
                s.view_mode = CenterViewMode::Active;
                s.selected_nav = None;
            }
            rebuild_center_feed(&rc);
        });
    }
    {
        let rc = state.clone();
        undo_btn.connect_clicked(move |_| {
            undo_last_archive_action(&rc);
        });
    }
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
        center_clear_btn.connect_clicked(move |_| {
            let outcome = {
                let mut s = rc.borrow_mut();
                s.clear_all_toast_timers();
                s.expanded_bodies.clear();
                s.store.archive_all(now_epoch_ms())
            };
            rc.borrow().handle_removal_outcome(&outcome);
            schedule_persist_history(&rc);
            show_undo_bar(&rc, outcome.archived_count);
            rebuild_center_feed(&rc);
            rc.borrow_mut().publish_state();
        });
    }
    {
        let rc = state.clone();
        center_delete_all_btn.connect_clicked(move |_| {
            let removed = rc.borrow_mut().store.clear_archive();
            if !removed.is_empty() {
                remove_thumbnails_for_ids(&rc.borrow().paths, &removed);
            }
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

    // Click-outside backdrop dismissal & re-entrancy-safe size-allocate hooks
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
        center_window.connect_size_allocate(move |_, alloc| {
            if let Ok(mut s) = rc.try_borrow_mut() {
                if s.store.is_center_visible() {
                    s.apply_anchors(false);
                    s.update_backdrop_input_region(false);
                    let w = alloc.width().max(s.config.center_width_px);
                    let h = alloc.height().max(1);
                    s.publish_extruded_state(true, Some((w, h)));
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
    {
        let rc = state.clone();
        toast_window.connect_leave_notify_event(move |win, ev| {
            let (px, py) = ev.position();
            if toast_window_pointer_pos(win).is_none()
                || should_treat_leave_as_exit(
                    ev.detail(),
                    px,
                    py,
                    win.allocated_width(),
                    win.allocated_height(),
                )
            {
                clear_all_toast_hover(&rc);
            }
            glib::Propagation::Proceed
        });
    }
    {
        let rc = state.clone();
        toast_window.connect_hide(move |_| {
            clear_all_toast_hover(&rc);
            clear_all_toast_typing(&rc);
        });
    }
    {
        let rc = state.clone();
        toast_window.connect_unmap(move |_| {
            clear_all_toast_hover(&rc);
            clear_all_toast_typing(&rc);
        });
    }
    {
        let rc = state.clone();
        toast_window.connect_focus_out_event(move |_, _| {
            clear_all_toast_typing(&rc);
            glib::Propagation::Proceed
        });
    }
    {
        let rc = state.clone();
        center_window.connect_leave_notify_event(move |win, ev| {
            let (px, py) = ev.position();
            if window_gdk_pointer_pos(win).is_none()
                || should_treat_leave_as_exit(
                    ev.detail(),
                    px,
                    py,
                    win.allocated_width(),
                    win.allocated_height(),
                )
            {
                if let Ok(s) = rc.try_borrow() {
                    s.clear_center_cards_hover();
                }
            }
            glib::Propagation::Proceed
        });
    }
    {
        let rc = state.clone();
        center_window.connect_hide(move |_| {
            if let Ok(s) = rc.try_borrow() {
                s.clear_center_cards_hover();
            }
        });
    }
    {
        let rc = state.clone();
        center_window.connect_unmap(move |_| {
            if let Ok(s) = rc.try_borrow() {
                s.clear_center_cards_hover();
            }
        });
    }

    // Center keyboard navigation (Active & Archive + Ctrl+Z Undo + Tab/A view switch)
    {
        let rc = state.clone();
        center_window.connect_key_press_event(move |win, ev| {
            use gtk::gdk::keys::constants as keys;
            use gtk::gdk::ModifierType;

            let focus_is_entry = win.focused_widget().is_some_and(|w| w.is::<Entry>());
            if focus_is_entry {
                return glib::Propagation::Proceed;
            }

            let key = ev.keyval();
            let mods = ev.state();
            if key == keys::Escape {
                let in_archive = rc.borrow().view_mode == CenterViewMode::Archive;
                if in_archive {
                    {
                        let mut s = rc.borrow_mut();
                        s.view_mode = CenterViewMode::Active;
                        s.selected_nav = None;
                    }
                    rebuild_center_feed(&rc);
                } else {
                    rc.borrow_mut().hide_center();
                }
                return glib::Propagation::Stop;
            }
            if (key == keys::z || key == keys::Z) && mods.contains(ModifierType::CONTROL_MASK) {
                undo_last_archive_action(&rc);
                return glib::Propagation::Stop;
            }
            if (key == keys::Tab || key == keys::a) && !mods.contains(ModifierType::CONTROL_MASK) {
                let archive_enabled = rc.borrow().config.archive_enabled;
                if archive_enabled {
                    {
                        let mut s = rc.borrow_mut();
                        s.view_mode = match s.view_mode {
                            CenterViewMode::Active => {
                                s.hide_undo_bar();
                                CenterViewMode::Archive
                            }
                            CenterViewMode::Archive => CenterViewMode::Active,
                        };
                        s.selected_nav = None;
                    }
                    rebuild_center_feed(&rc);
                    return glib::Propagation::Stop;
                }
            }
            if key == keys::Down || key == keys::j {
                let mut s = rc.borrow_mut();
                let len = s.nav_items.len();
                if len > 0 {
                    let next = match s.selected_nav {
                        None => 0,
                        Some(i) => (i + 1) % len,
                    };
                    s.update_selected_nav_in_place(Some(next));
                }
                return glib::Propagation::Stop;
            }
            if key == keys::Up || key == keys::k {
                let mut s = rc.borrow_mut();
                let len = s.nav_items.len();
                if len > 0 {
                    let next = match s.selected_nav {
                        None | Some(0) => len - 1,
                        Some(i) => i - 1,
                    };
                    s.update_selected_nav_in_place(Some(next));
                }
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
                            let (has_def, is_restored) =
                                rc.borrow().store.get(id).map_or((false, false), |r| {
                                    (
                                        r.has_default_action && !r.restored_from_disk,
                                        r.restored_from_disk,
                                    )
                                });
                            if has_def {
                                invoke_notification_action(&rc, id, DEFAULT_ACTION_KEY, false);
                            } else if is_restored {
                                activate_restored_notification_app(&rc, id);
                            }
                        }
                        CenterNavItem::GroupHeader { group_key }
                        | CenterNavItem::GroupToggle { group_key } => {
                            toggle_group_in_place(&rc, &group_key);
                        }
                        CenterNavItem::Archived(id) => {
                            restore_archived_card(&rc, id);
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
                        CenterNavItem::Single(id) => archive_notification_card(&rc, id),
                        CenterNavItem::GroupHeader { group_key } => {
                            archive_group_cards(&rc, &group_key);
                        }
                        CenterNavItem::GroupToggle { .. } => {}
                        CenterNavItem::Archived(id) => delete_archived_card(&rc, id),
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
                let in_archive = rc.borrow().view_mode == CenterViewMode::Archive;
                if in_archive {
                    let removed = rc.borrow_mut().store.clear_archive();
                    if !removed.is_empty() {
                        remove_thumbnails_for_ids(&rc.borrow().paths, &removed);
                    }
                } else {
                    let outcome = {
                        let mut s = rc.borrow_mut();
                        s.clear_all_toast_timers();
                        s.expanded_bodies.clear();
                        s.store.archive_all(now_epoch_ms())
                    };
                    rc.borrow().handle_removal_outcome(&outcome);
                    schedule_persist_history(&rc);
                    show_undo_bar(&rc, outcome.archived_count);
                }
                rebuild_center_feed(&rc);
                rc.borrow_mut().publish_state();
                return glib::Propagation::Stop;
            }

            glib::Propagation::Proceed
        });
    }

    // Start D-Bus org.freedesktop.Notifications server
    let bus = {
        let rc_notify = state.clone();
        let rc_close = state.clone();
        let rc_live = Rc::downgrade(&state);
        Rc::new(NotificationBus::start(
            move |incoming| handle_incoming_notification(&rc_notify, incoming),
            move |id| handle_close_notification_call(&rc_close, id),
            move |id| {
                // Fall back to keeping the sender if the state is busy (re-entrant call).
                rc_live.upgrade().is_some_and(|rc| match rc.try_borrow() {
                    Ok(s) => s.store.get(id).is_some(),
                    Err(_) => true,
                })
            },
        ))
    };
    state.borrow_mut().bus = Some(bus);

    // Start event-driven Wayfire IPC monitor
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

    // Watch Unix IPC socket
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

    // Publish initial hydrated state immediately for sfwbar (so unread restored items show bell dot!)
    state.borrow_mut().publish_state();

    if show_on_start {
        let rc = state.clone();
        glib::idle_add_local_once(move || {
            DaemonState::show_center(&rc, None);
        });
    }

    let shutdown_flag = Rc::new(Cell::new(false));
    let _sigterm = glib::unix_signal_add_local(libc::SIGTERM, {
        let flag = shutdown_flag.clone();
        let rc = state.clone();
        move || {
            if !flag.replace(true) {
                rc.borrow_mut().flush_persist_history();
                gtk::main_quit();
            }
            glib::ControlFlow::Break
        }
    });
    let _sigint = glib::unix_signal_add_local(libc::SIGINT, {
        let flag = shutdown_flag.clone();
        let rc = state.clone();
        move || {
            if !flag.replace(true) {
                rc.borrow_mut().flush_persist_history();
                gtk::main_quit();
            }
            glib::ControlFlow::Break
        }
    });

    gtk::main();

    // Final synchronous flush of Active history on exit (Session Archive is dropped cleanly!)
    state.borrow_mut().hide_center_immediately();
    state.borrow_mut().flush_persist_history();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn toast_controls_keep_focus_outside_actions_until_reply() {
        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let paths = KansoNotificationPaths::new(None);
        let _style = create_provider(
            &paths,
            &resolve_anchor_geometry(&load_taskbar_hints(&paths)),
        );
        for role in [Action::Quiet, Action::Destructive, Action::Secondary] {
            let action = compact_action(role);
            action.set_label("Test");
            action.show_all();
            assert!(action.style_context().has_class("ku-compact"));
            assert_eq!(action.preferred_height().0, 30);
        }
        for toast in [true, false] {
            let close = card_icon("window-close-symbolic", "Dismiss", toast);
            let action = card_action("Open", toast);
            let (entry, send) = reply_controls("Reply", toast);
            assert!(entry.style_context().has_class("ku-entry") && entry.can_focus());
            assert!(send.style_context().has_class("ku-primary"));
            assert!(action.style_context().has_class("ku-secondary"));
            assert!(close.tooltip_text().is_none());
            for button in [close, action, send] {
                assert_eq!(button.can_focus(), !toast);
                assert!(button.style_context().has_class("ku-pointer"));
            }
        }

        // Standard 14px non-overlay scrollbar stays inside the locked center width.
        let center_w = 380;
        let scroll_inner = center_w - 2;
        let scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(PolicyType::Never, PolicyType::Always);
        scroll.set_propagate_natural_width(false);
        scroll.set_min_content_width(scroll_inner - 14);
        scroll.set_max_content_width(scroll_inner);
        scroll.set_size_request(scroll_inner, 120);
        ui::style_scroll(&scroll);
        scroll.style_context().add_class("kanso-notif-scroll");
        let feed = GtkBox::new(Orientation::Vertical, 8);
        feed.style_context().add_class("kanso-notif-feed");
        feed.style_context().add_class("scrolling");
        for i in 0..10 {
            feed.add(&Label::new(Some(&format!("Notification {i}"))));
        }
        scroll.add(&feed);
        let host = gtk::OffscreenWindow::new();
        host.set_default_size(scroll_inner, 120);
        host.add(&scroll);
        host.show_all();
        host.check_resize();
        assert!(!scroll.is_overlay_scrolling());
        assert!(scroll.style_context().has_class("ku-scroll"));
        let vbar = scroll.vscrollbar().unwrap();
        assert!(vbar.style_context().has_class("ku-scrollbar-drag"));
        assert_eq!(vbar.allocated_width(), 14);
        assert_eq!(scroll.allocated_width(), scroll_inner);
        host.hide();
    }

    #[test]
    fn xdg_open_args_never_pass_double_dash() {
        for uri in [
            "https://example.com/path?q=1",
            "  http://example.com  ",
            "mailto:user@example.com",
        ] {
            let args = xdg_open_args(uri).expect("safe uri must be accepted");
            assert_eq!(args, vec![uri.trim()]);
            assert!(!args.contains(&"--"), "xdg-open rejects `--`: {args:?}");
        }
    }

    #[test]
    fn xdg_open_args_refuse_option_like_or_empty_uris() {
        assert_eq!(xdg_open_args(""), None);
        assert_eq!(xdg_open_args("   "), None);
        assert_eq!(xdg_open_args("--"), None);
        assert_eq!(xdg_open_args("-x"), None);
        assert_eq!(xdg_open_args("  --help"), None);
        assert_eq!(xdg_open_args("https://a\0b"), None);
    }

    #[test]
    fn gtk_launch_args_keep_double_dash_separator() {
        assert_eq!(
            gtk_launch_args("org.example.App.desktop"),
            Some(vec!["--", "org.example.App"])
        );
        assert_eq!(gtk_launch_args("-evil"), None);
        assert_eq!(gtk_launch_args("../x"), None);
    }

    #[test]
    fn bounded_preview_size_preserves_aspect_without_upscaling() {
        assert_eq!(bounded_preview_size(1600, 400, 512), (512, 128));
        assert_eq!(bounded_preview_size(400, 1600, 512), (128, 512));
        assert_eq!(bounded_preview_size(2048, 2048, 512), (512, 512));
        assert_eq!(bounded_preview_size(1920, 1080, 512), (512, 288));
        // Small images (including 44px avatars and exactly-512 images) stay unchanged.
        assert_eq!(bounded_preview_size(44, 44, 512), (44, 44));
        assert_eq!(bounded_preview_size(300, 120, 512), (300, 120));
        assert_eq!(bounded_preview_size(512, 512, 512), (512, 512));
        // Extreme aspect ratios never collapse to zero.
        assert_eq!(bounded_preview_size(100_000, 10, 512), (512, 1));
        assert_eq!(bounded_preview_size(0, 0, 512), (1, 1));
    }

    #[test]
    fn bounded_wide_preview_still_qualifies_as_wide() {
        let (w, h) = bounded_preview_size(1600, 400, MAX_NOTIFICATION_PIXBUF_DIM);
        let pb = Pixbuf::new(Colorspace::Rgb, true, 8, w, h).expect("pixbuf alloc");
        assert!(is_wide_preview_pixbuf(&pb));
    }

    #[test]
    fn leave_exit_handles_inferior_child_vs_outside_bounds() {
        // Crossing into an interior child widget keeps hover active.
        assert!(!should_treat_leave_as_exit(
            NotifyType::Inferior,
            120.0,
            80.0,
            360,
            191
        ));
        // Any non-Inferior crossing (Ancestor, Virtual, Nonlinear, NonlinearVirtual) exits.
        assert!(should_treat_leave_as_exit(
            NotifyType::Nonlinear,
            120.0,
            80.0,
            360,
            191
        ));
        assert!(should_treat_leave_as_exit(
            NotifyType::NonlinearVirtual,
            120.0,
            80.0,
            360,
            191
        ));
        // Even if Wayland reports Inferior, coordinates outside the widget rect force exit.
        assert!(should_treat_leave_as_exit(
            NotifyType::Inferior,
            -1.0,
            80.0,
            360,
            191
        ));
        assert!(should_treat_leave_as_exit(
            NotifyType::Inferior,
            360.0,
            80.0,
            360,
            191
        ));
        assert!(should_treat_leave_as_exit(
            NotifyType::Inferior,
            120.0,
            191.0,
            360,
            191
        ));
    }

    #[test]
    fn paused_remaining_ms_never_drains_timed_toast_to_sticky_zero() {
        assert_eq!(compute_paused_remaining_ms(0, 5000), 0);
        assert_eq!(compute_paused_remaining_ms(5000, 1200), 3800);
        assert_eq!(compute_paused_remaining_ms(5000, 5000), 1);
        assert_eq!(compute_paused_remaining_ms(5000, 99_999), 1);
    }

    #[test]
    fn toast_expiry_fraction_tracks_countdown_and_pause() {
        // Sticky toasts (total_ms == 0 or remaining_ms == 0) have no expiry ring.
        assert_eq!(compute_toast_expiry_fraction(0, 0, 0, false), None);
        assert_eq!(compute_toast_expiry_fraction(6000, 0, 0, false), None);

        // Fresh 6s toast drains linearly and clamps cleanly to [0.0, 1.0].
        assert_eq!(
            compute_toast_expiry_fraction(6000, 6000, 0, false),
            Some(1.0)
        );
        assert_eq!(
            compute_toast_expiry_fraction(6000, 6000, 1500, false),
            Some(0.75)
        );
        assert_eq!(
            compute_toast_expiry_fraction(6000, 6000, 6000, false),
            Some(0.0)
        );
        assert_eq!(
            compute_toast_expiry_fraction(6000, 6000, 9000, false),
            Some(0.0)
        );

        // Paused toast freezes at remaining_ms / total_ms regardless of elapsed time.
        assert_eq!(
            compute_toast_expiry_fraction(6000, 3000, 2500, true),
            Some(0.5)
        );
    }

    #[test]
    fn resumed_toast_timer_resets_to_full_duration() {
        assert_eq!(compute_resumed_toast_timeout_ms(0, 0), None);
        assert_eq!(compute_resumed_toast_timeout_ms(6000, 0), None);
        assert_eq!(compute_resumed_toast_timeout_ms(6000, 1), Some(6000));
        assert_eq!(compute_resumed_toast_timeout_ms(6000, 4200), Some(6000));
        assert_eq!(compute_resumed_toast_timeout_ms(4000, 500), Some(4000));
    }

    #[test]
    fn stale_hovered_toasts_detected_when_pointer_leaves_window_or_card() {
        let mut rects = HashMap::new();
        rects.insert(48, (0, 0, 360, 191));
        rects.insert(49, (0, 199, 360, 110));

        // Pointer left the toast_window completely -> every hovered toast is stale.
        assert_eq!(
            stale_hovered_toast_ids(&[48, 49], None, &rects),
            vec![48, 49]
        );

        // Pointer is over card 48 -> 48 stays hovered, 49 is stale.
        assert_eq!(
            stale_hovered_toast_ids(&[48, 49], Some((180.0, 90.0)), &rects),
            vec![49]
        );

        // Pointer is in the 8px gap between cards -> both are stale.
        assert_eq!(
            stale_hovered_toast_ids(&[48, 49], Some((180.0, 195.0)), &rects),
            vec![48, 49]
        );

        // Missing/unmapped card rect is treated as stale.
        assert_eq!(
            stale_hovered_toast_ids(&[50], Some((180.0, 90.0)), &rects),
            vec![50]
        );
    }
}
