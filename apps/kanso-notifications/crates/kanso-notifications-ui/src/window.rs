use crate::activation::mint_activation_token;
use crate::dbus::NotificationBus;
use crate::extrude::{apply_extruded_classes, ExtrudeAnimator, ExtrudeSeam};
use crate::layer_shell::{self, Edge, KeyboardMode};
use crate::style::{create_provider, reload_provider};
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
    ScrolledWindow, StateFlags, Widget, Window, WindowType,
};
use kanso_notifications_core::config::NotificationsConfig;
use kanso_notifications_core::desktop::DesktopAppIndex;
use kanso_notifications_core::history::{
    load_persisted_history, prune_orphaned_thumbnails, remove_thumbnails_for_ids,
    save_persisted_history,
};
use kanso_notifications_core::ipc::{send_sibling_hide, DndCommand, IpcRequest, IpcResponse};
use kanso_notifications_core::model::{
    compact_relative_time, format_relative_time, CloseReason, IncomingNotification,
    NotificationImage, NotificationRecord, NotificationStore, RawImageData, RemovalOutcome,
    StateSnapshot, Urgency, DEFAULT_ACTION_KEY,
};
use kanso_notifications_core::paths::KansoNotificationPaths;
use kanso_notifications_core::taskbar::{
    load_taskbar_hints, load_widget_anchor_hint, resolve_aligned_anchor_geometry,
    resolve_anchor_geometry, resolve_toast_anchor_geometry, AnchorGeometry, ExtrudedSurfaceState,
    SurfaceRect, TaskbarEdge, TaskbarHints, ToastAnchorGeometry, WidgetAnchorHint,
};
use kanso_notifications_core::wayfire::{query_layer_surface_cursor_pos, watch_focus};
use kanso_ui::{self as ui, Action, Toggle};
use kanso_wayfire_ipc::{State, Update};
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
const GROUP_CHILD_INDENT_PX: i32 = ui::GAP;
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

struct BuiltCard {
    outer: GtkBox,
    event_box: EventBox,
    card: GtkBox,
    expand_btn: Option<Button>,
    reply_entry: Option<Entry>,
    time_tracker: Option<CardTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusTarget {
    KeepOrBest,
    FeedOrFallback,
    AfterClearActive,
    AfterClearArchive,
    AfterUndoHide,
    AfterInhibitResume,
    ExpandButton(u32),
    AfterViewSwitch,
}

struct GroupChildCard {
    id: u32,
    mark_widget: Widget,
    focus_widget: Widget,
    card: GtkBox,
    expand_btn: Option<Button>,
    reply_entry: Option<Entry>,
}

enum FeedEntry {
    Single {
        item: CenterNavItem,
        mark_widget: Widget,
        focus_widget: Widget,
        card: GtkBox,
        expand_btn: Option<Button>,
        reply_entry: Option<Entry>,
    },
    Group {
        group_key: String,
        display_app_name: String,
        total_count: usize,
        more_count: usize,
        header_mark: Widget,
        header_focus: Widget,
        header_card: GtkBox,
        header_chevron: Image,
        first_id: u32,
        first_mark: Widget,
        first_focus: Widget,
        first_card: GtkBox,
        first_expand_btn: Option<Button>,
        first_reply_entry: Option<Entry>,
        rest_revealer: Revealer,
        rest_box: GtkBox,
        rest_ids: Vec<u32>,
        rest_populated: bool,
        rest_items: Vec<GroupChildCard>,
        toggle_btn: Button,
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
    last_backdrop_input_shape: Option<(i32, i32, SurfaceRect)>,
    last_toast_input_shape: Option<Vec<(i32, i32, i32, i32)>>,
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
    center_footer: GtkBox,
    center_footer_archive_row: GtkBox,
    center_archive_note: Label,
    center_footer_back_btn: Button,
    center_dnd_toggle: Toggle,
    suppress_dnd_toggle: Rc<Cell<bool>>,
    center_clear_btn: Button,
    center_delete_all_btn: Button,
    inhibit_banner: GtkBox,
    inhibit_label: Label,
    inhibit_resume_btn: Button,
    undo_bar: GtkBox,
    undo_label: Label,
    undo_btn: Button,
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
    built_new_ids: HashSet<u32>,
    built_view_mode: CenterViewMode,
    built_archive_enabled: bool,
    built_center_width_px: i32,
    feed_dirty: bool,
    warm_feed_idle: Option<glib::SourceId>,
    image_cache: ImageCache,
    feed_entries: Vec<FeedEntry>,
    nav_items: Vec<CenterNavItem>,
    nav_cards: Vec<Option<GtkBox>>,
    nav_focus_widgets: Vec<Widget>,
    nav_mark_widgets: Vec<Widget>,
    nav_reply_entries: Vec<Option<Entry>>,
    pending_focus_expand_id: Option<u32>,
    live_time_labels: Vec<CardTime>,
    selected_nav: Option<usize>,
    center_tick_timer: Option<glib::SourceId>,

    // Toast stack state
    toast_stack_box: GtkBox,
    toast_tooltip_lbl: Label,
    toast_tooltip_timer: Option<glib::SourceId>,
    toast_hover_guard_timer: Option<glib::SourceId>,
    in_toast_hover_guard: bool,
    cursor_query_pending: bool,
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

fn animations_enabled(widget: &impl WidgetExt) -> bool {
    widget
        .settings()
        .or_else(gtk::Settings::default)
        .is_none_or(|s| s.is_gtk_enable_animations())
}

/// Keep the overlay tooltip in this layer surface, including when a toast
/// overlaps the taskbar. The shared icon still supplies its accessible name.
fn card_icon(symbol: &str, description: &str, toast: bool) -> Button {
    let (button, image) = ui::icon_button_with_image(symbol, description);
    image.set_pixel_size(14);
    button.set_tooltip_text(None);
    button.set_focus_on_click(false);
    button.set_can_focus(!toast);
    button.style_context().add_class("ku-compact");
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
    if let Some(accessible) = button.accessible() {
        accessible.set_name(text);
    }
    let label = ui::label(text, "kanso-body-medium");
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
    send.set_sensitive(false);
    let send_clone = send.clone();
    entry.connect_changed(move |e| {
        send_clone.set_sensitive(!e.text().trim().is_empty());
    });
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

fn is_motion_event_inside_widget(w: &EventBox, ev: &gtk::gdk::EventMotion) -> bool {
    if !w.is_mapped() {
        return false;
    }
    let (mx, my) = ev.position();
    match (ev.window(), w.window()) {
        (Some(ev_win), Some(w_win)) if ev_win != w_win => {
            is_pointer_inside_card_bounds(mx, my, 0, 0, ev_win.width(), ev_win.height())
        }
        _ => is_pointer_inside_card_bounds(mx, my, 0, 0, w.allocated_width(), w.allocated_height()),
    }
}

/// Event boxes own nested targets such as links, progress and action buttons.
/// Keep the card cursor on the parent while crossing child GDK windows.
fn attach_pointer_cursor(widget: &EventBox) {
    widget.add_events(
        EventMask::ENTER_NOTIFY_MASK
            | EventMask::LEAVE_NOTIFY_MASK
            | EventMask::POINTER_MOTION_MASK,
    );
    let cursor_active = Rc::new(Cell::new(false));
    {
        let active = cursor_active.clone();
        widget.connect_enter_notify_event(move |w, _| {
            let want = w.is_sensitive();
            set_widget_cursor(w, want.then_some("pointer"));
            active.set(want);
            glib::Propagation::Proceed
        });
    }
    {
        let active = cursor_active.clone();
        widget.connect_motion_notify_event(move |w, ev| {
            if !active.get() && w.is_sensitive() && is_motion_event_inside_widget(w, ev) {
                set_widget_cursor(w, Some("pointer"));
                active.set(true);
            }
            glib::Propagation::Proceed
        });
    }
    {
        let active = cursor_active.clone();
        widget.connect_leave_notify_event(move |w, ev| {
            if ev.detail() != NotifyType::Inferior {
                set_widget_cursor(w, None);
                active.set(false);
            }
            glib::Propagation::Proceed
        });
    }
    {
        let active = cursor_active.clone();
        widget.connect_state_flags_changed(move |w, old| {
            let flags = w.state_flags();
            if !w.is_sensitive() || (old ^ flags).contains(StateFlags::INSENSITIVE) {
                let want = w.is_sensitive() && flags.contains(StateFlags::PRELIGHT);
                set_widget_cursor(w, want.then_some("pointer"));
                active.set(want);
            } else if flags.contains(StateFlags::PRELIGHT) {
                set_widget_cursor(w, Some("pointer"));
                active.set(true);
            }
        });
    }
    {
        let active = cursor_active.clone();
        widget.connect_hide(move |w| {
            set_widget_cursor(w, None);
            active.set(false);
        });
    }
    {
        let active = cursor_active;
        widget.connect_unmap(move |w| {
            set_widget_cursor(w, None);
            active.set(false);
        });
    }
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
    let w = if alloc.width() > 1 {
        alloc.width()
    } else {
        top_gdk.width()
    };
    let h = if alloc.height() > 1 {
        alloc.height()
    } else {
        top_gdk.height()
    };
    if !is_pointer_inside_card_bounds(px, py, 0, 0, w, h) {
        return None;
    }
    Some((px, py))
}

/// Tracks pointer crossing and motion on a wrapping `EventBox` and toggles the `.hovered` CSS
/// class on `target` (needed in GTK3 because `GtkBox` containers do not set `:hover`/`PRELIGHT`).
/// Listening to `POINTER_MOTION_MASK` guarantees hover recovers immediately on the first motion
/// event if a notification appeared directly under the pointer or an initial crossing was lost.
fn attach_hover_class(event_box: &EventBox, target: &GtkBox) {
    event_box.add_events(
        EventMask::ENTER_NOTIFY_MASK
            | EventMask::LEAVE_NOTIFY_MASK
            | EventMask::POINTER_MOTION_MASK,
    );
    {
        let target_enter = target.clone();
        event_box.connect_enter_notify_event(move |_, _| {
            let ctx = target_enter.style_context();
            if !ctx.has_class("hovered") {
                ctx.add_class("hovered");
            }
            glib::Propagation::Proceed
        });
    }
    {
        let target_motion = target.clone();
        event_box.connect_motion_notify_event(move |w, ev| {
            let ctx = target_motion.style_context();
            if !ctx.has_class("hovered") && is_motion_event_inside_widget(w, ev) {
                ctx.add_class("hovered");
            }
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

/// Computes `margin_start` for an `Align::Start` overlay tooltip label inside a frame of
/// width `frame_w`, given physical left-edge coordinates `(bx, bw)` from `translate_coordinates`.
/// In RTL layouts `Align::Start` anchors the label's right edge to `frame_w - margin_start`,
/// so physical coordinates are converted back to start-edge margins without mirroring drift.
fn compute_overlay_tooltip_margin_start(
    bx: i32,
    bw: i32,
    tip_w: i32,
    frame_w: i32,
    rtl: bool,
    prefer_inward_beside: bool,
) -> i32 {
    let max_left = (frame_w - tip_w - 8).max(8);
    let left_x = if prefer_inward_beside {
        if rtl {
            (bx + bw + 8).clamp(8, max_left)
        } else {
            (bx - tip_w - 8).clamp(8, max_left)
        }
    } else {
        (bx + (bw - tip_w) / 2).clamp(8, max_left)
    };
    if rtl {
        (frame_w - (left_x + tip_w)).max(0)
    } else {
        left_x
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

                    let rtl = s.center_frame.direction() == gtk::TextDirection::Rtl;
                    let margin_x =
                        compute_overlay_tooltip_margin_start(bx, bw, tip_w, fw, rtl, false);
                    let below_y = by + bh + 8;
                    let margin_y = if below_y + tip_h <= fh - 8 {
                        below_y
                    } else {
                        (by - tip_h - 8).max(8)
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
                    let bw = anchor_clone.allocated_width().max(1);
                    let bh = anchor_clone.allocated_height().max(1);
                    let fw = s
                        .toast_stack_box
                        .allocated_width()
                        .max(s.config.toast_width_px);
                    let fh = s.toast_stack_box.allocated_height().max(1);

                    // Prefer placing inward beside the close button so it stays inside the toast in LTR and RTL.
                    let rtl = s.toast_stack_box.direction() == gtk::TextDirection::Rtl;
                    let margin_x =
                        compute_overlay_tooltip_margin_start(bx, bw, tip_w, fw, rtl, true);
                    let margin_y = (by + (bh - tip_h) / 2).clamp(8, (fh - tip_h - 8).max(8));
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

const MAX_NOTIFICATION_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
const MAX_NOTIFICATION_PIXBUF_DIM: i32 = 512;
const AVATAR_SIZE_PX: i32 = 44;
const IMAGE_CACHE_MAX_BYTES: usize = 24 * 1024 * 1024;
const IMAGE_CACHE_MAX_ENTRIES: usize = 128;
const ICON_CACHE_MAX_ENTRIES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PixbufDecodeMode {
    Icon(i32),
    NotificationImage,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FilePixbufKey {
    path: String,
    len: u64,
    mtime_nanos: u128,
    mode: PixbufDecodeMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ScaledPixbufKey {
    file_key: FilePixbufKey,
    target_w: i32,
    target_h: i32,
    aspect_fill: bool,
}

struct CachedPixbuf {
    pixbuf: Pixbuf,
    file_key: Option<FilePixbufKey>,
}

#[derive(Default)]
struct ImageCache {
    clock: u64,
    file_bytes: usize,
    file_pixbufs: HashMap<FilePixbufKey, (u64, usize, Pixbuf)>,
    scaled_bytes: usize,
    scaled_pixbufs: HashMap<ScaledPixbufKey, (u64, usize, i32, i32, Pixbuf)>,
    icon_names: HashMap<String, String>,
    theme_pixbufs: HashMap<(String, i32), Option<Pixbuf>>,
}

impl ImageCache {
    fn next_tick(&mut self) -> u64 {
        self.clock = self.clock.saturating_add(1);
        self.clock
    }

    fn clear_all(&mut self) {
        self.file_bytes = 0;
        self.file_pixbufs.clear();
        self.scaled_bytes = 0;
        self.scaled_pixbufs.clear();
        self.icon_names.clear();
        self.theme_pixbufs.clear();
    }

    fn clear_theme_icons(&mut self) {
        self.icon_names.clear();
        self.theme_pixbufs.clear();
    }

    fn get_file(&mut self, key: &FilePixbufKey) -> Option<Pixbuf> {
        let tick = self.next_tick();
        if let Some((last_used, _, pb)) = self.file_pixbufs.get_mut(key) {
            *last_used = tick;
            Some(pb.clone())
        } else {
            None
        }
    }

    fn insert_file(&mut self, key: FilePixbufKey, pb: Pixbuf) {
        let bytes = pixbuf_byte_size(&pb);
        if bytes > IMAGE_CACHE_MAX_BYTES {
            return;
        }
        let tick = self.next_tick();
        if let Some((_, prev_bytes, _)) = self.file_pixbufs.insert(key, (tick, bytes, pb)) {
            self.file_bytes = self.file_bytes.saturating_sub(prev_bytes);
        }
        self.file_bytes = self.file_bytes.saturating_add(bytes);
        self.evict_file_cache();
    }

    fn evict_file_cache(&mut self) {
        while self.file_pixbufs.len() > IMAGE_CACHE_MAX_ENTRIES
            || self.file_bytes > IMAGE_CACHE_MAX_BYTES
        {
            let oldest = self
                .file_pixbufs
                .iter()
                .min_by_key(|(_, (tick, _, _))| *tick)
                .map(|(k, _)| k.clone());
            let Some(k) = oldest else {
                break;
            };
            if let Some((_, bytes, _)) = self.file_pixbufs.remove(&k) {
                self.file_bytes = self.file_bytes.saturating_sub(bytes);
            }
        }
    }

    fn get_scaled(&mut self, key: &ScaledPixbufKey) -> Option<(i32, i32, Pixbuf)> {
        let tick = self.next_tick();
        if let Some((last_used, _, dw, dh, pb)) = self.scaled_pixbufs.get_mut(key) {
            *last_used = tick;
            Some((*dw, *dh, pb.clone()))
        } else {
            None
        }
    }

    fn insert_scaled(&mut self, key: ScaledPixbufKey, draw_w: i32, draw_h: i32, pb: Pixbuf) {
        let bytes = pixbuf_byte_size(&pb);
        if bytes > IMAGE_CACHE_MAX_BYTES {
            return;
        }
        let tick = self.next_tick();
        if let Some((_, prev_bytes, _, _, _)) = self
            .scaled_pixbufs
            .insert(key, (tick, bytes, draw_w, draw_h, pb))
        {
            self.scaled_bytes = self.scaled_bytes.saturating_sub(prev_bytes);
        }
        self.scaled_bytes = self.scaled_bytes.saturating_add(bytes);
        self.evict_scaled_cache();
    }

    fn evict_scaled_cache(&mut self) {
        while self.scaled_pixbufs.len() > IMAGE_CACHE_MAX_ENTRIES
            || self.scaled_bytes > IMAGE_CACHE_MAX_BYTES
        {
            let oldest = self
                .scaled_pixbufs
                .iter()
                .min_by_key(|(_, (tick, _, _, _, _))| *tick)
                .map(|(k, _)| k.clone());
            let Some(k) = oldest else {
                break;
            };
            if let Some((_, bytes, _, _, _)) = self.scaled_pixbufs.remove(&k) {
                self.scaled_bytes = self.scaled_bytes.saturating_sub(bytes);
            }
        }
    }

    fn insert_icon_name(&mut self, raw: String, resolved: String) {
        if self.icon_names.len() >= ICON_CACHE_MAX_ENTRIES {
            self.icon_names.clear();
        }
        self.icon_names.insert(raw, resolved);
    }

    fn insert_theme_pixbuf(&mut self, name: String, size: i32, pb: Option<Pixbuf>) {
        if self.theme_pixbufs.len() >= IMAGE_CACHE_MAX_ENTRIES {
            self.theme_pixbufs.clear();
        }
        self.theme_pixbufs.insert((name, size), pb);
    }
}

fn pixbuf_byte_size(pb: &Pixbuf) -> usize {
    (pb.rowstride().max(0) as usize).saturating_mul(pb.height().max(0) as usize)
}

fn file_pixbuf_key(path: &str, mode: PixbufDecodeMode) -> Option<FilePixbufKey> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_NOTIFICATION_IMAGE_BYTES {
        return None;
    }
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(FilePixbufKey {
        path: path.to_string(),
        len: meta.len(),
        mtime_nanos,
        mode,
    })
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

fn resolve_gtk_icon_name_cached(state_rc: &Rc<RefCell<DaemonState>>, preferred: &str) -> String {
    let trimmed = preferred.trim();
    let hit = state_rc
        .borrow()
        .image_cache
        .icon_names
        .get(trimmed)
        .cloned();
    if let Some(cached) = hit {
        return cached;
    }
    let resolved = resolve_gtk_icon_name(trimmed);
    state_rc
        .borrow_mut()
        .image_cache
        .insert_icon_name(trimmed.to_string(), resolved.clone());
    resolved
}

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

fn is_wide_preview_dims(w: i32, h: i32) -> bool {
    w >= 120 && h >= 64 && (f64::from(w) / f64::from(h)) > 1.28
}

/// Computes the decode target dimensions for a notification image file.
/// Wide previews keep up to `MAX_NOTIFICATION_PIXBUF_DIM` for crisp rich previews,
/// while square/portrait avatars decode directly to cover `44x44` without upscaling.
fn notification_image_decode_size(w: i32, h: i32) -> (i32, i32) {
    let w = w.max(1);
    let h = h.max(1);
    if is_wide_preview_dims(w, h) {
        bounded_preview_size(w, h, MAX_NOTIFICATION_PIXBUF_DIM)
    } else {
        let scale = (f64::from(AVATAR_SIZE_PX) / f64::from(w))
            .max(f64::from(AVATAR_SIZE_PX) / f64::from(h))
            .min(1.0);
        let dw = (f64::from(w) * scale)
            .round()
            .clamp(1.0, f64::from(MAX_NOTIFICATION_PIXBUF_DIM)) as i32;
        let dh = (f64::from(h) * scale)
            .round()
            .clamp(1.0, f64::from(MAX_NOTIFICATION_PIXBUF_DIM)) as i32;
        (dw, dh)
    }
}

fn decode_file_pixbuf_for_mode(path: &str, mode: PixbufDecodeMode) -> Option<Pixbuf> {
    match mode {
        PixbufDecodeMode::Icon(size) => {
            let size = size.max(1);
            match Pixbuf::file_info(path) {
                Some((_, w, h)) if w <= 0 || h <= 0 => return None,
                _ => {}
            }
            Pixbuf::from_file_at_scale(path, size, size, true).ok()
        }
        PixbufDecodeMode::NotificationImage => {
            let (req_w, req_h) = match Pixbuf::file_info(path) {
                Some((_, w, h)) if w > 0 && h > 0 => notification_image_decode_size(w, h),
                Some(_) => return None,
                None => (MAX_NOTIFICATION_PIXBUF_DIM, MAX_NOTIFICATION_PIXBUF_DIM),
            };
            Pixbuf::from_file_at_scale(path, req_w, req_h, true).ok()
        }
    }
}

fn load_cached_file_pixbuf(
    state_rc: &Rc<RefCell<DaemonState>>,
    path: &str,
    mode: PixbufDecodeMode,
) -> Option<CachedPixbuf> {
    let key = file_pixbuf_key(path, mode)?;
    let hit = state_rc.borrow_mut().image_cache.get_file(&key);
    if let Some(pb) = hit {
        return Some(CachedPixbuf {
            pixbuf: pb,
            file_key: Some(key),
        });
    }
    let pb = decode_file_pixbuf_for_mode(path, mode)?;
    state_rc
        .borrow_mut()
        .image_cache
        .insert_file(key.clone(), pb.clone());
    Some(CachedPixbuf {
        pixbuf: pb,
        file_key: Some(key),
    })
}

fn build_app_icon_image(
    state_rc: &Rc<RefCell<DaemonState>>,
    preferred: &str,
    pixel_size: i32,
) -> Image {
    let trimmed = preferred.trim();
    if let Some(path) = resolve_local_file_path(trimmed) {
        if let Some(cached) =
            load_cached_file_pixbuf(state_rc, &path, PixbufDecodeMode::Icon(pixel_size))
        {
            let img = Image::from_pixbuf(Some(&cached.pixbuf));
            img.set_valign(Align::Center);
            return img;
        }
    }

    let icon_name = resolve_gtk_icon_name_cached(state_rc, trimmed);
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
    let target = AVATAR_SIZE_PX;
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

fn load_notification_pixbuf(
    state_rc: &Rc<RefCell<DaemonState>>,
    rec: &NotificationRecord,
) -> Option<CachedPixbuf> {
    if let Some(ref img) = rec.hints.image {
        match img {
            NotificationImage::Raw(raw) => {
                if let Some(pb) = decode_raw_pixbuf(raw) {
                    return Some(CachedPixbuf {
                        pixbuf: pb,
                        file_key: None,
                    });
                }
            }
            NotificationImage::FilePath(path) => {
                if let Some(cached) =
                    load_cached_file_pixbuf(state_rc, path, PixbufDecodeMode::NotificationImage)
                {
                    return Some(cached);
                }
            }
            NotificationImage::IconName(name) => {
                let cached = state_rc
                    .borrow()
                    .image_cache
                    .theme_pixbufs
                    .get(&(name.clone(), AVATAR_SIZE_PX))
                    .cloned();
                if let Some(opt_pb) = cached {
                    if let Some(pb) = opt_pb {
                        return Some(CachedPixbuf {
                            pixbuf: pb,
                            file_key: None,
                        });
                    }
                } else {
                    let loaded = IconTheme::default().and_then(|theme| {
                        theme
                            .load_icon(name, AVATAR_SIZE_PX, gtk::IconLookupFlags::FORCE_SIZE)
                            .ok()
                            .flatten()
                    });
                    state_rc.borrow_mut().image_cache.insert_theme_pixbuf(
                        name.clone(),
                        AVATAR_SIZE_PX,
                        loaded.clone(),
                    );
                    if let Some(pb) = loaded {
                        return Some(CachedPixbuf {
                            pixbuf: pb,
                            file_key: None,
                        });
                    }
                }
            }
        }
    }
    if let Some(ref thumb) = rec.thumbnail_path {
        if let Some(cached) =
            load_cached_file_pixbuf(state_rc, thumb, PixbufDecodeMode::NotificationImage)
        {
            return Some(cached);
        }
    }
    if let Some(path) = resolve_local_file_path(&rec.app_icon) {
        if let Some(cached) =
            load_cached_file_pixbuf(state_rc, &path, PixbufDecodeMode::NotificationImage)
        {
            return Some(cached);
        }
    }
    None
}

fn is_wide_preview_pixbuf(pb: &Pixbuf) -> bool {
    is_wide_preview_dims(pb.width(), pb.height())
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

fn compute_rounded_pixbuf_layout(
    src_w: i32,
    src_h: i32,
    target_w: i32,
    target_h: i32,
    aspect_fill: bool,
) -> (i32, i32, i32, i32) {
    let src_wf = src_w.max(1) as f64;
    let src_hf = src_h.max(1) as f64;
    if aspect_fill {
        let scale = (target_w as f64 / src_wf).max(target_h as f64 / src_hf);
        let sw = (src_wf * scale).round().max(1.0) as i32;
        let sh = (src_hf * scale).round().max(1.0) as i32;
        (target_w, target_h, sw, sh)
    } else {
        let scale = (target_w as f64 / src_wf)
            .min(target_h as f64 / src_hf)
            .min(1.0);
        let sw = (src_wf * scale).round().max(1.0) as i32;
        let sh = (src_hf * scale).round().max(1.0) as i32;
        (sw, sh, sw, sh)
    }
}

fn build_rounded_pixbuf_widget(
    state_rc: &Rc<RefCell<DaemonState>>,
    cached: &CachedPixbuf,
    target_w: i32,
    target_h: i32,
    radius: f64,
    aspect_fill: bool,
) -> DrawingArea {
    let pb = &cached.pixbuf;
    let (draw_w, draw_h, sw, sh) =
        compute_rounded_pixbuf_layout(pb.width(), pb.height(), target_w, target_h, aspect_fill);

    let (draw_w, draw_h, scaled) = if sw == pb.width() && sh == pb.height() {
        (draw_w, draw_h, pb.clone())
    } else if let Some(ref file_key) = cached.file_key {
        let scaled_key = ScaledPixbufKey {
            file_key: file_key.clone(),
            target_w,
            target_h,
            aspect_fill,
        };
        let hit = state_rc.borrow_mut().image_cache.get_scaled(&scaled_key);
        if let Some(hit) = hit {
            hit
        } else {
            let s = pb
                .scale_simple(sw, sh, InterpType::Bilinear)
                .unwrap_or_else(|| pb.clone());
            state_rc
                .borrow_mut()
                .image_cache
                .insert_scaled(scaled_key, draw_w, draw_h, s.clone());
            (draw_w, draw_h, s)
        }
    } else {
        let s = pb
            .scale_simple(sw, sh, InterpType::Bilinear)
            .unwrap_or_else(|| pb.clone());
        (draw_w, draw_h, s)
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
        for mark_w in &self.nav_mark_widgets {
            ui::focus::set_side_mark_active(mark_w, false);
        }
        for card in self.nav_cards.iter().flatten() {
            set_css_class(card, "kb-focused", false);
        }

        let mut items = Vec::new();
        let mut cards = Vec::new();
        let mut focus_widgets = Vec::new();
        let mut mark_widgets = Vec::new();
        let mut reply_entries = Vec::new();

        for entry in &self.feed_entries {
            match entry {
                FeedEntry::Single {
                    item,
                    mark_widget,
                    focus_widget,
                    card,
                    reply_entry,
                    ..
                } => {
                    items.push(item.clone());
                    cards.push(Some(card.clone()));
                    focus_widgets.push(focus_widget.clone());
                    mark_widgets.push(mark_widget.clone());
                    reply_entries.push(reply_entry.clone());
                }
                FeedEntry::Group {
                    group_key,
                    header_mark,
                    header_focus,
                    header_card,
                    first_id,
                    first_mark,
                    first_focus,
                    first_card,
                    first_reply_entry,
                    rest_items,
                    toggle_btn,
                    ..
                } => {
                    items.push(CenterNavItem::GroupHeader {
                        group_key: group_key.clone(),
                    });
                    cards.push(Some(header_card.clone()));
                    focus_widgets.push(header_focus.clone());
                    mark_widgets.push(header_mark.clone());
                    reply_entries.push(None);

                    items.push(CenterNavItem::Single(*first_id));
                    cards.push(Some(first_card.clone()));
                    focus_widgets.push(first_focus.clone());
                    mark_widgets.push(first_mark.clone());
                    reply_entries.push(first_reply_entry.clone());

                    if self.store.is_group_expanded(group_key) {
                        for child in rest_items {
                            items.push(CenterNavItem::Single(child.id));
                            cards.push(Some(child.card.clone()));
                            focus_widgets.push(child.focus_widget.clone());
                            mark_widgets.push(child.mark_widget.clone());
                            reply_entries.push(child.reply_entry.clone());
                        }
                    }

                    items.push(CenterNavItem::GroupToggle {
                        group_key: group_key.clone(),
                    });
                    cards.push(None);
                    focus_widgets.push(toggle_btn.clone().upcast());
                    mark_widgets.push(toggle_btn.clone().upcast());
                    reply_entries.push(None);
                }
            }
        }

        self.nav_items = items;
        self.nav_cards = cards;
        self.nav_focus_widgets = focus_widgets;
        self.nav_mark_widgets = mark_widgets;
        self.nav_reply_entries = reply_entries;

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

        self.sync_feed_focus_visuals();
    }

    fn sync_feed_focus_visuals(&self) {
        self.sync_feed_focus_visuals_for(self.center_window.focused_widget().as_ref());
    }

    fn sync_feed_focus_visuals_for(&self, focused: Option<&Widget>) {
        let show_cue = self.center_window.gets_focus_visible();
        let focused_idx = if show_cue {
            focused.and_then(|f| self.nav_focus_widgets.iter().position(|w| w == f))
        } else {
            None
        };
        for (i, mark_w) in self.nav_mark_widgets.iter().enumerate() {
            let active = focused_idx == Some(i);
            ui::focus::set_side_mark_active(mark_w, active);
            if let Some(Some(card)) = self.nav_cards.get(i) {
                set_css_class(card, "kb-focused", active);
            }
        }
    }

    fn scroll_nav_into_view(&self, idx: usize) {
        let Some(widget) = self.nav_mark_widgets.get(idx) else {
            return;
        };
        if let Some((_, y)) = widget.translate_coordinates(&self.center_feed, 0, 0) {
            let card_h = widget.allocated_height().max(1);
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

    fn focus_nav_index(&mut self, next: usize, reveal_focus: bool) {
        if next >= self.nav_focus_widgets.len() {
            return;
        }
        self.selected_nav = Some(next);
        let target = self.nav_focus_widgets[next].clone();
        target.grab_focus();
        if reveal_focus {
            self.center_window.set_focus_visible(true);
        }
        self.sync_feed_focus_visuals_for(Some(&target));
        self.scroll_nav_into_view(next);
    }

    fn compute_page_nav_target(&self, current: Option<usize>, down: bool) -> Option<usize> {
        let len = self.nav_items.len();
        if len == 0 {
            return None;
        }
        let start = match current {
            Some(i) => i.min(len - 1),
            None => return Some(if down { 0 } else { len - 1 }),
        };
        let page = self.center_scroll.vadjustment().page_size();
        let start_y = self
            .nav_mark_widgets
            .get(start)
            .and_then(|w| w.translate_coordinates(&self.center_feed, 0, 0))
            .map(|(_, y)| f64::from(y));
        if let (Some(sy), true) = (start_y, page > 40.0) {
            if down {
                let target_y = sy + page * 0.85;
                let mut best = (start + 1).min(len - 1);
                for (i, w) in self.nav_mark_widgets.iter().enumerate().skip(start + 1) {
                    if let Some((_, y)) = w.translate_coordinates(&self.center_feed, 0, 0) {
                        best = i;
                        if f64::from(y) >= target_y {
                            break;
                        }
                    }
                }
                return Some(best);
            } else {
                let target_y = (sy - page * 0.85).max(0.0);
                let mut best = start.saturating_sub(1);
                for i in (0..start).rev() {
                    if let Some((_, y)) =
                        self.nav_mark_widgets[i].translate_coordinates(&self.center_feed, 0, 0)
                    {
                        best = i;
                        if f64::from(y) <= target_y {
                            break;
                        }
                    }
                }
                return Some(best);
            }
        }
        if down {
            Some((start + 4).min(len - 1))
        } else {
            Some(start.saturating_sub(4))
        }
    }

    fn group_key_for_nav_index(&self, idx: usize) -> Option<String> {
        match self.nav_items.get(idx)? {
            CenterNavItem::GroupHeader { group_key } | CenterNavItem::GroupToggle { group_key } => {
                Some(group_key.clone())
            }
            CenterNavItem::Single(id) => {
                for entry in &self.feed_entries {
                    if let FeedEntry::Group {
                        group_key,
                        first_id,
                        rest_ids,
                        rest_items,
                        ..
                    } = entry
                    {
                        if first_id == id
                            || rest_ids.contains(id)
                            || rest_items.iter().any(|child| child.id == *id)
                        {
                            return Some(group_key.clone());
                        }
                    }
                }
                None
            }
            CenterNavItem::Archived(_) => None,
        }
    }

    fn expanded_group_for_escape(&self) -> Option<String> {
        if self.view_mode != CenterViewMode::Active {
            return None;
        }
        if let Some(focused) = self.center_window.focused_widget() {
            for entry in &self.feed_entries {
                if let FeedEntry::Group {
                    group_key,
                    header_focus,
                    first_focus,
                    rest_revealer,
                    toggle_btn,
                    ..
                } = entry
                {
                    if !self.store.is_group_expanded(group_key) {
                        continue;
                    }
                    if focused == *header_focus
                        || focused == *first_focus
                        || focused == *toggle_btn.upcast_ref::<Widget>()
                        || focused.is_ancestor(header_focus)
                        || focused.is_ancestor(first_focus)
                        || focused.is_ancestor(rest_revealer)
                    {
                        return Some(group_key.clone());
                    }
                }
            }
        }
        if let Some(idx) = self.selected_nav {
            if let Some(gk) = self.group_key_for_nav_index(idx) {
                if self.store.is_group_expanded(&gk) {
                    return Some(gk);
                }
            }
        }
        for entry in &self.feed_entries {
            if let FeedEntry::Group { group_key, .. } = entry {
                if self.store.is_group_expanded(group_key) {
                    return Some(group_key.clone());
                }
            }
        }
        None
    }

    fn is_widget_focus_usable(&self, w: &Widget) -> bool {
        if !w.is_visible() || !w.is_sensitive() || !w.can_focus() {
            return false;
        }
        if !w.is_ancestor(&self.center_frame) {
            return false;
        }
        let mut cur = w.parent();
        while let Some(parent) = cur {
            if !parent.is_visible() || !parent.is_sensitive() {
                return false;
            }
            if let Some(rev) = parent.downcast_ref::<Revealer>() {
                if !rev.reveals_child() {
                    return false;
                }
            }
            if parent == *self.center_frame.upcast_ref::<Widget>() {
                break;
            }
            cur = parent.parent();
        }
        true
    }

    fn keyboard_focus_stops(&self) -> Vec<Widget> {
        let mut stops = Vec::with_capacity(6);
        let push_usable = |stops: &mut Vec<Widget>, w: &Widget| {
            if self.is_widget_focus_usable(w) {
                stops.push(w.clone());
            }
        };

        // 1. Header
        match self.view_mode {
            CenterViewMode::Active => {
                push_usable(&mut stops, self.center_dnd_toggle.button().upcast_ref());
                push_usable(&mut stops, self.center_clear_btn.upcast_ref());
            }
            CenterViewMode::Archive => {
                push_usable(&mut stops, self.center_back_btn.upcast_ref());
            }
        }

        // 2. Inhibitor banner
        if self.inhibit_banner.is_visible() {
            push_usable(&mut stops, self.inhibit_resume_btn.upcast_ref());
        }

        // 3. Feed (one Tab stop per list)
        if self.center_scroll.is_visible() && !self.nav_focus_widgets.is_empty() {
            let idx = self
                .selected_nav
                .filter(|&i| i < self.nav_focus_widgets.len())
                .unwrap_or(0);
            if let Some(target) = self.nav_focus_widgets.get(idx) {
                push_usable(&mut stops, target);
            }
        }

        // 4. Undo bar
        if self.undo_bar.is_visible() {
            push_usable(&mut stops, self.undo_btn.upcast_ref());
        }

        // 5. Footer
        if self.center_footer.is_visible() {
            match self.view_mode {
                CenterViewMode::Active => {
                    if self.config.archive_enabled {
                        push_usable(&mut stops, self.center_archive_btn.upcast_ref());
                    }
                }
                CenterViewMode::Archive => {
                    if self.center_footer_archive_row.is_visible() {
                        push_usable(&mut stops, self.center_delete_all_btn.upcast_ref());
                        push_usable(&mut stops, self.center_footer_back_btn.upcast_ref());
                    }
                }
            }
        }

        stops
    }

    fn advance_keyboard_focus(&mut self, backward: bool) {
        let stops = self.keyboard_focus_stops();
        if stops.is_empty() {
            return;
        }
        let current = self.center_window.focused_widget();
        let current_idx = current.as_ref().and_then(|focused| {
            stops.iter().position(|stop| {
                if stop == focused {
                    return true;
                }
                // Treat any widget inside center_feed as belonging to the Feed stop.
                stop.is_ancestor(&self.center_feed) && focused.is_ancestor(&self.center_feed)
            })
        });

        let next_idx = match current_idx {
            Some(i) if backward => (i + stops.len() - 1) % stops.len(),
            Some(i) => (i + 1) % stops.len(),
            None if backward => stops.len() - 1,
            None => 0,
        };
        let target = stops[next_idx].clone();
        if let Some(nav_idx) = self.nav_focus_widgets.iter().position(|w| w == &target) {
            self.selected_nav = Some(nav_idx);
            self.scroll_nav_into_view(nav_idx);
        }
        target.grab_focus();
        self.center_window.set_focus_visible(true);
        self.sync_feed_focus_visuals_for(Some(&target));
    }

    fn find_expand_button(&self, id: u32) -> Option<Button> {
        for entry in &self.feed_entries {
            match entry {
                FeedEntry::Single {
                    item: CenterNavItem::Single(cid) | CenterNavItem::Archived(cid),
                    expand_btn,
                    ..
                } if *cid == id => return expand_btn.clone(),
                FeedEntry::Group {
                    first_id,
                    first_expand_btn,
                    rest_items,
                    ..
                } => {
                    if *first_id == id {
                        return first_expand_btn.clone();
                    }
                    for child in rest_items {
                        if child.id == id {
                            return child.expand_btn.clone();
                        }
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn find_nav_index_for_card_id(&self, id: u32) -> Option<usize> {
        self.nav_items.iter().position(|item| {
            matches!(item, CenterNavItem::Single(cid) | CenterNavItem::Archived(cid) if *cid == id)
        })
    }

    fn recover_focus(&mut self, target: FocusTarget, restore_focus_visible: bool) {
        if !self.store.is_center_visible() {
            return;
        }
        let chosen: Option<Widget> = match target {
            FocusTarget::KeepOrBest => {
                if let Some(cur) = self.center_window.focused_widget() {
                    if self.is_widget_focus_usable(&cur) {
                        self.sync_feed_focus_visuals_for(Some(&cur));
                        return;
                    }
                }
                self.pick_fallback_focus(FocusTarget::FeedOrFallback)
            }
            FocusTarget::ExpandButton(id) => self
                .find_expand_button(id)
                .map(|b| b.upcast::<Widget>())
                .filter(|w| self.is_widget_focus_usable(w))
                .or_else(|| {
                    self.find_nav_index_for_card_id(id)
                        .and_then(|idx| self.nav_focus_widgets.get(idx).cloned())
                        .filter(|w| self.is_widget_focus_usable(w))
                })
                .or_else(|| self.pick_fallback_focus(FocusTarget::FeedOrFallback)),
            other => self.pick_fallback_focus(other),
        };

        if let Some(widget) = chosen {
            if let Some(nav_idx) = self.nav_focus_widgets.iter().position(|w| w == &widget) {
                self.selected_nav = Some(nav_idx);
                self.scroll_nav_into_view(nav_idx);
            }
            widget.grab_focus();
            if restore_focus_visible {
                self.center_window.set_focus_visible(true);
            }
            self.sync_feed_focus_visuals_for(Some(&widget));
        } else {
            self.center_window.set_focus(Widget::NONE);
            self.sync_feed_focus_visuals_for(None);
        }
    }

    fn pick_fallback_focus(&self, target: FocusTarget) -> Option<Widget> {
        let usable = |w: &Widget| self.is_widget_focus_usable(w).then(|| w.clone());
        let feed_target = || {
            if !self.center_scroll.is_visible() || self.nav_focus_widgets.is_empty() {
                return None;
            }
            let idx = self
                .selected_nav
                .filter(|&i| i < self.nav_focus_widgets.len())
                .unwrap_or(0);
            self.nav_focus_widgets
                .get(idx)
                .and_then(|w| self.is_widget_focus_usable(w).then(|| w.clone()))
        };
        let first_stop = || self.keyboard_focus_stops().into_iter().next();

        match target {
            FocusTarget::AfterClearActive => usable(self.undo_btn.upcast_ref())
                .or_else(|| usable(self.center_archive_btn.upcast_ref()))
                .or_else(|| usable(self.center_dnd_toggle.button().upcast_ref()))
                .or_else(first_stop),
            FocusTarget::AfterClearArchive => usable(self.center_back_btn.upcast_ref())
                .or_else(|| usable(self.center_footer_back_btn.upcast_ref()))
                .or_else(first_stop),
            FocusTarget::AfterUndoHide => usable(self.center_archive_btn.upcast_ref())
                .or_else(feed_target)
                .or_else(|| usable(self.center_dnd_toggle.button().upcast_ref()))
                .or_else(first_stop),
            FocusTarget::AfterInhibitResume => feed_target()
                .or_else(|| usable(self.center_dnd_toggle.button().upcast_ref()))
                .or_else(first_stop),
            FocusTarget::FeedOrFallback
            | FocusTarget::KeepOrBest
            | FocusTarget::ExpandButton(_) => feed_target().or_else(|| match self.view_mode {
                CenterViewMode::Active => self.pick_fallback_focus(FocusTarget::AfterClearActive),
                CenterViewMode::Archive => self.pick_fallback_focus(FocusTarget::AfterClearArchive),
            }),
            FocusTarget::AfterViewSwitch => feed_target()
                .or_else(|| match self.view_mode {
                    CenterViewMode::Archive => usable(self.center_back_btn.upcast_ref()),
                    CenterViewMode::Active => usable(self.center_archive_btn.upcast_ref())
                        .or_else(|| usable(self.center_dnd_toggle.button().upcast_ref())),
                })
                .or_else(first_stop),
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
        for card in self.nav_cards.iter().flatten() {
            clear_card_hover_visuals(card);
        }
    }

    fn sync_center_cards_hover(&self) {
        let Some((px, py)) = window_gdk_pointer_pos(&self.center_window) else {
            self.clear_center_cards_hover();
            return;
        };
        for card in self.nav_cards.iter().flatten() {
            if !card.is_mapped() {
                continue;
            }
            let w = card.allocated_width();
            let h = card.allocated_height();
            if w <= 1 || h <= 1 {
                continue;
            }
            let under_pointer = card
                .translate_coordinates(&self.center_window, 0, 0)
                .is_some_and(|(cx, cy)| is_pointer_inside_card_bounds(px, py, cx, cy, w, h));
            if under_pointer {
                let ctx = card.style_context();
                if !ctx.has_class("hovered") {
                    ctx.add_class("hovered");
                }
            } else {
                clear_card_hover_visuals(card);
            }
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

    fn cancel_warm_feed_idle(&mut self) {
        if let Some(src) = self.warm_feed_idle.take() {
            src.remove();
        }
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
        if self.center_scroll.get_visible() {
            lock_scroll_height(&self.center_scroll, self.desired_scroll_height());
        } else {
            self.center_scroll.set_min_content_height(-1);
            self.center_scroll
                .set_max_content_height(self.center_scroll_max_h);
        }
    }

    fn update_center_max_height_bounds(&mut self) {
        let output = self
            .last_center_output
            .as_deref()
            .or(self.store.focused_output());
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
    }

    fn update_center_max_height(&mut self) {
        self.update_center_max_height_bounds();
        if self.height_anim_id.is_none() && self.store.is_center_visible() {
            self.sync_center_scroll_height();
        }
    }

    fn current_center_size(&self) -> (i32, i32) {
        let fixed_w = self.config.center_width_px.max(260);
        let alloc_h = self.center_window.allocated_height();
        let h = if self.center_window.is_mapped() && alloc_h > 1 {
            alloc_h
        } else {
            self.center_window
                .preferred_height_for_width(fixed_w)
                .1
                .max(140)
        };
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
                &self.anchor,
            );
            self.extrude_anim.set_anchor_geometry(&self.anchor);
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
            self.extrude_anim.set_anchor_geometry(&self.anchor);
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

    fn reset_toast_input_region(&mut self) {
        self.last_toast_input_shape = None;
        self.toast_window.input_shape_combine_region(None);
    }

    fn update_toast_input_region(&mut self) {
        if !self.toast_window.is_mapped() {
            return;
        }
        let mut rects: Vec<(i32, i32, i32, i32)> = Vec::new();
        for child in self.toast_stack_box.children() {
            if !child.is_visible() {
                continue;
            }
            let alloc = child.allocation();
            if alloc.width() > 0 && alloc.height() > 0 {
                let (x, y) = child
                    .translate_coordinates(&self.toast_window, 0, 0)
                    .unwrap_or((alloc.x(), alloc.y()));
                rects.push((x, y, alloc.width(), alloc.height()));
            }
        }
        if rects.is_empty() || self.last_toast_input_shape.as_ref() == Some(&rects) {
            return;
        }
        let region = Region::create();
        for &(x, y, w, h) in &rects {
            let _ = region.union_rectangle(&RectangleInt::new(x, y, w, h));
        }
        if !region.is_empty() {
            self.toast_window.input_shape_combine_region(Some(&region));
            self.last_toast_input_shape = Some(rects);
            // Flush double-buffered wl_surface.set_input_region immediately on Wayland.
            self.toast_window.queue_draw();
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

                self.center_dnd_toggle.widget().show_all();
                if self.center_dnd_toggle.is_active() != snap.dnd {
                    let prev = self.suppress_dnd_toggle.replace(true);
                    self.center_dnd_toggle.set_active(snap.dnd);
                    self.suppress_dnd_toggle.set(prev);
                }
                if let Some(a) = self.center_dnd_toggle.button().accessible() {
                    a.set_name(if snap.dnd {
                        "Unmute notifications"
                    } else {
                        "Mute notifications"
                    });
                }

                ui::set_action(
                    &self.center_clear_btn,
                    if archive_enabled {
                        Action::Quiet
                    } else {
                        Action::Destructive
                    },
                );
                if let Some(a) = self.center_clear_btn.accessible() {
                    a.set_name(if archive_enabled {
                        "Archive all notifications"
                    } else {
                        "Clear all permanently"
                    });
                }
                self.center_clear_btn.show();
                self.center_clear_btn.set_sensitive(snap.total_count > 0);
                self.center_delete_all_btn.hide();

                if archive_enabled {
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
                    if let Some(a) = self.center_archive_btn.accessible() {
                        if snap.archive_count > 0 {
                            a.set_name(&format!("Archived notifications ({})", snap.archive_count));
                        } else {
                            a.set_name("Archived notifications");
                        }
                    }
                } else {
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
                            Some("kanso-notifications-symbolic"),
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

                self.center_dnd_toggle.widget().hide();
                self.center_clear_btn.hide();
                self.inhibit_banner.hide();
                self.center_footer.show();
                self.center_archive_btn.hide();
                self.center_footer_archive_row.show_all();
                self.center_delete_all_btn
                    .set_sensitive(snap.archive_count > 0);
                if snap.archive_count > 0 {
                    self.center_archive_note.show();
                } else {
                    self.center_archive_note.hide();
                }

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
        // Dispatch sibling hide IPC off the GTK main loop so opening never blocks on peers.
        {
            let s = state_rc.borrow();
            let sibling_sockets = [
                s.paths.launcher_socket_path(),
                s.paths.volume_socket_path(),
                s.paths.calendar_socket_path(),
            ];
            std::thread::spawn(move || {
                for sock in sibling_sockets {
                    send_sibling_hide(&sock);
                }
            });
        }

        let (was_visible, was_closing, had_unread, removal) = {
            let mut s = state_rc.borrow_mut();
            let was_visible = s.store.is_center_visible();
            let was_closing = s.extrude_anim.is_closing();
            s.cancel_warm_feed_idle();
            s.clear_all_toast_timers();
            s.hide_toast_tooltip();
            s.toast_cards.clear();
            for child in s.toast_stack_box.children() {
                s.toast_stack_box.remove(&child);
            }
            s.reset_toast_input_region();
            s.toast_window.hide();
            s.update_toast_keyboard_mode();

            // Always reset to Active view on open so users never get stuck in Archive.
            s.stop_center_height_anim();
            s.view_mode = CenterViewMode::Active;
            s.hide_undo_bar();
            s.session_new_ids = s.store.unread_active_ids();
            let had_unread = !s.session_new_ids.is_empty();
            let removal = s.store.set_center_visible(true, now_epoch_ms());
            s.selected_nav = None;
            s.taskbar_hints = load_taskbar_hints(&s.paths);
            s.widget_hint = load_widget_anchor_hint(&s.paths);

            let effective_output = output
                .map(str::to_owned)
                .or_else(|| s.widget_hint.as_ref().and_then(|h| h.output.clone()))
                .or_else(|| s.store.focused_output().map(str::to_owned));
            if layer_shell::is_supported() {
                if effective_output != s.last_center_output {
                    let monitor = effective_output.as_deref().and_then(find_monitor_by_name);
                    layer_shell::set_monitor(&s.backdrop, monitor.as_ref());
                    layer_shell::set_monitor(&s.center_window, monitor.as_ref());
                    s.last_center_output = effective_output;
                }
                layer_shell::set_keyboard_mode(&s.center_window, KeyboardMode::OnDemand);
            }
            s.update_center_max_height_bounds();
            (was_visible, was_closing, had_unread, removal)
        };

        state_rc.borrow().handle_removal_outcome(&removal);
        if had_unread || !removal.closed_dbus.is_empty() || !removal.permanently_removed.is_empty()
        {
            schedule_persist_history(state_rc);
        }

        let needs_rebuild = {
            let s = state_rc.borrow();
            s.feed_dirty
                || s.built_view_mode != CenterViewMode::Active
                || s.built_new_ids != s.session_new_ids
                || s.built_archive_enabled != s.config.archive_enabled
                || s.built_center_width_px != s.config.center_width_px
                || !removal.closed_dbus.is_empty()
                || !removal.permanently_removed.is_empty()
        };

        if needs_rebuild {
            rebuild_center_feed_with_layout(state_rc, false);
        } else {
            let s = state_rc.borrow();
            let now = now_epoch_ms();
            for time in &s.live_time_labels {
                time.refresh(now);
            }
        }

        let (backdrop_win, center_win, center_w, first_realize) = {
            let mut s = state_rc.borrow_mut();
            s.sync_center_header_and_banners();
            s.sync_center_scroll_height();
            s.apply_anchors(false);
            s.last_backdrop_input_shape = None;
            let (cw, ch) = s.current_center_size();
            s.publish_extruded_state(true, Some((cw, ch)));
            if !was_visible || was_closing {
                s.extrude_anim.open(ExtrudeSeam::from(s.anchor.edge));
            }
            let first_realize = !s.center_window.is_realized();
            (
                s.backdrop.clone(),
                s.center_window.clone(),
                s.config.center_width_px,
                first_realize,
            )
        };
        center_win.resize(center_w, 1);
        backdrop_win.show();
        center_win.show();
        center_win.present();
        {
            let mut s = state_rc.borrow_mut();
            if first_realize {
                s.sync_center_scroll_height();
                s.apply_anchors(false);
            }
            s.update_backdrop_input_region(true);
            s.publish_extruded_state(true, None);
            s.center_window.set_focus(Widget::NONE);
            s.center_window.set_focus_visible(false);
            s.sync_feed_focus_visuals_for(None);
            s.publish_state();
        }
        start_center_tick_timer(state_rc);
    }

    fn finish_hide_center(&mut self) {
        self.extrude_anim.cancel();
        self.publish_extruded_state(false, None);
        self.center_window.hide();
        self.backdrop.hide();
        self.center_scroll.vadjustment().set_value(0.0);
        let needs_warm = self.feed_dirty
            || self.view_mode != CenterViewMode::Active
            || self.built_view_mode != CenterViewMode::Active
            || !self.session_new_ids.is_empty()
            || !self.built_new_ids.is_empty();
        self.view_mode = CenterViewMode::Active;
        self.session_new_ids.clear();
        self.selected_nav = None;
        self.last_backdrop_input_shape = None;
        if needs_warm {
            self.feed_dirty = true;
            if let Some(rc) = self.self_weak.upgrade() {
                let weak = Rc::downgrade(&rc);
                glib::idle_add_local_once(move || {
                    if let Some(rc2) = weak.upgrade() {
                        mark_feed_dirty_and_schedule_warm(&rc2);
                    }
                });
            }
        }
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

        if self.center_window.is_visible()
            && self.center_window.is_mapped()
            && animations_enabled(&self.center_window)
        {
            let weak = self.self_weak.clone();
            self.extrude_anim
                .close(ExtrudeSeam::from(self.anchor.edge), move |opened| {
                    if !opened {
                        if let Some(rc) = weak.upgrade() {
                            if let Ok(mut s) = rc.try_borrow_mut() {
                                if !s.store.is_center_visible() {
                                    s.finish_hide_center();
                                }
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
        s.undo_bar.set_no_show_all(false);
        s.undo_bar.show_all();
        s.undo_bar.set_no_show_all(true);
        let weak = Rc::downgrade(state_rc);
        s.undo_bar_timer = Some(glib::timeout_add_local_once(
            Duration::from_millis(UNDO_BAR_TIMEOUT_MS),
            move || {
                if let Some(rc) = weak.upgrade() {
                    let hide_from_h = {
                        let mut st = rc.borrow_mut();
                        st.undo_bar_timer = None;
                        let had_undo_focus = st
                            .center_window
                            .focused_widget()
                            .is_some_and(|w| w.is_ancestor(&st.undo_bar));
                        let had_focus_visible = st.center_window.gets_focus_visible();
                        let h = if st.store.is_center_visible() && st.center_window.is_mapped() {
                            st.center_window.allocated_height()
                        } else {
                            0
                        };
                        st.undo_bar.hide();
                        if had_undo_focus {
                            st.recover_focus(FocusTarget::AfterUndoHide, had_focus_visible);
                        }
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
        let scroll_mode = s.center_scroll.get_visible();
        let max_scroll_h = s.center_scroll_max_h;
        let (target_win_h, non_body_h, target_body_h, min_body_h) = if scroll_mode {
            let feed_h = feed_height_override
                .unwrap_or_else(|| s.center_feed.preferred_height_for_width(body_w).1);
            set_css_class(&s.center_feed, "scrolling", feed_h > max_scroll_h);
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

        let effective_duration_ms = if animations_enabled(&s.center_window) {
            duration_ms
        } else {
            0
        };
        if (target_win_h - from_win_h).abs() <= 1 || effective_duration_ms == 0 {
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
                    if scroll_mode && s.center_scroll.get_visible() {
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
                for time in &st.live_time_labels {
                    time.refresh(now);
                }
                st.sync_center_scroll_height();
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
            } else {
                mark_feed_dirty_and_schedule_warm(&rc);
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
    let mut state = state_rc.borrow_mut();
    let Some(initial) = window_gdk_pointer_pos(&state.toast_window) else {
        drop(state);
        apply_toast_hover(state_rc, None);
        return;
    };
    if state.cursor_query_pending {
        return;
    }
    let alloc = state.toast_window.allocation();
    let expected_size =
        (alloc.width() > 1 && alloc.height() > 1).then_some((alloc.width(), alloc.height()));
    state.cursor_query_pending = true;
    let weak = Rc::downgrade(state_rc);
    glib::MainContext::default().spawn_local(async move {
        let reply = gtk::gio::spawn_blocking(move || {
            query_layer_surface_cursor_pos("kanso-notifications-toasts", expected_size)
        })
        .await
        .ok()
        .flatten();
        let Some(rc) = weak.upgrade() else { return };
        let mut state = rc.borrow_mut();
        state.cursor_query_pending = false;
        // A newer GTK motion or leave supersedes any in-flight compositor reply.
        if window_gdk_pointer_pos(&state.toast_window) != Some(initial) {
            return;
        }
        let alloc = state.toast_window.allocation();
        let pos = reply.unwrap_or(Some(initial)).filter(|&(x, y)| {
            is_pointer_inside_card_bounds(x, y, 0, 0, alloc.width(), alloc.height())
        });
        drop(state);
        apply_toast_hover(&rc, pos);
    });
}

fn apply_toast_hover(state_rc: &Rc<RefCell<DaemonState>>, pointer_pos: Option<(f64, f64)>) {
    let (stale_ids, newly_hovered_ids) = {
        let Ok(mut s) = state_rc.try_borrow_mut() else {
            return;
        };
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

        // Bidirectionally sync `.hovered` + `PRELIGHT` on every mapped card: clear cards the
        // pointer left, and highlight/pause cards already under the pointer (e.g. when a toast
        // appears or rebuilds directly under the cursor without a fresh crossing event).
        let mut newly_hovered_ids = Vec::new();
        for (&id, card) in &s.toast_cards {
            if let Some((px, py)) = pointer_pos {
                let Some(&(cx, cy, cw, ch)) = rects.get(&id) else {
                    // Card is still mapping/allocating; avoid falsely clearing hover mid-layout.
                    continue;
                };
                if is_pointer_inside_card_bounds(px, py, cx, cy, cw, ch) {
                    let ctx = card.style_context();
                    if !ctx.has_class("hovered") {
                        ctx.add_class("hovered");
                    }
                    if s.toast_timers.get(&id).is_some_and(|e| !e.hovered) {
                        newly_hovered_ids.push(id);
                    }
                } else {
                    clear_card_hover_visuals(card);
                }
            } else {
                clear_card_hover_visuals(card);
            }
        }

        let hovered_ids: Vec<u32> = s
            .toast_timers
            .iter()
            .filter_map(|(&id, e)| e.hovered.then_some(id))
            .collect();
        let stale: Vec<u32> = if hovered_ids.is_empty() {
            Vec::new()
        } else {
            // Only treat a hovered card as stale if pointer left the window completely or its
            // mapped geometry is known and no longer contains the pointer.
            stale_hovered_toast_ids(&hovered_ids, pointer_pos, &rects)
                .into_iter()
                .filter(|id| {
                    pointer_pos.is_none()
                        || rects.contains_key(id)
                        || !s.toast_cards.contains_key(id)
                })
                .collect()
        };
        for &id in &stale {
            if let Some(card) = s.toast_cards.get(&id) {
                clear_card_hover_visuals(card);
            }
        }
        (stale, newly_hovered_ids)
    };

    for id in stale_ids {
        resume_toast_timer_if_idle(state_rc, id, Some(false), None);
    }
    for id in newly_hovered_ids {
        pause_toast_timer(state_rc, id, Some(true), None);
    }

    let any_hover = state_rc.try_borrow().is_ok_and(|s| s.has_any_toast_hover());
    if any_hover {
        ensure_toast_hover_guard(state_rc);
    } else if let Ok(mut s) = state_rc.try_borrow_mut() {
        s.stop_toast_hover_guard();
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
        {
            let mut s = state_rc.borrow_mut();
            s.feed_dirty = true;
            s.hide_center();
        }
    } else if from_toast {
        sync_toast_window(state_rc);
        if state_rc.borrow().store.is_center_visible() {
            rebuild_center_feed(state_rc);
        } else {
            mark_feed_dirty_and_schedule_warm(state_rc);
        }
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
        if state_rc.borrow().store.is_center_visible() {
            rebuild_center_feed(state_rc);
        } else {
            mark_feed_dirty_and_schedule_warm(state_rc);
        }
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
    } else {
        mark_feed_dirty_and_schedule_warm(state_rc);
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
    } else {
        mark_feed_dirty_and_schedule_warm(state_rc);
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
    } else {
        mark_feed_dirty_and_schedule_warm(state_rc);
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
    } else {
        mark_feed_dirty_and_schedule_warm(state_rc);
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
    } else {
        mark_feed_dirty_and_schedule_warm(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

fn undo_last_archive_action(state_rc: &Rc<RefCell<DaemonState>>) {
    let restored = state_rc.borrow_mut().store.undo_last_archive();
    if restored.is_empty() {
        return;
    }
    let (had_undo_focus, had_focus_visible) = {
        let mut s = state_rc.borrow_mut();
        let had_undo = s
            .center_window
            .focused_widget()
            .is_some_and(|w| w.is_ancestor(&s.undo_bar));
        let had_vis = s.center_window.gets_focus_visible();
        s.view_mode = CenterViewMode::Active;
        s.hide_undo_bar();
        (had_undo, had_vis)
    };
    schedule_persist_history(state_rc);
    if state_rc.borrow().store.is_center_visible() {
        rebuild_center_feed(state_rc);
        if had_undo_focus {
            state_rc
                .borrow_mut()
                .recover_focus(FocusTarget::FeedOrFallback, had_focus_visible);
        }
    } else {
        mark_feed_dirty_and_schedule_warm(state_rc);
    }
    state_rc.borrow_mut().publish_state();
}

fn switch_center_view(state_rc: &Rc<RefCell<DaemonState>>, target_mode: CenterViewMode) {
    let (changed, had_focus, had_focus_visible) = {
        let mut s = state_rc.borrow_mut();
        if s.view_mode == target_mode {
            return;
        }
        let had_focus = s.center_window.focused_widget().is_some();
        let had_vis = s.center_window.gets_focus_visible();
        s.view_mode = target_mode;
        s.selected_nav = None;
        if target_mode == CenterViewMode::Archive {
            s.hide_undo_bar();
        }
        (true, had_focus, had_vis)
    };
    if changed {
        rebuild_center_feed(state_rc);
        if had_focus || had_focus_visible {
            state_rc
                .borrow_mut()
                .recover_focus(FocusTarget::AfterViewSwitch, had_focus_visible);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardSurface {
    Toast,
    ActiveCenter,
    ArchiveCenter,
}

#[derive(Clone)]
struct CardTime {
    epoch_ms: u64,
    earlier: bool,
    label: Label,
    title: GtkBox,
    app: Label,
}

impl CardTime {
    fn refresh(&self, now: u64) {
        if let Some(row) = self.label.parent().and_downcast::<GtkBox>() {
            self.layout(&row, row.allocated_width(), now);
        }
    }

    fn layout(&self, row: &GtkBox, width: i32, now: u64) -> bool {
        let age = format_relative_time(self.epoch_ms, now);
        let prefix = if self.earlier { "Earlier · " } else { "" };
        let full = format!("{prefix}{age}");
        let measure = |text: &str| self.label.create_pango_layout(Some(text)).pixel_size().0;

        // The icon, urgent badge and unread dot always belong to the first row.
        // Reserve a readable prefix of a long name, or the entire name if shorter.
        let fixed = self.title.preferred_width().0 - self.app.preferred_width().0;
        let name = self
            .app
            .create_pango_layout(Some(&self.app.text()))
            .pixel_size()
            .0;
        let remaining = width - fixed - 8 - name.min(measure("0000000"));
        let crowded = measure(&full) > remaining;
        let wrap = crowded
            && self
                .label
                .settings()
                .and_then(|s| s.gtk_font_name())
                .is_some_and(|font| {
                    gtk::pango::FontDescription::from_string(&font).size() > 10 * gtk::pango::SCALE
                });
        let text = if crowded && !wrap {
            format!("{prefix}{}", compact_relative_time(&age))
        } else {
            full
        };
        let orientation = if wrap {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        };
        let reflow = row.orientation() != orientation;
        if reflow {
            row.set_orientation(orientation);
            row.set_spacing(if wrap { 0 } else { 8 });
            self.label.set_margin_start(if wrap { 24 } else { 0 });
        }
        if self.label.text() != text.as_str() {
            self.label.set_text(&text);
            return true;
        }
        reflow
    }
}

fn build_notification_card(
    state_rc: &Rc<RefCell<DaemonState>>,
    rec: &NotificationRecord,
    surface: CardSurface,
    in_group: bool,
) -> BuiltCard {
    let id = rec.id;
    let is_toast = surface == CardSurface::Toast;
    let is_archive = surface == CardSurface::ArchiveCenter;
    let archive_enabled = state_rc.borrow().config.archive_enabled;
    let has_default_action = !is_archive && !rec.restored_from_disk && rec.has_default_action;
    let is_restored_active = surface == CardSurface::ActiveCenter && rec.restored_from_disk;
    let is_clickable = has_default_action || is_restored_active || is_toast;
    let is_new_this_open = surface == CardSurface::ActiveCenter && {
        let s = state_rc.borrow();
        if s.store.is_center_visible() {
            s.session_new_ids.contains(&id)
        } else {
            s.built_new_ids.contains(&id)
        }
    };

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
        ui::focus::side_mark(&outer);
    }

    let event_box = EventBox::new();
    event_box.set_above_child(false);
    event_box.set_can_focus(!is_toast);
    event_box.set_focus_on_click(false);
    event_box
        .style_context()
        .add_class("kanso-notif-focus-target");
    event_box.add_events(
        EventMask::BUTTON_PRESS_MASK | EventMask::ENTER_NOTIFY_MASK | EventMask::LEAVE_NOTIFY_MASK,
    );
    if let Some(a) = event_box.accessible() {
        let urgent_prefix = if !is_archive && rec.hints.urgency == Urgency::Critical {
            "Urgent — "
        } else {
            ""
        };
        let label = if rec.summary.is_empty() {
            format!("{urgent_prefix}{}", rec.display_app_name)
        } else {
            format!("{urgent_prefix}{}: {}", rec.display_app_name, rec.summary)
        };
        a.set_name(&label);
    }

    let card = GtkBox::new(Orientation::Vertical, 8);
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
    if is_clickable {
        card.style_context().add_class("clickable");
    }

    // 1. Compact Header Strip: [app icon] [app name] ... [dot] [badges + time] [ring?] [↩?] [X]
    let header = GtkBox::new(Orientation::Horizontal, 8);
    let app_icon_img = build_app_icon_image(state_rc, &rec.app_icon, 16);

    let app_label = ui::label(&rec.display_app_name, "kanso-body-medium ku-muted");
    app_label.set_single_line_mode(true);
    app_label.set_ellipsize(EllipsizeMode::End);
    // Let the name use the space left by the age, badges and controls on every surface.
    app_label.set_max_width_chars(1);

    let title = GtkBox::new(Orientation::Horizontal, 8);
    title.pack_start(&app_icon_img, false, false, 0);
    title.pack_start(&app_label, true, true, 0);

    let close_tip: &'static str = match surface {
        CardSurface::Toast => "Hide banner to Notifications",
        CardSurface::ActiveCenter if archive_enabled => "Move to Archive",
        CardSurface::ActiveCenter | CardSurface::ArchiveCenter => "Delete permanently",
    };
    let close_btn = card_icon("window-close-symbolic", close_tip, is_toast);
    if surface == CardSurface::ArchiveCenter
        || (surface == CardSurface::ActiveCenter && !archive_enabled)
    {
        ui::set_action(&close_btn, Action::Destructive);
    }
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
    close_btn.set_valign(Align::Start);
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
        restore_btn.set_valign(Align::Start);
        header.pack_end(&restore_btn, false, false, 0);
    }

    if is_toast
        && state_rc
            .borrow()
            .toast_timers
            .get(&id)
            .is_some_and(|e| e.total_ms > 0)
    {
        let expiry_ring = build_toast_expiry_indicator(state_rc, id);
        header.pack_end(&expiry_ring, false, false, 0);
    }

    if !is_archive && rec.hints.urgency == Urgency::Critical {
        let urgent_box = GtkBox::new(Orientation::Horizontal, 4);
        urgent_box.set_valign(Align::Center);
        urgent_box
            .style_context()
            .add_class("kanso-notif-urgent-tag");
        let urgent_icon = Image::from_icon_name(Some("dialog-warning-symbolic"), IconSize::Menu);
        urgent_icon.set_pixel_size(12);
        urgent_box.add(&urgent_icon);
        urgent_box.add(&ui::label("Urgent", "kanso-micro-strong"));
        title.add(&urgent_box);
    }
    if is_new_this_open {
        let dot = GtkBox::new(Orientation::Horizontal, 0);
        dot.set_size_request(6, 6);
        dot.set_valign(Align::Center);
        dot.style_context().add_class("kanso-notif-unread-dot");
        title.add(&dot);
    }

    let time_tracker = if is_toast {
        header.pack_start(&title, true, true, 0);
        header.pack_end(&ui::label("now", "kanso-body ku-muted"), false, false, 0);
        None
    } else {
        let row = GtkBox::new(Orientation::Vertical, 0);
        row.set_valign(Align::Center);
        let label = ui::label("", "kanso-body ku-muted");
        label.set_halign(Align::Start);
        label.set_margin_start(24);
        row.pack_start(&title, true, true, 0);
        row.pack_start(&label, false, false, 0);
        header.pack_start(&row, true, true, 0);
        let time = CardTime {
            epoch_ms: rec.updated_epoch_ms,
            earlier: is_restored_active && !is_new_this_open,
            label,
            title,
            app: app_label,
        };
        // Seed the preferred height before the feed locks its scroll height.
        // Allow for feed borders and scrollbar, card padding and compact actions.
        let actions = if is_archive { 2 } else { 1 };
        let initial_width = card_width - 8 - 26 - actions * (30 + 8);
        let clock = time.clone();
        row.connect_show(move |row| {
            clock.layout(row, initial_width, now_epoch_ms());
        });
        let clock = time.clone();
        row.connect_size_allocate(move |row, alloc| {
            if clock.layout(row, alloc.width(), now_epoch_ms()) {
                // GTK can ignore a resize requested inside size-allocate. Reclaim the
                // space freed by the compact age after this allocation has finished.
                let weak = row.downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(row) = weak.upgrade() {
                        row.queue_resize();
                    }
                });
            }
        });
        Some(time)
    };

    card.pack_start(&header, false, false, 0);

    // 2. Main Content Row: [optional 44x44 avatar] + [summary + body]
    let pixbuf = load_notification_pixbuf(state_rc, rec);
    let wide_preview = pixbuf
        .as_ref()
        .is_some_and(|c| is_wide_preview_pixbuf(&c.pixbuf));

    let content_row = GtkBox::new(Orientation::Horizontal, ui::GAP);
    if let Some(ref cached_pb) = pixbuf {
        if !wide_preview {
            let avatar = build_rounded_pixbuf_widget(
                state_rc,
                cached_pb,
                AVATAR_SIZE_PX,
                AVATAR_SIZE_PX,
                10.0,
                true,
            );
            content_row.pack_start(&avatar, false, false, 0);
        }
    }

    let text_col = GtkBox::new(Orientation::Vertical, 4);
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
        text_col.pack_start(&summary_lbl, false, false, 0);
    }

    let mut expand_btn: Option<Button> = None;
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
        body_lbl.style_context().add_class("kanso-body");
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
            let toggle_btn = compact_action(Action::Quiet);
            toggle_btn.set_label(if is_expanded {
                "Show less"
            } else {
                "Show more"
            });
            toggle_btn.set_halign(Align::Start);
            let rc = state_rc.clone();
            toggle_btn.connect_clicked(move |_| {
                {
                    let mut s = rc.borrow_mut();
                    if !s.expanded_bodies.remove(&id) {
                        s.expanded_bodies.insert(id);
                    }
                    s.pending_focus_expand_id = Some(id);
                }
                rebuild_center_feed(&rc);
            });
            text_col.pack_start(&toggle_btn, false, false, 0);
            expand_btn = Some(toggle_btn);
        }
    }

    content_row.pack_start(&text_col, true, true, 0);
    card.pack_start(&content_row, false, false, 0);

    // 3. Optional Wide Rich Image Preview
    if wide_preview {
        if let Some(ref cached_pb) = pixbuf {
            let preview_w = if is_toast {
                (card_width - 28).max(160)
            } else {
                let indent = if in_group { GROUP_CHILD_INDENT_PX } else { 0 };
                (state_rc.borrow().config.center_width_px - 68 - indent).max(160)
            };
            let preview =
                build_rounded_pixbuf_widget(state_rc, cached_pb, preview_w, 156, 8.0, false);
            card.pack_start(&preview, false, false, 0);
        }
    }

    // 4. Optional Progress Bar (`value` 0..100 hint)
    if let Some(val) = rec.hints.value {
        let pct = val.clamp(0, 100);
        let bar = ui::styled(ProgressBar::new(), "ku-progress");
        bar.set_fraction(f64::from(pct) / 100.0);
        if let Some(a) = bar.accessible() {
            if rec.summary.is_empty() {
                a.set_name(&format!("Progress: {pct}%"));
            } else {
                a.set_name(&format!("{} progress: {pct}%", rec.summary));
            }
        }
        card.pack_start(&bar, false, false, 0);
    }

    // 5. Optional Inline Reply Field (live notifications only)
    let mut reply_entry: Option<Entry> = None;
    if !is_archive && !rec.restored_from_disk {
        if let Some(ref placeholder) = rec.inline_reply_label {
            let reply_row = GtkBox::new(Orientation::Horizontal, 8);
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
                let card_focus_target = event_box.clone();
                entry.connect_key_press_event(move |e, ev| {
                    if ev.keyval() == gtk::gdk::keys::constants::Escape {
                        // Nested Escape levels (1) & (2): clear non-empty text first,
                        // then blur empty entry back to its owning card / feed.
                        if !e.text().is_empty() {
                            e.set_text("");
                            return glib::Propagation::Stop;
                        }
                        if is_toast {
                            {
                                let mut s = rc.borrow_mut();
                                s.toast_reply_focused_ids.remove(&id);
                                s.update_toast_keyboard_mode();
                                s.toast_window.set_focus(gtk::Widget::NONE);
                            }
                            resume_toast_timer_if_idle(&rc, id, None, Some(false));
                        } else {
                            let mut s = rc.borrow_mut();
                            let keep_visible = s.center_window.gets_focus_visible();
                            if let Some(idx) = s
                                .nav_focus_widgets
                                .iter()
                                .position(|w| w == card_focus_target.upcast_ref::<Widget>())
                            {
                                s.selected_nav = Some(idx);
                            }
                            card_focus_target.grab_focus();
                            s.center_window.set_focus_visible(keep_visible);
                            s.sync_feed_focus_visuals_for(Some(
                                card_focus_target.upcast_ref::<Widget>(),
                            ));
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
            card.pack_start(&reply_row, false, false, 0);
            reply_entry = Some(entry);
        }
    }

    // 6. Optional Action Pill Buttons (live notifications only)
    let visible_actions = rec.visible_actions();
    if !visible_actions.is_empty() {
        let actions_row = GtkBox::new(Orientation::Horizontal, 8);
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
        card.pack_start(&actions_row, false, false, 0);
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
            event_box.connect_motion_notify_event(move |w, ev| {
                if is_motion_event_inside_widget(w, ev) {
                    let needs_pause = rc
                        .try_borrow()
                        .is_ok_and(|s| s.toast_timers.get(&id).is_some_and(|e| !e.hovered));
                    if needs_pause {
                        pause_toast_timer(&rc, id, Some(true), None);
                    }
                }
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
                    .is_ok_and(|s| window_gdk_pointer_pos(&s.toast_window).is_none());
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

    BuiltCard {
        outer,
        event_box,
        card,
        expand_btn,
        reply_entry,
        time_tracker,
    }
}

fn mark_feed_dirty_and_schedule_warm(state_rc: &Rc<RefCell<DaemonState>>) {
    let should_schedule = {
        let mut s = state_rc.borrow_mut();
        s.feed_dirty = true;
        !s.store.is_center_visible() && s.warm_feed_idle.is_none()
    };
    if !should_schedule {
        return;
    }
    let weak = Rc::downgrade(state_rc);
    let src = glib::idle_add_local_full(glib::Priority::LOW, move || {
        if let Some(rc) = weak.upgrade() {
            let should_rebuild = {
                let mut s = rc.borrow_mut();
                s.warm_feed_idle = None;
                s.feed_dirty
                    && !s.store.is_center_visible()
                    && s.view_mode == CenterViewMode::Active
            };
            if should_rebuild {
                rebuild_center_feed_with_layout(&rc, false);
                let mut s = rc.borrow_mut();
                if !s.store.is_center_visible() {
                    s.update_center_max_height_bounds();
                    s.sync_center_scroll_height();
                    s.apply_anchors(false);
                }
            }
        }
        glib::ControlFlow::Break
    });
    let mut s = state_rc.borrow_mut();
    if s.store.is_center_visible() || !s.feed_dirty {
        src.remove();
    } else {
        s.warm_feed_idle = Some(src);
    }
}

/// Expands or collapses a grouped app section in place with a smooth `SlideDown`
/// revealer animation (or instant snap under reduced motion) and clamps focus to the
/// group header whenever collapsing from inside the collapsed section or via Escape/Left.
fn set_group_expanded_in_place(
    state_rc: &Rc<RefCell<DaemonState>>,
    group_key: &str,
    target_expanded: Option<bool>,
    focus_header_on_collapse: bool,
) -> bool {
    let lazy_build = {
        let s = state_rc.borrow();
        let currently_expanded = s.store.is_group_expanded(group_key);
        if let Some(want) = target_expanded {
            if want == currently_expanded {
                return false;
            }
        }
        if !currently_expanded {
            s.feed_entries.iter().find_map(|entry| match entry {
                FeedEntry::Group {
                    group_key: gk,
                    rest_box,
                    rest_ids,
                    rest_populated,
                    ..
                } if gk == group_key && !rest_populated => {
                    let recs: Vec<NotificationRecord> = rest_ids
                        .iter()
                        .filter_map(|id| s.store.get(*id).cloned())
                        .collect();
                    Some((rest_box.clone(), recs))
                }
                _ => None,
            })
        } else {
            None
        }
    };

    let populated_payload = if let Some((rest_box, recs)) = lazy_build {
        let mut built_items = Vec::with_capacity(recs.len());
        let mut built_times = Vec::with_capacity(recs.len());
        for rec in &recs {
            let built = build_notification_card(state_rc, rec, CardSurface::ActiveCenter, true);
            if let Some(t) = built.time_tracker {
                built_times.push(t);
            }
            rest_box.pack_start(&built.outer, false, false, 0);
            built_items.push(GroupChildCard {
                id: rec.id,
                mark_widget: built.outer.upcast(),
                focus_widget: built.event_box.upcast(),
                card: built.card,
                expand_btn: built.expand_btn,
                reply_entry: built.reply_entry,
            });
        }
        rest_box.show_all();
        Some((built_items, built_times))
    } else {
        None
    };

    let (expanded, revealer_opt, from_win_h, target_feed_h) = {
        let mut s = state_rc.borrow_mut();
        if let Some((built_items, built_times)) = populated_payload {
            for entry in &mut s.feed_entries {
                if let FeedEntry::Group {
                    group_key: gk,
                    rest_populated,
                    rest_items,
                    ..
                } = entry
                {
                    if gk == group_key && !*rest_populated {
                        *rest_items = built_items;
                        *rest_populated = true;
                        s.live_time_labels.extend(built_times);
                        break;
                    }
                }
            }
        }
        let currently_expanded = s.store.is_group_expanded(group_key);
        if let Some(want) = target_expanded {
            if want == currently_expanded {
                return false;
            }
        }
        s.hide_center_tooltip();
        let had_focus_visible = s.center_window.gets_focus_visible();
        let prev_focused = s.center_window.focused_widget();
        let prev_h = if s.store.is_center_visible() && s.center_window.is_mapped() {
            s.center_window.allocated_height()
        } else {
            0
        };
        let expanded = s.store.toggle_group_expanded(group_key);
        let mut rev = None;
        let mut target_feed = None;
        let mut focus_was_in_rest = false;
        let mut header_focus_widget: Option<Widget> = None;

        for entry in &s.feed_entries {
            if let FeedEntry::Group {
                group_key: gk,
                display_app_name,
                total_count,
                more_count,
                header_focus,
                header_chevron,
                rest_revealer,
                rest_box,
                toggle_btn,
                toggle_icon,
                toggle_label,
                ..
            } = entry
            {
                if gk == group_key {
                    focus_was_in_rest = prev_focused
                        .as_ref()
                        .is_some_and(|w| w.is_ancestor(rest_revealer));
                    header_focus_widget = Some(header_focus.clone());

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
                    if let Some(a) = header_focus.accessible() {
                        a.set_name(&format!(
                            "{display_app_name} ({total_count} notifications, {})",
                            if expanded { "expanded" } else { "collapsed" }
                        ));
                    }
                    if let Some(a) = toggle_btn.accessible() {
                        if expanded {
                            a.set_name(&format!(
                                "Show fewer notifications from {display_app_name}"
                            ));
                        } else {
                            a.set_name(&format!(
                                "Show {more_count} more notifications from {display_app_name}"
                            ));
                        }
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

        if !expanded && (focus_header_on_collapse || focus_was_in_rest) {
            if let Some(header_idx) = s.nav_items.iter().position(
                |it| matches!(it, CenterNavItem::GroupHeader { group_key: gk } if gk == group_key),
            ) {
                s.selected_nav = Some(header_idx);
                if let Some(hw) = header_focus_widget {
                    hw.grab_focus();
                    s.center_window.set_focus_visible(had_focus_visible);
                    s.sync_feed_focus_visuals_for(Some(&hw));
                    s.scroll_nav_into_view(header_idx);
                }
            }
        }
        (expanded, rev, prev_h, target_feed)
    };

    if let Some(revealer) = revealer_opt {
        revealer.set_transition_duration(if animations_enabled(&revealer) {
            GROUP_REVEAL_DURATION_MS
        } else {
            0
        });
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
    true
}

fn toggle_group_in_place(state_rc: &Rc<RefCell<DaemonState>>, group_key: &str) {
    set_group_expanded_in_place(state_rc, group_key, None, false);
}

fn rebuild_center_feed(state_rc: &Rc<RefCell<DaemonState>>) {
    rebuild_center_feed_with_layout(state_rc, true);
}

fn rebuild_center_feed_with_layout(state_rc: &Rc<RefCell<DaemonState>>, update_layout: bool) {
    let (
        view_mode,
        from_win_h,
        archive_enabled,
        center_width_px,
        prev_focused,
        had_focus_in_feed,
        had_focus_visible,
        pending_expand_id,
    ) = {
        let mut s = state_rc.borrow_mut();
        s.hide_center_tooltip();
        reset_window_cursor(&s.center_window);
        let prev_focused = s.center_window.focused_widget();
        let had_focus_in_feed = prev_focused
            .as_ref()
            .is_some_and(|w| w.is_ancestor(&s.center_feed));
        let had_focus_visible = s.center_window.gets_focus_visible();
        let pending_expand_id = s.pending_focus_expand_id.take();
        let prev_h = if s.store.is_center_visible() && s.center_window.is_mapped() {
            s.center_window.allocated_height()
        } else {
            0
        };
        if s.view_mode == CenterViewMode::Active {
            s.built_new_ids = if s.store.is_center_visible() {
                s.session_new_ids.clone()
            } else {
                s.store.unread_active_ids()
            };
        } else {
            s.built_new_ids.clear();
        }
        (
            s.view_mode,
            prev_h,
            s.config.archive_enabled,
            s.config.center_width_px,
            prev_focused,
            had_focus_in_feed,
            had_focus_visible,
            pending_expand_id,
        )
    };

    let feed = state_rc.borrow().center_feed.clone();
    for child in feed.children() {
        feed.remove(&child);
    }

    let mut feed_entries = Vec::new();
    let mut live_time_labels = Vec::new();
    let reveal_duration = if animations_enabled(&feed) {
        GROUP_REVEAL_DURATION_MS
    } else {
        0
    };

    match view_mode {
        CenterViewMode::Active => {
            let (groups, records_snapshot) = {
                let s = state_rc.borrow();
                let groups = s.store.build_center_groups();
                let mut map = HashMap::new();
                for g in &groups {
                    if let Some(&first_id) = g.ids.first() {
                        if let Some(rec) = s.store.get(first_id) {
                            map.insert(first_id, rec.clone());
                        }
                    }
                    if g.expanded {
                        for &id in g.ids.iter().skip(1) {
                            if let Some(rec) = s.store.get(id) {
                                map.insert(id, rec.clone());
                            }
                        }
                    }
                }
                (groups, map)
            };

            for group in groups {
                if group.ids.len() == 1 {
                    let id = group.ids[0];
                    if let Some(rec) = records_snapshot.get(&id) {
                        let built = build_notification_card(
                            state_rc,
                            rec,
                            CardSurface::ActiveCenter,
                            false,
                        );
                        feed_entries.push(FeedEntry::Single {
                            item: CenterNavItem::Single(id),
                            mark_widget: built.outer.clone().upcast(),
                            focus_widget: built.event_box.clone().upcast(),
                            card: built.card,
                            expand_btn: built.expand_btn,
                            reply_entry: built.reply_entry,
                        });
                        if let Some(t) = built.time_tracker {
                            live_time_labels.push(t);
                        }
                        feed.pack_start(&built.outer, false, false, 0);
                    }
                } else {
                    let Some(&first_id) = group.ids.first() else {
                        continue;
                    };
                    let Some(first_rec) = records_snapshot.get(&first_id) else {
                        continue;
                    };
                    let total_count = group.ids.len();
                    let more_count = total_count.saturating_sub(1);
                    let group_box = GtkBox::new(Orientation::Vertical, 0);
                    group_box.set_hexpand(true);
                    group_box.set_halign(Align::Fill);

                    // 1. Separate Group Header Bubble (app icon + name + count + chevron + close)
                    let header_outer = GtkBox::new(Orientation::Vertical, 0);
                    header_outer.set_hexpand(true);
                    header_outer.set_halign(Align::Fill);
                    ui::focus::side_mark(&header_outer);

                    let header_event = EventBox::new();
                    header_event.set_above_child(false);
                    header_event.set_can_focus(true);
                    header_event.set_focus_on_click(false);
                    header_event
                        .style_context()
                        .add_class("kanso-notif-focus-target");
                    header_event.add_events(
                        EventMask::BUTTON_PRESS_MASK
                            | EventMask::ENTER_NOTIFY_MASK
                            | EventMask::LEAVE_NOTIFY_MASK,
                    );
                    if let Some(a) = header_event.accessible() {
                        a.set_name(&format!(
                            "{} ({total_count} notifications, {})",
                            group.display_app_name,
                            if group.expanded {
                                "expanded"
                            } else {
                                "collapsed"
                            }
                        ));
                    }
                    attach_pointer_cursor(&header_event);

                    let header_card = GtkBox::new(Orientation::Horizontal, 8);
                    header_card.set_hexpand(true);
                    header_card.set_halign(Align::Fill);
                    header_card
                        .style_context()
                        .add_class("kanso-notif-group-header-bubble");

                    let icon = build_app_icon_image(state_rc, &group.app_icon, 16);

                    let title = Label::new(Some(&group.display_app_name));
                    title.set_halign(Align::Fill);
                    title.set_xalign(0.0);
                    title.set_hexpand(true);
                    title.set_max_width_chars(1);
                    title.set_ellipsize(EllipsizeMode::End);
                    title.style_context().add_class("kanso-body-medium");

                    let count_pill = Label::new(Some(&total_count.to_string()));
                    count_pill.set_valign(Align::Center);
                    count_pill.style_context().add_class("kanso-micro-strong");
                    count_pill
                        .style_context()
                        .add_class("kanso-notif-group-count-pill");
                    count_pill.style_context().add_class("ku-muted");

                    let chevron_name = if group.expanded {
                        "pan-up-symbolic"
                    } else {
                        "pan-down-symbolic"
                    };
                    let header_chevron = Image::from_icon_name(Some(chevron_name), IconSize::Menu);
                    header_chevron.set_pixel_size(14);
                    header_chevron.set_valign(Align::Center);
                    header_chevron.style_context().add_class("ku-muted");

                    let clear_grp_tip = if archive_enabled {
                        "Archive app group"
                    } else {
                        "Delete permanently"
                    };
                    let clear_grp_btn = card_icon("window-close-symbolic", clear_grp_tip, false);
                    if !archive_enabled {
                        ui::set_action(&clear_grp_btn, Action::Destructive);
                    }
                    attach_center_tooltip(state_rc, &clear_grp_btn, move |_| {
                        Some(clear_grp_tip.to_string())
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
                    header_card.pack_end(&header_chevron, false, false, 0);
                    header_card.pack_end(&count_pill, false, false, 0);
                    header_event.add(&header_card);
                    header_outer.pack_start(&header_event, false, false, 0);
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
                    group_box.pack_start(&header_outer, false, false, 0);

                    // 2. Newest Notification Card (indented with start margin)
                    let first_built = build_notification_card(
                        state_rc,
                        first_rec,
                        CardSurface::ActiveCenter,
                        true,
                    );
                    first_built.outer.set_margin_start(GROUP_CHILD_INDENT_PX);
                    first_built.outer.set_margin_top(8);
                    if let Some(t) = first_built.time_tracker {
                        live_time_labels.push(t);
                    }
                    group_box.pack_start(&first_built.outer, false, false, 0);

                    // 3. Remaining Notifications inside Animated SlideDown Revealer
                    let rest_box = GtkBox::new(Orientation::Vertical, 8);
                    rest_box.set_hexpand(true);
                    rest_box.set_halign(Align::Fill);
                    rest_box.set_margin_start(GROUP_CHILD_INDENT_PX);
                    rest_box.set_margin_top(8);

                    let rest_ids: Vec<u32> = group.ids.iter().skip(1).copied().collect();
                    let rest_populated = group.expanded;
                    let mut rest_items = Vec::new();
                    if group.expanded {
                        for &id in &rest_ids {
                            if let Some(rec) = records_snapshot.get(&id) {
                                let built = build_notification_card(
                                    state_rc,
                                    rec,
                                    CardSurface::ActiveCenter,
                                    true,
                                );
                                if let Some(t) = built.time_tracker {
                                    live_time_labels.push(t);
                                }
                                rest_box.pack_start(&built.outer, false, false, 0);
                                rest_items.push(GroupChildCard {
                                    id,
                                    mark_widget: built.outer.upcast(),
                                    focus_widget: built.event_box.upcast(),
                                    card: built.card,
                                    expand_btn: built.expand_btn,
                                    reply_entry: built.reply_entry,
                                });
                            }
                        }
                    }

                    let rest_revealer = Revealer::new();
                    rest_revealer.set_transition_type(RevealerTransitionType::SlideDown);
                    rest_revealer.set_transition_duration(reveal_duration);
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

                    // 4. Shared Compact Focusable "+X more" / "Show less" Toggle Button
                    let toggle_btn = compact_action(Action::Quiet);
                    toggle_btn.set_hexpand(true);
                    toggle_btn.set_halign(Align::Fill);
                    toggle_btn.set_margin_start(GROUP_CHILD_INDENT_PX);
                    toggle_btn.set_margin_top(8);
                    ui::focus::side_mark(&toggle_btn);
                    if let Some(a) = toggle_btn.accessible() {
                        if group.expanded {
                            a.set_name(&format!(
                                "Show fewer notifications from {}",
                                group.display_app_name
                            ));
                        } else {
                            a.set_name(&format!(
                                "Show {more_count} more notifications from {}",
                                group.display_app_name
                            ));
                        }
                    }

                    let toggle_inner = GtkBox::new(Orientation::Horizontal, 4);
                    toggle_inner.set_halign(Align::Center);
                    toggle_inner.set_hexpand(true);

                    let toggle_icon = Image::from_icon_name(Some(chevron_name), IconSize::Menu);
                    toggle_icon.set_pixel_size(14);
                    toggle_icon.set_valign(Align::Center);

                    let toggle_text = if group.expanded {
                        "Show less".to_string()
                    } else {
                        format!("+{more_count} more")
                    };
                    let toggle_label = Label::new(Some(&toggle_text));
                    toggle_label.set_valign(Align::Center);

                    toggle_inner.pack_start(&toggle_icon, false, false, 0);
                    toggle_inner.pack_start(&toggle_label, false, false, 0);
                    toggle_btn.add(&toggle_inner);
                    {
                        let rc = state_rc.clone();
                        let gk = group.group_key.clone();
                        toggle_btn.connect_clicked(move |_| {
                            toggle_group_in_place(&rc, &gk);
                        });
                    }
                    group_box.pack_start(&toggle_btn, false, false, 0);

                    feed_entries.push(FeedEntry::Group {
                        group_key: group.group_key,
                        display_app_name: group.display_app_name,
                        total_count,
                        more_count,
                        header_mark: header_outer.upcast(),
                        header_focus: header_event.upcast(),
                        header_card,
                        header_chevron,
                        first_id,
                        first_mark: first_built.outer.upcast(),
                        first_focus: first_built.event_box.upcast(),
                        first_card: first_built.card,
                        first_expand_btn: first_built.expand_btn,
                        first_reply_entry: first_built.reply_entry,
                        rest_revealer,
                        rest_box,
                        rest_ids,
                        rest_populated,
                        rest_items,
                        toggle_btn,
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
                let built =
                    build_notification_card(state_rc, rec, CardSurface::ArchiveCenter, false);
                feed_entries.push(FeedEntry::Single {
                    item: CenterNavItem::Archived(rec.id),
                    mark_widget: built.outer.clone().upcast(),
                    focus_widget: built.event_box.clone().upcast(),
                    card: built.card,
                    expand_btn: built.expand_btn,
                    reply_entry: built.reply_entry,
                });
                if let Some(t) = built.time_tracker {
                    live_time_labels.push(t);
                }
                feed.pack_start(&built.outer, false, false, 0);
            }
        }
    }

    feed.show_all();

    let is_visible = {
        let mut s = state_rc.borrow_mut();
        s.feed_entries = feed_entries;
        s.live_time_labels = live_time_labels;
        s.built_view_mode = view_mode;
        s.built_archive_enabled = archive_enabled;
        s.built_center_width_px = center_width_px;
        s.feed_dirty = false;
        s.cancel_warm_feed_idle();
        s.sync_nav_from_feed_entries();
        s.sync_center_header_and_banners();
        if s.store.is_center_visible() {
            if let Some(eid) = pending_expand_id {
                if had_focus_in_feed || had_focus_visible {
                    s.recover_focus(FocusTarget::ExpandButton(eid), had_focus_visible);
                }
            } else if had_focus_in_feed {
                s.recover_focus(FocusTarget::FeedOrFallback, had_focus_visible);
            } else if prev_focused
                .as_ref()
                .is_some_and(|w| !s.is_widget_focus_usable(w))
            {
                s.recover_focus(FocusTarget::KeepOrBest, had_focus_visible);
            } else {
                s.sync_feed_focus_visuals();
            }
        }
        s.store.is_center_visible()
    };
    if update_layout && is_visible {
        animate_center_height(state_rc, from_win_h, None, CENTER_RESIZE_DURATION_MS);
    }
    if is_visible {
        let weak = Rc::downgrade(state_rc);
        glib::idle_add_local_once(move || {
            if let Some(rc) = weak.upgrade() {
                if let Ok(s) = rc.try_borrow() {
                    if s.store.is_center_visible() {
                        s.sync_center_cards_hover();
                    }
                }
            }
        });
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
            s.store.focused_output().map(str::to_owned),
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
            s.reset_toast_input_region();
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

    let overflow_chip = if overflow_count > 0 {
        let chip = GtkBox::new(Orientation::Horizontal, 0);
        chip.style_context().add_class("kanso-notif-overflow-chip");
        chip.set_halign(if state_rc.borrow().toast_anchor.anchor_right {
            Align::End
        } else {
            Align::Start
        });
        let btn = compact_action(Action::Quiet);
        btn.set_label(&format!("+{overflow_count} more in Notifications"));
        btn.set_can_focus(false);
        let rc = state_rc.clone();
        btn.connect_clicked(move |_| {
            DaemonState::show_center(&rc, None);
        });
        chip.pack_start(&btn, false, false, 0);
        Some(chip)
    } else {
        None
    };

    if newest_at_bottom {
        if let Some(ref chip) = overflow_chip {
            stack_box.pack_start(chip, false, false, 0);
        }
    }

    let mut new_cards = HashMap::new();
    let newest_id = visible_ids.first().copied();
    let toast_anim_on = animations_enabled(&stack_box);
    let can_animate_newest =
        toast_anim_on && state_rc.borrow().toast_window.is_mapped() && records.len() > 1;
    let transition = if newest_at_bottom {
        RevealerTransitionType::SlideUp
    } else {
        RevealerTransitionType::SlideDown
    };

    for rec in &records {
        let id = rec.id;
        let built = build_notification_card(state_rc, rec, CardSurface::Toast, false);
        let revealer = Revealer::new();
        revealer.set_transition_type(transition);
        revealer.set_transition_duration(if toast_anim_on { 180 } else { 0 });
        revealer.add(&built.outer);

        let already_shown = state_rc.borrow().toast_cards.contains_key(&id);
        // Only start collapsed when animations are enabled and the layer-shell toast window is
        // already mapped with at least one other revealed card; starting collapsed on a hidden
        // 0->1 surface commits a 0-height buffer that never receives wl_surface.frame ticks on Wayland.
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
        new_cards.insert(id, built.card);
    }

    if !newest_at_bottom {
        if let Some(ref chip) = overflow_chip {
            stack_box.pack_start(chip, false, false, 0);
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
            if let Ok(mut s) = rc.try_borrow_mut() {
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
        mark_feed_dirty_and_schedule_warm(state_rc);
    } else if state_rc.borrow().store.is_center_visible() {
        {
            let mut s = state_rc.borrow_mut();
            if s.store.get(outcome.id).is_some_and(|r| r.in_center) {
                s.session_new_ids.insert(outcome.id);
            }
        }
        rebuild_center_feed(state_rc);
    } else {
        mark_feed_dirty_and_schedule_warm(state_rc);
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
    } else {
        mark_feed_dirty_and_schedule_warm(state_rc);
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
            } else {
                mark_feed_dirty_and_schedule_warm(state_rc);
            }
            state_rc.borrow_mut().publish_state();
            state_rc.borrow().status_response(false, false)
        }
        IpcRequest::DismissToasts { app, id, on_paste } => {
            let (dismissed_ids, outcome) = {
                let mut s = state_rc.borrow_mut();
                let (ids, outcome) = s.store.dismiss_toasts_for_request(
                    app.as_deref(),
                    id,
                    on_paste,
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
                } else {
                    mark_feed_dirty_and_schedule_warm(state_rc);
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
            } else {
                mark_feed_dirty_and_schedule_warm(state_rc);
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
                } else {
                    mark_feed_dirty_and_schedule_warm(state_rc);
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
                s.image_cache.clear_all();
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
            if state_rc.borrow().store.is_center_visible() {
                rebuild_center_feed(state_rc);
            } else {
                mark_feed_dirty_and_schedule_warm(state_rc);
            }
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
                                s2.image_cache.clear_theme_icons();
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
                            if rc2.borrow().store.is_center_visible() {
                                rebuild_center_feed(&rc2);
                            } else {
                                mark_feed_dirty_and_schedule_warm(&rc2);
                            }
                        }
                    },
                ));
            });
            monitors.push(mon);
        }
    }
    monitors
}

fn build_daemon_state(paths: KansoNotificationPaths) -> Rc<RefCell<DaemonState>> {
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
    extrude_anim.set_anchor_geometry(&anchor);
    apply_extruded_classes(center_frame.upcast_ref(), &center_window, &anchor);

    // Sticky Single-Row Header (adapts cleanly between Active & Archive views)
    let header_bar = GtkBox::new(Orientation::Horizontal, 8);
    header_bar.style_context().add_class("kanso-notif-header");

    let center_back_btn = card_icon("go-previous-symbolic", "Back to Notifications", false);

    let center_title_lbl = Label::new(Some("Notifications"));
    center_title_lbl.set_halign(Align::Start);
    center_title_lbl.set_ellipsize(EllipsizeMode::End);
    center_title_lbl.style_context().add_class("kanso-heading");

    let center_count_pill = Label::new(Some("0"));
    center_count_pill
        .style_context()
        .add_class("kanso-micro-strong");
    center_count_pill
        .style_context()
        .add_class("kanso-notif-count-pill");
    center_count_pill.set_valign(Align::Center);

    let center_dnd_toggle =
        Toggle::with_icon("notifications-disabled-symbolic", "Mute", store.is_dnd()).compact();
    center_dnd_toggle.button().set_focus_on_click(false);
    if let Some(a) = center_dnd_toggle.button().accessible() {
        a.set_name(if store.is_dnd() {
            "Unmute notifications"
        } else {
            "Mute notifications"
        });
    }

    let center_clear_btn = compact_action(if config.archive_enabled {
        Action::Quiet
    } else {
        Action::Destructive
    });
    center_clear_btn.set_label("Clear All");
    let center_delete_all_btn = compact_action(Action::Destructive);
    center_delete_all_btn.set_label("Delete All");
    center_delete_all_btn.set_valign(Align::Center);
    if let Some(a) = center_delete_all_btn.accessible() {
        a.set_name("Delete all archived notifications");
    }

    header_bar.pack_start(&center_back_btn, false, false, 0);
    header_bar.pack_start(&center_title_lbl, false, false, 0);
    header_bar.pack_start(&center_count_pill, false, false, 0);
    header_bar.pack_end(&center_clear_btn, false, false, 0);
    header_bar.pack_end(center_dnd_toggle.widget(), false, false, 0);

    // Conditional Auto-Paused Inhibitor Banner (shared .ku-notice)
    let inhibit_banner = GtkBox::new(Orientation::Horizontal, 8);
    inhibit_banner.style_context().add_class("ku-notice");
    inhibit_banner
        .style_context()
        .add_class("kanso-notif-banner");
    let inhibit_icon = ui::icon("notifications-disabled-symbolic");
    inhibit_icon.set_valign(Align::Center);
    let inhibit_label = Label::new(Some("Popups paused"));
    inhibit_label.set_halign(Align::Fill);
    inhibit_label.set_valign(Align::Center);
    inhibit_label.set_xalign(0.0);
    inhibit_label.set_hexpand(true);
    inhibit_label.set_line_wrap(true);
    inhibit_label.set_line_wrap_mode(WrapMode::WordChar);
    inhibit_label.set_max_width_chars(1);
    inhibit_label.style_context().add_class("kanso-body");
    let inhibit_resume_btn = compact_action(Action::Quiet);
    inhibit_resume_btn.set_label("Resume");
    inhibit_resume_btn.set_valign(Align::Center);
    inhibit_banner.pack_start(&inhibit_icon, false, false, 0);
    inhibit_banner.pack_start(&inhibit_label, true, true, 0);
    inhibit_banner.pack_end(&inhibit_resume_btn, false, false, 0);

    // Inline Auto-Dismissing Undo Bar (shared .ku-notice with symbolic icon)
    let undo_bar = GtkBox::new(Orientation::Horizontal, 8);
    undo_bar.set_no_show_all(true);
    undo_bar.style_context().add_class("ku-notice");
    undo_bar.style_context().add_class("kanso-notif-banner");
    let undo_icon = ui::icon("edit-undo-symbolic");
    undo_icon.set_valign(Align::Center);
    let undo_label = Label::new(Some("Moved to Archive"));
    undo_label.set_halign(Align::Fill);
    undo_label.set_valign(Align::Center);
    undo_label.set_xalign(0.0);
    undo_label.set_hexpand(true);
    undo_label.set_line_wrap(true);
    undo_label.set_line_wrap_mode(WrapMode::WordChar);
    undo_label.set_max_width_chars(1);
    undo_label.style_context().add_class("kanso-body");
    let undo_btn = compact_action(Action::Quiet);
    undo_btn.set_label("Undo");
    undo_btn.set_valign(Align::Center);
    undo_bar.pack_start(&undo_icon, false, false, 0);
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

    let center_feed = GtkBox::new(Orientation::Vertical, 8);
    center_feed.set_hexpand(true);
    center_feed.set_halign(Align::Fill);
    center_feed.style_context().add_class("kanso-notif-feed");
    center_scroll.add(&center_feed);

    // Calm Empty State (fills exact same fixed width as feed; only height adapts)
    let center_empty_host = GtkBox::new(Orientation::Vertical, 0);
    center_empty_host.set_hexpand(true);
    center_empty_host.set_halign(Align::Fill);

    let center_empty_box = GtkBox::new(Orientation::Vertical, 8);
    center_empty_box.set_hexpand(true);
    center_empty_box.set_halign(Align::Fill);
    center_empty_box.set_valign(Align::Center);
    center_empty_box
        .style_context()
        .add_class("kanso-notif-empty-box");
    let center_empty_icon =
        Image::from_icon_name(Some("kanso-notifications-symbolic"), IconSize::Dialog);
    center_empty_icon.set_pixel_size(32);
    center_empty_icon.set_halign(Align::Center);
    center_empty_icon
        .style_context()
        .add_class("kanso-notif-empty-icon");
    center_empty_icon.style_context().add_class("ku-muted");
    let center_empty_title = Label::new(Some("You're all caught up"));
    center_empty_title.set_halign(Align::Center);
    center_empty_title
        .style_context()
        .add_class("kanso-body-strong");
    let center_empty_sub = Label::new(Some("No notifications right now."));
    center_empty_sub.set_halign(Align::Fill);
    center_empty_sub.set_xalign(0.5);
    center_empty_sub.set_justify(gtk::Justification::Center);
    center_empty_sub.set_line_wrap(true);
    center_empty_sub.set_line_wrap_mode(WrapMode::WordChar);
    center_empty_sub.set_max_width_chars(1);
    center_empty_sub.style_context().add_class("kanso-body");
    center_empty_sub.style_context().add_class("ku-muted");
    center_empty_box.pack_start(&center_empty_icon, false, false, 0);
    center_empty_box.pack_start(&center_empty_title, false, false, 0);
    center_empty_box.pack_start(&center_empty_sub, false, false, 0);
    center_empty_host.pack_start(&center_empty_box, true, true, 0);

    // Persistent Transparent Bottom Footer (identical 3-zone structure across Active & Archive views)
    let center_footer = GtkBox::new(Orientation::Horizontal, 0);
    center_footer.set_hexpand(true);
    center_footer.set_halign(Align::Fill);
    center_footer
        .style_context()
        .add_class("kanso-notif-footer");

    let center_archive_btn = compact_action(Action::Quiet);
    center_archive_btn.set_halign(Align::End);
    if let Some(a) = center_archive_btn.accessible() {
        a.set_name("Archived notifications");
    }
    let archive_inner = GtkBox::new(Orientation::Horizontal, 8);
    archive_inner.set_halign(Align::Center);
    let archive_icon = Image::from_icon_name(Some("document-open-recent-symbolic"), IconSize::Menu);
    archive_icon.set_pixel_size(14);
    let archive_lbl = Label::new(Some("Archived"));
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

    let center_footer_archive_row = GtkBox::new(Orientation::Vertical, 4);
    center_footer_archive_row.set_hexpand(true);
    center_footer_archive_row.set_halign(Align::Fill);
    let center_archive_note = Label::new(Some("Archive gets cleared on log out"));
    center_archive_note.set_halign(Align::Fill);
    center_archive_note.set_valign(Align::Center);
    center_archive_note.set_xalign(0.0);
    center_archive_note.set_hexpand(true);
    center_archive_note.set_line_wrap(true);
    center_archive_note.set_line_wrap_mode(WrapMode::WordChar);
    center_archive_note.set_max_width_chars(1);
    center_archive_note
        .style_context()
        .add_class("kanso-caption");
    center_archive_note.style_context().add_class("ku-muted");
    let center_footer_back_btn = compact_action(Action::Quiet);
    center_footer_back_btn.set_valign(Align::Center);
    if let Some(a) = center_footer_back_btn.accessible() {
        a.set_name("Back to Notifications");
    }
    let back_footer_inner = GtkBox::new(Orientation::Horizontal, 4);
    let back_footer_icon = Image::from_icon_name(Some("go-previous-symbolic"), IconSize::Menu);
    back_footer_icon.set_pixel_size(14);
    let back_footer_lbl = Label::new(Some("Notifications"));
    back_footer_inner.pack_start(&back_footer_icon, false, false, 0);
    back_footer_inner.pack_start(&back_footer_lbl, false, false, 0);
    center_footer_back_btn.add(&back_footer_inner);

    let archive_footer_actions = GtkBox::new(Orientation::Horizontal, 8);
    archive_footer_actions.set_hexpand(true);
    archive_footer_actions.set_halign(Align::Fill);
    archive_footer_actions.pack_start(&center_delete_all_btn, false, false, 0);
    archive_footer_actions.pack_end(&center_footer_back_btn, false, false, 0);

    center_footer_archive_row.pack_start(&center_archive_note, false, false, 0);
    center_footer_archive_row.pack_start(&archive_footer_actions, false, false, 0);

    center_footer.pack_end(&center_archive_btn, false, false, 0);
    center_footer.pack_start(&center_footer_archive_row, true, true, 0);

    center_frame.pack_start(&header_bar, false, false, 0);
    center_frame.pack_start(&inhibit_banner, false, false, 0);
    center_frame.pack_start(&center_scroll, true, true, 0);
    center_frame.pack_start(&center_empty_host, true, true, 0);
    center_frame.pack_start(&undo_bar, false, false, 0);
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
        .add_class("kanso-caption");
    center_tooltip_lbl
        .style_context()
        .add_class("kanso-notif-tooltip");
    center_overlay.add_overlay(&center_tooltip_lbl);
    center_overlay.set_overlay_pass_through(&center_tooltip_lbl, true);

    center_overlay.show_all();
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
    toast_tooltip_lbl.style_context().add_class("kanso-caption");
    toast_tooltip_lbl
        .style_context()
        .add_class("kanso-notif-tooltip");
    toast_overlay.add_overlay(&toast_tooltip_lbl);
    toast_overlay.set_overlay_pass_through(&toast_tooltip_lbl, true);

    toast_window.add(&toast_overlay);

    let init_archive_enabled = config.archive_enabled;
    let init_center_width_px = config.center_width_px;
    let suppress_dnd_toggle = Rc::new(Cell::new(false));
    let state = Rc::new(RefCell::new(DaemonState {
        paths,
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
        last_backdrop_input_shape: None,
        last_toast_input_shape: None,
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
        center_footer,
        center_footer_archive_row,
        center_archive_note,
        center_footer_back_btn: center_footer_back_btn.clone(),
        center_dnd_toggle: center_dnd_toggle.clone(),
        suppress_dnd_toggle: suppress_dnd_toggle.clone(),
        center_clear_btn: center_clear_btn.clone(),
        center_delete_all_btn: center_delete_all_btn.clone(),
        inhibit_banner,
        inhibit_label,
        inhibit_resume_btn: inhibit_resume_btn.clone(),
        undo_bar,
        undo_label,
        undo_btn: undo_btn.clone(),
        undo_bar_timer: None,
        center_scroll,
        center_feed,
        center_empty_host,
        center_empty_icon,
        center_empty_title,
        center_empty_sub,
        expanded_bodies: HashSet::new(),
        session_new_ids: HashSet::new(),
        built_new_ids: HashSet::new(),
        built_view_mode: CenterViewMode::Active,
        built_archive_enabled: init_archive_enabled,
        built_center_width_px: init_center_width_px,
        feed_dirty: true,
        warm_feed_idle: None,
        image_cache: ImageCache::default(),
        feed_entries: Vec::new(),
        nav_items: Vec::new(),
        nav_cards: Vec::new(),
        nav_focus_widgets: Vec::new(),
        nav_mark_widgets: Vec::new(),
        nav_reply_entries: Vec::new(),
        pending_focus_expand_id: None,
        live_time_labels: Vec::new(),
        selected_nav: None,
        center_tick_timer: None,
        toast_stack_box: toast_stack_box.clone(),
        toast_tooltip_lbl,
        toast_tooltip_timer: None,
        toast_hover_guard_timer: None,
        in_toast_hover_guard: false,
        cursor_query_pending: false,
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
    }));

    state.borrow_mut().self_weak = Rc::downgrade(&state);

    if let Some(theme) = IconTheme::default() {
        let weak = Rc::downgrade(&state);
        theme.connect_changed(move |_| {
            if let Some(rc) = weak.upgrade() {
                if let Ok(mut s) = rc.try_borrow_mut() {
                    s.image_cache.clear_theme_icons();
                    if !s.store.is_center_visible() {
                        s.feed_dirty = true;
                    }
                }
            }
        });
    }

    // Keep leading feed side-marks synchronized with keyboard focus visibility and focused widget.
    {
        let weak = Rc::downgrade(&state);
        center_window.connect_focus_visible_notify(move |_| {
            if let Some(rc) = weak.upgrade() {
                if let Ok(s) = rc.try_borrow() {
                    s.sync_feed_focus_visuals();
                }
            }
        });
    }
    {
        let weak = Rc::downgrade(&state);
        center_window.connect_set_focus(move |_, focused| {
            if let Some(rc) = weak.upgrade() {
                if let Ok(mut s) = rc.try_borrow_mut() {
                    if let Some(f) = focused {
                        if let Some(idx) = s.nav_focus_widgets.iter().position(|w| w == f) {
                            s.selected_nav = Some(idx);
                        }
                    }
                    s.sync_feed_focus_visuals_for(focused);
                }
            }
        });
    }

    // Wire Center header, footer, and navigation buttons + strictly in-window hover tooltips
    attach_center_tooltip(&state, &center_back_btn, |_| {
        Some("Back to Notifications (Esc)".to_string())
    });
    attach_center_tooltip(&state, &center_footer_back_btn, |_| {
        Some("Back to Notifications (Esc)".to_string())
    });
    attach_center_tooltip(&state, center_dnd_toggle.button(), |s| {
        Some(if s.store.is_dnd() {
            "Unmute notifications (D)".to_string()
        } else {
            "Mute notifications (D)".to_string()
        })
    });
    attach_center_tooltip(&state, &center_clear_btn, |s| {
        Some(if s.config.archive_enabled {
            "Archive all notifications".to_string()
        } else {
            "Clear all permanently".to_string()
        })
    });
    attach_center_tooltip(&state, &center_delete_all_btn, |_| {
        Some("Delete all archived".to_string())
    });
    attach_center_tooltip(&state, &center_archive_btn, |s| {
        let count = s.store.archive_len();
        Some(if count > 0 {
            format!("{count} dismissed this session (A)")
        } else {
            "Session Archive (A)".to_string()
        })
    });
    {
        let rc = state.clone();
        center_archive_btn.connect_clicked(move |_| {
            switch_center_view(&rc, CenterViewMode::Archive);
        });
    }
    {
        let rc = state.clone();
        center_back_btn.connect_clicked(move |_| {
            switch_center_view(&rc, CenterViewMode::Active);
        });
    }
    {
        let rc = state.clone();
        center_footer_back_btn.connect_clicked(move |_| {
            switch_center_view(&rc, CenterViewMode::Active);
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
        let suppress = suppress_dnd_toggle.clone();
        center_dnd_toggle.connect_toggled(move |active| {
            if suppress.get() {
                return;
            }
            let mut s = rc.borrow_mut();
            if s.store.is_dnd() != active {
                s.store.set_dnd(active);
                s.sync_center_header_and_banners();
                s.publish_state();
            }
        });
    }
    {
        let rc = state.clone();
        center_clear_btn.connect_clicked(move |_| {
            let (outcome, had_focus, had_focus_visible) = {
                let mut s = rc.borrow_mut();
                let had_focus = s.center_window.focused_widget().is_some();
                let had_vis = s.center_window.gets_focus_visible();
                s.clear_all_toast_timers();
                s.expanded_bodies.clear();
                (s.store.archive_all(now_epoch_ms()), had_focus, had_vis)
            };
            rc.borrow().handle_removal_outcome(&outcome);
            schedule_persist_history(&rc);
            show_undo_bar(&rc, outcome.archived_count);
            rebuild_center_feed(&rc);
            if had_focus || had_focus_visible {
                rc.borrow_mut()
                    .recover_focus(FocusTarget::AfterClearActive, had_focus_visible);
            }
            rc.borrow_mut().publish_state();
        });
    }
    {
        let rc = state.clone();
        center_delete_all_btn.connect_clicked(move |_| {
            let (removed, had_focus, had_focus_visible) = {
                let mut s = rc.borrow_mut();
                let had_focus = s.center_window.focused_widget().is_some();
                let had_vis = s.center_window.gets_focus_visible();
                (s.store.clear_archive(), had_focus, had_vis)
            };
            if !removed.is_empty() {
                remove_thumbnails_for_ids(&rc.borrow().paths, &removed);
            }
            rebuild_center_feed(&rc);
            if had_focus || had_focus_visible {
                rc.borrow_mut()
                    .recover_focus(FocusTarget::AfterClearArchive, had_focus_visible);
            }
            rc.borrow_mut().publish_state();
        });
    }
    {
        let rc = state.clone();
        inhibit_resume_btn.connect_clicked(move |_| {
            let mut s = rc.borrow_mut();
            let had_inhibit_focus = s
                .center_window
                .focused_widget()
                .is_some_and(|w| w.is_ancestor(&s.inhibit_banner));
            let had_vis = s.center_window.gets_focus_visible();
            s.store.clear_inhibitors();
            s.sync_center_header_and_banners();
            if had_inhibit_focus {
                s.recover_focus(FocusTarget::AfterInhibitResume, had_vis);
            }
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
            if let Ok(mut s) = rc.try_borrow_mut() {
                s.update_toast_input_region();
            }
        });
    }
    {
        let rc = state.clone();
        toast_window.connect_map(move |_| {
            let weak = Rc::downgrade(&rc);
            glib::idle_add_local_once(move || {
                if let Some(rc2) = weak.upgrade() {
                    if let Ok(mut s) = rc2.try_borrow_mut() {
                        s.update_toast_input_region();
                    }
                    reconcile_toast_hover(&rc2);
                }
            });
        });
    }
    {
        let rc = state.clone();
        center_window.connect_map(move |_| {
            let weak = Rc::downgrade(&rc);
            glib::idle_add_local_once(move || {
                if let Some(rc2) = weak.upgrade() {
                    if let Ok(s) = rc2.try_borrow() {
                        if s.store.is_center_visible() {
                            s.sync_center_cards_hover();
                        }
                    }
                }
            });
        });
    }
    {
        let rc = state.clone();
        toast_window.connect_leave_notify_event(move |win, ev| {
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

    // Center keyboard traversal, nested Escape hierarchy, feed navigation & shortcuts
    {
        let rc = state.clone();
        center_window.connect_key_press_event(move |win, ev| {
            use gtk::gdk::keys::constants as keys;
            use gtk::gdk::ModifierType;

            let key = ev.keyval();
            let mods = ev.state() & gtk::accelerator_get_default_mod_mask();
            let no_ctrl_alt = !mods.intersects(ModifierType::CONTROL_MASK | ModifierType::MOD1_MASK);

            // Reading-order Tab / Shift+Tab across Header -> Inhibitor -> Feed (1 stop) -> Undo -> Footer.
            if matches!(key, keys::Tab | keys::ISO_Left_Tab | keys::KP_Tab)
                && (mods - ModifierType::SHIFT_MASK).is_empty()
            {
                let backward = key == keys::ISO_Left_Tab || mods.contains(ModifierType::SHIFT_MASK);
                rc.borrow_mut().advance_keyboard_focus(backward);
                return glib::Propagation::Stop;
            }

            // Leave inline reply editing in control of its keys (including Escape levels 1 & 2).
            let focus_is_entry = win.focused_widget().is_some_and(|w| w.is::<Entry>());
            if focus_is_entry {
                return glib::Propagation::Proceed;
            }

            // Nested Escape hierarchy: (1)-(2) handled by Entry, (3) collapse expanded group &
            // focus header, (4) return from Archive to Active, (5) hide Center.
            if key == keys::Escape {
                let expanded_group = rc.borrow().expanded_group_for_escape();
                if let Some(group_key) = expanded_group {
                    set_group_expanded_in_place(&rc, &group_key, Some(false), true);
                } else if rc.borrow().view_mode == CenterViewMode::Archive {
                    switch_center_view(&rc, CenterViewMode::Active);
                } else {
                    rc.borrow_mut().hide_center();
                }
                return glib::Propagation::Stop;
            }

            if (key == keys::z || key == keys::Z) && mods.contains(ModifierType::CONTROL_MASK) {
                undo_last_archive_action(&rc);
                return glib::Propagation::Stop;
            }

            if (key == keys::a || key == keys::A) && no_ctrl_alt {
                let target_mode = {
                    let s = rc.borrow();
                    if !s.config.archive_enabled {
                        None
                    } else {
                        Some(match s.view_mode {
                            CenterViewMode::Active => CenterViewMode::Archive,
                            CenterViewMode::Archive => CenterViewMode::Active,
                        })
                    }
                };
                if let Some(mode) = target_mode {
                    switch_center_view(&rc, mode);
                    return glib::Propagation::Stop;
                }
            }

            if (matches!(key, keys::Down | keys::KP_Down) || key == keys::j) && no_ctrl_alt {
                let mut s = rc.borrow_mut();
                let len = s.nav_items.len();
                if len > 0 && s.center_scroll.is_visible() {
                    let next = match s.selected_nav {
                        None => 0,
                        Some(i) => (i + 1).min(len - 1),
                    };
                    s.focus_nav_index(next, true);
                }
                return glib::Propagation::Stop;
            }

            if (matches!(key, keys::Up | keys::KP_Up) || key == keys::k) && no_ctrl_alt {
                let mut s = rc.borrow_mut();
                let len = s.nav_items.len();
                if len > 0 && s.center_scroll.is_visible() {
                    let next = match s.selected_nav {
                        None => len - 1,
                        Some(i) => i.saturating_sub(1),
                    };
                    s.focus_nav_index(next, true);
                }
                return glib::Propagation::Stop;
            }

            if matches!(key, keys::Home | keys::KP_Home) && no_ctrl_alt {
                let mut s = rc.borrow_mut();
                if !s.nav_items.is_empty() && s.center_scroll.is_visible() {
                    s.focus_nav_index(0, true);
                    return glib::Propagation::Stop;
                }
            }

            if matches!(key, keys::End | keys::KP_End) && no_ctrl_alt {
                let mut s = rc.borrow_mut();
                let len = s.nav_items.len();
                if len > 0 && s.center_scroll.is_visible() {
                    s.focus_nav_index(len - 1, true);
                    return glib::Propagation::Stop;
                }
            }

            if matches!(key, keys::Page_Down | keys::KP_Page_Down) && no_ctrl_alt {
                let mut s = rc.borrow_mut();
                if s.center_scroll.is_visible() {
                    if let Some(next) = s.compute_page_nav_target(s.selected_nav, true) {
                        s.focus_nav_index(next, true);
                        return glib::Propagation::Stop;
                    }
                }
            }

            if matches!(key, keys::Page_Up | keys::KP_Page_Up) && no_ctrl_alt {
                let mut s = rc.borrow_mut();
                if s.center_scroll.is_visible() {
                    if let Some(next) = s.compute_page_nav_target(s.selected_nav, false) {
                        s.focus_nav_index(next, true);
                        return glib::Propagation::Stop;
                    }
                }
            }

            if matches!(key, keys::Left | keys::KP_Left | keys::Right | keys::KP_Right)
                && no_ctrl_alt
            {
                let rtl = win.direction() == gtk::TextDirection::Rtl;
                let is_expand = if rtl {
                    matches!(key, keys::Left | keys::KP_Left)
                } else {
                    matches!(key, keys::Right | keys::KP_Right)
                };
                let action = {
                    let s = rc.borrow();
                    let focused_idx = win
                        .focused_widget()
                        .and_then(|f| s.nav_focus_widgets.iter().position(|w| w == &f));
                    focused_idx.and_then(|idx| {
                        let gk = s.group_key_for_nav_index(idx)?;
                        let expanded = s.store.is_group_expanded(&gk);
                        let on_header = matches!(
                            s.nav_items.get(idx),
                            Some(CenterNavItem::GroupHeader { .. })
                        );
                        let header_idx = s.nav_items.iter().position(|it| {
                            matches!(it, CenterNavItem::GroupHeader { group_key } if group_key == &gk)
                        });
                        Some((idx, gk, expanded, on_header, header_idx))
                    })
                };
                if let Some((idx, gk, expanded, on_header, header_idx)) = action {
                    if is_expand {
                        if !expanded {
                            set_group_expanded_in_place(&rc, &gk, Some(true), false);
                        } else if on_header {
                            let mut s = rc.borrow_mut();
                            if idx + 1 < s.nav_items.len() {
                                s.focus_nav_index(idx + 1, true);
                            }
                        }
                    } else if expanded {
                        set_group_expanded_in_place(&rc, &gk, Some(false), true);
                    } else if !on_header {
                        if let Some(hidx) = header_idx {
                            rc.borrow_mut().focus_nav_index(hidx, true);
                        }
                    }
                    return glib::Propagation::Stop;
                }
            }

            if matches!(key, keys::Return | keys::KP_Enter | keys::space) {
                // Let Return/Space activate the currently focused button natively instead of
                // hijacking Return for the feed when a header/banner/undo/footer/card button has focus.
                if win.focused_widget().is_some_and(|w| w.is::<Button>()) {
                    return glib::Propagation::Proceed;
                }
                let active_feed = {
                    let s = rc.borrow();
                    let idx = win
                        .focused_widget()
                        .and_then(|f| s.nav_focus_widgets.iter().position(|w| w == &f))
                        .or_else(|| win.focused_widget().is_none().then_some(s.selected_nav)?);
                    idx.and_then(|i| {
                        Some((
                            s.nav_items.get(i)?.clone(),
                            s.nav_reply_entries.get(i).and_then(Clone::clone),
                        ))
                    })
                };
                if let Some((item, reply_entry)) = active_feed {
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
                            } else if let Some(entry) = reply_entry {
                                entry.grab_focus();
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

            if matches!(key, keys::Delete | keys::BackSpace) && no_ctrl_alt {
                let item = {
                    let s = rc.borrow();
                    let idx = win
                        .focused_widget()
                        .and_then(|f| s.nav_focus_widgets.iter().position(|w| w == &f))
                        .or_else(|| win.focused_widget().is_none().then_some(s.selected_nav)?);
                    idx.and_then(|i| s.nav_items.get(i).cloned())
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

            if (key == keys::d || key == keys::D) && no_ctrl_alt {
                let mut s = rc.borrow_mut();
                s.store.toggle_dnd();
                s.sync_center_header_and_banners();
                s.publish_state();
                return glib::Propagation::Stop;
            }

            if (key == keys::C || key == keys::c)
                && mods.contains(ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK)
            {
                let (in_archive, had_focus, had_focus_visible) = {
                    let s = rc.borrow();
                    (
                        s.view_mode == CenterViewMode::Archive,
                        s.center_window.focused_widget().is_some(),
                        s.center_window.gets_focus_visible(),
                    )
                };
                if in_archive {
                    let removed = rc.borrow_mut().store.clear_archive();
                    if !removed.is_empty() {
                        remove_thumbnails_for_ids(&rc.borrow().paths, &removed);
                    }
                    rebuild_center_feed(&rc);
                    if had_focus || had_focus_visible {
                        rc.borrow_mut()
                            .recover_focus(FocusTarget::AfterClearArchive, had_focus_visible);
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
                    rebuild_center_feed(&rc);
                    if had_focus || had_focus_visible {
                        rc.borrow_mut()
                            .recover_focus(FocusTarget::AfterClearActive, had_focus_visible);
                    }
                }
                rc.borrow_mut().publish_state();
                return glib::Propagation::Stop;
            }

            glib::Propagation::Proceed
        });
    }

    state
}

pub fn run_daemon(paths: KansoNotificationPaths, show_on_start: bool) -> Result<(), String> {
    let (_socket_guard, listener) = kanso_ipc::bind_nonblocking(&paths.socket_path())
        .map_err(|e| format!("bind IPC socket: {e}"))?;
    gtk::init().map_err(|e| format!("failed to initialize GTK3: {e}"))?;

    let state = build_daemon_state(paths);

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

    let watch = watch_focus();
    let weak = Rc::downgrade(&state);
    let monitor = glib::MainContext::default().spawn_local(async move {
        loop {
            let update = watch.recv().await;
            let Some(rc) = weak.upgrade() else { break };
            let mut s = rc.borrow_mut();
            let Some(update) = update else {
                s.store
                    .apply_wayfire_update(Update::State(State::Disconnected));
                s.publish_state();
                break;
            };
            if s.store.apply_wayfire_update(update) {
                s.sync_center_header_and_banners();
                let resumed = s.store.resume_fullscreen_toasts(now_epoch_ms());
                if !resumed.is_empty() {
                    drop(s);
                    for (id, timeout) in resumed {
                        schedule_toast_expiry(&rc, id, timeout);
                    }
                    sync_toast_window(&rc);
                    s = rc.borrow_mut();
                }
            }
            s.publish_state();
        }
    });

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
    } else {
        mark_feed_dirty_and_schedule_warm(&state);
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
    monitor.abort();

    // Final synchronous flush of Active history on exit (Session Archive is dropped cleanly!)
    state.borrow_mut().hide_center_immediately();
    state.borrow_mut().flush_persist_history();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_tooltip_margin_start_handles_ltr_and_rtl() {
        // Centered tooltip above/below a button in a 380px frame.
        // Button at physical x=280, w=80 -> centered tip (w=120) sits at physical left=260, right=380 -> clamped to [252, 372].
        assert_eq!(
            compute_overlay_tooltip_margin_start(280, 80, 120, 380, false, false),
            252
        );
        // In RTL, Align::Start anchors from the right edge: 380 - (252 + 120) = 8.
        assert_eq!(
            compute_overlay_tooltip_margin_start(280, 80, 120, 380, true, false),
            8
        );
        // Left-side button (x=12, w=30, tip_w=100) clamps to physical left=8 -> RTL margin_start = 380 - 108 = 272.
        assert_eq!(
            compute_overlay_tooltip_margin_start(12, 30, 100, 380, false, false),
            8
        );
        assert_eq!(
            compute_overlay_tooltip_margin_start(12, 30, 100, 380, true, false),
            272
        );

        // Toast close button inward placement:
        // LTR: close button at right (x=320, w=30) -> tip (w=110) placed to its left at x=202.
        assert_eq!(
            compute_overlay_tooltip_margin_start(320, 30, 110, 360, false, true),
            202
        );
        // RTL: close button at left (x=10, w=30) -> tip (w=110) placed to its right at physical x=48 -> RTL margin_start = 360 - (48 + 110) = 202.
        assert_eq!(
            compute_overlay_tooltip_margin_start(10, 30, 110, 360, true, true),
            202
        );
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn toast_controls_keep_focus_outside_actions_until_reply() {
        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        verify_toast_controls_and_scrollbar();
        verify_center_shared_controls_keyboard_escape_recovery_and_reduced_motion();
    }

    fn verify_toast_controls_and_scrollbar() {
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
            close.show_all();
            assert!(close.style_context().has_class("ku-compact"));
            assert!(close.style_context().has_class("ku-icon"));
            assert_eq!(close.preferred_width().0, 30);
            assert_eq!(close.preferred_height().0, 30);

            let action = card_action("Open", toast);
            assert_eq!(
                action
                    .accessible()
                    .and_then(|a| a.accessible_name())
                    .as_deref(),
                Some("Open")
            );
            let (entry, send) = reply_controls("Reply", toast);
            assert!(entry.style_context().has_class("ku-entry") && entry.can_focus());
            assert!(send.style_context().has_class("ku-primary"));
            assert!(action.style_context().has_class("ku-secondary"));
            assert!(close.tooltip_text().is_none());

            // Blank / whitespace replies keep Send insensitive.
            assert!(!send.is_sensitive());
            entry.set_text("   \t  ");
            assert!(!send.is_sensitive());
            entry.set_text("Sounds good");
            assert!(send.is_sensitive());
            entry.set_text("");
            assert!(!send.is_sensitive());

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

    fn verify_card_header_layout(state: &Rc<RefCell<DaemonState>>, id: u32) {
        // Long names yield to a full age and the controls, even at the narrowest widths.
        const FEED_INSETS: i32 = 2 + 16 + 14; // Frame, scrolling feed padding and scrollbar.
        let mut record = state.borrow().store.get(id).unwrap().clone();
        record.display_app_name = "A very long application name ".repeat(4);
        record.updated_epoch_ms = now_epoch_ms() - 90_000_000; // Yesterday
        record.hints.image = None;
        record.actions.clear();
        let grouped_width = 320 - FEED_INSETS - GROUP_CHILD_INDENT_PX;
        let large = gtk::Settings::default()
            .unwrap()
            .gtk_font_name()
            .unwrap()
            .ends_with(" 15");
        let settle = |host: &gtk::OffscreenWindow| {
            host.check_resize();
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
            host.check_resize();
        };
        for (surface, width, urgent) in [
            (CardSurface::Toast, 280, false),
            (CardSurface::ActiveCenter, grouped_width, false),
            (CardSurface::ActiveCenter, grouped_width, true),
            (CardSurface::ArchiveCenter, 320 - FEED_INSETS, false),
        ] {
            let mut record = record.clone();
            if urgent {
                record.hints.urgency = Urgency::Critical;
                record.id = u32::MAX; // Outside the current session's unread set.
                record.restored_from_disk = true;
            }
            let built = build_notification_card(
                state,
                &record,
                surface,
                surface == CardSurface::ActiveCenter,
            );
            let header = built.card.children()[0]
                .clone()
                .downcast::<GtkBox>()
                .unwrap();
            built.event_box.remove(&built.card);
            let host = gtk::OffscreenWindow::new();
            host.set_default_size(width, -1);
            host.add(&built.card);
            host.show_all();
            settle(&host);
            assert_eq!(built.card.allocated_width(), width);
            let app = if let Some(time) = &built.time_tracker {
                time.app.clone()
            } else {
                let title = header.children()[0].clone().downcast::<GtkBox>().unwrap();
                title.children()[1].clone().downcast::<Label>().unwrap()
            };
            assert!(app.style_context().has_class("kanso-body-medium"));
            assert!(app.layout().unwrap().is_ellipsized());
            assert!(app.allocated_width() > app.preferred_width().0);
            if let Some(time) = built.time_tracker {
                let age = &time.label;
                assert!(age.style_context().has_class("kanso-body"));
                // GTK includes the second-line indent in the request, outside the label allocation.
                assert!(age.allocated_width() + age.margin_start() >= age.preferred_width().1);
                assert!(
                    age.allocated_width()
                        >= age.create_pango_layout(Some(&age.text())).pixel_size().0
                );
                assert_eq!(age.layout().unwrap().line_count(), 1);
                assert!(
                    app.allocated_width() >= app.create_pango_layout(Some("Tele…")).pixel_size().0
                );
                if !large {
                    assert_eq!(time.title.allocation().y(), age.allocation().y());
                }
                if urgent {
                    let badge = time.title.children().last().unwrap().clone();
                    assert!(badge.style_context().has_class("kanso-notif-urgent-tag"));
                    assert!(badge.allocation().y() < app.allocation().y() + app.allocated_height());
                    if large {
                        assert_eq!(age.text(), "Earlier · Yesterday");
                        assert!(
                            age.allocation().y() >= app.allocation().y() + app.allocated_height()
                        );
                        assert_eq!(age.allocation().x(), app.allocation().x());
                    } else {
                        assert_eq!(age.text(), "Earlier · 1d");
                    }
                }
            }
            host.hide();
        }

        record.id = u32::MAX;
        record.display_app_name = "Telegram".into();
        record.updated_epoch_ms = now_epoch_ms() - 3_600_000;
        record.restored_from_disk = true;
        let built = build_notification_card(state, &record, CardSurface::ActiveCenter, false);
        let time = built.time_tracker.unwrap();
        let host = gtk::OffscreenWindow::new();
        host.set_default_size(357, -1);
        host.add(&built.outer);
        host.show_all();
        settle(&host);
        let age = &time.label;
        assert_eq!(age.text(), "Earlier · 1h ago");
        assert_eq!(age.allocation().y(), time.title.allocation().y());
        assert!(!time.app.layout().unwrap().is_ellipsized());

        // At the same width, cross a day boundary and then return to a shorter age.
        let row = age.parent().unwrap().downcast::<GtkBox>().unwrap();
        let spare = time.app.allocated_width()
            - time
                .app
                .create_pango_layout(Some("Telegram"))
                .pixel_size()
                .0;
        host.set_default_size(
            built.card.allocated_width() - spare + 2,
            host.allocated_height(),
        );
        settle(&host);
        time.refresh(time.epoch_ms + 90_000_000);
        if large {
            assert_eq!(row.orientation(), Orientation::Vertical);
            assert_eq!(age.text(), "Earlier · Yesterday");
        } else {
            assert_eq!(row.orientation(), Orientation::Horizontal);
            assert_eq!(age.text(), "Earlier · 1d");
        }
        time.refresh(now_epoch_ms());
        settle(&host);
        assert_eq!(row.orientation(), Orientation::Horizontal);
        assert_eq!(age.text(), "Earlier · 1h ago");
        assert_eq!(age.allocation().y(), time.title.allocation().y());
        host.hide();
    }

    fn verify_center_shared_controls_keyboard_escape_recovery_and_reduced_motion() {
        use gtk::gdk;
        use gtk::gdk::keys::constants as keys;
        use gtk::gdk::{EventType, ModifierType};
        use gtk::glib::translate::ToGlibPtr;
        use kanso_notifications_core::model::{
            NotificationAction, NotificationHints, INLINE_REPLY_ACTION_KEY,
        };

        let settings = gtk::Settings::default().unwrap();
        let prev_anim = settings.is_gtk_enable_animations();
        let prev_font = settings.gtk_font_name();
        settings.set_gtk_enable_animations(false);

        struct TempHome(std::path::PathBuf);
        impl Drop for TempHome {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let temp_dir = TempHome(std::env::temp_dir().join(format!(
            "kanso-notif-ui-test-{}-{}",
            std::process::id(),
            now_epoch_ms()
        )));
        fs::create_dir_all(&temp_dir.0).unwrap();

        let paths = KansoNotificationPaths::new(Some(temp_dir.0.clone()));
        // Use the isolated runner's palette with the disposable notification history.
        let theme = KansoNotificationPaths::new(None).theme_state();
        if theme.exists() {
            fs::create_dir_all(paths.kanso_dir()).unwrap();
            fs::copy(theme, paths.theme_state()).unwrap();
        }
        let state = build_daemon_state(paths);

        let flush = || {
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
        };

        let send_key = |win: &Window, keyval: gdk::keys::Key, mods: ModifierType| {
            let target = win.window().expect("center window must be realized");
            let keyboard = target.display().default_seat().unwrap().keyboard();
            let keymap = gdk::Keymap::for_display(&target.display()).unwrap();
            let mut event = gdk::Event::new(EventType::KeyPress);
            event.set_device(keyboard.as_ref());
            let k = event.downcast_mut::<gdk::EventKey>().unwrap().as_mut();
            k.window = target.to_glib_full();
            k.keyval = *keyval;
            k.hardware_keycode = keymap
                .entries_for_keyval(*keyval)
                .first()
                .map_or(0, |e| e.keycode() as u16);
            k.state = mods.bits();
            gtk::main_do_event(&mut event);
            flush();
        };

        let make_incoming = |app: &str,
                             summary: &str,
                             body: &str,
                             urgency: Urgency,
                             with_reply: bool,
                             progress: Option<i32>| {
            let mut actions = vec![NotificationAction {
                key: "open".to_string(),
                label: "Open item".to_string(),
            }];
            if with_reply {
                actions.push(NotificationAction {
                    key: INLINE_REPLY_ACTION_KEY.to_string(),
                    label: "Write a reply...".to_string(),
                });
            }
            IncomingNotification {
                app_name: app.to_string(),
                resolved_app_name: None,
                resolved_app_icon: None,
                replaces_id: 0,
                app_icon: String::new(),
                summary: summary.to_string(),
                body: body.to_string(),
                actions,
                hints: NotificationHints {
                    urgency,
                    value: progress,
                    ..NotificationHints::default()
                },
                expire_timeout_ms: -1,
            }
        };

        let long_body = "This is a detailed notification body that spans well beyond the truncation threshold so the Notification Center renders a shared Show more toggle button inside the card for keyboard and pointer expansion tests. Adding extra words ensures it always crosses the limit cleanly.";
        let urgent_id = handle_incoming_notification(
            &state,
            make_incoming(
                "Mail",
                "Urgent alert",
                long_body,
                Urgency::Critical,
                false,
                Some(65),
            ),
        );
        let _chat1 = handle_incoming_notification(
            &state,
            make_incoming(
                "Chat",
                "Message 1",
                "First message",
                Urgency::Normal,
                true,
                None,
            ),
        );
        let _chat2 = handle_incoming_notification(
            &state,
            make_incoming(
                "Chat",
                "Message 2",
                "Second message",
                Urgency::Normal,
                false,
                None,
            ),
        );
        let _chat3 = handle_incoming_notification(
            &state,
            make_incoming(
                "Chat",
                "Message 3",
                "Third message",
                Urgency::Normal,
                false,
                None,
            ),
        );
        // Create a real wide PNG preview file to exercise file_pixbufs & scaled_pixbufs cache
        // miss + hit paths (including wide preview downscaling without RefCell re-entrancy).
        let preview_png_path = state.borrow().paths.home.join("wide-preview.png");
        let wide_pb = Pixbuf::new(Colorspace::Rgb, true, 8, 640, 360).expect("wide pixbuf");
        wide_pb
            .savev(&preview_png_path, "png", &[])
            .expect("save wide preview png");
        let mut extra_incoming = make_incoming(
            "Calendar",
            "Standup",
            "Starts in 5 minutes",
            Urgency::Normal,
            false,
            None,
        );
        extra_incoming.hints.image = Some(NotificationImage::FilePath(
            preview_png_path.to_string_lossy().into_owned(),
        ));
        let extra_id = handle_incoming_notification(&state, extra_incoming);

        verify_card_header_layout(&state, extra_id);

        // Add external screen-share inhibitor so Resume banner shows.
        state
            .borrow_mut()
            .store
            .inhibit("screen-share", "Screen sharing");

        DaemonState::show_center(&state, None);
        flush();

        // 1. Open state, shared controls, Toggle DND sync, banners & zero focus glow on open.
        {
            let s = state.borrow();
            assert!(s.store.is_center_visible());
            assert!(!s.center_window.gets_focus_visible());
            assert!(s.center_window.focused_widget().is_none());
            assert!(s
                .center_dnd_toggle
                .widget()
                .style_context()
                .has_class("ku-toggle"));
            assert!(s
                .center_dnd_toggle
                .widget()
                .style_context()
                .has_class("ku-compact"));
            assert!(s
                .center_dnd_toggle
                .button()
                .style_context()
                .has_class("ku-button"));
            assert!(s
                .center_dnd_toggle
                .button()
                .style_context()
                .has_class("ku-compact"));
            assert!(!s.center_dnd_toggle.is_active());
            assert_eq!(
                s.center_dnd_toggle
                    .button()
                    .accessible()
                    .and_then(|a| a.accessible_name())
                    .as_deref(),
                Some("Mute notifications")
            );
            assert!(s.inhibit_banner.style_context().has_class("ku-notice"));
            assert!(s.undo_bar.style_context().has_class("ku-notice"));
            assert!(s.center_scroll.style_context().has_class("ku-scroll"));
            assert!(!s.center_scroll.is_overlay_scrolling());

            // Group toggle is a real focusable Button with shared classes & accessible name,
            // and collapsed hidden group cards are lazily deferred until first expansion.
            let group_entry = s
                .feed_entries
                .iter()
                .find_map(|e| match e {
                    FeedEntry::Group {
                        toggle_btn,
                        rest_revealer,
                        rest_box,
                        rest_ids,
                        rest_populated,
                        rest_items,
                        ..
                    } => Some((
                        toggle_btn,
                        rest_revealer,
                        rest_box,
                        rest_ids,
                        *rest_populated,
                        rest_items.len(),
                    )),
                    _ => None,
                })
                .expect("Chat notifications should form a group");
            assert!(group_entry.0.can_focus());
            assert!(group_entry.0.style_context().has_class("ku-button"));
            assert!(group_entry.0.style_context().has_class("ku-compact"));
            assert!(group_entry.0.style_context().has_class("ku-side-mark"));
            assert!(group_entry
                .0
                .accessible()
                .and_then(|a| a.accessible_name())
                .is_some());
            assert_eq!(group_entry.1.transition_duration(), 0);
            assert!(!group_entry.4, "collapsed group cards should be lazy");
            assert_eq!(group_entry.3.len(), 2);
            assert_eq!(group_entry.5, 0);
            assert!(group_entry.2.children().is_empty());
            assert!(s.height_anim_id.is_none());
        }

        // Toggle DND via button AND via `d` key without width shift or recursive loop.
        let win = state.borrow().center_window.clone();
        let dnd_width_off = state
            .borrow()
            .center_dnd_toggle
            .widget()
            .preferred_width()
            .1;
        {
            let btn = state.borrow().center_dnd_toggle.button().clone();
            btn.set_active(true);
            flush();
        }
        {
            let s = state.borrow();
            assert!(s.store.is_dnd());
            assert!(s.center_dnd_toggle.is_active());
            assert_eq!(
                s.center_dnd_toggle.widget().preferred_width().1,
                dnd_width_off
            );
            assert_eq!(
                s.center_dnd_toggle
                    .button()
                    .accessible()
                    .and_then(|a| a.accessible_name())
                    .as_deref(),
                Some("Unmute notifications")
            );
        }
        send_key(&win, keys::d, ModifierType::empty());
        assert!(!state.borrow().store.is_dnd());
        assert!(!state.borrow().center_dnd_toggle.is_active());

        // Archive one card so Undo bar becomes visible for full Tab traversal verification.
        archive_notification_card(&state, extra_id);
        flush();
        assert!(state.borrow().undo_bar.is_visible());

        // 2. Reading-order Tab & Shift+Tab traversal (Header -> Inhibitor -> Feed(1 stop) -> Undo -> Footer).
        let expected_stops = state.borrow().keyboard_focus_stops();
        assert_eq!(expected_stops.len(), 6);
        for expected in &expected_stops {
            send_key(&win, keys::Tab, ModifierType::empty());
            assert_eq!(
                win.focused_widget().as_ref(),
                Some(expected),
                "Tab did not land on expected stop"
            );
            assert!(win.gets_focus_visible());
            assert_eq!(
                state.borrow().view_mode,
                CenterViewMode::Active,
                "Tab must not hijack Active/Archive switching"
            );
        }
        // Shift+Tab walks backward cleanly.
        send_key(&win, keys::ISO_Left_Tab, ModifierType::SHIFT_MASK);
        assert_eq!(
            win.focused_widget().as_ref(),
            Some(&expected_stops[expected_stops.len() - 2])
        );

        // Return on a focused button activates the button natively (GTK's 250ms activate timeout)
        // instead of hijacking Return for the feed.
        {
            let dnd_btn = state.borrow().center_dnd_toggle.button().clone();
            state.borrow_mut().selected_nav = Some(0);
            dnd_btn.grab_focus();
            flush();
        }
        send_key(&win, keys::Return, ModifierType::empty());
        let deadline = Instant::now() + Duration::from_millis(400);
        while !state.borrow().store.is_dnd() && Instant::now() < deadline {
            flush();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(state.borrow().store.is_dnd());
        send_key(&win, keys::d, ModifierType::empty());
        assert!(!state.borrow().store.is_dnd());

        // 3. Feed navigation (Down/Up/End/Home/Page_Down/Page_Up) + side mark gating.
        send_key(&win, keys::Home, ModifierType::empty());
        assert_eq!(state.borrow().selected_nav, Some(0));
        assert!(state.borrow().nav_mark_widgets[0]
            .style_context()
            .has_class("ku-side-mark-active"));
        send_key(&win, keys::Down, ModifierType::empty());
        assert_eq!(state.borrow().selected_nav, Some(1));
        assert!(!state.borrow().nav_mark_widgets[0]
            .style_context()
            .has_class("ku-side-mark-active"));
        assert!(state.borrow().nav_mark_widgets[1]
            .style_context()
            .has_class("ku-side-mark-active"));
        let last_idx = state.borrow().nav_items.len() - 1;
        send_key(&win, keys::End, ModifierType::empty());
        assert_eq!(state.borrow().selected_nav, Some(last_idx));
        send_key(&win, keys::Page_Up, ModifierType::empty());
        assert!(state.borrow().selected_nav.unwrap() < last_idx);
        send_key(&win, keys::Page_Down, ModifierType::empty());
        assert!(state.borrow().selected_nav.is_some());

        // 4. Left/Right group expand/collapse (LTR + RTL) + focus clamp to GroupHeader on collapse.
        let group_header_idx = state
            .borrow()
            .nav_items
            .iter()
            .position(|it| matches!(it, CenterNavItem::GroupHeader { .. }))
            .expect("group header in nav");
        state.borrow_mut().focus_nav_index(group_header_idx, true);
        flush();
        send_key(&win, keys::Right, ModifierType::empty());
        assert!(state.borrow().store.is_group_expanded("chat"));
        // Move focus into one of the revealed rest_items cards, then collapse with Left.
        let rest_idx = group_header_idx + 2;
        state.borrow_mut().focus_nav_index(rest_idx, true);
        flush();
        send_key(&win, keys::Left, ModifierType::empty());
        assert!(!state.borrow().store.is_group_expanded("chat"));
        assert_eq!(
            state.borrow().selected_nav,
            Some(group_header_idx),
            "collapsing group must clamp focus to GroupHeader"
        );
        assert_eq!(
            win.focused_widget().as_ref(),
            Some(&state.borrow().nav_focus_widgets[group_header_idx])
        );

        // RTL mirrors Left (expand) and Right (collapse).
        win.set_direction(gtk::TextDirection::Rtl);
        send_key(&win, keys::Left, ModifierType::empty());
        assert!(state.borrow().store.is_group_expanded("chat"));
        send_key(&win, keys::Right, ModifierType::empty());
        assert!(!state.borrow().store.is_group_expanded("chat"));
        win.set_direction(gtk::TextDirection::Ltr);

        // 5. Full 5-level nested Escape hierarchy:
        // (1) clear non-empty reply Entry -> (2) blur empty Entry back to card ->
        // (3) collapse expanded group & focus header -> (4) Archive to Active -> (5) hide Center.
        send_key(&win, keys::Right, ModifierType::empty()); // expand "chat" group
        assert!(state.borrow().store.is_group_expanded("chat"));
        let reply_entry = state
            .borrow()
            .nav_reply_entries
            .iter()
            .find_map(Clone::clone)
            .expect("chat group notification should have inline reply entry");
        reply_entry.grab_focus();
        reply_entry.set_text("Draft reply");
        flush();
        assert_eq!(
            win.focused_widget().as_ref(),
            Some(reply_entry.upcast_ref::<Widget>())
        );

        // Escape 1: clears draft text, keeps focus in Entry.
        send_key(&win, keys::Escape, ModifierType::empty());
        assert_eq!(reply_entry.text(), "");
        assert_eq!(
            win.focused_widget().as_ref(),
            Some(reply_entry.upcast_ref::<Widget>())
        );
        assert!(state.borrow().store.is_group_expanded("chat"));
        assert!(state.borrow().store.is_center_visible());

        // Escape 2: blurs empty Entry back to its owning card in Feed.
        send_key(&win, keys::Escape, ModifierType::empty());
        assert_ne!(
            win.focused_widget().as_ref(),
            Some(reply_entry.upcast_ref::<Widget>())
        );
        assert!(win
            .focused_widget()
            .is_some_and(|w| w.is_ancestor(&state.borrow().center_feed)));
        assert!(state.borrow().store.is_group_expanded("chat"));
        assert!(state.borrow().store.is_center_visible());

        // Escape 3: collapses expanded group & focuses its header.
        send_key(&win, keys::Escape, ModifierType::empty());
        assert!(!state.borrow().store.is_group_expanded("chat"));
        assert_eq!(state.borrow().selected_nav, Some(group_header_idx));
        assert!(state.borrow().store.is_center_visible());

        // Switch to Archive via `a`, then Escape 4 returns from Archive to Active.
        send_key(&win, keys::a, ModifierType::empty());
        assert_eq!(state.borrow().view_mode, CenterViewMode::Archive);
        {
            let s = state.borrow();
            assert!(
                s.center_delete_all_btn
                    .is_ancestor(&s.center_footer_archive_row),
                "Delete All should live in the Archive footer away from per-card Restore"
            );
            assert!(s.center_archive_note.is_visible());
            let stops = s.keyboard_focus_stops();
            assert_eq!(
                stops.first().cloned(),
                Some(s.center_back_btn.clone().upcast::<Widget>())
            );
            assert_eq!(
                stops.get(stops.len().saturating_sub(2)).cloned(),
                Some(s.center_delete_all_btn.clone().upcast::<Widget>())
            );
            assert_eq!(
                stops.last().cloned(),
                Some(s.center_footer_back_btn.clone().upcast::<Widget>())
            );
        }
        send_key(&win, keys::Escape, ModifierType::empty());
        assert_eq!(state.borrow().view_mode, CenterViewMode::Active);
        assert!(state.borrow().store.is_center_visible());
        assert!(
            state.borrow().center_scroll.min_content_height() >= 150,
            "returning from Archive must keep full locked scroll height (got {})",
            state.borrow().center_scroll.min_content_height()
        );

        // Escape 5: hides Center immediately under reduced motion.
        send_key(&win, keys::Escape, ModifierType::empty());
        assert!(!state.borrow().store.is_center_visible());
        assert!(!win.is_visible());

        // 6. Reopen and verify warm-feed reuse when unchanged + non-collapsed scroll height + focus recovery.
        // Idle flush after closing clears unread dots in the background so reopening reuses the
        // existing feed widgets without rebuilding them.
        flush();
        let pre_reopen_first_child = state.borrow().center_feed.children().into_iter().next();
        assert!(!state.borrow().feed_dirty);
        assert!(
            state.borrow().center_scroll.min_content_height() >= 150,
            "idle pre-warm while hidden must still lock scroll height (got {})",
            state.borrow().center_scroll.min_content_height()
        );
        DaemonState::show_center(&state, None);
        flush();
        assert_eq!(
            state.borrow().center_feed.children().into_iter().next(),
            pre_reopen_first_child,
            "unchanged warm feed should be reused without tearing down widgets on reopen"
        );
        assert!(
            state.borrow().center_scroll.min_content_height() >= 150,
            "reopening Notification Center must preserve full scroll height (got {})",
            state.borrow().center_scroll.min_content_height()
        );
        assert!(
            win.allocated_height() >= 240,
            "reopened Notification Center window must not collapse (got {}px)",
            win.allocated_height()
        );

        // Resume inhibitor recovery.
        {
            let resume = state.borrow().inhibit_resume_btn.clone();
            resume.grab_focus();
            win.set_focus_visible(true);
            resume.emit_clicked();
            flush();
        }
        assert!(!state.borrow().inhibit_banner.is_visible());
        assert!(win
            .focused_widget()
            .is_some_and(|w| state.borrow().is_widget_focus_usable(&w)));

        // Body-expand ("Show more" -> "Show less") focus recovery.
        {
            let expand_btn = state
                .borrow()
                .find_expand_button(urgent_id)
                .expect("urgent card should have Show more button");
            expand_btn.grab_focus();
            win.set_focus_visible(true);
            expand_btn.emit_clicked();
            flush();
        }
        {
            let s = state.borrow();
            let rebuilt = s
                .find_expand_button(urgent_id)
                .expect("rebuilt Show less button");
            assert_eq!(rebuilt.label().as_deref(), Some("Show less"));
            assert_eq!(
                win.focused_widget().as_ref(),
                Some(rebuilt.upcast_ref::<Widget>())
            );
        }

        // Clear All recovery -> moves focus to Undo button.
        {
            let clear = state.borrow().center_clear_btn.clone();
            clear.grab_focus();
            win.set_focus_visible(true);
            clear.emit_clicked();
            flush();
        }
        assert!(!state.borrow().center_clear_btn.is_sensitive());
        assert_eq!(
            win.focused_widget().as_ref(),
            Some(state.borrow().undo_btn.upcast_ref::<Widget>())
        );

        // Undo auto-hide recovery -> moves focus off hidden undo bar to usable control.
        {
            let mut s = state.borrow_mut();
            let had_vis = s.center_window.gets_focus_visible();
            s.undo_bar.hide();
            s.recover_focus(FocusTarget::AfterUndoHide, had_vis);
            flush();
        }
        assert!(win
            .focused_widget()
            .is_some_and(|w| state.borrow().is_widget_focus_usable(&w)));

        // Switch to Archive, Delete All recovery -> focuses Back button.
        switch_center_view(&state, CenterViewMode::Archive);
        flush();
        {
            let del_all = state.borrow().center_delete_all_btn.clone();
            del_all.grab_focus();
            win.set_focus_visible(true);
            del_all.emit_clicked();
            flush();
        }
        assert!(!state.borrow().center_delete_all_btn.is_sensitive());
        assert!(!state.borrow().center_archive_note.is_visible());
        assert_eq!(
            win.focused_widget().as_ref(),
            Some(state.borrow().center_back_btn.upcast_ref::<Widget>())
        );

        // 7. Floating toast overflow chip uses .kanso-notif-overflow-chip + compact Quiet button + 0ms reduced motion.
        state.borrow_mut().hide_center_immediately();
        flush();
        for i in 1..=5 {
            handle_incoming_notification(
                &state,
                make_incoming(
                    "Build",
                    &format!("Job {i}"),
                    "Completed",
                    Urgency::Normal,
                    false,
                    None,
                ),
            );
        }
        flush();
        {
            let s = state.borrow();
            let children = s.toast_stack_box.children();
            let chip = children
                .iter()
                .find(|w| w.style_context().has_class("kanso-notif-overflow-chip"))
                .expect("overflow chip should be present when >3 toasts are queued");
            let chip_box = chip.clone().downcast::<GtkBox>().unwrap();
            let chip_btn = chip_box
                .children()
                .into_iter()
                .next()
                .unwrap()
                .downcast::<Button>()
                .unwrap();
            assert!(chip_btn.style_context().has_class("ku-button"));
            assert!(chip_btn.style_context().has_class("ku-quiet"));
            assert!(chip_btn.style_context().has_class("ku-compact"));
            for rev in children
                .iter()
                .filter_map(|w| w.clone().downcast::<Revealer>().ok())
            {
                assert_eq!(rev.transition_duration(), 0);
            }
            assert!(
                s.last_toast_input_shape.is_some(),
                "visible toast stack must publish an up-to-date input region"
            );
        }

        // Bidirectional toast hover sync: pointer over a freshly shown card applies `.hovered`
        // and pauses its timer even if no crossing event arrived; leaving clears both.
        let target_toast = {
            let s = state.borrow();
            s.toast_cards
                .iter()
                .find_map(|(&id, card)| {
                    if !card.is_mapped() {
                        return None;
                    }
                    let (cx, cy) = card.translate_coordinates(&s.toast_window, 0, 0)?;
                    let w = card.allocated_width();
                    let h = card.allocated_height();
                    (w > 1 && h > 1).then_some((
                        id,
                        f64::from(cx) + f64::from(w) * 0.5,
                        f64::from(cy) + f64::from(h) * 0.5,
                    ))
                })
                .expect("mapped toast card should have valid coordinates")
        };
        apply_toast_hover(&state, Some((target_toast.1, target_toast.2)));
        {
            let s = state.borrow();
            let card = s.toast_cards.get(&target_toast.0).unwrap();
            assert!(
                card.style_context().has_class("hovered"),
                "apply_toast_hover must highlight card under pointer"
            );
            assert!(
                s.toast_timers
                    .get(&target_toast.0)
                    .is_some_and(|e| e.hovered),
                "apply_toast_hover must pause timer for card under pointer"
            );
        }
        apply_toast_hover(&state, None);
        {
            let s = state.borrow();
            let card = s.toast_cards.get(&target_toast.0).unwrap();
            assert!(!card.style_context().has_class("hovered"));
            assert!(s
                .toast_timers
                .get(&target_toast.0)
                .is_some_and(|e| !e.hovered));
        }

        // 8. 15pt layout fit check across Active & Archive views.
        settings.set_gtk_font_name(Some("Google Sans 15"));
        state
            .borrow_mut()
            .store
            .inhibit("screen-share", "Screen sharing");
        handle_incoming_notification(
            &state,
            make_incoming(
                "Mail",
                "Urgent 15pt check",
                long_body,
                Urgency::Critical,
                true,
                Some(50),
            ),
        );
        DaemonState::show_center(&state, None);
        flush();
        {
            let s = state.borrow();
            let max_w = s.config.center_width_px;
            assert!(
                s.center_frame.preferred_width().0 <= max_w,
                "Active center min width {} exceeded {} at 15pt",
                s.center_frame.preferred_width().0,
                max_w
            );
        }
        switch_center_view(&state, CenterViewMode::Archive);
        flush();
        {
            let s = state.borrow();
            let max_w = s.config.center_width_px;
            assert!(
                s.center_frame.preferred_width().0 <= max_w,
                "Archive center min width {} exceeded {} at 15pt",
                s.center_frame.preferred_width().0,
                max_w
            );
        }

        // 9. !archive_enabled switches Clear All to Destructive and hides footer.
        switch_center_view(&state, CenterViewMode::Active);
        {
            let mut s = state.borrow_mut();
            s.config.archive_enabled = false;
            s.sync_center_header_and_banners();
            assert!(s
                .center_clear_btn
                .style_context()
                .has_class("ku-destructive"));
            assert!(!s.center_footer.is_visible());
            s.hide_center_immediately();
        }

        if let Some(font) = prev_font {
            settings.set_gtk_font_name(Some(font.as_str()));
        }
        settings.set_gtk_enable_animations(prev_anim);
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

    #[test]
    fn notification_image_decode_size_targets_avatars_and_preserves_wide_previews() {
        // Large square app icon (e.g. 1024x1024 PNG) decodes directly to 44x44 avatar size.
        assert_eq!(notification_image_decode_size(1024, 1024), (44, 44));
        // Small icons never upscale.
        assert_eq!(notification_image_decode_size(32, 32), (32, 32));
        // Portrait and slightly-wide avatars cover 44x44 without shrinking below 44px.
        assert_eq!(notification_image_decode_size(200, 400), (44, 88));
        assert_eq!(notification_image_decode_size(400, 350), (50, 44));
        // Wide screenshots preserve full bounded preview resolution and stay wide.
        let (ww, wh) = notification_image_decode_size(1920, 1080);
        assert_eq!((ww, wh), (512, 288));
        assert!(is_wide_preview_dims(ww, wh));
    }

    #[test]
    fn image_cache_reuses_entries_invalidates_on_change_and_enforces_cap() {
        let mut cache = ImageCache::default();
        let pb1 = Pixbuf::new(Colorspace::Rgb, true, 8, 44, 44).expect("pixbuf alloc");
        let key1 = FilePixbufKey {
            path: "/tmp/icon.png".to_string(),
            len: 128,
            mtime_nanos: 1,
            mode: PixbufDecodeMode::NotificationImage,
        };
        cache.insert_file(key1.clone(), pb1.clone());
        let hit = cache.get_file(&key1).expect("cached pixbuf hit");
        assert_eq!(hit.width(), 44);
        assert_eq!(hit.height(), 44);

        // Changing mtime/len misses cleanly instead of serving stale bytes.
        let key1_updated = FilePixbufKey {
            mtime_nanos: 2,
            ..key1.clone()
        };
        assert!(cache.get_file(&key1_updated).is_none());

        // Entry cap evicts least-recently-used entries cleanly.
        for i in 0..(IMAGE_CACHE_MAX_ENTRIES + 16) {
            let k = FilePixbufKey {
                path: format!("/tmp/item-{i}.png"),
                len: 64,
                mtime_nanos: i as u128,
                mode: PixbufDecodeMode::Icon(16),
            };
            let pb = Pixbuf::new(Colorspace::Rgb, true, 8, 16, 16).expect("pixbuf alloc");
            cache.insert_file(k, pb);
        }
        assert!(cache.file_pixbufs.len() <= IMAGE_CACHE_MAX_ENTRIES);
        assert!(cache.file_bytes <= IMAGE_CACHE_MAX_BYTES);
    }
}
