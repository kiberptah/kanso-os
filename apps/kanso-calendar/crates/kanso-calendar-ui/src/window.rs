use crate::calendar_canvas::{CalendarCanvas, CALENDAR_CANVAS_HEIGHT_PX};
use crate::extrude::{apply_extruded_classes, ExtrudeAnimator, ExtrudeSeam};
use crate::glint::{self, GlintOptions};
use crate::layer_shell::{self, Edge, KeyboardMode};
use crate::style::create_provider;
use gtk::cairo::{Context, Format, ImageSurface, LineCap, Operator, RectangleInt, Region};
use gtk::gdk::prelude::GdkContextExt;
use gtk::gdk::{Display, EventMask, EventScroll, Monitor, NotifyType, ScrollDirection, RGBA};
use gtk::gio::{Cancellable, File, FileMonitor, FileMonitorFlags};
use gtk::glib;
use gtk::pango::{
    AttrColor, AttrFontFeatures, AttrInt, AttrList, EllipsizeMode, Weight, SCALE as PANGO_SCALE,
};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, Container, DrawingArea, Entry, EventBox, GestureMultiPress,
    IconLookupFlags, IconTheme, Image, ImageType, Label, ListBox, ListBoxRow, Orientation, Overlay,
    PackType, PolicyType, PropagationPhase, Revealer, RevealerTransitionType, ScrolledWindow,
    SizeGroup, SizeGroupMode, Stack, StackTransitionType, StateFlags, ToggleButton, Widget, Window,
    WindowType,
};
use kanso_calendar_core::calendar::{
    refresh_local_timezone, CalendarLocaleNames, CivilDate, LocalDateTime,
};
use kanso_calendar_core::calendar_view::{format_relative_day, year_block_start, CalendarZoom};
use kanso_calendar_core::ipc::{send_sibling_hide, IpcRequest, IpcResponse};
use kanso_calendar_core::model::{
    default_timer_presets, format_countdown, format_countdown_hms, normalize_timer_hms,
    CalendarConfig, PlansStore, RailPanel, TimerPreset,
};
use kanso_calendar_core::paths::KansoCalendarPaths;
use kanso_calendar_core::smart_time::{
    find_time_in_text, format_duration_short, format_hm_mode, next_full_hour,
    step_duration_minutes, strip_time_from_title,
};
use kanso_calendar_core::taskbar::{
    load_taskbar_hints, load_widget_anchor_hint, resolve_aligned_anchor_geometry_with_snap_ref,
    resolve_anchor_geometry, AnchorGeometry, ExtrudedSurfaceState, RailPlacement, SurfaceRect,
    TaskbarEdge, TaskbarHints, WidgetAnchorHint,
};
use kanso_calendar_core::tz::{
    load_zone_catalog, resolve_zone_now, search_zones, ZoneCatalogEntry, ZoneClock,
};
use kanso_ui as ui;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::process::{Command, ExitCode, Stdio};
use std::rc::{Rc, Weak};
use std::thread;
use std::time::{Duration, Instant};

const CALENDAR_NAMESPACE: &str = "kanso-extruded-calendar";
const BACKDROP_NAMESPACE: &str = "kanso-calendar-backdrop";

const CAL_PANE_WIDTH_PX: i32 = 340;
const MENU_PANE_WIDTH_PX: i32 = 340;
const RAIL_WIDTH_PX: i32 = 52;
const MENU_SLIDE_MS: u32 = 240;
const MENU_FADE_IN_MS: u64 = 220;
const MENU_FADE_OUT_MS: u64 = 190;
const CAL_RETURN_FADE_MS: u64 = 130;
const MENU_STACK_CROSSFADE_MS: u32 = 140;
const TIMER_TICK_MS: u64 = 100;
const MAX_TIMER_SECS: u32 = 23 * 3600 + 59 * 60 + 59;
const MAX_EVENT_DURATION_MIN: u16 = 480;

fn collapsed_width_for(anchor: &AnchorGeometry) -> i32 {
    if anchor.rail_placement().is_horizontal() {
        CAL_PANE_WIDTH_PX
    } else {
        CAL_PANE_WIDTH_PX + RAIL_WIDTH_PX
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComposerMode {
    Todo,
    Scheduled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlansFocusTarget {
    TodoCheck(u64),
    EventDeleteIndex(usize),
    TodoDeleteIndex(usize),
}

fn set_css_class(widget: &impl IsA<Widget>, name: &str, active: bool) {
    let ctx = widget.style_context();
    if active {
        ctx.add_class(name);
    } else {
        ctx.remove_class(name);
    }
}

fn animations_enabled() -> bool {
    gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations())
}

fn menu_fade_alpha(progress: f64) -> f64 {
    let t = progress.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn cal_return_fade_alpha(progress: f64) -> f64 {
    let inv = 1.0 - progress.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

fn lookup_accent_rgba(widget: &impl IsA<Widget>) -> RGBA {
    widget
        .style_context()
        .lookup_color("kanso_accent")
        .unwrap_or_else(|| RGBA::new(0.894, 0.894, 0.906, 1.0))
}

fn lookup_accent_text_rgba(widget: &impl IsA<Widget>) -> RGBA {
    widget
        .style_context()
        .lookup_color("kanso_accent_text")
        .unwrap_or_else(|| RGBA::new(0.894, 0.894, 0.906, 1.0))
}

fn rgba_to_pango_u16(c: f64) -> u16 {
    (c.clamp(0.0, 1.0) * 65535.0).round() as u16
}

fn reset_window_cursor(window: &Window) {
    if let Some(gdk_win) = window.window() {
        gdk_win.set_cursor(None);
    }
}

fn make_rail_btn(symbol: &str, description: &str) -> (ToggleButton, Label) {
    let button = ui::action_button(ToggleButton::new(), ui::Action::Quiet);
    button.style_context().add_class("ku-icon");
    button.set_relief(gtk::ReliefStyle::None);
    button.set_tooltip_text(Some(description));
    if let Some(a) = button.accessible() {
        a.set_name(description);
    }
    let content = GtkBox::new(Orientation::Horizontal, 6);
    content.set_halign(Align::Center);
    content.set_valign(Align::Center);
    let icon = ui::icon(symbol);
    icon.set_pixel_size(16);
    install_cached_symbolic_icon(&icon);
    let label = ui::label(description, "kanso-caption");
    label.set_no_show_all(true);
    label.hide();
    content.pack_start(&icon, false, false, 0);
    content.pack_start(&label, false, false, 0);
    button.add(&content);
    button.set_halign(Align::Center);
    button.set_valign(Align::Center);
    (button, label)
}

fn compact_icon_btn(symbol: &str, description: &str, size: i32) -> (Button, Image) {
    let (button, image) = ui::icon_button_with_image(symbol, description);
    image.set_pixel_size(size);
    install_cached_symbolic_icon(&image);
    button.style_context().add_class("ku-compact");
    button.set_valign(Align::Center);
    (button, image)
}

fn compact_delete_btn(description: &str, muted: bool) -> Button {
    let (button, image) = compact_icon_btn("window-close-symbolic", description, 14);
    if muted {
        image.style_context().add_class("ku-muted");
    }
    button
}

fn plans_composer() -> (GtkBox, Button, Entry, Button) {
    let composer_row = GtkBox::new(Orientation::Horizontal, 8);
    let time_pill_btn = ui::action_button(Button::with_label("To-do"), ui::Action::Secondary);
    time_pill_btn.style_context().add_class("ku-compact");
    time_pill_btn.style_context().add_class("kanso-cal-tnum");
    time_pill_btn.set_valign(Align::Center);
    time_pill_btn.set_tooltip_text(Some("Toggle To-do / Scheduled time & duration"));
    if let Some(a) = time_pill_btn.accessible() {
        a.set_name("Toggle To-do or Scheduled time and duration");
    }

    let plans_entry = ui::entry();
    plans_entry.set_width_chars(8);
    plans_entry.set_hexpand(true);
    plans_entry.set_placeholder_text(Some("17:00 event or task..."));
    if let Some(a) = plans_entry.accessible() {
        a.set_name("New event or task");
    }

    let plans_add_btn = ui::icon_button("list-add-symbolic", "Add plan");
    plans_add_btn.set_valign(Align::Center);
    plans_add_btn.set_sensitive(false);

    composer_row.pack_start(&time_pill_btn, false, false, 0);
    composer_row.pack_start(&plans_entry, true, true, 0);
    composer_row.pack_end(&plans_add_btn, false, false, 0);
    (composer_row, time_pill_btn, plans_entry, plans_add_btn)
}

fn todo_checkbox(text: &str, done: bool) -> gtk::CheckButton {
    let check = ui::checkbox(text);
    check.set_active(done);
    check.set_hexpand(true);
    check.set_tooltip_text(Some(text));
    if let Some(label) = check.child().and_downcast::<Label>() {
        label.set_xalign(0.0);
        label.set_ellipsize(EllipsizeMode::End);
        if done {
            label.style_context().add_class("ku-muted");
            let escaped = glib::markup_escape_text(text);
            label.set_markup(&format!("<s>{escaped}</s>"));
        }
    }
    check
}

/// Shared compact secondary action for appending a preset or timezone.
fn add_row(text: &str) -> Button {
    let button = ui::action_button(Button::new(), ui::Action::Secondary);
    button.style_context().add_class("ku-compact");
    let inner = GtkBox::new(Orientation::Horizontal, 8);
    inner.set_halign(Align::Center);
    let plus = ui::icon("list-add-symbolic");
    plus.set_pixel_size(14);
    install_cached_symbolic_icon(&plus);
    inner.add(&plus);
    inner.add(&ui::label(text, "kanso-body-medium"));
    button.add(&inner);
    if let Some(a) = button.accessible() {
        a.set_name(text);
    }
    button
}

/// Wraps a `GtkBox` row in an invisible `EventBox` so `.hovered` CSS rules activate cleanly
/// in GTK3 (plain `GtkBox` containers do not track `:hover`/`PRELIGHT`).
fn wrap_hover_row(row: &GtkBox) -> EventBox {
    let ev = EventBox::new();
    ev.set_visible_window(false);
    ev.add_events(EventMask::ENTER_NOTIFY_MASK | EventMask::LEAVE_NOTIFY_MASK);
    ev.add(row);
    {
        let target = row.clone();
        ev.connect_enter_notify_event(move |_, _| {
            target.style_context().add_class("hovered");
            glib::Propagation::Proceed
        });
    }
    {
        let target = row.clone();
        ev.connect_leave_notify_event(move |_, e| {
            if e.detail() != NotifyType::Inferior {
                target.style_context().remove_class("hovered");
            }
            glib::Propagation::Proceed
        });
    }
    {
        let target = row.clone();
        ev.connect_hide(move |_| {
            target.style_context().remove_class("hovered");
        });
    }
    {
        let target = row.clone();
        ev.connect_unmap(move |_| {
            target.style_context().remove_class("hovered");
        });
    }
    ev
}

fn spawn_timer_done_notification(done_label: String) {
    let _ = thread::Builder::new()
        .name("kanso-cal-notify".into())
        .spawn(move || {
            if let Ok(mut child) = Command::new("notify-send")
                .args([
                    "-a",
                    "Kanso Calendar",
                    "-i",
                    "alarm-symbolic",
                    "Timer finished",
                    &format!("{done_label} countdown complete."),
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                let _ = child.wait();
            }
        });
}

/// Sanitizes an Entry to at most 2 ASCII digits clamped to `max_v`.
/// Returns `Some(val)` when at least one digit is present, or `None` when empty.
fn sanitize_two_digit_entry(ent: &Entry, max_v: u8, guard: &Cell<bool>) -> Option<u8> {
    if guard.get() {
        return None;
    }
    let raw = ent.text().to_string();
    let mut digits: String = raw.chars().filter(|c| c.is_ascii_digit()).take(2).collect();
    let parsed = if digits.is_empty() {
        None
    } else {
        let v = digits.parse::<u8>().unwrap_or(0).min(max_v);
        if digits.parse::<u8>().unwrap_or(0) > max_v {
            digits = format!("{v:02}");
        }
        Some(v)
    };
    if digits != raw {
        guard.set(true);
        let pos = digits.len() as i32;
        ent.set_text(&digits);
        ent.set_position(pos);
        guard.set(false);
    }
    parsed
}

/// Sanitizes an Entry to at most 3 ASCII digits clamped to `max_v` (for event duration minutes).
fn sanitize_three_digit_entry(ent: &Entry, max_v: u16, guard: &Cell<bool>) -> Option<u16> {
    if guard.get() {
        return None;
    }
    let raw = ent.text().to_string();
    let mut digits: String = raw.chars().filter(|c| c.is_ascii_digit()).take(3).collect();
    let parsed = if digits.is_empty() {
        None
    } else {
        let raw_val = digits.parse::<u16>().unwrap_or(0);
        let v = raw_val.min(max_v);
        if raw_val > max_v {
            digits = v.to_string();
        }
        Some(v)
    };
    if digits != raw {
        guard.set(true);
        let pos = digits.len() as i32;
        ent.set_text(&digits);
        ent.set_position(pos);
        guard.set(false);
    }
    parsed
}

/// Converts a discrete or smooth GDK scroll event into `+1` (scroll up) / `-1` (scroll down)
/// steps with sub-unit accumulation so hi-res wheels and touchpads step cleanly.
fn scroll_step_from_event(ev: &EventScroll, accum: &Cell<f64>) -> i32 {
    const THRESHOLD: f64 = 0.60;
    match ev.direction() {
        ScrollDirection::Up => {
            accum.set(0.0);
            1
        }
        ScrollDirection::Down => {
            accum.set(0.0);
            -1
        }
        ScrollDirection::Smooth => {
            if ev.is_scroll_stop_event() {
                accum.set(0.0);
                return 0;
            }
            let (_, dy) = ev.scroll_deltas().unwrap_or((0.0, 0.0));
            if dy.abs() < 1e-4 {
                return 0;
            }
            let up = -dy;
            if up.abs() >= THRESHOLD {
                accum.set(0.0);
                if up > 0.0 {
                    1
                } else {
                    -1
                }
            } else {
                let mut cur = accum.get();
                if (up > 0.0 && cur < 0.0) || (up < 0.0 && cur > 0.0) {
                    cur = 0.0;
                }
                cur += up;
                if cur >= THRESHOLD {
                    accum.set(cur - THRESHOLD);
                    1
                } else if cur <= -THRESHOLD {
                    accum.set(cur + THRESHOLD);
                    -1
                } else {
                    accum.set(cur);
                    0
                }
            }
        }
        _ => 0,
    }
}

fn detach_from_parent(widget: &impl IsA<Widget>) {
    if let Some(parent) = widget.parent().and_downcast::<Container>() {
        parent.remove(widget);
    }
}

#[derive(Clone)]
struct CachedSymbolicMask {
    surface: ImageSurface,
    logical_w: f64,
    logical_h: f64,
}

#[derive(Default)]
struct SymbolicIconCache {
    masks: HashMap<(String, i32, i32), Option<CachedSymbolicMask>>,
    attached: Vec<glib::WeakRef<Image>>,
    theme_watcher_connected: bool,
}

thread_local! {
    static SYMBOLIC_ICON_CACHE: RefCell<SymbolicIconCache> = RefCell::new(SymbolicIconCache::default());
}

fn clear_symbolic_icon_cache() {
    SYMBOLIC_ICON_CACHE.with(|cache| {
        if let Ok(mut c) = cache.try_borrow_mut() {
            c.masks.clear();
        }
    });
}

fn image_icon_pixel_size(img: &Image) -> i32 {
    let px = img.pixel_size();
    if px > 0 {
        return px;
    }
    img.icon_size()
        .lookup()
        .map(|(w, h)| w.max(h))
        .unwrap_or(16)
}

fn lookup_or_load_symbolic_mask(
    name: &str,
    size_px: i32,
    scale: i32,
) -> Option<CachedSymbolicMask> {
    let key = (name.to_string(), size_px, scale);
    let cached = SYMBOLIC_ICON_CACHE.with(|cache| {
        let mut c = cache.borrow_mut();
        if !c.theme_watcher_connected {
            if let Some(theme) = IconTheme::default() {
                c.theme_watcher_connected = true;
                theme.connect_changed(|_| {
                    clear_symbolic_icon_cache();
                });
            }
        }
        c.masks.get(&key).cloned()
    });
    if let Some(entry) = cached {
        return entry;
    }

    let loaded = (|| -> Option<CachedSymbolicMask> {
        let theme = IconTheme::default()?;
        let info = theme.lookup_icon_for_scale(
            name,
            size_px,
            scale,
            IconLookupFlags::FORCE_SYMBOLIC | IconLookupFlags::FORCE_SIZE,
        )?;
        let white = RGBA::new(1.0, 1.0, 1.0, 1.0);
        let (pixbuf, was_symbolic) = info.load_symbolic(&white, None, None, None).ok()?;
        if !was_symbolic {
            return None;
        }
        let pw = pixbuf.width();
        let ph = pixbuf.height();
        if pw <= 0 || ph <= 0 {
            return None;
        }
        let surface = ImageSurface::create(Format::ARgb32, pw, ph).ok()?;
        {
            let cr = Context::new(&surface).ok()?;
            cr.set_operator(Operator::Source);
            cr.set_source_pixbuf(&pixbuf, 0.0, 0.0);
            let _ = cr.paint();
        }
        surface.set_device_scale(f64::from(scale), f64::from(scale));
        Some(CachedSymbolicMask {
            surface,
            logical_w: f64::from(pw) / f64::from(scale),
            logical_h: f64::from(ph) / f64::from(scale),
        })
    })();

    SYMBOLIC_ICON_CACHE.with(|cache| {
        if let Ok(mut c) = cache.try_borrow_mut() {
            c.masks.insert(key, loaded.clone());
        }
    });
    loaded
}

/// Attaches a fast cached symbolic mask draw handler to `img` so GTK3's `GtkIconHelper`
/// does not re-spawn `gdk-pixbuf`/`glycin-svg` on `realize`, `map`, reparent, hover, or
/// theme transitions.
fn install_cached_symbolic_icon(img: &Image) {
    let already_attached = SYMBOLIC_ICON_CACHE.with(|cache| {
        let mut c = cache.borrow_mut();
        c.attached.retain(|w| w.upgrade().is_some());
        if c.attached.iter().any(|w| w.upgrade().as_ref() == Some(img)) {
            true
        } else {
            c.attached.push(img.downgrade());
            false
        }
    });
    if already_attached {
        return;
    }

    img.connect_draw(|img, cr| {
        if img.storage_type() != ImageType::IconName {
            return glib::Propagation::Proceed;
        }
        let Some(name) = img.icon_name() else {
            return glib::Propagation::Proceed;
        };
        if !name.ends_with("-symbolic") {
            return glib::Propagation::Proceed;
        }
        let size_px = image_icon_pixel_size(img);
        let scale = img.scale_factor().max(1);
        let Some(mask) = lookup_or_load_symbolic_mask(name.as_str(), size_px, scale) else {
            return glib::Propagation::Proceed;
        };

        let alloc = img.allocation();
        let w = f64::from(alloc.width());
        let h = f64::from(alloc.height());
        if w <= 0.0 || h <= 0.0 {
            return glib::Propagation::Stop;
        }
        let ctx = img.style_context();
        let state = img.state_flags();
        gtk::render_background(&ctx, cr, 0.0, 0.0, w, h);
        gtk::render_frame(&ctx, cr, 0.0, 0.0, w, h);

        let border = ctx.border(state);
        let padding = ctx.padding(state);
        let cx = f64::from(border.left + padding.left);
        let cy = f64::from(border.top + padding.top);
        let cw =
            (w - f64::from(border.left + border.right + padding.left + padding.right)).max(0.0);
        let ch =
            (h - f64::from(border.top + border.bottom + padding.top + padding.bottom)).max(0.0);
        let x = (cx + (cw - mask.logical_w) * 0.5).floor();
        let y = (cy + (ch - mask.logical_h) * 0.5).floor();

        let fg = ctx.color(state);
        let _ = cr.save();
        cr.set_source_rgba(fg.red(), fg.green(), fg.blue(), fg.alpha());
        let _ = cr.mask_surface(&mask.surface, x, y);
        let _ = cr.restore();
        glib::Propagation::Stop
    });
}

fn warm_up_text_recursive(widget: &Widget, cr: &Context) {
    if let Some(label) = widget.downcast_ref::<Label>() {
        if let Some(layout) = label.layout() {
            gtk::render_layout(&label.style_context(), cr, 0.0, 0.0, &layout);
        }
    } else if let Some(entry) = widget.downcast_ref::<Entry>() {
        if let Some(layout) = entry.layout() {
            gtk::render_layout(&entry.style_context(), cr, 0.0, 0.0, &layout);
        }
    }
    if let Some(container) = widget.downcast_ref::<Container>() {
        for child in container.children() {
            warm_up_text_recursive(&child, cr);
        }
    }
}

fn warm_up_symbolic_icons_recursive(widget: &Widget, scale: i32) {
    if let Some(img) = widget.downcast_ref::<Image>() {
        install_cached_symbolic_icon(img);
        if img.storage_type() == ImageType::IconName {
            if let Some(name) = img.icon_name() {
                if name.ends_with("-symbolic") {
                    let size_px = image_icon_pixel_size(img);
                    let _ = lookup_or_load_symbolic_mask(name.as_str(), size_px, scale);
                }
            }
        }
    }
    if let Some(container) = widget.downcast_ref::<Container>() {
        for child in container.children() {
            warm_up_symbolic_icons_recursive(&child, scale);
        }
    }
}

fn widget_contains_window_point(widget: &impl IsA<Widget>, win: &Window, x: f64, y: f64) -> bool {
    if !widget.is_mapped() {
        return false;
    }
    let Some((wx, wy)) = widget.translate_coordinates(win, 0, 0) else {
        return false;
    };
    let alloc = widget.allocation();
    let x0 = f64::from(wx);
    let y0 = f64::from(wy);
    x >= x0 && x <= x0 + f64::from(alloc.width()) && y >= y0 && y <= y0 + f64::from(alloc.height())
}

fn timer_ring_segment_at_x(x: f64, width: f64) -> u8 {
    let w = width.max(1.0);
    if x < w * 0.37 {
        0 // HH
    } else if x > w * 0.63 {
        2 // SS
    } else {
        1 // MM
    }
}

struct DaemonState {
    paths: KansoCalendarPaths,
    taskbar_hints: TaskbarHints,
    anchor: AnchorGeometry,
    widget_hint: Option<WidgetAnchorHint>,
    config: CalendarConfig,
    plans: PlansStore,
    zone_catalog: Vec<ZoneCatalogEntry>,
    locale_names: CalendarLocaleNames,

    provider: kanso_ui::foundation::LiveStyle,
    backdrop: Window,
    window: Window,
    frame: GtkBox,
    bevel_overlay: GtkBox,
    extrude_anim: Rc<ExtrudeAnimator>,
    self_weak: Weak<RefCell<DaemonState>>,
    suppress_toggles: Rc<Cell<bool>>,

    // Top-level layout containers (adapted for vertical vs horizontal screen-edge rail)
    _pane_height_group: SizeGroup,
    dock_column: GtkBox,
    dock_top_slot: GtkBox,
    cal_event_box: EventBox,
    menu_revealer: Revealer,
    menu_pane: GtkBox,
    menu_stack: Stack,
    menu_fade_tick: Option<gtk::TickCallbackId>,
    menu_fade_watchdog: Option<glib::SourceId>,
    cal_fade_tick: Option<gtk::TickCallbackId>,
    cal_fade_watchdog: Option<glib::SourceId>,
    icon_rail: GtkBox,

    // Rail buttons & adaptive horizontal labels
    rail_plans_btn: ToggleButton,
    rail_plans_label: Label,
    rail_timer_btn: ToggleButton,
    rail_timer_label: Label,
    rail_zones_btn: ToggleButton,
    rail_zones_label: Label,
    active_panel: Option<RailPanel>,
    last_panel: RailPanel,

    // Calendar pane widgets & state
    today: CivilDate,
    view_year: i32,
    view_month: u8,
    selected_date: CivilDate,
    clock_hm_label: Label,
    clock_sec_label: Label,
    clock_meridiem_label: Label,
    #[cfg(test)]
    date_sub_btn: Button,
    date_sub_label: Label,
    month_pill_btn: ToggleButton,
    month_pill_label: Label,
    year_pill_btn: ToggleButton,
    year_pill_label: Label,
    today_revealer: Revealer,
    #[cfg(test)]
    today_btn: Button,
    prev_btn: Button,
    next_btn: Button,
    calendar_canvas: CalendarCanvas,
    footer_week_label: Label,
    footer_rel_label: Label,
    footer_plans_btn: Button,
    footer_plans_label: Label,

    // Plans panel widgets & state
    plans_date_label: Label,
    #[cfg(test)]
    plans_scroll: ScrolledWindow,
    plans_list_box: GtkBox,
    plans_entry: Entry,
    plans_add_btn: Button,
    time_pill_btn: Button,
    time_popover_revealer: Revealer,
    time_popover_box: GtkBox,
    composer_mode_seg: ui::Segmented,
    composer_h_entry: Entry,
    composer_m_entry: Entry,
    composer_dur_entry: Entry,
    suppress_composer_hms: Rc<Cell<bool>>,
    composer_mode: ComposerMode,
    composer_mode_manual: bool,
    composer_time_overridden: bool,
    composer_hour: u8,
    composer_minute: u8,
    composer_duration_min: u16,
    last_caught_token: Option<String>,
    time_popover_open: bool,
    suppress_entry_signal: bool,
    _popover_dismiss_gesture: GestureMultiPress,

    // Timer panel widgets & state
    timer_header_title: Label,
    timer_header_status: Label,
    timer_gear_toggle: ui::Toggle,
    timer_stack: Stack,
    timer_ring_area: DrawingArea,
    timer_ring_hover_seg: Rc<Cell<Option<u8>>>,
    timer_custom_row: GtkBox,
    timer_custom_h: Entry,
    timer_custom_m: Entry,
    timer_custom_s: Entry,
    suppress_custom_hms: Rc<Cell<bool>>,
    #[cfg(test)]
    timer_presets_scroll: ScrolledWindow,
    timer_presets_row: GtkBox,
    timer_preset_chips: RefCell<Vec<(u32, ToggleButton)>>,
    timer_start_btn: Button,
    timer_reset_btn: Button,
    timer_edit_scroll: ScrolledWindow,
    timer_edit_list: GtkBox,
    timer_add_preset_btn: Button,
    timer_editing: bool,
    timer_total_secs: u32,
    timer_remaining_secs: u32,
    timer_running: bool,
    timer_deadline: Option<Instant>,
    timer_tick_source: Option<glib::SourceId>,
    timer_pulse_phase: f64,

    // Zones panel widgets & state
    zones_count_label: Label,
    zones_scroll: ScrolledWindow,
    zones_list_box: GtkBox,
    zone_search_open: bool,
    zone_search_query: String,
    zone_search_entry: Option<Entry>,
    zone_empty_clear_btn: Option<Button>,
    zones_add_btn: Option<Button>,
    zones_results_list: Option<ListBox>,
    last_zones_minute: Option<(CivilDate, u8, u8)>,

    // Visibility, output & monitors
    visible: bool,
    plans_list_dirty: Cell<bool>,
    timer_presets_dirty: Cell<bool>,
    zones_list_dirty: Cell<bool>,
    calendar_plans_dirty: Cell<bool>,
    last_output: Option<String>,
    last_published_state: Option<ExtrudedSurfaceState>,
    last_backdrop_input_shape: Option<(i32, i32, SurfaceRect)>,
    last_self_config_write: Option<Instant>,
    reload_timer: Option<glib::SourceId>,
    _monitors: Vec<FileMonitor>,
}

impl DaemonState {
    fn save_config(&mut self) {
        self.last_self_config_write = Some(Instant::now());
        let _ = self.config.save(&self.paths);
    }

    fn collapsed_width_px(&self) -> i32 {
        collapsed_width_for(&self.anchor)
    }

    fn current_popup_size(&self) -> (i32, i32) {
        let collapsed_w = self.collapsed_width_px();
        let (_, nat) = self.window.preferred_size();
        if self.visible && self.window.is_mapped() {
            let alloc_w = self.window.allocated_width();
            let alloc_h = self.window.allocated_height();
            let w = if alloc_w > 1 {
                alloc_w
            } else {
                nat.width.max(collapsed_w)
            };
            let h = if alloc_h > 1 {
                alloc_h
            } else {
                nat.height.max(400)
            };
            (w.max(collapsed_w), h.max(1))
        } else {
            let min_w = if self.active_panel.is_some() {
                collapsed_w + MENU_PANE_WIDTH_PX
            } else {
                collapsed_w
            };
            (nat.width.max(min_w), nat.height.max(400))
        }
    }

    fn publish_extruded_state(&mut self, visible: bool, size_override: Option<(i32, i32)>) {
        let extruded = visible && self.anchor.is_extruded();
        let (start, end) = if extruded {
            let (w, h) = size_override.unwrap_or_else(|| self.current_popup_size());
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
                .last_output
                .clone()
                .or_else(|| self.widget_hint.as_ref().and_then(|h| h.output.clone())),
            edge: self.anchor.edge,
            start,
            end,
        };
        if self.last_published_state.as_ref() == Some(&state) {
            return;
        }
        self.last_published_state = Some(state.clone());

        if let Ok(json_line) = serde_json::to_string(&state) {
            let path = self.paths.extruded_state_path();
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let tmp = path.with_file_name(format!(
                ".kanso-extruded-calendar.json.tmp.{}",
                std::process::id()
            ));
            if let Ok(mut file) = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)
            {
                if file.write_all(format!("{json_line}\n").as_bytes()).is_ok() {
                    let _ = file.flush();
                    drop(file);
                    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
                    let _ = fs::rename(&tmp, &path);
                }
            }
        }
    }

    fn update_backdrop_input_region(&mut self, force: bool) {
        if !self.visible {
            return;
        }
        let (ww, wh) = self.current_popup_size();
        self.update_backdrop_input_region_for_size(ww, wh, force);
    }

    fn update_backdrop_input_region_for_size(&mut self, ww: i32, wh: i32, force: bool) {
        if !self.visible {
            return;
        }
        let bw = self.backdrop.allocated_width();
        let bh = self.backdrop.allocated_height();
        let Some(cutout) = self.anchor.backdrop_cutout_rect(bw, bh, ww, wh) else {
            return;
        };
        let key = (bw, bh, cutout);
        if !force && self.last_backdrop_input_shape == Some(key) {
            return;
        }
        self.last_backdrop_input_shape = Some(key);

        let full = Region::create_rectangle(&RectangleInt::new(0, 0, bw, bh));
        let hole = Region::create_rectangle(&RectangleInt::new(
            cutout.x,
            cutout.y,
            cutout.width,
            cutout.height,
        ));
        let _ = full.subtract(&hole);
        self.backdrop.input_shape_combine_region(Some(&full));
        if self.backdrop.is_mapped() {
            self.backdrop.queue_draw();
        }
    }

    fn apply_rail_orientation(&self) {
        let placement = self.anchor.rail_placement();
        let horizontal = placement.is_horizontal();
        let expands_right = self.anchor.expands_right();

        set_css_class(&self.icon_rail, "rail-horizontal", horizontal);
        set_css_class(
            &self.icon_rail,
            "rail-bottom",
            placement == RailPlacement::Bottom,
        );
        set_css_class(&self.icon_rail, "rail-top", placement == RailPlacement::Top);
        set_css_class(
            &self.icon_rail,
            "rail-left",
            placement == RailPlacement::Left,
        );

        let rail_items = [
            (&self.rail_plans_btn, &self.rail_plans_label),
            (&self.rail_timer_btn, &self.rail_timer_label),
            (&self.rail_zones_btn, &self.rail_zones_label),
        ];

        if horizontal {
            self.icon_rail.set_orientation(Orientation::Horizontal);
            self.icon_rail.set_spacing(6);
            self.icon_rail.set_homogeneous(true);
            self.icon_rail.set_size_request(-1, -1);

            for (btn, lbl) in rail_items {
                btn.style_context().remove_class("ku-icon");
                btn.style_context().add_class("ku-compact");
                btn.set_halign(Align::Fill);
                btn.set_hexpand(true);
                lbl.show();
                self.icon_rail
                    .set_child_packing(btn, true, true, 0, PackType::Start);
            }

            if self.icon_rail.parent().as_ref() != Some(self.dock_column.upcast_ref::<Widget>()) {
                detach_from_parent(&self.icon_rail);
                self.dock_column
                    .pack_start(&self.icon_rail, false, false, 0);
            }
            if placement == RailPlacement::Top {
                self.dock_column.reorder_child(&self.icon_rail, 0);
                self.dock_column.reorder_child(&self.dock_top_slot, 1);
            } else {
                self.dock_column.reorder_child(&self.dock_top_slot, 0);
                self.dock_column.reorder_child(&self.icon_rail, 1);
            }

            // When a sub-widget is selected (or still retracting), place the sub-widget directly
            // above/below the selector bar while Calendar slides out to the side in menu_revealer.
            let expanded_slots =
                self.active_panel.is_some() || self.menu_revealer.is_child_revealed();
            if expanded_slots {
                if self.cal_event_box.parent().as_ref()
                    != Some(self.menu_revealer.upcast_ref::<Widget>())
                {
                    detach_from_parent(&self.cal_event_box);
                    detach_from_parent(&self.menu_pane);
                    self.menu_revealer.add(&self.cal_event_box);
                    self.dock_top_slot
                        .pack_start(&self.menu_pane, true, true, 0);
                    self.cal_event_box.show();
                    self.menu_pane.show();
                } else if self.menu_pane.parent().as_ref()
                    != Some(self.dock_top_slot.upcast_ref::<Widget>())
                {
                    detach_from_parent(&self.menu_pane);
                    self.dock_top_slot
                        .pack_start(&self.menu_pane, true, true, 0);
                    self.menu_pane.show();
                }
            } else if self.cal_event_box.parent().as_ref()
                != Some(self.dock_top_slot.upcast_ref::<Widget>())
            {
                detach_from_parent(&self.cal_event_box);
                detach_from_parent(&self.menu_pane);
                self.dock_top_slot
                    .pack_start(&self.cal_event_box, true, true, 0);
                self.cal_event_box.show();
            }

            if self.dock_column.parent().as_ref() != Some(self.frame.upcast_ref::<Widget>()) {
                detach_from_parent(&self.dock_column);
                self.frame.pack_start(&self.dock_column, false, false, 0);
            }
            if self.menu_revealer.parent().as_ref() != Some(self.frame.upcast_ref::<Widget>()) {
                detach_from_parent(&self.menu_revealer);
                self.frame.pack_start(&self.menu_revealer, false, false, 0);
            }

            if expands_right {
                // Left taskbar: [ dock_column (Sub-widget / Selector) | Calendar -> right ]
                self.frame.reorder_child(&self.dock_column, 0);
                self.frame.reorder_child(&self.menu_revealer, 1);
                self.menu_revealer
                    .set_transition_type(RevealerTransitionType::SlideRight);
                set_css_class(&self.menu_pane, "rail-left", true);
            } else {
                // Right taskbar: [ Calendar <- left | dock_column (Sub-widget / Selector) ]
                self.frame.reorder_child(&self.menu_revealer, 0);
                self.frame.reorder_child(&self.dock_column, 1);
                self.menu_revealer
                    .set_transition_type(RevealerTransitionType::SlideLeft);
                set_css_class(&self.menu_pane, "rail-left", false);
            }
            self.dock_column.show();
        } else {
            self.icon_rail.set_orientation(Orientation::Vertical);
            self.icon_rail.set_spacing(8);
            self.icon_rail.set_homogeneous(false);
            self.icon_rail.set_size_request(RAIL_WIDTH_PX, -1);

            for (btn, lbl) in rail_items {
                btn.style_context().remove_class("ku-compact");
                btn.style_context().add_class("ku-icon");
                btn.set_halign(Align::Center);
                btn.set_hexpand(false);
                lbl.hide();
                self.icon_rail
                    .set_child_packing(btn, false, false, 0, PackType::Start);
            }

            detach_from_parent(&self.dock_column);
            if self.cal_event_box.parent().as_ref() != Some(self.frame.upcast_ref::<Widget>()) {
                detach_from_parent(&self.cal_event_box);
                self.frame.pack_start(&self.cal_event_box, false, false, 0);
                self.cal_event_box.show();
            }
            if self.menu_pane.parent().as_ref() != Some(self.menu_revealer.upcast_ref::<Widget>()) {
                detach_from_parent(&self.menu_pane);
                self.menu_revealer.add(&self.menu_pane);
                self.menu_pane.show();
            }
            if self.icon_rail.parent().as_ref() != Some(self.frame.upcast_ref::<Widget>()) {
                detach_from_parent(&self.icon_rail);
                self.frame.pack_start(&self.icon_rail, false, false, 0);
            }

            if placement == RailPlacement::Left {
                self.frame.reorder_child(&self.icon_rail, 0);
                self.frame.reorder_child(&self.menu_revealer, 1);
                self.frame.reorder_child(&self.cal_event_box, 2);
                self.menu_revealer
                    .set_transition_type(RevealerTransitionType::SlideRight);
                set_css_class(&self.menu_pane, "rail-left", true);
            } else {
                self.frame.reorder_child(&self.cal_event_box, 0);
                self.frame.reorder_child(&self.menu_revealer, 1);
                self.frame.reorder_child(&self.icon_rail, 2);
                self.menu_revealer
                    .set_transition_type(RevealerTransitionType::SlideLeft);
                set_css_class(&self.menu_pane, "rail-left", false);
            }
        }
        self.icon_rail.show();
    }

    fn apply_anchor_for_size(&mut self, popup_w: i32, popup_h: i32, force_classes: bool) {
        let base_geo = resolve_anchor_geometry(&self.taskbar_hints);
        let snap_ref_w = collapsed_width_for(&base_geo);
        let geo = if self.widget_hint.is_some() {
            resolve_aligned_anchor_geometry_with_snap_ref(
                &self.taskbar_hints,
                self.widget_hint.as_ref(),
                popup_w,
                popup_h,
                snap_ref_w,
                popup_h,
            )
        } else {
            base_geo
        };
        let changed = geo != self.anchor;
        self.anchor = geo.clone();

        if changed || force_classes {
            if layer_shell::is_supported() {
                layer_shell::apply_anchor_geometry(&self.window, &geo);
                layer_shell::set_layer(
                    &self.backdrop,
                    layer_shell::surface_layer_to_layer(geo.layer),
                );
            }
            apply_extruded_classes(
                self.frame.upcast_ref(),
                self.bevel_overlay.upcast_ref(),
                &self.window,
                &geo,
            );
            self.extrude_anim.set_anchor_geometry(&geo);
            self.apply_rail_orientation();
            self.last_backdrop_input_shape = None;
        }
    }

    fn refresh_anchor(&mut self, output_override: Option<&str>, force_classes: bool) {
        let prev_24h = self.taskbar_hints.clock_24h;
        let prev_sun = self.taskbar_hints.week_starts_on_sunday;
        self.taskbar_hints = load_taskbar_hints(&self.paths);
        if self.taskbar_hints.clock_24h != prev_24h {
            self.plans_list_dirty.set(true);
            self.zones_list_dirty.set(true);
        }
        if self.taskbar_hints.week_starts_on_sunday != prev_sun {
            self.calendar_canvas.sync_config(
                self.taskbar_hints.week_starts_on_sunday,
                self.config.show_week_numbers,
                self.locale_names.clone(),
            );
        }
        self.widget_hint = load_widget_anchor_hint(&self.paths);

        let effective_output = output_override
            .map(str::to_owned)
            .or_else(|| self.widget_hint.as_ref().and_then(|h| h.output.clone()))
            .or_else(|| self.last_output.clone());
        if layer_shell::is_supported() && effective_output != self.last_output {
            let monitor = find_monitor(effective_output.as_deref());
            layer_shell::set_monitor(&self.window, monitor.as_ref());
            layer_shell::set_monitor(&self.backdrop, monitor.as_ref());
            self.last_output = effective_output;
        }

        let (pw, ph) = self.current_popup_size();
        self.apply_anchor_for_size(pw, ph, force_classes);
    }

    /// Pre-warms GTK CSS resolution, layout sizing, Pango/FreeType glyph caches, and
    /// `gdk-pixbuf`/`glycin-svg` symbolic icons at daemon startup so the very first open
    /// and first sub-widget reveal run at locked VSync framerate with zero cold-start freeze.
    fn warm_up(&self) {
        // 1. Resolve CSS styles, SizeGroups, and Pango metrics across all panes.
        let _ = self.window.preferred_size();

        // 2. Rasterize CalendarCanvas offscreen (Google Sans Regular/Medium/Semibold/Bold + tnum).
        self.calendar_canvas
            .warm_up(CAL_PANE_WIDTH_PX, CALENDAR_CANVAS_HEIGHT_PX);

        // 3. Rasterize every label/entry layout plus custom monospace timer digits offscreen
        // using the screen's exact Cairo FontOptions and device scale so Cairo/FreeType
        // scaled-font caches hit 100% on the very first painted frame of every pane.
        let scale = self.window.scale_factor().max(1);
        if let Ok(surface) = ImageSurface::create(Format::ARgb32, 320 * scale, 96 * scale) {
            surface.set_device_scale(f64::from(scale), f64::from(scale));
            if let Ok(cr) = Context::new(&surface) {
                if let Some(opts) = WidgetExt::screen(&self.window).and_then(|s| s.font_options()) {
                    cr.set_font_options(&opts);
                }
                warm_up_text_recursive(self.frame.upcast_ref(), &cr);
                if self.menu_pane.parent().is_none() {
                    warm_up_text_recursive(self.menu_pane.upcast_ref(), &cr);
                }
                let ring_ctx = self.timer_ring_area.style_context();
                let ring_layout = self
                    .timer_ring_area
                    .create_pango_layout(Some("0123456789:"));
                let mut desc = ring_ctx.font(StateFlags::NORMAL);
                desc.set_family("monospace");
                let base_sz = if desc.size() > 0 {
                    f64::from(desc.size())
                } else {
                    13.0 * f64::from(PANGO_SCALE)
                };
                let scaled_sz = (base_sz * 1.46).round() as i32;
                if desc.is_size_absolute() {
                    desc.set_absolute_size(f64::from(scaled_sz));
                } else {
                    desc.set_size(scaled_sz);
                }
                ring_layout.set_font_description(Some(&desc));
                let attrs = AttrList::new();
                attrs.insert(AttrFontFeatures::new("tnum"));
                ring_layout.set_attributes(Some(&attrs));
                gtk::render_layout(&ring_ctx, &cr, 0.0, 0.0, &ring_layout);
            }
        }

        // 4. Pre-rasterize every symbolic icon once into the persistent alpha-mask cache and
        // attach the fast draw handler across both the main frame and detached menu pane so
        // GTK3 never re-invokes gdk-pixbuf/glycin-svg during first open, expand, or hover.
        warm_up_symbolic_icons_recursive(self.frame.upcast_ref(), scale);
        if self.menu_pane.parent().is_none() {
            warm_up_symbolic_icons_recursive(self.menu_pane.upcast_ref(), scale);
        }
    }

    fn ensure_panel_fresh(&mut self, panel: RailPanel) {
        match panel {
            RailPanel::Plans => {
                if self.plans_list_dirty.get() {
                    self.rebuild_plans_list();
                }
            }
            RailPanel::Timer => {
                if self.timer_presets_dirty.get() {
                    self.rebuild_timer_presets_ui();
                } else {
                    self.sync_timer_controls();
                }
            }
            RailPanel::Zones => {
                let now = LocalDateTime::now();
                let cur_min = (now.date, now.hour, now.minute);
                if self.zones_list_dirty.get() || self.last_zones_minute != Some(cur_min) {
                    self.rebuild_zones_list();
                }
            }
        }
    }

    /// Advances `today` (and `selected_date` / viewed month when the user was still on the
    /// previous day) across midnight rollovers. Returns `true` when the date rolled over.
    fn sync_date_rollover(&mut self, now_date: CivilDate) -> bool {
        if now_date == self.today {
            return false;
        }
        let old_today = self.today;
        self.today = now_date;
        if self.selected_date == old_today {
            self.selected_date = now_date;
            self.plans_list_dirty.set(true);
        }
        self.zones_list_dirty.set(true);
        if self.view_year == old_today.year && self.view_month == old_today.month {
            self.view_year = now_date.year;
            self.view_month = now_date.month;
            self.calendar_canvas.reset_instant(
                now_date.year,
                now_date.month,
                self.today,
                self.selected_date,
            );
        } else {
            self.calendar_canvas
                .sync_dates(self.today, self.selected_date);
        }
        true
    }

    /// Immediately collapses all transient submenus/sub-views (Plans/Timer/Zones
    /// rail drawer, Plans time popover, Timer preset editor, Zones search, and
    /// Months/Years calendar zoom) without animating, so reopening the widget
    /// always starts cleanly in the compact Calendar view focused on today.
    fn reset_transient_submenus_instant(&mut self) {
        if self.timer_editing {
            self.timer_editing = false;
            self.config.prune_empty_timer_presets();
            self.save_config();
            self.timer_presets_dirty.set(true);
        }
        if self.time_popover_open || self.time_popover_revealer.reveals_child() {
            self.time_popover_open = false;
            self.time_popover_revealer.set_transition_duration(0);
            self.time_popover_revealer.set_reveal_child(false);
            self.time_popover_revealer.set_transition_duration(140);
        }

        if self.zone_search_open {
            self.zone_search_open = false;
            self.zone_search_query.clear();
            self.zone_search_entry = None;
            self.zone_empty_clear_btn = None;
            self.zones_results_list = None;
            self.zones_list_dirty.set(true);
        }
        self.composer_time_overridden = false;
        self.window.set_focus(None::<&Widget>);

        let date_changed = self.selected_date != self.today;
        let canvas_resting = self.calendar_canvas.is_resting_on(self.today);
        self.view_year = self.today.year;
        self.view_month = self.today.month;
        self.selected_date = self.today;
        if date_changed {
            self.plans_list_dirty.set(true);
        }
        if !canvas_resting {
            self.calendar_canvas.reset_instant(
                self.today.year,
                self.today.month,
                self.today,
                self.today,
            );
        }

        let had_panel = self.active_panel.is_some()
            || self.menu_revealer.reveals_child()
            || self.menu_revealer.is_child_revealed();
        self.active_panel = None;
        self.cancel_menu_fade(true);
        self.cancel_cal_fade(true);
        if had_panel {
            self.menu_revealer.set_transition_duration(0);
            self.menu_revealer.set_reveal_child(false);
            self.menu_revealer.set_transition_duration(MENU_SLIDE_MS);
            self.apply_rail_orientation();
            self.window.resize(self.collapsed_width_px(), 1);
        }
        if had_panel || !canvas_resting || date_changed {
            self.refresh_calendar_header_and_footer();
            self.sync_rail_buttons();
        }
    }

    fn show(&mut self, output: Option<String>, panel: Option<RailPanel>) {
        // Mutual exclusion: dismiss sibling Kanso taskbar/shell popups if open.
        send_sibling_hide(&self.paths.launcher_socket_path());
        send_sibling_hide(&self.paths.volume_socket_path());
        send_sibling_hide(&self.paths.notifications_socket_path());

        let was_visible = self.visible;
        let was_closing = self.extrude_anim.is_closing();
        refresh_local_timezone();
        let now = LocalDateTime::now();
        self.sync_date_rollover(now.date);

        if let Some(p) = panel {
            if !was_visible || was_closing {
                self.reset_transient_submenus_instant();
            }
            self.set_active_panel(Some(p));
        } else if !was_visible || was_closing {
            // Reopening via clock click / `toggle` / `show` always lands on the
            // collapsed Calendar view without leaving previous submenus open.
            self.reset_transient_submenus_instant();
        }

        self.refresh_clock_labels();
        self.sync_calendar_ui();
        if let Some(active) = self.active_panel {
            self.ensure_panel_fresh(active);
        }
        self.sync_rail_buttons();

        self.refresh_anchor(output.as_deref(), false);
        if layer_shell::is_supported() {
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::OnDemand);
        }

        let (target_w, target_h) = self.current_popup_size();
        // Publish extruded seam span & start extrusion BEFORE mapping so frame 1 is
        // synchronized with sfwbar's border cutout with zero flash.
        self.publish_extruded_state(true, Some((target_w, target_h)));
        if !was_visible || was_closing {
            self.extrude_anim.open(ExtrudeSeam::from(self.anchor.edge));
        }

        self.visible = true;
        self.last_backdrop_input_shape = None;
        self.backdrop.show();
        self.window.show();
        self.window.present();
        if self.active_panel == Some(RailPanel::Plans) {
            self.plans_entry.grab_focus();
        } else if self.active_panel.is_none() {
            self.calendar_canvas.widget().grab_focus();
            self.window.set_focus_visible(false);
        }
        self.update_backdrop_input_region_for_size(target_w, target_h, true);
    }

    fn finish_hide(&mut self) {
        self.extrude_anim.cancel();
        self.publish_extruded_state(false, None);
        self.window.hide();
        self.backdrop.hide();
        reset_window_cursor(&self.window);
        self.visible = false;
        self.last_backdrop_input_shape = None;
        // Collapse any open side panel / popover / zoom while hidden so the next
        // open starts cleanly in the resting Calendar state without mid-retract jank.
        self.reset_transient_submenus_instant();
    }

    fn hide(&mut self) {
        if !self.visible {
            return;
        }
        glint::cancel_all();
        self.time_popover_open = false;
        self.time_popover_revealer.set_reveal_child(false);
        if self.timer_editing {
            self.timer_editing = false;
            self.config.prune_empty_timer_presets();
            self.save_config();
            self.rebuild_timer_presets_ui();
        }
        if layer_shell::is_supported() {
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::None);
        }
        reset_window_cursor(&self.window);
        self.backdrop.hide();
        self.visible = false;
        self.last_backdrop_input_shape = None;

        let anim_on = self
            .window
            .settings()
            .is_none_or(|s| s.is_gtk_enable_animations());
        if anim_on && self.window.is_visible() && self.window.is_mapped() {
            let weak = self.self_weak.clone();
            let seam = ExtrudeSeam::from(self.anchor.edge);
            self.extrude_anim.close(seam, move |opened| {
                if !opened {
                    if let Some(rc) = weak.upgrade() {
                        if let Ok(mut st) = rc.try_borrow_mut() {
                            if !st.visible {
                                st.finish_hide();
                            }
                        }
                    }
                }
            });
        } else {
            self.finish_hide();
        }
    }

    fn toggle(&mut self, output: Option<String>) {
        if self.visible && !self.extrude_anim.is_closing() {
            self.hide();
        } else {
            self.show(output, None);
        }
    }

    fn reload_all(&mut self) {
        refresh_local_timezone();
        self.config = CalendarConfig::load(&self.paths);
        self.plans = PlansStore::load(&self.paths);
        self.locale_names = CalendarLocaleNames::from_env();
        self.plans_list_dirty.set(true);
        self.timer_presets_dirty.set(true);
        self.zones_list_dirty.set(true);
        self.calendar_plans_dirty.set(true);
        self.refresh_anchor(None, true);
        self.provider.reload();
        self.calendar_canvas.invalidate_style_cache();
        self.calendar_canvas
            .warm_up(CAL_PANE_WIDTH_PX, CALENDAR_CANVAS_HEIGHT_PX);
        let scale = self.window.scale_factor().max(1);
        warm_up_symbolic_icons_recursive(self.frame.upcast_ref(), scale);
        if self.menu_pane.parent().is_none() {
            warm_up_symbolic_icons_recursive(self.menu_pane.upcast_ref(), scale);
        }
        self.refresh_clock_labels();
        self.sync_time_pill_label();
        self.calendar_canvas.sync_config(
            self.taskbar_hints.week_starts_on_sunday,
            self.config.show_week_numbers,
            self.locale_names.clone(),
        );
        self.sync_calendar_ui();
        self.rebuild_plans_list();
        self.sync_plans_add_sensitivity();
        self.reapply_entry_time_highlight();
        self.rebuild_timer_presets_ui();
        self.rebuild_zones_list();
        self.sync_rail_buttons();
        if self.visible {
            self.publish_extruded_state(true, None);
            self.update_backdrop_input_region(true);
        }
    }

    fn cancel_menu_fade(&mut self, reset_opacity: bool) {
        if let Some(tick) = self.menu_fade_tick.take() {
            tick.remove();
        }
        if let Some(wd) = self.menu_fade_watchdog.take() {
            wd.remove();
        }
        if reset_opacity {
            self.menu_pane.set_opacity(1.0);
        }
    }

    fn cancel_cal_fade(&mut self, reset_opacity: bool) {
        if let Some(tick) = self.cal_fade_tick.take() {
            tick.remove();
        }
        if let Some(wd) = self.cal_fade_watchdog.take() {
            wd.remove();
        }
        if reset_opacity {
            self.cal_event_box.set_opacity(1.0);
        }
    }

    fn start_menu_fade(&mut self, fade_in: bool, from_zero: bool) {
        self.cancel_menu_fade(false);
        let target = if fade_in { 1.0 } else { 0.0 };
        if !animations_enabled() || !self.visible || !self.window.is_mapped() {
            self.menu_pane.set_opacity(1.0);
            return;
        }
        let start_opacity = if fade_in {
            if from_zero {
                0.0
            } else {
                self.menu_pane.opacity().clamp(0.0, 1.0)
            }
        } else {
            self.menu_pane.opacity().clamp(0.0, 1.0)
        };
        if (target - start_opacity).abs() < 1e-4 {
            self.menu_pane.set_opacity(target);
            return;
        }
        self.menu_pane.set_opacity(start_opacity);
        self.menu_pane.queue_draw();

        let base_ms = if fade_in {
            MENU_FADE_IN_MS
        } else {
            MENU_FADE_OUT_MS
        };
        let dur_ms = ((base_ms as f64) * (target - start_opacity).abs().clamp(0.25, 1.0))
            .round()
            .max(45.0) as u64;
        let dur_us = (dur_ms as i64).saturating_mul(1_000).max(1_000);

        let weak = self.self_weak.clone();
        let started_us: Rc<Cell<Option<i64>>> = Rc::new(Cell::new(None));
        let tick_id = self.window.add_tick_callback(move |_, clock| {
            let Some(rc) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let Ok(mut s) = rc.try_borrow_mut() else {
                return glib::ControlFlow::Continue;
            };
            if s.active_panel.is_some() != fade_in {
                s.menu_fade_tick = None;
                if let Some(wd) = s.menu_fade_watchdog.take() {
                    wd.remove();
                }
                return glib::ControlFlow::Break;
            }
            let now_us = clock.frame_time();
            let start = match started_us.get() {
                Some(t0) => t0,
                None => {
                    started_us.set(Some(now_us));
                    now_us
                }
            };
            let t = (now_us.saturating_sub(start).max(0) as f64 / dur_us as f64).clamp(0.0, 1.0);
            if t >= 1.0 {
                s.menu_fade_tick = None;
                if let Some(wd) = s.menu_fade_watchdog.take() {
                    wd.remove();
                }
                s.menu_pane.set_opacity(target);
                glib::ControlFlow::Break
            } else {
                let eased = menu_fade_alpha(t);
                let opacity = (start_opacity + (target - start_opacity) * eased).clamp(0.0, 1.0);
                s.menu_pane.set_opacity(opacity);
                glib::ControlFlow::Continue
            }
        });
        self.menu_fade_tick = Some(tick_id);

        let weak_wd = self.self_weak.clone();
        let wd_id = glib::timeout_add_local_once(Duration::from_millis(dur_ms + 140), move || {
            if let Some(rc) = weak_wd.upgrade() {
                if let Ok(mut s) = rc.try_borrow_mut() {
                    s.menu_fade_watchdog = None;
                    if let Some(tick) = s.menu_fade_tick.take() {
                        tick.remove();
                    }
                    if s.active_panel.is_some() == fade_in {
                        s.menu_pane.set_opacity(target);
                    }
                }
            }
        });
        self.menu_fade_watchdog = Some(wd_id);
    }

    fn start_cal_fade_in(&mut self) {
        self.cancel_cal_fade(false);
        if !animations_enabled()
            || !self.visible
            || !self.window.is_mapped()
            || self.active_panel.is_some()
        {
            self.cal_event_box.set_opacity(1.0);
            return;
        }
        self.cal_event_box.set_opacity(0.0);
        self.cal_event_box.queue_draw();

        let weak = self.self_weak.clone();
        let started_us: Rc<Cell<Option<i64>>> = Rc::new(Cell::new(None));
        let dur_us = (CAL_RETURN_FADE_MS as i64).saturating_mul(1_000).max(1_000);
        let tick_id = self.window.add_tick_callback(move |_, clock| {
            let Some(rc) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let Ok(mut s) = rc.try_borrow_mut() else {
                return glib::ControlFlow::Continue;
            };
            if s.active_panel.is_some() {
                s.cal_fade_tick = None;
                if let Some(wd) = s.cal_fade_watchdog.take() {
                    wd.remove();
                }
                s.cal_event_box.set_opacity(1.0);
                return glib::ControlFlow::Break;
            }
            let now_us = clock.frame_time();
            let start = match started_us.get() {
                Some(t0) => t0,
                None => {
                    started_us.set(Some(now_us));
                    now_us
                }
            };
            let t = (now_us.saturating_sub(start).max(0) as f64 / dur_us as f64).clamp(0.0, 1.0);
            if t >= 1.0 {
                s.cal_fade_tick = None;
                if let Some(wd) = s.cal_fade_watchdog.take() {
                    wd.remove();
                }
                s.cal_event_box.set_opacity(1.0);
                glib::ControlFlow::Break
            } else {
                s.cal_event_box.set_opacity(cal_return_fade_alpha(t));
                glib::ControlFlow::Continue
            }
        });
        self.cal_fade_tick = Some(tick_id);

        let weak_wd = self.self_weak.clone();
        let wd_id = glib::timeout_add_local_once(
            Duration::from_millis(CAL_RETURN_FADE_MS + 140),
            move || {
                if let Some(rc) = weak_wd.upgrade() {
                    if let Ok(mut s) = rc.try_borrow_mut() {
                        s.cal_fade_watchdog = None;
                        if let Some(tick) = s.cal_fade_tick.take() {
                            tick.remove();
                        }
                        s.cal_event_box.set_opacity(1.0);
                    }
                }
            },
        );
        self.cal_fade_watchdog = Some(wd_id);
    }

    fn set_active_panel(&mut self, next: Option<RailPanel>) {
        // If leaving Timer while editing presets, prune zero-second rows and persist cleanly.
        if self.timer_editing && next != Some(RailPanel::Timer) {
            self.timer_editing = false;
            self.config.prune_empty_timer_presets();
            self.save_config();
            self.timer_presets_dirty.set(true);
        }
        if next != Some(RailPanel::Zones) && self.zone_search_open {
            self.zone_search_open = false;
            self.zone_search_query.clear();
            self.zone_search_entry = None;
            self.zone_empty_clear_btn = None;
            self.zones_results_list = None;
            self.zones_list_dirty.set(true);
        }
        if next != Some(RailPanel::Plans) {
            self.time_popover_open = false;
            self.time_popover_revealer.set_reveal_child(false);
        }
        let was_collapsed = self.active_panel.is_none();
        let prev_last_panel = self.last_panel;
        self.active_panel = next;
        if let Some(panel) = next {
            self.cancel_cal_fade(true);
            self.last_panel = panel;
            let reversing_same_panel = was_collapsed
                && prev_last_panel == panel
                && self.menu_revealer.is_child_revealed()
                && self.menu_pane.opacity() < 0.99;
            if was_collapsed {
                // Switch stack child immediately so the newly opened sub-widget fades in cleanly
                // without crossfading from a previously closed panel.
                self.menu_stack.set_transition_duration(0);
                self.menu_stack.set_visible_child_name(panel.as_str());
                self.menu_stack
                    .set_transition_duration(MENU_STACK_CROSSFADE_MS);
            } else {
                self.menu_stack.set_visible_child_name(panel.as_str());
            }
            self.ensure_panel_fresh(panel);
            if self.anchor.rail_placement().is_horizontal() {
                self.apply_rail_orientation();
            }
            if self.visible && was_collapsed {
                let (_, cur_h) = self.current_popup_size();
                let expanded_w = self.collapsed_width_px() + MENU_PANE_WIDTH_PX;
                self.update_backdrop_input_region_for_size(expanded_w, cur_h, false);
            }
            self.menu_revealer.set_reveal_child(true);
            if was_collapsed {
                self.start_menu_fade(true, !reversing_same_panel);
            }
            match panel {
                RailPanel::Plans => {
                    let weak = self.self_weak.clone();
                    glib::idle_add_local_once(move || {
                        if let Some(rc) = weak.upgrade() {
                            if let Ok(s) = rc.try_borrow() {
                                if s.active_panel == Some(RailPanel::Plans) && !s.time_popover_open
                                {
                                    s.plans_entry.grab_focus();
                                }
                            }
                        }
                    });
                }
                RailPanel::Timer => {
                    self.timer_ring_area.queue_draw();
                }
                RailPanel::Zones => {}
            }
        } else {
            let had_panel = !was_collapsed;
            self.menu_revealer.set_reveal_child(false);
            if !self.menu_revealer.is_child_revealed() {
                self.cancel_menu_fade(true);
                if self.anchor.rail_placement().is_horizontal() {
                    self.apply_rail_orientation();
                }
                if self.visible {
                    self.update_backdrop_input_region(false);
                }
            } else if had_panel {
                self.start_menu_fade(false, false);
            }
        }
        self.sync_rail_buttons();
    }

    fn sync_rail_buttons(&self) {
        let prev = self.suppress_toggles.replace(true);
        self.rail_plans_btn
            .set_active(self.active_panel == Some(RailPanel::Plans));
        self.rail_timer_btn
            .set_active(self.active_panel == Some(RailPanel::Timer));
        self.rail_zones_btn
            .set_active(self.active_panel == Some(RailPanel::Zones));
        self.suppress_toggles.set(prev);
        self.rail_plans_btn.queue_draw();
        self.rail_timer_btn.queue_draw();
    }

    fn refresh_clock_labels(&mut self) {
        let now = LocalDateTime::now();
        let (hm, meridiem) = now.format_hm_mode(self.taskbar_hints.clock_24h);
        self.clock_hm_label.set_text(&hm);
        self.clock_sec_label.set_text(&now.format_sec());
        if self
            .config
            .effective_show_seconds(self.taskbar_hints.clock_show_seconds)
        {
            self.clock_sec_label.show();
        } else {
            self.clock_sec_label.hide();
        }
        if let Some(mer) = meridiem {
            self.clock_meridiem_label.set_text(mer);
            self.clock_meridiem_label.show();
        } else {
            self.clock_meridiem_label.hide();
        }
        self.date_sub_label
            .set_text(&self.locale_names.format_long_subtitle(now.date));
        self.sync_composer_time_placeholders_for(now.hour, now.minute);

        if self.sync_date_rollover(now.date) {
            self.sync_calendar_ui();
            self.rebuild_plans_list();
            self.sync_rail_buttons();
        }
    }

    fn sync_calendar_ui(&self) {
        self.calendar_canvas
            .sync_dates(self.today, self.selected_date);
        if self.calendar_plans_dirty.replace(false) {
            self.calendar_canvas.sync_plans(&self.plans);
        }
        self.refresh_calendar_header_and_footer();
    }

    fn on_canvas_header_changed(&mut self, year: i32, month: u8, _zoom: CalendarZoom) {
        self.view_year = year;
        self.view_month = month;
        self.refresh_calendar_header_and_footer();
    }

    fn refresh_calendar_header_and_footer(&self) {
        let zoom = self.calendar_canvas.zoom();
        let (view_y, view_m) = (self.view_year, self.view_month);

        let month_text = if zoom == CalendarZoom::Years {
            self.locale_names.month_short(view_m)
        } else {
            self.locale_names.month_name(view_m)
        };
        self.month_pill_label.set_text(month_text);
        let year_text = match zoom {
            CalendarZoom::Years => {
                let start = year_block_start(view_y);
                format!("{start}–{}", start + 11)
            }
            CalendarZoom::Days | CalendarZoom::Months => view_y.to_string(),
        };
        self.year_pill_label.set_text(&year_text);

        let prev = self.suppress_toggles.replace(true);
        self.month_pill_btn.set_active(zoom == CalendarZoom::Months);
        self.year_pill_btn.set_active(zoom == CalendarZoom::Years);
        self.suppress_toggles.set(prev);
        set_css_class(
            &self.year_pill_label,
            "ku-muted",
            zoom != CalendarZoom::Years,
        );

        let (prev_tip, next_tip) = match zoom {
            CalendarZoom::Days => ("Previous month (Page Up)", "Next month (Page Down)"),
            CalendarZoom::Months => ("Previous year", "Next year"),
            CalendarZoom::Years => ("Previous 12 years", "Next 12 years"),
        };
        for (button, tip) in [(&self.prev_btn, prev_tip), (&self.next_btn, next_tip)] {
            button.set_tooltip_text(Some(tip));
            if let Some(accessible) = button.accessible() {
                accessible.set_name(tip);
            }
        }

        let show_today = view_y != self.today.year
            || view_m != self.today.month
            || self.selected_date != self.today
            || zoom != CalendarZoom::Days;
        self.today_revealer.set_reveal_child(show_today);

        self.footer_week_label
            .set_text(&format!("W{}", self.selected_date.iso_week()));
        self.footer_week_label
            .set_visible(self.config.show_week_numbers);
        self.footer_rel_label
            .set_text(&format_relative_day(self.selected_date, self.today));

        let active_cnt = self.plans.active_count_for(self.selected_date);
        if active_cnt > 0 {
            let plans_text = if active_cnt == 1 {
                "1 plan ›".to_string()
            } else {
                format!("{active_cnt} plans ›")
            };
            self.footer_plans_label.set_text(&plans_text);
            set_css_class(&self.footer_plans_label, "kanso-cal-accent-text", true);
            set_css_class(&self.footer_plans_label, "ku-muted", false);
            self.footer_plans_btn.show();
        } else {
            self.footer_plans_btn.hide();
        }
    }

    fn jump_to_today(&mut self) {
        let now = LocalDateTime::now();
        self.today = now.date;
        self.selected_date = now.date;
        self.view_year = now.date.year;
        self.view_month = now.date.month;
        self.calendar_canvas
            .sync_dates(self.today, self.selected_date);
        self.calendar_canvas
            .glide_to_month(now.date.year, now.date.month, true);
        self.refresh_calendar_header_and_footer();
        self.plans_list_dirty.set(true);
        if self.active_panel == Some(RailPanel::Plans) {
            self.rebuild_plans_list();
        }
    }

    fn select_date_and_follow(&mut self, date: CivilDate, open_plans: bool) {
        let month_changed = date.year != self.view_year || date.month != self.view_month;
        self.selected_date = date;
        self.calendar_canvas
            .sync_dates(self.today, self.selected_date);
        if month_changed {
            self.view_year = date.year;
            self.view_month = date.month;
            self.calendar_canvas
                .glide_to_month(date.year, date.month, true);
        }
        self.refresh_calendar_header_and_footer();
        self.plans_list_dirty.set(true);
        if self.active_panel == Some(RailPanel::Plans) {
            self.rebuild_plans_list();
        }
        if open_plans {
            self.open_plans_for_selected_date();
        }
    }

    fn open_plans_for_selected_date(&mut self) {
        if self.active_panel != Some(RailPanel::Plans) {
            self.set_active_panel(Some(RailPanel::Plans));
        } else {
            self.rebuild_plans_list();
            let entry = self.plans_entry.clone();
            glib::idle_add_local_once(move || {
                entry.grab_focus();
            });
        }
    }

    fn rebuild_plans_list(&self) {
        self.rebuild_plans_list_with_focus(None, false);
    }

    fn rebuild_plans_list_with_focus(
        &self,
        focus_target: Option<PlansFocusTarget>,
        preserve_kb_vis: bool,
    ) {
        self.plans_list_dirty.set(false);
        self.plans_date_label
            .set_text(&self.locale_names.format_short(self.selected_date));

        for child in self.plans_list_box.children() {
            self.plans_list_box.remove(&child);
        }

        let day = self.plans.day(self.selected_date);
        let weak = self.self_weak.clone();
        let sel_date = self.selected_date;

        // Schedule section
        let sched_group = ui::category::group("Schedule");
        sched_group.set_halign(Align::Start);
        self.plans_list_box
            .pack_start(&sched_group, false, false, 0);

        let mut event_del_btns: Vec<Button> = Vec::new();
        let events = day.map(|d| d.events.as_slice()).unwrap_or(&[]);
        if events.is_empty() {
            let empty = ui::label("No scheduled events", "kanso-body ku-muted");
            empty.set_halign(Align::Start);
            self.plans_list_box.pack_start(&empty, false, false, 4);
        } else {
            for (ev_idx, ev) in events.iter().enumerate() {
                let row = GtkBox::new(Orientation::Horizontal, 8);
                row.style_context().add_class("kanso-cal-event-row");

                let bar = GtkBox::new(Orientation::Vertical, 0);
                bar.style_context().add_class("kanso-cal-event-bar");
                row.pack_start(&bar, false, false, 0);

                let text_col = GtkBox::new(Orientation::Vertical, 2);
                text_col.set_hexpand(true);
                let title_lbl = Label::new(Some(&ev.title));
                title_lbl.set_halign(Align::Start);
                title_lbl.set_ellipsize(EllipsizeMode::End);
                title_lbl.set_tooltip_text(Some(&ev.title));
                title_lbl.style_context().add_class("kanso-body-medium");

                let time_lbl =
                    Label::new(Some(&ev.formatted_time_mode(self.taskbar_hints.clock_24h)));
                time_lbl.set_halign(Align::Start);
                time_lbl.style_context().add_class("kanso-caption");
                time_lbl.style_context().add_class("ku-muted");
                time_lbl.style_context().add_class("kanso-monospace");
                time_lbl.style_context().add_class("kanso-cal-tnum");

                text_col.pack_start(&title_lbl, false, false, 0);
                text_col.pack_start(&time_lbl, false, false, 0);
                row.pack_start(&text_col, true, true, 0);

                let del_btn = compact_delete_btn("Delete event", true);
                let ev_id = ev.id;
                let w_del = weak.clone();
                del_btn.connect_clicked(move |btn| {
                    let had_focus = btn.is_focus();
                    if let Some(rc) = w_del.upgrade() {
                        let mut st = rc.borrow_mut();
                        let kb_vis = st.window.gets_focus_visible();
                        if st.plans.remove_event(sel_date, ev_id) {
                            let _ = st.plans.save(&st.paths);
                            st.calendar_plans_dirty.set(true);
                            let target =
                                had_focus.then_some(PlansFocusTarget::EventDeleteIndex(ev_idx));
                            st.rebuild_plans_list_with_focus(target, kb_vis);
                            st.sync_calendar_ui();
                            st.sync_rail_buttons();
                        }
                    }
                });
                event_del_btns.push(del_btn.clone());
                row.pack_end(&del_btn, false, false, 0);

                let ev_wrap = wrap_hover_row(&row);
                self.plans_list_box.pack_start(&ev_wrap, false, false, 0);
            }
        }

        // To-Do section
        let todo_group = ui::category::group("To-do");
        todo_group.set_halign(Align::Start);
        todo_group.set_margin_top(12);
        self.plans_list_box.pack_start(&todo_group, false, false, 0);

        let mut todo_checks: Vec<(u64, gtk::CheckButton)> = Vec::new();
        let mut todo_del_btns: Vec<Button> = Vec::new();
        let todos = day.map(|d| d.todos.as_slice()).unwrap_or(&[]);
        if todos.is_empty() {
            let empty = ui::label("No tasks for this day", "kanso-body ku-muted");
            empty.set_halign(Align::Start);
            self.plans_list_box.pack_start(&empty, false, false, 4);
        } else {
            for (todo_idx, td) in todos.iter().enumerate() {
                let row = GtkBox::new(Orientation::Horizontal, 8);
                row.style_context().add_class("kanso-cal-todo-row");

                let chk = todo_checkbox(&td.text, td.done);
                let tid = td.id;
                let w_tog = weak.clone();
                chk.connect_toggled(move |btn| {
                    let had_focus = btn.is_focus();
                    if let Some(rc) = w_tog.upgrade() {
                        let mut st = rc.borrow_mut();
                        let kb_vis = st.window.gets_focus_visible();
                        if st.plans.toggle_todo(sel_date, tid).is_some() {
                            let _ = st.plans.save(&st.paths);
                            st.calendar_plans_dirty.set(true);
                            let target = had_focus.then_some(PlansFocusTarget::TodoCheck(tid));
                            st.rebuild_plans_list_with_focus(target, kb_vis);
                            st.sync_calendar_ui();
                            st.sync_rail_buttons();
                        }
                    }
                });
                todo_checks.push((tid, chk.clone()));
                row.pack_start(&chk, true, true, 0);

                let del_btn = compact_delete_btn("Delete task", true);
                let w_del = weak.clone();
                del_btn.connect_clicked(move |btn| {
                    let had_focus = btn.is_focus();
                    if let Some(rc) = w_del.upgrade() {
                        let mut st = rc.borrow_mut();
                        let kb_vis = st.window.gets_focus_visible();
                        if st.plans.remove_todo(sel_date, tid) {
                            let _ = st.plans.save(&st.paths);
                            st.calendar_plans_dirty.set(true);
                            let target =
                                had_focus.then_some(PlansFocusTarget::TodoDeleteIndex(todo_idx));
                            st.rebuild_plans_list_with_focus(target, kb_vis);
                            st.sync_calendar_ui();
                            st.sync_rail_buttons();
                        }
                    }
                });
                todo_del_btns.push(del_btn.clone());
                row.pack_end(&del_btn, false, false, 0);

                let ev_wrap = wrap_hover_row(&row);
                self.plans_list_box.pack_start(&ev_wrap, false, false, 0);
            }
        }

        self.plans_list_box.show_all();

        if let Some(target) = focus_target {
            match target {
                PlansFocusTarget::TodoCheck(tid) => {
                    if let Some((_, chk)) = todo_checks.iter().find(|(id, _)| *id == tid) {
                        chk.grab_focus();
                    } else {
                        self.plans_entry.grab_focus();
                    }
                }
                PlansFocusTarget::EventDeleteIndex(i) => {
                    if let Some(btn) = event_del_btns.get(i).or_else(|| event_del_btns.last()) {
                        btn.grab_focus();
                    } else if let Some((_, chk)) = todo_checks.first() {
                        chk.grab_focus();
                    } else {
                        self.plans_entry.grab_focus();
                    }
                }
                PlansFocusTarget::TodoDeleteIndex(i) => {
                    if let Some(btn) = todo_del_btns.get(i).or_else(|| todo_del_btns.last()) {
                        btn.grab_focus();
                    } else if let Some(btn) = event_del_btns.last() {
                        btn.grab_focus();
                    } else {
                        self.plans_entry.grab_focus();
                    }
                }
            }
            if preserve_kb_vis {
                self.window.set_focus_visible(true);
            }
        }
    }

    fn sync_plans_add_sensitivity(&self) {
        let has_text = !self.plans_entry.text().trim().is_empty();
        let add_had_focus = self.plans_add_btn.is_focus();
        let kb_vis = self.window.gets_focus_visible();
        self.plans_add_btn.set_sensitive(has_text);
        if !has_text && add_had_focus {
            self.plans_entry.grab_focus();
            if kb_vis {
                self.window.set_focus_visible(true);
            }
        }
    }

    fn sync_time_pill_label(&self) {
        match self.composer_mode {
            ComposerMode::Todo => {
                self.time_pill_btn.set_label("To-do");
                ui::set_action(&self.time_pill_btn, ui::Action::Secondary);
            }
            ComposerMode::Scheduled => {
                let hm = format_hm_mode(
                    self.composer_hour,
                    self.composer_minute,
                    self.taskbar_hints.clock_24h,
                );
                let label = if self.composer_duration_min > 0 {
                    format!(
                        "{hm} · {}",
                        format_duration_short(self.composer_duration_min)
                    )
                } else {
                    hm
                };
                self.time_pill_btn.set_label(&label);
                ui::set_action(&self.time_pill_btn, ui::Action::Primary);
            }
        }
    }

    fn sync_composer_time_placeholders_for(&self, hour: u8, minute: u8) {
        self.composer_h_entry
            .set_placeholder_text(Some(&format!("{hour:02}")));
        self.composer_m_entry
            .set_placeholder_text(Some(&format!("{minute:02}")));
    }

    fn sync_composer_time_placeholders(&self) {
        let now = LocalDateTime::now();
        self.sync_composer_time_placeholders_for(now.hour, now.minute);
    }

    fn sync_time_popover_controls(&self) {
        self.sync_composer_time_placeholders();
        let is_sched = self.composer_mode == ComposerMode::Scheduled;
        self.composer_mode_seg
            .set_active_quiet(usize::from(is_sched));

        let prev_hms = self.suppress_composer_hms.replace(true);
        if !self.composer_h_entry.is_focus() {
            if is_sched {
                self.composer_h_entry
                    .set_text(&format!("{:02}", self.composer_hour));
            } else {
                self.composer_h_entry.set_text("");
            }
        }
        if !self.composer_m_entry.is_focus() {
            if is_sched {
                self.composer_m_entry
                    .set_text(&format!("{:02}", self.composer_minute));
            } else {
                self.composer_m_entry.set_text("");
            }
        }
        if !self.composer_dur_entry.is_focus() {
            let dur_txt = if self.composer_duration_min > 0 {
                self.composer_duration_min.to_string()
            } else {
                String::new()
            };
            self.composer_dur_entry.set_text(&dur_txt);
        }
        self.suppress_composer_hms.set(prev_hms);
    }

    fn sync_time_popover_entries_force(&self) {
        self.sync_composer_time_placeholders();
        let is_sched = self.composer_mode == ComposerMode::Scheduled;
        let prev_hms = self.suppress_composer_hms.replace(true);
        if is_sched {
            self.composer_h_entry
                .set_text(&format!("{:02}", self.composer_hour));
            self.composer_m_entry
                .set_text(&format!("{:02}", self.composer_minute));
        } else {
            self.composer_h_entry.set_text("");
            self.composer_m_entry.set_text("");
        }
        let dur_txt = if self.composer_duration_min > 0 {
            self.composer_duration_min.to_string()
        } else {
            String::new()
        };
        self.composer_dur_entry.set_text(&dur_txt);
        self.suppress_composer_hms.set(prev_hms);
    }

    fn reapply_entry_time_highlight(&self) {
        let attrs = AttrList::new();
        if self.composer_mode == ComposerMode::Scheduled && !self.composer_time_overridden {
            let text = self.plans_entry.text().to_string();
            if let Some(hit) = find_time_in_text(&text) {
                let accent = lookup_accent_text_rgba(&self.plans_entry);
                let mut fg = AttrColor::new_foreground(
                    rgba_to_pango_u16(accent.red()),
                    rgba_to_pango_u16(accent.green()),
                    rgba_to_pango_u16(accent.blue()),
                );
                fg.set_start_index(hit.byte_start as u32);
                fg.set_end_index(hit.byte_end as u32);
                attrs.insert(fg);

                let mut bold = AttrInt::new_weight(Weight::Bold);
                bold.set_start_index(hit.byte_start as u32);
                bold.set_end_index(hit.byte_end as u32);
                attrs.insert(bold);
            }
        }
        self.plans_entry.set_attributes(&attrs);
    }

    fn on_plans_entry_changed(&mut self) {
        if self.suppress_entry_signal {
            return;
        }
        self.sync_plans_add_sensitivity();
        let text = self.plans_entry.text().to_string();

        if let Some(hit) = find_time_in_text(&text) {
            if self.last_caught_token.as_deref() != Some(hit.token.as_str()) {
                self.last_caught_token = Some(hit.token);
                self.composer_mode = ComposerMode::Scheduled;
                self.composer_mode_manual = false;
                self.composer_time_overridden = false;
                self.composer_hour = hit.hour;
                self.composer_minute = hit.minute;
                self.sync_time_pill_label();
                self.sync_time_popover_controls();
                // Fire Kanso's canonical 24-degree diagonal glare highlight on the time selector!
                glint::trigger_with_options(
                    &self.time_pill_btn,
                    GlintOptions::default()
                        .with_delay_ms(0)
                        .with_corner_radius(9.0)
                        .with_intensity(1.25),
                );
            }
            self.reapply_entry_time_highlight();
        } else {
            self.plans_entry.set_attributes(&AttrList::new());
            let had_caught = self.last_caught_token.take().is_some();
            if had_caught
                && !self.composer_mode_manual
                && self.composer_mode == ComposerMode::Scheduled
            {
                self.composer_mode = ComposerMode::Todo;
                self.sync_time_pill_label();
                self.sync_time_popover_controls();
            }
        }
    }

    fn submit_plan(&mut self) {
        let raw = self.plans_entry.text().trim().to_string();
        if raw.is_empty() {
            return;
        }
        match self.composer_mode {
            ComposerMode::Scheduled => {
                let title = match find_time_in_text(&raw) {
                    Some(hit) => strip_time_from_title(&raw, &hit),
                    None => raw,
                };
                self.plans.add_event(
                    self.selected_date,
                    self.composer_hour,
                    self.composer_minute,
                    self.composer_duration_min,
                    title,
                );
            }
            ComposerMode::Todo => {
                self.plans.add_todo(self.selected_date, raw);
            }
        }
        let _ = self.plans.save(&self.paths);
        self.calendar_plans_dirty.set(true);

        self.suppress_entry_signal = true;
        self.plans_entry.set_text("");
        self.plans_entry.set_attributes(&AttrList::new());
        self.suppress_entry_signal = false;

        let now = LocalDateTime::now();
        let (nh, nm) = next_full_hour(now.hour, now.minute);
        self.composer_mode = ComposerMode::Todo;
        self.composer_mode_manual = false;
        self.composer_time_overridden = false;
        self.composer_hour = nh;
        self.composer_minute = nm;
        self.composer_duration_min = 0;
        self.last_caught_token = None;
        self.time_popover_open = false;
        self.time_popover_revealer.set_reveal_child(false);
        self.sync_plans_add_sensitivity();
        self.sync_time_pill_label();
        self.sync_time_popover_entries_force();
        self.sync_time_popover_controls();
        self.rebuild_plans_list();
        self.sync_calendar_ui();
        self.sync_rail_buttons();
    }

    fn stop_timer_tick(&mut self) {
        if let Some(src) = self.timer_tick_source.take() {
            src.remove();
        }
        self.timer_deadline = None;
        self.timer_running = false;
    }

    fn start_timer_tick(&mut self) {
        self.stop_timer_tick();
        if self.timer_remaining_secs == 0 {
            if self.timer_total_secs == 0 {
                self.timer_total_secs = 60;
            }
            self.timer_remaining_secs = self.timer_total_secs;
        }
        self.timer_running = true;
        self.timer_deadline =
            Some(Instant::now() + Duration::from_secs(u64::from(self.timer_remaining_secs)));
        self.timer_pulse_phase = 0.0;

        let weak = self.self_weak.clone();
        let src = glib::timeout_add_local(Duration::from_millis(TIMER_TICK_MS), move || {
            let Some(rc) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let mut st = rc.borrow_mut();
            st.tick_timer_precise()
        });
        self.timer_tick_source = Some(src);
    }

    fn tick_timer_precise(&mut self) -> glib::ControlFlow {
        if !self.timer_running {
            self.timer_tick_source = None;
            return glib::ControlFlow::Break;
        }
        let now = Instant::now();
        let rem_dur = self
            .timer_deadline
            .map_or(Duration::ZERO, |dl| dl.saturating_duration_since(now));
        let new_rem = if rem_dur.is_zero() {
            0
        } else {
            rem_dur
                .as_secs()
                .saturating_add(u64::from(rem_dur.subsec_nanos() > 0)) as u32
        };

        let changed = new_rem != self.timer_remaining_secs;
        self.timer_remaining_secs = new_rem;

        if self.visible {
            if animations_enabled() {
                self.timer_pulse_phase = (self.timer_pulse_phase + 0.18) % (2.0 * PI);
                self.rail_timer_btn.queue_draw();
            } else if self.timer_pulse_phase != 0.0 {
                self.timer_pulse_phase = 0.0;
                self.rail_timer_btn.queue_draw();
            }
        }

        if new_rem == 0 {
            self.timer_running = false;
            self.timer_deadline = None;
            self.timer_tick_source = None;
            let done_label = format_countdown(self.timer_total_secs);
            spawn_timer_done_notification(done_label);
            self.sync_timer_controls();
            self.sync_rail_buttons();
            if self.visible && self.active_panel == Some(RailPanel::Timer) {
                self.timer_ring_area.queue_draw();
            }
            return glib::ControlFlow::Break;
        }

        if self.visible && self.active_panel == Some(RailPanel::Timer) {
            self.timer_ring_area.queue_draw();
        }
        let _ = changed;
        glib::ControlFlow::Continue
    }

    fn sync_timer_custom_hms_entries(&self) {
        self.sync_timer_custom_hms_entries_force(false);
    }

    fn sync_timer_custom_hms_entries_force(&self, force: bool) {
        let total = self.timer_total_secs;
        let h = (total / 3600).min(23);
        let m = (total % 3600) / 60;
        let s = total % 60;
        let prev = self.suppress_custom_hms.replace(true);
        for (ent, val) in [
            (&self.timer_custom_h, h),
            (&self.timer_custom_m, m),
            (&self.timer_custom_s, s),
        ] {
            if force || !ent.is_focus() {
                ent.set_text(&format!("{val:02}"));
            }
        }
        self.suppress_custom_hms.set(prev);
        self.timer_custom_row.set_sensitive(!self.timer_running);
    }

    fn adjust_timer_by_secs(&mut self, delta_secs: i64) {
        if self.timer_running || delta_secs == 0 {
            return;
        }
        let next = (i64::from(self.timer_total_secs) + delta_secs)
            .clamp(0, i64::from(MAX_TIMER_SECS)) as u32;
        if next == self.timer_total_secs && self.timer_remaining_secs == next {
            return;
        }
        self.timer_total_secs = next;
        self.timer_remaining_secs = next;
        self.sync_timer_custom_hms_entries_force(true);
        self.sync_timer_controls();
        self.timer_ring_area.queue_draw();
        self.sync_rail_buttons();
    }

    fn apply_custom_timer_hms(&mut self) {
        if self.timer_running {
            return;
        }
        let parse_raw = |ent: &Entry, max_v: u32| -> u32 {
            let digits: String = ent
                .text()
                .chars()
                .filter(|c| c.is_ascii_digit())
                .take(2)
                .collect();
            digits.parse::<u32>().unwrap_or(0).min(max_v)
        };
        let raw_h = parse_raw(&self.timer_custom_h, 23);
        let raw_m = parse_raw(&self.timer_custom_m, 99);
        let raw_s = parse_raw(&self.timer_custom_s, 99);
        let (h, m, s) = normalize_timer_hms(raw_h, raw_m, raw_s);
        let overflowed =
            raw_m > 59 || raw_s > 59 || raw_h * 3600 + raw_m * 60 + raw_s > MAX_TIMER_SECS;
        let secs = u32::from(h) * 3600 + u32::from(m) * 60 + u32::from(s);
        self.timer_total_secs = secs;
        self.timer_remaining_secs = secs;
        if overflowed {
            self.sync_timer_custom_hms_entries_force(true);
            for ent in [
                &self.timer_custom_h,
                &self.timer_custom_m,
                &self.timer_custom_s,
            ] {
                if ent.is_focus() {
                    ent.set_position(ent.text().len() as i32);
                }
            }
        }
        self.sync_timer_controls();
        self.timer_ring_area.queue_draw();
        self.sync_rail_buttons();
    }

    fn sync_timer_controls(&self) {
        if self.timer_editing {
            self.timer_header_title.set_text("Timer Presets");
            self.timer_header_status.hide();
            self.timer_stack.set_visible_child_name("edit");
        } else {
            self.timer_header_title.set_text("Timer");
            let status_txt = if self.timer_running {
                "Running"
            } else if self.timer_total_secs == 0 {
                "Set time"
            } else if self.timer_remaining_secs == 0 {
                "Done"
            } else if self.timer_remaining_secs < self.timer_total_secs {
                "Paused"
            } else {
                "Ready"
            };
            self.timer_header_status.set_text(status_txt);
            self.timer_header_status.show();
            self.timer_stack.set_visible_child_name("ring");
        }

        let prev = self.suppress_toggles.replace(true);
        self.timer_gear_toggle.set_active(self.timer_editing);
        for (secs, chip) in self.timer_preset_chips.borrow().iter() {
            chip.set_active(*secs == self.timer_total_secs);
        }
        self.suppress_toggles.set(prev);
        self.sync_timer_custom_hms_entries();

        let gear_desc = if self.timer_editing {
            "Done editing timer presets"
        } else {
            "Edit timer presets"
        };
        self.timer_gear_toggle
            .button()
            .set_tooltip_text(Some(gear_desc));
        if let Some(a) = self.timer_gear_toggle.button().accessible() {
            a.set_name(gear_desc);
        }

        self.timer_start_btn
            .set_label(if self.timer_running { "Pause" } else { "Start" });
        self.timer_start_btn
            .set_sensitive(self.timer_running || self.timer_total_secs > 0);

        let can_reset = self.timer_running || self.timer_remaining_secs != self.timer_total_secs;
        let reset_had_focus = self.timer_reset_btn.is_focus();
        let kb_vis = self.window.gets_focus_visible();
        self.timer_reset_btn.set_sensitive(can_reset);
        if !can_reset && reset_had_focus {
            self.timer_start_btn.grab_focus();
            if kb_vis {
                self.window.set_focus_visible(true);
            }
        }

        if let Some(a) = self.timer_ring_area.accessible() {
            a.set_description(&format!(
                "{} remaining",
                format_countdown_hms(self.timer_remaining_secs)
            ));
        }
    }

    fn rebuild_timer_presets_ui(&self) {
        self.rebuild_timer_presets_ui_with_focus(None, false);
    }

    fn rebuild_timer_presets_ui_with_focus(
        &self,
        delete_focus_idx: Option<usize>,
        preserve_kb_vis: bool,
    ) {
        self.timer_presets_dirty.set(false);
        // 1. Horizontal single-row quick preset chips in ring view
        for child in self.timer_presets_row.children() {
            self.timer_presets_row.remove(&child);
        }
        self.timer_preset_chips.borrow_mut().clear();

        let weak = self.self_weak.clone();
        for preset in &self.config.timer_presets {
            let secs = preset.total_seconds();
            if secs == 0 {
                continue;
            }
            let chip = ui::action_button(
                ToggleButton::with_label(&preset.format_chip()),
                ui::Action::Quiet,
            );
            chip.style_context().add_class("ku-compact");
            chip.style_context().add_class("kanso-cal-tnum");
            chip.set_valign(Align::Center);
            chip.set_active(self.timer_total_secs == secs);

            self.timer_presets_row.pack_start(&chip, false, false, 0);
            self.timer_preset_chips
                .borrow_mut()
                .push((secs, chip.clone()));

            let w = weak.clone();
            let suppress = Rc::clone(&self.suppress_toggles);
            chip.connect_toggled(move |_| {
                if suppress.get() {
                    return;
                }
                if let Some(rc) = w.upgrade() {
                    let mut st = rc.borrow_mut();
                    st.stop_timer_tick();
                    st.timer_total_secs = secs;
                    st.timer_remaining_secs = secs;
                    st.sync_timer_controls();
                    st.timer_ring_area.queue_draw();
                    st.sync_rail_buttons();
                }
            });
        }
        self.timer_presets_row.show_all();

        // 2. Sync header, gear toggle, Start/Pause, Reset & chip checked states
        self.sync_timer_controls();

        // 3. One-column H/M/S preset editor list
        for child in self.timer_edit_list.children() {
            self.timer_edit_list.remove(&child);
        }
        let can_delete = self.config.timer_presets.len() > 1;
        let mut preset_del_btns: Vec<Button> = Vec::new();
        for (idx, preset) in self.config.timer_presets.iter().enumerate() {
            let row = GtkBox::new(Orientation::Horizontal, 8);
            row.style_context().add_class("kanso-cal-preset-row");

            let fields = GtkBox::new(Orientation::Horizontal, 4);
            fields.set_homogeneous(true);
            fields.set_hexpand(true);

            let row_guard = Rc::new(Cell::new(false));
            let mut row_entries: Vec<(Entry, GtkBox, char, u8)> = Vec::with_capacity(3);
            for (unit, unit_name, val, max_v) in [
                ('h', "hours", preset.hours, 23u8),
                ('m', "minutes", preset.minutes, 99u8),
                ('s', "seconds", preset.seconds, 99u8),
            ] {
                let hms_box = GtkBox::new(Orientation::Horizontal, 4);
                hms_box.style_context().add_class("kanso-cal-hms-box");

                // Embed only the digits. The enclosing field also contains a unit.
                let ent = ui::styled(Entry::new(), "kanso-cal-hms-entry kanso-monospace");
                ent.set_width_chars(2);
                ent.set_max_length(2);
                ent.set_alignment(1.0);
                ent.set_hexpand(true);
                ent.set_text(&format!("{val:02}"));
                if let Some(a) = ent.accessible() {
                    a.set_name(&format!("Preset {} {unit_name}", idx + 1));
                }

                let unit_lbl = Label::new(Some(&unit.to_string()));
                unit_lbl.style_context().add_class("kanso-caption");
                unit_lbl.style_context().add_class("kanso-cal-hms-unit");

                hms_box.pack_start(&ent, true, true, 0);
                hms_box.pack_end(&unit_lbl, false, false, 0);
                fields.pack_start(&hms_box, true, true, 0);
                row_entries.push((ent, hms_box, unit, max_v));
            }
            let h_ent = row_entries[0].0.clone();
            let m_ent = row_entries[1].0.clone();
            let s_ent = row_entries[2].0.clone();
            for (ent, hms_box, unit, max_v) in row_entries {
                {
                    let w_e = weak.clone();
                    let g_chg = Rc::clone(&row_guard);
                    let he = h_ent.clone();
                    let me = m_ent.clone();
                    let se = s_ent.clone();
                    ent.connect_changed(move |e| {
                        if g_chg.get() {
                            return;
                        }
                        let _ = sanitize_two_digit_entry(e, max_v, &g_chg);
                        let parse_raw = |entry: &Entry, cap: u32| -> u32 {
                            let d: String = entry
                                .text()
                                .chars()
                                .filter(|c| c.is_ascii_digit())
                                .take(2)
                                .collect();
                            d.parse::<u32>().unwrap_or(0).min(cap)
                        };
                        let rh = parse_raw(&he, 23);
                        let rm = parse_raw(&me, 99);
                        let rs = parse_raw(&se, 99);
                        let (nh, nm, ns) = normalize_timer_hms(rh, rm, rs);
                        let overflowed =
                            rm > 59 || rs > 59 || rh * 3600 + rm * 60 + rs > MAX_TIMER_SECS;
                        if overflowed {
                            g_chg.set(true);
                            he.set_text(&format!("{nh:02}"));
                            me.set_text(&format!("{nm:02}"));
                            se.set_text(&format!("{ns:02}"));
                            for field in [&he, &me, &se] {
                                if field.is_focus() {
                                    field.set_position(field.text().len() as i32);
                                }
                            }
                            g_chg.set(false);
                        }
                        if let Some(rc) = w_e.upgrade() {
                            if let Ok(mut st) = rc.try_borrow_mut() {
                                if let Some(p) = st.config.timer_presets.get_mut(idx) {
                                    p.hours = nh;
                                    p.minutes = nm;
                                    p.seconds = ns;
                                    st.save_config();
                                }
                            }
                        }
                    });
                }
                {
                    let hb_in = hms_box.clone();
                    ent.connect_focus_in_event(move |_, _| {
                        hb_in.style_context().add_class("focused");
                        glib::Propagation::Proceed
                    });
                    let hb_out = hms_box.clone();
                    let w_out = weak.clone();
                    let g_out = Rc::clone(&row_guard);
                    ent.connect_focus_out_event(move |e, _| {
                        hb_out.style_context().remove_class("focused");
                        if let Some(rc) = w_out.upgrade() {
                            if let Ok(st) = rc.try_borrow() {
                                if let Some(p) = st.config.timer_presets.get(idx) {
                                    let v = match unit {
                                        'h' => p.hours,
                                        'm' => p.minutes,
                                        _ => p.seconds,
                                    };
                                    g_out.set(true);
                                    e.set_text(&format!("{v:02}"));
                                    g_out.set(false);
                                }
                            }
                        }
                        glib::Propagation::Proceed
                    });
                }
            }

            row.pack_start(&fields, true, true, 0);

            let del = compact_delete_btn("Remove preset", can_delete);
            del.set_sensitive(can_delete);
            if !can_delete {
                del.set_tooltip_text(Some("At least one preset is required"));
                if let Some(a) = del.accessible() {
                    a.set_description("At least one preset is required");
                }
            }
            let w_d = weak.clone();
            del.connect_clicked(move |btn| {
                let had_focus = btn.is_focus();
                if let Some(rc) = w_d.upgrade() {
                    let mut st = rc.borrow_mut();
                    let kb_vis = st.window.gets_focus_visible();
                    if st.config.timer_presets.len() > 1 && idx < st.config.timer_presets.len() {
                        st.config.timer_presets.remove(idx);
                        st.save_config();
                        let focus_idx = had_focus.then_some(idx);
                        st.rebuild_timer_presets_ui_with_focus(focus_idx, kb_vis);
                    }
                }
            });
            preset_del_btns.push(del.clone());
            row.pack_end(&del, false, false, 0);

            let row_wrap = wrap_hover_row(&row);
            self.timer_edit_list.pack_start(&row_wrap, false, false, 0);
        }
        self.timer_edit_list.show_all();

        if let Some(idx) = delete_focus_idx {
            if can_delete {
                if let Some(btn) = preset_del_btns.get(idx).or_else(|| preset_del_btns.last()) {
                    btn.grab_focus();
                }
            } else {
                self.timer_add_preset_btn.grab_focus();
            }
            if preserve_kb_vis {
                self.window.set_focus_visible(true);
            }
        }
    }

    fn close_zone_search(&mut self, restore_focus: bool) {
        let kb_vis = self.window.gets_focus_visible();
        self.zone_search_open = false;
        self.zone_search_query.clear();
        self.zone_search_entry = None;
        self.zone_empty_clear_btn = None;
        self.zones_results_list = None;
        self.rebuild_zones_list();
        if restore_focus {
            if let Some(add_btn) = self.zones_add_btn.as_ref() {
                add_btn.grab_focus();
                if kb_vis {
                    self.window.set_focus_visible(true);
                }
            }
        }
    }

    fn add_zone_and_close_search(&mut self, iana: String) {
        if !self.config.zones.contains(&iana) {
            self.config.zones.push(iana);
            self.save_config();
        }
        self.close_zone_search(true);
    }

    fn rebuild_zones_list(&mut self) {
        self.rebuild_zones_list_with_focus(None, false);
    }

    fn rebuild_zones_list_with_focus(
        &mut self,
        delete_focus_idx: Option<usize>,
        preserve_kb_vis: bool,
    ) {
        self.zones_list_dirty.set(false);
        for child in self.zones_list_box.children() {
            self.zones_list_box.remove(&child);
        }
        self.zone_search_entry = None;
        self.zone_empty_clear_btn = None;
        self.zones_add_btn = None;
        self.zones_results_list = None;

        let weak = self.self_weak.clone();
        let now = LocalDateTime::now();
        let use_24h = self.taskbar_hints.clock_24h;
        self.last_zones_minute = Some((now.date, now.hour, now.minute));

        // Pre-resolve configured zones so shared SizeGroups align UTC/GMT abbreviations,
        // right-aligned times, and dedicated +1d/-1d day-shift columns across all rows.
        let resolved_zones: Vec<(usize, String, ZoneClock)> = self
            .config
            .zones
            .iter()
            .enumerate()
            .filter_map(|(idx, iana)| resolve_zone_now(iana).map(|zc| (idx, iana.clone(), zc)))
            .collect();
        let any_day_shift = resolved_zones.iter().any(|(_, _, zc)| zc.day_delta != 0);

        let city_col_group = SizeGroup::new(SizeGroupMode::Horizontal);
        let zone_col_group = SizeGroup::new(SizeGroupMode::Horizontal);
        let time_col_group = SizeGroup::new(SizeGroupMode::Horizontal);
        let shift_col_group = SizeGroup::new(SizeGroupMode::Horizontal);

        // Pinned Local row
        let local_row = GtkBox::new(Orientation::Horizontal, 8);
        local_row.style_context().add_class("kanso-cal-zone-row");
        let l_city = Label::new(Some("Local"));
        l_city.set_xalign(0.0);
        l_city.set_halign(Align::Fill);
        l_city.set_hexpand(true);
        l_city.set_ellipsize(EllipsizeMode::End);
        l_city.style_context().add_class("kanso-body-medium");
        city_col_group.add_widget(&l_city);

        let l_off = Label::new(Some(&now.format_utc_offset()));
        l_off.set_xalign(0.0);
        l_off.set_halign(Align::Start);
        l_off.style_context().add_class("kanso-caption");
        l_off.style_context().add_class("ku-muted");
        l_off.style_context().add_class("kanso-monospace");
        l_off.style_context().add_class("kanso-cal-tnum");
        zone_col_group.add_widget(&l_off);

        let l_mid_spacer = GtkBox::new(Orientation::Horizontal, 0);
        l_mid_spacer.set_hexpand(true);
        l_mid_spacer.set_size_request(18, -1);

        let (l_hm, l_mer) = now.format_hm_mode(use_24h);
        let l_time_str = match l_mer {
            Some(m) => format!("{l_hm} {m}"),
            None => l_hm,
        };
        let l_time = Label::new(Some(&l_time_str));
        l_time.set_xalign(1.0);
        l_time.set_halign(Align::End);
        l_time.style_context().add_class("kanso-body-medium");
        l_time.style_context().add_class("kanso-monospace");
        l_time.style_context().add_class("kanso-cal-tnum");
        time_col_group.add_widget(&l_time);

        // Invisible 30px spacer matching the compact remove button column on user cities.
        let l_spacer = GtkBox::new(Orientation::Horizontal, 0);
        l_spacer.set_size_request(30, 30);

        local_row.pack_start(&l_city, true, true, 0);
        local_row.pack_start(&l_off, false, false, 0);
        local_row.pack_start(&l_mid_spacer, true, true, 0);
        local_row.pack_start(&l_time, false, false, 0);
        if any_day_shift {
            let l_shift = Label::new(Some(""));
            l_shift.set_xalign(0.0);
            l_shift.set_halign(Align::Start);
            l_shift.style_context().add_class("kanso-caption");
            l_shift.style_context().add_class("kanso-monospace");
            l_shift.style_context().add_class("kanso-cal-tnum");
            shift_col_group.add_widget(&l_shift);
            local_row.pack_start(&l_shift, false, false, 0);
        }
        local_row.pack_start(&l_spacer, false, false, 0);
        let local_wrap = wrap_hover_row(&local_row);
        self.zones_list_box.pack_start(&local_wrap, false, false, 0);

        // User-added IANA cities
        let rendered_cities: usize = 1 + resolved_zones.len();
        let mut zone_del_btns: Vec<Button> = Vec::new();
        for (z_idx, iana, zc) in resolved_zones {
            let row = GtkBox::new(Orientation::Horizontal, 8);
            row.style_context().add_class("kanso-cal-zone-row");
            row.set_tooltip_text(Some(&zc.iana));

            let city_lbl = Label::new(Some(&zc.city));
            city_lbl.set_xalign(0.0);
            city_lbl.set_halign(Align::Fill);
            city_lbl.set_hexpand(true);
            city_lbl.set_ellipsize(EllipsizeMode::End);
            city_lbl.style_context().add_class("kanso-body-medium");
            city_col_group.add_widget(&city_lbl);

            let abbr_lbl = Label::new(Some(&zc.abbrev));
            abbr_lbl.set_xalign(0.0);
            abbr_lbl.set_halign(Align::Start);
            abbr_lbl.style_context().add_class("kanso-caption");
            abbr_lbl.style_context().add_class("ku-muted");
            abbr_lbl.style_context().add_class("kanso-monospace");
            abbr_lbl.style_context().add_class("kanso-cal-tnum");
            zone_col_group.add_widget(&abbr_lbl);

            let mid_spacer = GtkBox::new(Orientation::Horizontal, 0);
            mid_spacer.set_hexpand(true);
            mid_spacer.set_size_request(18, -1);

            let base_hm = zc.format_hm_mode(use_24h);
            let time_lbl = Label::new(Some(&base_hm));
            time_lbl.set_xalign(1.0);
            time_lbl.set_halign(Align::End);
            time_lbl.style_context().add_class("kanso-body-medium");
            time_lbl.style_context().add_class("kanso-monospace");
            time_lbl.style_context().add_class("kanso-cal-tnum");
            time_col_group.add_widget(&time_lbl);

            let del = compact_delete_btn("Remove timezone", true);
            let z_id = iana;
            let w_d = weak.clone();
            del.connect_clicked(move |btn| {
                let had_focus = btn.is_focus();
                if let Some(rc) = w_d.upgrade() {
                    let mut st = rc.borrow_mut();
                    let kb_vis = st.window.gets_focus_visible();
                    st.config.zones.retain(|z| z != &z_id);
                    st.save_config();
                    let focus_idx = had_focus.then_some(z_idx);
                    st.rebuild_zones_list_with_focus(focus_idx, kb_vis);
                }
            });
            zone_del_btns.push(del.clone());

            row.pack_start(&city_lbl, true, true, 0);
            row.pack_start(&abbr_lbl, false, false, 0);
            row.pack_start(&mid_spacer, true, true, 0);
            row.pack_start(&time_lbl, false, false, 0);
            if any_day_shift {
                let shift = zc.format_day_shift();
                let shift_lbl = Label::new(Some(&shift));
                shift_lbl.set_xalign(0.0);
                shift_lbl.set_halign(Align::Start);
                shift_lbl.style_context().add_class("kanso-caption");
                shift_lbl.style_context().add_class("kanso-cal-accent-text");
                shift_lbl.style_context().add_class("kanso-monospace");
                shift_lbl.style_context().add_class("kanso-cal-tnum");
                shift_col_group.add_widget(&shift_lbl);
                row.pack_start(&shift_lbl, false, false, 0);
            }
            row.pack_start(&del, false, false, 0);
            let row_wrap = wrap_hover_row(&row);
            self.zones_list_box.pack_start(&row_wrap, false, false, 0);
        }

        self.zones_count_label.set_text(&format!(
            "{rendered_cities} {}",
            if rendered_cities == 1 {
                "city"
            } else {
                "cities"
            }
        ));

        // Bottom "+" button or inline city search card right under the last item
        if self.zone_search_open {
            let search_card = GtkBox::new(Orientation::Vertical, 8);
            search_card.style_context().add_class("ku-panel");
            search_card
                .style_context()
                .add_class("kanso-cal-search-card");

            let top = GtkBox::new(Orientation::Horizontal, 4);
            let entry = ui::entry();
            entry.set_width_chars(8);
            entry.set_hexpand(true);
            entry.set_placeholder_text(Some("Search city or timezone..."));
            entry.set_text(&self.zone_search_query);
            if let Some(a) = entry.accessible() {
                a.set_name("Search city or timezone");
            }
            self.zone_search_entry = Some(entry.clone());

            let (close_btn, _) = compact_icon_btn("window-close-symbolic", "Close search", 14);
            {
                let w = weak.clone();
                close_btn.connect_clicked(move |_| {
                    if let Some(rc) = w.upgrade() {
                        let mut st = rc.borrow_mut();
                        st.close_zone_search(true);
                    }
                });
            }

            top.pack_start(&entry, true, true, 0);
            top.pack_end(&close_btn, false, false, 0);
            search_card.pack_start(&top, false, false, 0);

            let results_list = ui::choice_list();
            results_list.set_activate_on_single_click(true);
            results_list.set_no_show_all(true);
            let empty_box = GtkBox::new(Orientation::Vertical, 8);
            empty_box.set_no_show_all(true);
            let results_ianas: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
            self.zones_results_list = Some(results_list.clone());

            {
                let ianas_act = Rc::clone(&results_ianas);
                let w_act = weak.clone();
                results_list.connect_row_activated(move |_, row| {
                    let idx = row.index();
                    if idx < 0 {
                        return;
                    }
                    let iana = ianas_act.borrow().get(idx as usize).cloned();
                    if let (Some(iana), Some(rc)) = (iana, w_act.upgrade()) {
                        let mut st = rc.borrow_mut();
                        st.add_zone_and_close_search(iana);
                    }
                });
            }
            {
                let list_ref = results_list.clone();
                entry.connect_key_press_event(move |_, ev| {
                    use gtk::gdk::keys::constants as keys;
                    if matches!(ev.keyval(), keys::Down | keys::KP_Down) && list_ref.is_visible() {
                        if let Some(first) = list_ref.row_at_index(0) {
                            list_ref.select_row(Some(&first));
                            first.grab_focus();
                            return glib::Propagation::Stop;
                        }
                    }
                    glib::Propagation::Proceed
                });
            }
            {
                let entry_ref = entry.clone();
                results_list.connect_key_press_event(move |list, ev| {
                    use gtk::gdk::keys::constants as keys;
                    if matches!(ev.keyval(), keys::Up | keys::KP_Up) {
                        if let Some(row) = list.selected_row() {
                            if row.index() == 0 {
                                entry_ref.grab_focus();
                                return glib::Propagation::Stop;
                            }
                        }
                    }
                    glib::Propagation::Proceed
                });
            }

            self.zone_empty_clear_btn = populate_zone_results(
                &results_list,
                &empty_box,
                &results_ianas,
                &entry,
                &self.zone_catalog,
                &self.zone_search_query,
                &self.config.zones,
                use_24h,
            );
            search_card.pack_start(&results_list, false, false, 0);
            search_card.pack_start(&empty_box, false, false, 0);

            {
                let w = weak.clone();
                let res_ref = results_list.clone();
                let empty_ref = empty_box.clone();
                let ianas_ref = Rc::clone(&results_ianas);
                entry.connect_changed(move |ent| {
                    if let Some(rc) = w.upgrade() {
                        if let Ok(mut st) = rc.try_borrow_mut() {
                            st.zone_search_query = ent.text().to_string();
                            st.zone_empty_clear_btn = populate_zone_results(
                                &res_ref,
                                &empty_ref,
                                &ianas_ref,
                                ent,
                                &st.zone_catalog,
                                &st.zone_search_query,
                                &st.config.zones,
                                st.taskbar_hints.clock_24h,
                            );
                        }
                    }
                });
            }
            {
                let w = weak.clone();
                entry.connect_activate(move |_| {
                    if let Some(rc) = w.upgrade() {
                        let mut st = rc.borrow_mut();
                        let top_iana = search_zones(
                            &st.zone_catalog,
                            &st.zone_search_query,
                            &st.config.zones,
                            1,
                        )
                        .first()
                        .map(|e| e.iana.clone());
                        if let Some(iana) = top_iana {
                            st.add_zone_and_close_search(iana);
                        }
                    }
                });
            }

            self.zones_list_box
                .pack_start(&search_card, false, false, 4);
            self.zones_list_box.show_all();
            let ent_focus = entry.clone();
            let z_scroll = self.zones_scroll.clone();
            glib::idle_add_local_once(move || {
                let vadj = z_scroll.vadjustment();
                vadj.set_value((vadj.upper() - vadj.page_size()).max(0.0));
                if ent_focus.is_mapped() {
                    ent_focus.grab_focus();
                }
            });
        } else {
            let add_btn = add_row("Add timezone");
            self.zones_add_btn = Some(add_btn.clone());
            let w = weak.clone();
            add_btn.connect_clicked(move |_| {
                if let Some(rc) = w.upgrade() {
                    let mut st = rc.borrow_mut();
                    st.zone_search_open = true;
                    st.zone_search_query.clear();
                    st.rebuild_zones_list();
                }
            });
            self.zones_list_box.pack_start(&add_btn, false, false, 4);
            self.zones_list_box.show_all();

            if let Some(idx) = delete_focus_idx {
                if let Some(btn) = zone_del_btns.get(idx).or_else(|| zone_del_btns.last()) {
                    btn.grab_focus();
                } else {
                    add_btn.grab_focus();
                }
                if preserve_kb_vis {
                    self.window.set_focus_visible(true);
                }
            }
        }
    }

    fn tick_one_second(&mut self) {
        if self.visible {
            self.refresh_clock_labels();
            if self.active_panel == Some(RailPanel::Zones) && !self.zone_search_open {
                let now = LocalDateTime::now();
                let cur_min = (now.date, now.hour, now.minute);
                if self.last_zones_minute != Some(cur_min) {
                    self.rebuild_zones_list();
                }
            }
        }
    }

    fn status_response(&self) -> IpcResponse {
        let valid_zones = self
            .config
            .zones
            .iter()
            .filter(|z| resolve_zone_now(z).is_some())
            .count();
        IpcResponse {
            ok: true,
            visible: self.visible,
            active_panel: self.active_panel,
            timer_running: self.timer_running,
            timer_remaining_secs: self.timer_remaining_secs,
            active_plans: self.plans.total_active_count(),
            zone_count: 1 + valid_zones,
            message: None,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn populate_zone_results(
    results_list: &ListBox,
    empty_box: &GtkBox,
    results_ianas: &Rc<RefCell<Vec<String>>>,
    search_entry: &Entry,
    catalog: &[ZoneCatalogEntry],
    query: &str,
    excluded: &[String],
    use_24h: bool,
) -> Option<Button> {
    for child in results_list.children() {
        results_list.remove(&child);
    }
    for child in empty_box.children() {
        empty_box.remove(&child);
    }
    results_ianas.borrow_mut().clear();

    let hits = search_zones(catalog, query, excluded, 6);
    if hits.is_empty() {
        results_list.hide();
        let trimmed = query.trim();
        let msg = if trimmed.is_empty() {
            "All matching timezones are already added.".to_string()
        } else {
            format!("No cities match “{trimmed}”.")
        };
        let none = ui::label(&msg, "kanso-body ku-muted");
        none.set_line_wrap(true);
        none.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
        none.set_halign(Align::Start);
        empty_box.pack_start(&none, false, false, 0);

        let clear_btn = if !trimmed.is_empty() {
            let btn = ui::button("Clear search", ui::Action::Quiet);
            btn.style_context().add_class("ku-compact");
            btn.set_halign(Align::Start);
            let ent = search_entry.clone();
            btn.connect_clicked(move |_| {
                ent.set_text("");
                ent.grab_focus();
            });
            empty_box.pack_start(&btn, false, false, 0);
            Some(btn)
        } else {
            None
        };
        for child in empty_box.children() {
            child.show_all();
        }
        empty_box.show();
        clear_btn
    } else {
        empty_box.hide();
        let resolved_hits: Vec<(&ZoneCatalogEntry, Option<ZoneClock>)> = hits
            .into_iter()
            .map(|e| {
                let zc = resolve_zone_now(&e.iana);
                (e, zc)
            })
            .collect();
        let any_shift = resolved_hits
            .iter()
            .any(|(_, zc)| zc.as_ref().is_some_and(|c| c.day_delta != 0));
        let res_time_group = SizeGroup::new(SizeGroupMode::Horizontal);
        let res_shift_group = SizeGroup::new(SizeGroupMode::Horizontal);

        for (entry, zc) in resolved_hits {
            let item = ListBoxRow::new();
            ui::focus::side_mark(&item);
            item.set_tooltip_text(Some(&entry.iana));
            if let Some(a) = item.accessible() {
                a.set_name(&format!("{} ({})", entry.city, entry.iana));
            }

            let row = GtkBox::new(Orientation::Horizontal, 8);
            row.set_hexpand(true);
            let left = GtkBox::new(Orientation::Horizontal, 6);
            left.set_hexpand(true);
            let city_lbl = Label::new(Some(&entry.city));
            city_lbl.set_xalign(0.0);
            city_lbl.set_halign(Align::Start);
            city_lbl.set_ellipsize(EllipsizeMode::End);
            city_lbl.style_context().add_class("kanso-body-medium");
            left.pack_start(&city_lbl, false, false, 0);
            if !entry.region.is_empty() && entry.region != entry.city {
                let reg_lbl = Label::new(Some(&entry.region));
                reg_lbl.set_xalign(0.0);
                reg_lbl.set_halign(Align::Start);
                reg_lbl.set_ellipsize(EllipsizeMode::End);
                reg_lbl.style_context().add_class("kanso-caption");
                reg_lbl.style_context().add_class("ku-muted");
                left.pack_start(&reg_lbl, false, false, 0);
            }
            row.pack_start(&left, true, true, 0);

            if let Some(zc) = zc {
                let t_lbl = Label::new(Some(&zc.format_hm_mode(use_24h)));
                t_lbl.set_xalign(1.0);
                t_lbl.set_halign(Align::End);
                t_lbl.style_context().add_class("kanso-caption");
                t_lbl.style_context().add_class("kanso-monospace");
                t_lbl.style_context().add_class("kanso-cal-accent-text");
                res_time_group.add_widget(&t_lbl);
                row.pack_start(&t_lbl, false, false, 0);

                if any_shift {
                    let s_lbl = Label::new(Some(&zc.format_day_shift()));
                    s_lbl.set_xalign(0.0);
                    s_lbl.set_halign(Align::Start);
                    s_lbl.style_context().add_class("kanso-caption");
                    s_lbl.style_context().add_class("kanso-monospace");
                    s_lbl.style_context().add_class("ku-muted");
                    res_shift_group.add_widget(&s_lbl);
                    row.pack_start(&s_lbl, false, false, 0);
                }
            }

            item.add(&row);
            results_list.add(&item);
            results_ianas.borrow_mut().push(entry.iana.clone());
        }
        results_list.unselect_all();
        for child in results_list.children() {
            child.show_all();
        }
        results_list.show();
        None
    }
}

fn find_monitor(output_name: Option<&str>) -> Option<Monitor> {
    let display = Display::default()?;
    let target = output_name?;
    for idx in 0..display.n_monitors() {
        if let Some(mon) = display.monitor(idx) {
            if mon.model().as_deref() == Some(target) {
                return Some(mon);
            }
        }
    }
    None
}

fn enable_rgba_visual(win: &Window) {
    if let Some(screen) = gtk::prelude::GtkWindowExt::screen(win) {
        if let Some(visual) = screen.rgba_visual() {
            win.set_visual(Some(&visual));
        }
    }
    win.set_app_paintable(true);
}

fn build_backdrop(layer: layer_shell::Layer) -> Window {
    let win = Window::new(WindowType::Toplevel);
    win.set_title(BACKDROP_NAMESPACE);
    win.set_decorated(false);
    win.set_skip_taskbar_hint(true);
    win.set_skip_pager_hint(true);
    win.set_accept_focus(false);
    win.style_context().add_class("kanso-calendar-backdrop");
    enable_rgba_visual(&win);
    win.add_events(EventMask::BUTTON_PRESS_MASK);

    if layer_shell::is_supported() {
        layer_shell::init_for_window(&win);
        layer_shell::set_namespace(&win, BACKDROP_NAMESPACE);
        layer_shell::set_layer(&win, layer);
        layer_shell::set_exclusive_zone(&win, 0);
        layer_shell::set_keyboard_mode(&win, KeyboardMode::None);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            layer_shell::set_anchor(&win, edge, true);
        }
    }

    win.connect_draw(|_, cr| {
        let _ = cr.save();
        cr.set_operator(Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        let _ = cr.restore();
        glib::Propagation::Stop
    });

    win
}

fn draw_rail_dot(
    btn: &impl IsA<Widget>,
    cr: &Context,
    show: bool,
    alpha: f64,
    placement: RailPlacement,
) {
    if !show {
        return;
    }
    let w = f64::from(btn.allocated_width());
    let cx = match placement {
        RailPlacement::Right => 7.5,
        RailPlacement::Left => w - 7.5,
        RailPlacement::Bottom | RailPlacement::Top => w - 8.5,
    };
    let accent = lookup_accent_rgba(btn);
    let _ = cr.save();
    cr.arc(cx, 7.5, 2.6, 0.0, 2.0 * PI);
    cr.set_source_rgba(
        accent.red(),
        accent.green(),
        accent.blue(),
        alpha.clamp(0.25, 1.0),
    );
    let _ = cr.fill();
    let _ = cr.restore();
}

fn build_daemon_ui(paths: KansoCalendarPaths) -> Rc<RefCell<DaemonState>> {
    let taskbar_hints = load_taskbar_hints(&paths);
    let widget_hint = load_widget_anchor_hint(&paths);
    let base_anchor = resolve_anchor_geometry(&taskbar_hints);
    let initial_collapsed_w = collapsed_width_for(&base_anchor);
    let anchor = if widget_hint.is_some() {
        resolve_aligned_anchor_geometry_with_snap_ref(
            &taskbar_hints,
            widget_hint.as_ref(),
            initial_collapsed_w,
            420,
            initial_collapsed_w,
            420,
        )
    } else {
        base_anchor
    };
    let config = CalendarConfig::load(&paths);
    let plans = PlansStore::load(&paths);
    let zone_catalog = load_zone_catalog();
    let provider = create_provider(&paths);
    let suppress_toggles = Rc::new(Cell::new(false));

    let backdrop = build_backdrop(layer_shell::surface_layer_to_layer(anchor.layer));

    let window = Window::new(WindowType::Toplevel);
    ui::foundation::bind_window(&window);
    window.set_decorated(false);
    window.set_resizable(false);
    window.set_skip_taskbar_hint(true);
    window.set_skip_pager_hint(true);
    window.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);
    window.style_context().add_class("kanso-calendar-window");
    window.style_context().add_class("kanso-extruded-shell");
    enable_rgba_visual(&window);

    if layer_shell::is_supported() {
        layer_shell::init_for_window(&window);
        layer_shell::set_namespace(&window, CALENDAR_NAMESPACE);
        layer_shell::apply_anchor_geometry(&window, &anchor);
        layer_shell::set_keyboard_mode(&window, KeyboardMode::None);
    }

    let overlay = Overlay::new();
    let frame = GtkBox::new(Orientation::Horizontal, 0);
    // Use GtkBox (not DrawingArea) so GTK3 natively paints the CSS `.kanso-extruded-bevel`
    // 2px inset glass bevel overlay across both Calendar and slide-over panes.
    let bevel_overlay = GtkBox::new(Orientation::Vertical, 0);
    bevel_overlay.set_halign(Align::Fill);
    bevel_overlay.set_valign(Align::Fill);
    bevel_overlay.set_hexpand(true);
    bevel_overlay.set_vexpand(true);

    overlay.add(&frame);
    overlay.add_overlay(&bevel_overlay);
    overlay.set_overlay_pass_through(&bevel_overlay, true);
    window.add(&overlay);

    apply_extruded_classes(
        frame.upcast_ref(),
        bevel_overlay.upcast_ref(),
        &window,
        &anchor,
    );
    let extrude_anim = ExtrudeAnimator::attach(&window, &frame);
    extrude_anim.set_anchor_geometry(&anchor);

    // ---- 1. Dock Column & Calendar Pane (EventBox enables wheel/touchpad scrolling anywhere) ----
    let now = LocalDateTime::now();
    let locale_names = CalendarLocaleNames::from_env();

    let dock_column = GtkBox::new(Orientation::Vertical, 0);
    let dock_top_slot = GtkBox::new(Orientation::Vertical, 0);
    dock_top_slot.set_vexpand(true);
    dock_column.pack_start(&dock_top_slot, true, true, 0);

    let cal_event_box = EventBox::new();
    cal_event_box.set_visible_window(false);
    cal_event_box.set_vexpand(true);
    cal_event_box.set_valign(Align::Fill);
    cal_event_box.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);
    let cal_pane = GtkBox::new(Orientation::Vertical, 0);
    cal_pane.set_size_request(CAL_PANE_WIDTH_PX, -1);
    cal_pane.set_vexpand(true);
    cal_pane.style_context().add_class("kanso-cal-pane");
    cal_event_box.add(&cal_pane);
    dock_top_slot.pack_start(&cal_event_box, true, true, 0);

    let head_row = GtkBox::new(Orientation::Horizontal, 8);
    head_row.set_margin_bottom(14);
    let head_left = GtkBox::new(Orientation::Vertical, 2);
    head_left.set_hexpand(true);

    let clock_box = GtkBox::new(Orientation::Horizontal, 1);
    clock_box.set_halign(Align::Start);
    clock_box.set_margin_start(10);
    let clock_hm_label = Label::new(Some("00:00"));
    clock_hm_label.style_context().add_class("kanso-title-1");
    clock_hm_label.style_context().add_class("kanso-cal-clock");
    let clock_sec_label = Label::new(Some(":00"));
    clock_sec_label.set_valign(Align::End);
    clock_sec_label.style_context().add_class("kanso-caption");
    clock_sec_label
        .style_context()
        .add_class("kanso-cal-clock-sec");
    let clock_meridiem_label = Label::new(Some("AM"));
    clock_meridiem_label.set_valign(Align::End);
    clock_meridiem_label
        .style_context()
        .add_class("kanso-overline");
    clock_meridiem_label
        .style_context()
        .add_class("kanso-cal-clock-meridiem");
    clock_box.pack_start(&clock_hm_label, false, false, 0);
    clock_box.pack_start(&clock_sec_label, false, false, 0);
    clock_box.pack_start(&clock_meridiem_label, false, false, 0);

    let date_sub_btn = ui::action_button(Button::new(), ui::Action::Quiet);
    date_sub_btn.style_context().add_class("ku-compact");
    date_sub_btn.set_halign(Align::Start);
    date_sub_btn.set_valign(Align::Center);
    date_sub_btn.set_tooltip_text(Some("Jump to today"));
    if let Some(a) = date_sub_btn.accessible() {
        a.set_name("Jump to today");
    }
    let date_sub_label = Label::new(Some(""));
    date_sub_label.set_xalign(0.0);
    date_sub_label.set_ellipsize(EllipsizeMode::End);
    date_sub_label.set_max_width_chars(28);
    date_sub_label.style_context().add_class("kanso-caption");
    date_sub_label.style_context().add_class("ku-muted");
    date_sub_btn.add(&date_sub_label);

    head_left.pack_start(&clock_box, false, false, 0);
    head_left.pack_start(&date_sub_btn, false, false, 0);

    let today_revealer = Revealer::new();
    today_revealer.set_transition_type(RevealerTransitionType::Crossfade);
    today_revealer.set_transition_duration(140);
    today_revealer.set_reveal_child(false);
    today_revealer.set_valign(Align::Start);
    let today_btn = ui::button("Today", ui::Action::Secondary);
    today_btn.style_context().add_class("ku-compact");
    today_btn.set_valign(Align::Center);
    today_btn.set_tooltip_text(Some("Jump to today (Home / T)"));
    if let Some(a) = today_btn.accessible() {
        a.set_name("Jump to today");
    }
    today_revealer.add(&today_btn);

    head_row.pack_start(&head_left, true, true, 0);
    head_row.pack_end(&today_revealer, false, false, 0);
    cal_pane.pack_start(&head_row, false, false, 0);

    // Editorial Month & Year navigation bar + vertical ▲ / ▼ chevrons
    let nav_row = GtkBox::new(Orientation::Horizontal, 2);
    nav_row.set_margin_bottom(8);

    let month_pill_btn = ui::action_button(ToggleButton::new(), ui::Action::Quiet);
    month_pill_btn.style_context().add_class("ku-compact");
    month_pill_btn.set_relief(gtk::ReliefStyle::None);
    month_pill_btn.set_valign(Align::Center);
    month_pill_btn.set_tooltip_text(Some("Choose month"));
    if let Some(a) = month_pill_btn.accessible() {
        a.set_name("Choose month");
    }
    let month_pill_label = Label::new(Some(""));
    month_pill_label.set_ellipsize(EllipsizeMode::End);
    month_pill_label.style_context().add_class("kanso-subtitle");
    month_pill_btn.add(&month_pill_label);

    let year_pill_btn = ui::action_button(ToggleButton::new(), ui::Action::Quiet);
    year_pill_btn.style_context().add_class("ku-compact");
    year_pill_btn.set_relief(gtk::ReliefStyle::None);
    year_pill_btn.set_valign(Align::Center);
    year_pill_btn.set_tooltip_text(Some("Choose year"));
    if let Some(a) = year_pill_btn.accessible() {
        a.set_name("Choose year");
    }
    let year_pill_label = Label::new(Some(""));
    year_pill_label.style_context().add_class("kanso-subtitle");
    year_pill_label.style_context().add_class("ku-muted");
    year_pill_label.style_context().add_class("kanso-cal-tnum");
    year_pill_btn.add(&year_pill_label);

    let (prev_btn, _) = compact_icon_btn("pan-up-symbolic", "Previous month", 14);
    let (next_btn, _) = compact_icon_btn("pan-down-symbolic", "Next month", 14);

    nav_row.pack_start(&month_pill_btn, false, false, 0);
    nav_row.pack_start(&year_pill_btn, false, false, 0);
    nav_row.pack_end(&next_btn, false, false, 0);
    nav_row.pack_end(&prev_btn, false, false, 0);
    cal_pane.pack_start(&nav_row, false, false, 0);

    // VSync-locked continuous Cairo calendar canvas (Days / Months / Years)
    let calendar_canvas = CalendarCanvas::new(
        now.date,
        taskbar_hints.week_starts_on_sunday,
        config.show_week_numbers,
        locale_names.clone(),
    );
    cal_pane.pack_start(&calendar_canvas.widget(), false, false, 0);

    // Interactive context footer: ISO week badge + relative day distance + clickable Plans action
    let cal_footer = GtkBox::new(Orientation::Horizontal, 8);
    cal_footer.set_size_request(-1, 30);
    cal_footer.style_context().add_class("kanso-cal-footer");
    let footer_week_label = Label::new(Some("W1"));
    footer_week_label.set_valign(Align::Center);
    footer_week_label
        .style_context()
        .add_class("kanso-overline");
    footer_week_label
        .style_context()
        .add_class("kanso-cal-footer-week");
    let footer_rel_label = Label::new(Some("Today"));
    footer_rel_label.set_valign(Align::Center);
    footer_rel_label.style_context().add_class("kanso-caption");
    footer_rel_label.style_context().add_class("ku-muted");

    let footer_plans_btn = ui::action_button(Button::new(), ui::Action::Quiet);
    footer_plans_btn.style_context().add_class("ku-compact");
    footer_plans_btn.set_valign(Align::Center);
    footer_plans_btn.set_tooltip_text(Some("Open plans for selected day"));
    if let Some(a) = footer_plans_btn.accessible() {
        a.set_name("Open plans for selected day");
    }
    let footer_plans_label = Label::new(Some(""));
    footer_plans_label
        .style_context()
        .add_class("kanso-caption");
    footer_plans_btn.add(&footer_plans_label);

    cal_footer.pack_start(&footer_week_label, false, false, 0);
    cal_footer.pack_start(&footer_rel_label, false, false, 0);
    cal_footer.pack_end(&footer_plans_btn, false, false, 0);
    cal_pane.pack_end(&cal_footer, false, false, 0);

    // ---- 2. Slide-Over Menu Slot (Revealer) ----
    let menu_revealer = Revealer::new();
    menu_revealer.set_transition_duration(MENU_SLIDE_MS);
    menu_revealer.set_transition_type(RevealerTransitionType::SlideLeft);
    menu_revealer.set_reveal_child(false);

    let menu_pane = GtkBox::new(Orientation::Vertical, 0);
    menu_pane.set_size_request(MENU_PANE_WIDTH_PX, -1);
    menu_pane.set_vexpand(true);
    menu_pane.style_context().add_class("kanso-cal-menu-pane");

    // Lock vertical requisition of the Calendar pane and Sub-widget pane together so toggling
    // Plans / Timer / Zones never shrinks, jumps, or realigns the flyout height vertically.
    let pane_height_group = SizeGroup::new(SizeGroupMode::Vertical);
    pane_height_group.add_widget(&cal_pane);
    pane_height_group.add_widget(&menu_pane);

    let menu_stack = Stack::new();
    menu_stack.set_transition_type(StackTransitionType::Crossfade);
    menu_stack.set_transition_duration(MENU_STACK_CROSSFADE_MS);
    menu_stack.set_vexpand(true);
    menu_pane.pack_start(&menu_stack, true, true, 0);
    menu_revealer.add(&menu_pane);

    // ---- 2a. Plans View ----
    let plans_view = GtkBox::new(Orientation::Vertical, 0);
    let plans_head = GtkBox::new(Orientation::Horizontal, 8);
    plans_head
        .style_context()
        .add_class("kanso-cal-menu-header");
    let plans_title = Label::new(Some("Plans"));
    plans_title.style_context().add_class("kanso-heading");
    let plans_date_label = Label::new(Some(""));
    plans_date_label.style_context().add_class("kanso-caption");
    plans_date_label.style_context().add_class("ku-muted");
    plans_head.pack_start(&plans_title, false, false, 0);
    plans_head.pack_end(&plans_date_label, false, false, 0);
    plans_view.pack_start(&plans_head, false, false, 0);

    let plans_scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    ui::style_scroll(&plans_scroll);
    plans_scroll.set_can_focus(false);
    plans_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    plans_scroll.set_propagate_natural_width(false);
    plans_scroll.set_vexpand(true);
    let plans_list_box = GtkBox::new(Orientation::Vertical, 4);
    plans_scroll.add(&plans_list_box);
    plans_view.pack_start(&plans_scroll, true, true, 0);

    // Inline Time & Duration Popover (To-do / Scheduled tabs + always-ready single-row inputs)
    let time_popover_revealer = Revealer::new();
    time_popover_revealer.set_transition_type(RevealerTransitionType::SlideUp);
    time_popover_revealer.set_transition_duration(140);
    time_popover_revealer.set_reveal_child(false);
    let time_popover_box = GtkBox::new(Orientation::Vertical, 8);
    time_popover_box.style_context().add_class("ku-panel");
    time_popover_box
        .style_context()
        .add_class("kanso-cal-time-pop");

    let composer_mode_seg = ui::Segmented::new(&["To-do", "Scheduled"], 0).compact();
    composer_mode_seg.widget().set_hexpand(true);
    time_popover_box.pack_start(composer_mode_seg.widget(), false, false, 0);

    let time_dur_row = GtkBox::new(Orientation::Horizontal, 8);
    time_dur_row.set_valign(Align::Center);

    let hm_group = GtkBox::new(Orientation::Horizontal, 4);
    hm_group.set_valign(Align::Center);

    let composer_h_entry = ui::entry();
    composer_h_entry.set_width_chars(2);
    composer_h_entry.set_max_length(2);
    composer_h_entry.set_alignment(0.5);
    composer_h_entry.set_placeholder_text(Some(&format!("{:02}", now.hour)));
    composer_h_entry
        .style_context()
        .add_class("kanso-monospace");
    composer_h_entry.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);
    composer_h_entry.set_tooltip_text(Some("Hour (scroll to adjust)"));
    if let Some(a) = composer_h_entry.accessible() {
        a.set_name("Event hour");
    }

    let hm_colon = Label::new(Some(":"));
    hm_colon.style_context().add_class("kanso-monospace");
    hm_colon.style_context().add_class("ku-muted");

    let composer_m_entry = ui::entry();
    composer_m_entry.set_width_chars(2);
    composer_m_entry.set_max_length(2);
    composer_m_entry.set_alignment(0.5);
    composer_m_entry.set_placeholder_text(Some(&format!("{:02}", now.minute)));
    composer_m_entry
        .style_context()
        .add_class("kanso-monospace");
    composer_m_entry.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);
    composer_m_entry.set_tooltip_text(Some("Minute (scroll to adjust)"));
    if let Some(a) = composer_m_entry.accessible() {
        a.set_name("Event minute");
    }

    hm_group.pack_start(&composer_h_entry, false, false, 0);
    hm_group.pack_start(&hm_colon, false, false, 0);
    hm_group.pack_start(&composer_m_entry, false, false, 0);

    let dur_group = GtkBox::new(Orientation::Horizontal, 6);
    dur_group.set_valign(Align::Center);
    let dur_caption = ui::label("Duration", "kanso-caption ku-muted");
    dur_caption.set_valign(Align::Center);

    let composer_dur_ev = EventBox::new();
    composer_dur_ev.set_visible_window(false);
    composer_dur_ev.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);
    let composer_dur_box = GtkBox::new(Orientation::Horizontal, 4);
    composer_dur_box
        .style_context()
        .add_class("kanso-cal-hms-box");

    let composer_dur_entry = ui::styled(Entry::new(), "kanso-cal-hms-entry kanso-monospace");
    composer_dur_entry.set_width_chars(3);
    composer_dur_entry.set_max_length(3);
    composer_dur_entry.set_alignment(1.0);
    composer_dur_entry.set_placeholder_text(Some("0"));
    composer_dur_entry.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);
    composer_dur_entry.set_tooltip_text(Some("Duration in minutes (scroll to step)"));
    if let Some(a) = composer_dur_entry.accessible() {
        a.set_name("Event duration in minutes");
    }
    let dur_unit_lbl = Label::new(Some("m"));
    dur_unit_lbl.style_context().add_class("kanso-caption");
    dur_unit_lbl.style_context().add_class("kanso-cal-hms-unit");

    composer_dur_box.pack_start(&composer_dur_entry, true, true, 0);
    composer_dur_box.pack_end(&dur_unit_lbl, false, false, 0);
    composer_dur_ev.add(&composer_dur_box);

    dur_group.pack_start(&dur_caption, false, false, 0);
    dur_group.pack_start(&composer_dur_ev, false, false, 0);

    time_dur_row.pack_start(&hm_group, false, false, 0);
    time_dur_row.pack_end(&dur_group, false, false, 0);
    time_popover_box.pack_start(&time_dur_row, false, false, 0);
    time_popover_revealer.add(&time_popover_box);

    let suppress_composer_hms = Rc::new(Cell::new(false));
    let popover_dismiss_gesture = GestureMultiPress::new(&window);
    popover_dismiss_gesture.set_button(0);
    popover_dismiss_gesture.set_propagation_phase(PropagationPhase::Capture);

    // Composer Row: [ Time Selector Pill ] [ "17:00 event or task..." ] [ + ]
    let composer_wrap = GtkBox::new(Orientation::Vertical, 0);
    composer_wrap
        .style_context()
        .add_class("kanso-cal-composer");
    composer_wrap.pack_start(&time_popover_revealer, false, false, 0);

    let (composer_row, time_pill_btn, plans_entry, plans_add_btn) = plans_composer();
    composer_wrap.pack_start(&composer_row, false, false, 0);
    plans_view.pack_end(&composer_wrap, false, false, 0);

    menu_stack.add_named(&plans_view, "plans");

    // ---- 2b. Timer View (Ring + Inline One-Column H/M/S Preset Editor) ----
    let timer_view = GtkBox::new(Orientation::Vertical, 0);
    let timer_head = GtkBox::new(Orientation::Horizontal, 8);
    timer_head
        .style_context()
        .add_class("kanso-cal-menu-header");
    let timer_header_title = Label::new(Some("Timer"));
    timer_header_title
        .style_context()
        .add_class("kanso-heading");
    let timer_header_status = Label::new(Some("Ready"));
    timer_header_status
        .style_context()
        .add_class("kanso-caption");
    timer_header_status.style_context().add_class("ku-muted");

    let timer_gear_toggle =
        ui::Toggle::icon_only("preferences-system-symbolic", "Edit timer presets", false).compact();

    timer_head.pack_start(&timer_header_title, false, false, 0);
    timer_head.pack_end(timer_gear_toggle.widget(), false, false, 0);
    timer_head.pack_end(&timer_header_status, false, false, 4);
    timer_view.pack_start(&timer_head, false, false, 0);

    let timer_stack = Stack::new();
    timer_stack.set_transition_type(StackTransitionType::Crossfade);
    timer_stack.set_transition_duration(120);
    timer_stack.set_vexpand(true);

    // Timer Ring subpage
    let timer_ring_page = GtkBox::new(Orientation::Vertical, 10);
    timer_ring_page.set_valign(Align::Center);
    timer_ring_page.set_vexpand(true);

    let timer_ring_area = DrawingArea::new();
    timer_ring_area.set_size_request(148, 148);
    timer_ring_area.set_halign(Align::Center);
    timer_ring_area.add_events(
        EventMask::SCROLL_MASK
            | EventMask::SMOOTH_SCROLL_MASK
            | EventMask::POINTER_MOTION_MASK
            | EventMask::LEAVE_NOTIFY_MASK,
    );
    timer_ring_area.set_tooltip_text(Some("Scroll over hours, minutes, or seconds to adjust"));
    if let Some(a) = timer_ring_area.accessible() {
        a.set_name("Timer countdown");
    }
    timer_ring_page.pack_start(&timer_ring_area, false, false, 0);
    let timer_ring_hover_seg: Rc<Cell<Option<u8>>> = Rc::new(Cell::new(None));

    // Inline arbitrary H/M/S duration input (sets countdown directly without creating a preset)
    let timer_custom_row = GtkBox::new(Orientation::Horizontal, 6);
    timer_custom_row.set_homogeneous(true);
    timer_custom_row.set_halign(Align::Center);
    timer_custom_row.set_size_request(216, -1);

    let suppress_custom_hms = Rc::new(Cell::new(false));
    let mut custom_entries: Vec<(Entry, GtkBox, EventBox)> = Vec::with_capacity(3);
    for (unit, unit_name) in [
        ('h', "Timer hours"),
        ('m', "Timer minutes"),
        ('s', "Timer seconds"),
    ] {
        let ev_box = EventBox::new();
        ev_box.set_visible_window(false);
        ev_box.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);

        let hms_box = GtkBox::new(Orientation::Horizontal, 4);
        hms_box.style_context().add_class("kanso-cal-hms-box");

        let ent = ui::styled(Entry::new(), "kanso-cal-hms-entry kanso-monospace");
        ent.set_width_chars(2);
        ent.set_max_length(2);
        ent.set_alignment(1.0);
        ent.set_hexpand(true);
        ent.set_text("00");
        ent.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);
        if let Some(a) = ent.accessible() {
            a.set_name(unit_name);
        }

        let unit_lbl = Label::new(Some(&unit.to_string()));
        unit_lbl.style_context().add_class("kanso-caption");
        unit_lbl.style_context().add_class("kanso-cal-hms-unit");

        hms_box.pack_start(&ent, true, true, 0);
        hms_box.pack_end(&unit_lbl, false, false, 0);
        ev_box.add(&hms_box);
        timer_custom_row.pack_start(&ev_box, true, true, 0);
        custom_entries.push((ent, hms_box, ev_box));
    }
    let (timer_custom_h, timer_custom_h_box, timer_custom_h_ev) = custom_entries[0].clone();
    let (timer_custom_m, timer_custom_m_box, timer_custom_m_ev) = custom_entries[1].clone();
    let (timer_custom_s, timer_custom_s_box, timer_custom_s_ev) = custom_entries[2].clone();
    timer_ring_page.pack_start(&timer_custom_row, false, false, 0);

    // Horizontal single-row scrollable presets list (scrollbar underneath only when overflowing)
    let timer_presets_scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    ui::style_scroll(&timer_presets_scroll);
    timer_presets_scroll.set_can_focus(false);
    timer_presets_scroll.set_policy(PolicyType::Automatic, PolicyType::Never);
    timer_presets_scroll.set_propagate_natural_width(false);
    timer_presets_scroll.set_propagate_natural_height(true);
    timer_presets_scroll.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);
    let timer_presets_row = GtkBox::new(Orientation::Horizontal, 6);
    timer_presets_row.set_halign(Align::Center);
    timer_presets_row.set_valign(Align::Center);
    timer_presets_scroll.add(&timer_presets_row);
    timer_presets_scroll.connect_scroll_event(|sw, ev| {
        let hadj = sw.hadjustment();
        let max_val = (hadj.upper() - hadj.page_size()).max(0.0);
        if max_val <= 0.5 {
            return glib::Propagation::Proceed;
        }
        let delta = match ev.direction() {
            ScrollDirection::Up | ScrollDirection::Left => -48.0,
            ScrollDirection::Down | ScrollDirection::Right => 48.0,
            ScrollDirection::Smooth => {
                let (dx, dy) = ev.scroll_deltas().unwrap_or((0.0, 0.0));
                if dx.abs() > 1e-4 {
                    dx * 36.0
                } else {
                    dy * 36.0
                }
            }
            _ => 0.0,
        };
        if delta.abs() > 1e-4 {
            hadj.set_value((hadj.value() + delta).clamp(0.0, max_val));
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    timer_ring_page.pack_start(&timer_presets_scroll, false, false, 0);

    let timer_actions = GtkBox::new(Orientation::Horizontal, 8);
    timer_actions.set_halign(Align::Center);
    timer_actions.set_homogeneous(true);
    let timer_start_btn = ui::button("Start", ui::Action::Primary);
    if let Some(lbl) = timer_start_btn.child().and_downcast::<Label>() {
        lbl.set_width_chars(6);
    }

    let timer_reset_btn = ui::button("Reset", ui::Action::Secondary);
    if let Some(lbl) = timer_reset_btn.child().and_downcast::<Label>() {
        lbl.set_width_chars(6);
    }

    timer_actions.pack_start(&timer_start_btn, false, true, 0);
    timer_actions.pack_start(&timer_reset_btn, false, true, 0);
    timer_ring_page.pack_start(&timer_actions, false, false, 0);

    // Timer Preset Editor subpage (One-column H/M/S list + bottom "+ Add preset")
    let timer_edit_page = GtkBox::new(Orientation::Vertical, 8);
    let timer_edit_scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    ui::style_scroll(&timer_edit_scroll);
    timer_edit_scroll.set_can_focus(false);
    timer_edit_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    timer_edit_scroll.set_propagate_natural_width(false);
    timer_edit_scroll.set_vexpand(true);
    let timer_edit_list = GtkBox::new(Orientation::Vertical, 4);
    timer_edit_scroll.add(&timer_edit_list);
    timer_edit_page.pack_start(&timer_edit_scroll, true, true, 0);

    let timer_add_preset_btn = add_row("Add preset");
    timer_edit_page.pack_start(&timer_add_preset_btn, false, false, 0);

    let timer_edit_foot = GtkBox::new(Orientation::Horizontal, 8);
    timer_edit_foot.set_margin_top(4);
    let timer_defaults_btn = ui::button("Defaults", ui::Action::Secondary);
    let timer_done_btn = ui::button("Done", ui::Action::Primary);

    timer_edit_foot.pack_start(&timer_defaults_btn, false, false, 0);
    timer_edit_foot.pack_end(&timer_done_btn, false, false, 0);
    timer_edit_page.pack_end(&timer_edit_foot, false, false, 0);

    timer_stack.add_named(&timer_ring_page, "ring");
    timer_stack.add_named(&timer_edit_page, "edit");
    timer_view.pack_start(&timer_stack, true, true, 0);

    menu_stack.add_named(&timer_view, "timer");

    // ---- 2c. Zones View (List + bottom "+ Add timezone" with search, no scrubber) ----
    let zones_view = GtkBox::new(Orientation::Vertical, 0);
    let zones_head = GtkBox::new(Orientation::Horizontal, 8);
    zones_head
        .style_context()
        .add_class("kanso-cal-menu-header");
    let zones_title = Label::new(Some("Zones"));
    zones_title.style_context().add_class("kanso-heading");
    let zones_count_label = Label::new(Some(""));
    zones_count_label.style_context().add_class("kanso-caption");
    zones_count_label.style_context().add_class("ku-muted");
    zones_head.pack_start(&zones_title, false, false, 0);
    zones_head.pack_end(&zones_count_label, false, false, 0);
    zones_view.pack_start(&zones_head, false, false, 0);

    let zones_scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    ui::style_scroll(&zones_scroll);
    zones_scroll.set_can_focus(false);
    zones_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    zones_scroll.set_propagate_natural_width(false);
    zones_scroll.set_vexpand(true);
    let zones_list_box = GtkBox::new(Orientation::Vertical, 4);
    zones_scroll.add(&zones_list_box);
    zones_view.pack_start(&zones_scroll, true, true, 0);

    menu_stack.add_named(&zones_view, "zones");

    // ---- 3. Integrated Transparent-BG Adaptive Rail ----
    let icon_rail = GtkBox::new(Orientation::Vertical, 8);
    icon_rail.set_size_request(RAIL_WIDTH_PX, -1);
    icon_rail.style_context().add_class("kanso-cal-rail");

    let (rail_plans_btn, rail_plans_label) = make_rail_btn("x-office-calendar-symbolic", "Plans");
    let (rail_timer_btn, rail_timer_label) = make_rail_btn("alarm-symbolic", "Timer");
    let (rail_zones_btn, rail_zones_label) =
        make_rail_btn("preferences-desktop-locale-symbolic", "Zones");

    icon_rail.pack_start(&rail_plans_btn, false, false, 0);
    icon_rail.pack_start(&rail_timer_btn, false, false, 0);
    icon_rail.pack_start(&rail_zones_btn, false, false, 0);

    frame.pack_start(&dock_column, false, false, 0);
    frame.pack_start(&menu_revealer, false, false, 0);
    frame.pack_start(&icon_rail, false, false, 0);

    // Show internal hierarchy once at startup and protect conditionally hidden widgets so
    // `window.show()` never flashes or un-hides them on subsequent opens.
    overlay.show_all();
    clock_sec_label.set_no_show_all(true);
    clock_meridiem_label.set_no_show_all(true);
    footer_week_label.set_no_show_all(true);
    footer_plans_btn.set_no_show_all(true);
    timer_header_status.set_no_show_all(true);

    let initial_timer_secs = config
        .timer_presets
        .iter()
        .map(|p| p.total_seconds())
        .find(|&s| s > 0)
        .unwrap_or(1500);

    let (initial_sched_hour, initial_sched_minute) = next_full_hour(now.hour, now.minute);
    let state = Rc::new(RefCell::new(DaemonState {
        paths,
        taskbar_hints,
        anchor,
        widget_hint,
        config,
        plans,
        zone_catalog,
        locale_names,
        provider,
        backdrop: backdrop.clone(),
        window: window.clone(),
        frame,
        bevel_overlay,
        extrude_anim,
        self_weak: Weak::new(),
        suppress_toggles: Rc::clone(&suppress_toggles),
        _pane_height_group: pane_height_group,
        dock_column,
        dock_top_slot,
        cal_event_box: cal_event_box.clone(),
        menu_revealer: menu_revealer.clone(),
        menu_pane,
        menu_stack,
        menu_fade_tick: None,
        menu_fade_watchdog: None,
        cal_fade_tick: None,
        cal_fade_watchdog: None,
        icon_rail,
        rail_plans_btn: rail_plans_btn.clone(),
        rail_plans_label,
        rail_timer_btn: rail_timer_btn.clone(),
        rail_timer_label,
        rail_zones_btn: rail_zones_btn.clone(),
        rail_zones_label,
        active_panel: None,
        last_panel: RailPanel::Plans,
        today: now.date,
        view_year: now.date.year,
        view_month: now.date.month,
        selected_date: now.date,
        clock_hm_label,
        clock_sec_label,
        clock_meridiem_label,
        #[cfg(test)]
        date_sub_btn: date_sub_btn.clone(),
        date_sub_label,
        month_pill_btn: month_pill_btn.clone(),
        month_pill_label,
        year_pill_btn: year_pill_btn.clone(),
        year_pill_label,
        today_revealer,
        #[cfg(test)]
        today_btn: today_btn.clone(),
        prev_btn: prev_btn.clone(),
        next_btn: next_btn.clone(),
        calendar_canvas: calendar_canvas.clone(),
        footer_week_label,
        footer_rel_label,
        footer_plans_btn: footer_plans_btn.clone(),
        footer_plans_label,
        plans_date_label,
        #[cfg(test)]
        plans_scroll,
        plans_list_box,
        plans_entry: plans_entry.clone(),
        plans_add_btn: plans_add_btn.clone(),
        time_pill_btn: time_pill_btn.clone(),
        time_popover_revealer: time_popover_revealer.clone(),
        time_popover_box: time_popover_box.clone(),
        composer_mode_seg: composer_mode_seg.clone(),
        composer_h_entry: composer_h_entry.clone(),
        composer_m_entry: composer_m_entry.clone(),
        composer_dur_entry: composer_dur_entry.clone(),
        suppress_composer_hms: Rc::clone(&suppress_composer_hms),
        composer_mode: ComposerMode::Todo,
        composer_mode_manual: false,
        composer_time_overridden: false,
        composer_hour: initial_sched_hour,
        composer_minute: initial_sched_minute,
        composer_duration_min: 0,
        last_caught_token: None,
        time_popover_open: false,
        suppress_entry_signal: false,
        _popover_dismiss_gesture: popover_dismiss_gesture.clone(),
        timer_header_title,
        timer_header_status,
        timer_gear_toggle: timer_gear_toggle.clone(),
        timer_stack,
        timer_ring_area: timer_ring_area.clone(),
        timer_ring_hover_seg: Rc::clone(&timer_ring_hover_seg),
        timer_custom_row,
        timer_custom_h: timer_custom_h.clone(),
        timer_custom_m: timer_custom_m.clone(),
        timer_custom_s: timer_custom_s.clone(),
        suppress_custom_hms: Rc::clone(&suppress_custom_hms),
        #[cfg(test)]
        timer_presets_scroll,
        timer_presets_row,
        timer_preset_chips: RefCell::new(Vec::new()),
        timer_start_btn: timer_start_btn.clone(),
        timer_reset_btn: timer_reset_btn.clone(),
        timer_edit_scroll: timer_edit_scroll.clone(),
        timer_edit_list: timer_edit_list.clone(),
        timer_add_preset_btn: timer_add_preset_btn.clone(),
        timer_editing: false,
        timer_total_secs: initial_timer_secs,
        timer_remaining_secs: initial_timer_secs,
        timer_running: false,
        timer_deadline: None,
        timer_tick_source: None,
        timer_pulse_phase: 0.0,
        zones_count_label,
        zones_scroll,
        zones_list_box,
        zone_search_open: false,
        zone_search_query: String::new(),
        zone_search_entry: None,
        zone_empty_clear_btn: None,
        zones_add_btn: None,
        zones_results_list: None,
        last_zones_minute: None,
        visible: false,
        plans_list_dirty: Cell::new(true),
        timer_presets_dirty: Cell::new(true),
        zones_list_dirty: Cell::new(true),
        calendar_plans_dirty: Cell::new(true),
        last_output: None,
        last_published_state: None,
        last_backdrop_input_shape: None,
        last_self_config_write: None,
        reload_timer: None,
        _monitors: Vec::new(),
    }));
    state.borrow_mut().self_weak = Rc::downgrade(&state);

    // Wire CalendarCanvas callbacks to DaemonState
    {
        let st_hdr = Rc::downgrade(&state);
        let st_sel = Rc::downgrade(&state);
        calendar_canvas.set_callbacks(
            move |year, month, zoom| {
                if let Some(rc) = st_hdr.upgrade() {
                    if let Ok(mut s) = rc.try_borrow_mut() {
                        s.on_canvas_header_changed(year, month, zoom);
                    }
                }
            },
            move |date, open_plans| {
                if let Some(rc) = st_sel.upgrade() {
                    if let Ok(mut s) = rc.try_borrow_mut() {
                        s.select_date_and_follow(date, open_plans);
                    }
                }
            },
        );
    }

    // Initial render of internal views
    {
        let mut st = state.borrow_mut();
        st.apply_rail_orientation();
        st.refresh_clock_labels();
        st.sync_calendar_ui();
        st.rebuild_plans_list();
        st.sync_plans_add_sensitivity();
        st.sync_time_pill_label();
        st.sync_time_popover_controls();
        st.rebuild_timer_presets_ui();
        st.rebuild_zones_list();
    }

    // ---- Signal Wiring ----
    // Backdrop click dismisses
    {
        let st = Rc::clone(&state);
        backdrop.connect_button_press_event(move |_, _| {
            st.borrow_mut().hide();
            glib::Propagation::Stop
        });
    }

    // Keyboard navigation & layered Escape dismissal
    {
        let st = Rc::clone(&state);
        window.connect_key_press_event(move |win, ev| {
            use gtk::gdk::keys::constants as keys;
            let key = ev.keyval();
            if key == keys::Escape {
                let clear_zone_entry = {
                    let s = st.borrow();
                    if !s.time_popover_open && s.zone_search_open && !s.zone_search_query.is_empty()
                    {
                        s.zone_search_entry.clone()
                    } else {
                        None
                    }
                };
                if let Some(entry) = clear_zone_entry {
                    let had_kb = win.gets_focus_visible();
                    entry.set_text("");
                    entry.grab_focus();
                    if had_kb {
                        win.set_focus_visible(true);
                    }
                    return glib::Propagation::Stop;
                }

                let mut s = st.borrow_mut();
                let had_kb = win.gets_focus_visible();
                if s.time_popover_open {
                    s.time_popover_open = false;
                    s.time_popover_revealer.set_reveal_child(false);
                    s.time_pill_btn.grab_focus();
                    if had_kb {
                        win.set_focus_visible(true);
                    }
                } else if s.zone_search_open {
                    s.close_zone_search(true);
                    if had_kb {
                        win.set_focus_visible(true);
                    }
                } else if s.timer_editing {
                    s.timer_editing = false;
                    s.config.prune_empty_timer_presets();
                    s.save_config();
                    s.rebuild_timer_presets_ui();
                    s.timer_gear_toggle.button().grab_focus();
                    if had_kb {
                        win.set_focus_visible(true);
                    }
                } else if s.calendar_canvas.zoom() != CalendarZoom::Days {
                    let prev_zoom = s.calendar_canvas.zoom();
                    let focus_was_canvas = win.focused_widget().as_ref()
                        == Some(s.calendar_canvas.widget().upcast_ref());
                    s.calendar_canvas.set_zoom(CalendarZoom::Days, true);
                    s.refresh_calendar_header_and_footer();
                    if focus_was_canvas {
                        s.calendar_canvas.widget().grab_focus();
                    } else if prev_zoom == CalendarZoom::Months {
                        s.month_pill_btn.grab_focus();
                    } else {
                        s.year_pill_btn.grab_focus();
                    }
                    if had_kb {
                        win.set_focus_visible(true);
                    }
                } else if let Some(panel) = s.active_panel {
                    s.set_active_panel(None);
                    let opener = match panel {
                        RailPanel::Plans => &s.rail_plans_btn,
                        RailPanel::Timer => &s.rail_timer_btn,
                        RailPanel::Zones => &s.rail_zones_btn,
                    };
                    opener.grab_focus();
                    if had_kb {
                        win.set_focus_visible(true);
                    }
                } else {
                    s.hide();
                }
                return glib::Propagation::Stop;
            }

            let focused = win.focused_widget();
            if matches!(key, keys::Return | keys::KP_Enter) {
                if let Some(check) = focused
                    .as_ref()
                    .and_then(|w| w.downcast_ref::<gtk::CheckButton>())
                {
                    check.set_active(!check.is_active());
                    return glib::Propagation::Stop;
                }
            }

            // Scope calendar shortcuts so focused buttons, segmented controls, checkboxes,
            // list rows and entries keep native keyboard navigation and activation.
            let cal_widget = st.borrow().calendar_canvas.widget();
            let calendar_owns_shortcuts =
                focused.is_none() || focused.as_ref() == Some(cal_widget.upcast_ref::<Widget>());
            if !calendar_owns_shortcuts {
                return glib::Propagation::Proceed;
            }

            let mods = ev.state() & gtk::accelerator_get_default_mod_mask();
            if !mods.is_empty() {
                return glib::Propagation::Proceed;
            }

            let rtl = win.direction() == gtk::TextDirection::Rtl;
            let horiz_dir: i32 = if rtl { -1 } else { 1 };

            let mut s = st.borrow_mut();
            let zoom = s.calendar_canvas.zoom();
            let handled = match key {
                keys::Left | keys::KP_Left => {
                    if zoom == CalendarZoom::Days {
                        let next = s.selected_date.add_days(i64::from(-horiz_dir));
                        s.select_date_and_follow(next, false);
                    } else {
                        s.calendar_canvas.step_picker_selection(-horiz_dir);
                    }
                    true
                }
                keys::Right | keys::KP_Right => {
                    if zoom == CalendarZoom::Days {
                        let next = s.selected_date.add_days(i64::from(horiz_dir));
                        s.select_date_and_follow(next, false);
                    } else {
                        s.calendar_canvas.step_picker_selection(horiz_dir);
                    }
                    true
                }
                keys::Up | keys::KP_Up => {
                    if zoom == CalendarZoom::Days {
                        let next = s.selected_date.add_days(-7);
                        s.select_date_and_follow(next, false);
                    } else {
                        s.calendar_canvas.step_picker_selection(-4);
                    }
                    true
                }
                keys::Down | keys::KP_Down => {
                    if zoom == CalendarZoom::Days {
                        let next = s.selected_date.add_days(7);
                        s.select_date_and_follow(next, false);
                    } else {
                        s.calendar_canvas.step_picker_selection(4);
                    }
                    true
                }
                keys::Page_Up | keys::KP_Page_Up => {
                    s.calendar_canvas.step_page(-1);
                    let (y, m) = s.calendar_canvas.view_ym();
                    s.view_year = y;
                    s.view_month = m;
                    s.refresh_calendar_header_and_footer();
                    true
                }
                keys::Page_Down | keys::KP_Page_Down => {
                    s.calendar_canvas.step_page(1);
                    let (y, m) = s.calendar_canvas.view_ym();
                    s.view_year = y;
                    s.view_month = m;
                    s.refresh_calendar_header_and_footer();
                    true
                }
                keys::Home | keys::KP_Home | keys::t | keys::T => {
                    s.jump_to_today();
                    true
                }
                keys::Return | keys::KP_Enter => {
                    if zoom == CalendarZoom::Days {
                        s.open_plans_for_selected_date();
                    } else {
                        s.calendar_canvas.confirm_picker_selection();
                    }
                    true
                }
                _ => false,
            };
            if handled {
                if !matches!(key, keys::Return | keys::KP_Enter) {
                    if focused.is_none() {
                        cal_widget.grab_focus();
                    }
                    win.set_focus_visible(true);
                    cal_widget.queue_draw();
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }

    // Live seam cutout + anchor clamp + backdrop cutout sync as Revealer slides open/closed!
    {
        let st = Rc::clone(&state);
        window.connect_size_allocate(move |_, alloc| {
            let sz = (alloc.width(), alloc.height());
            if let Ok(mut s) = st.try_borrow_mut() {
                if s.visible {
                    s.apply_anchor_for_size(sz.0, sz.1, false);
                    s.publish_extruded_state(true, Some(sz));
                    let revealer_sliding =
                        s.menu_revealer.reveals_child() != s.menu_revealer.is_child_revealed();
                    if !revealer_sliding {
                        s.update_backdrop_input_region(false);
                    }
                }
            } else {
                let st_idle = Rc::clone(&st);
                glib::idle_add_local_once(move || {
                    if let Ok(mut s) = st_idle.try_borrow_mut() {
                        if s.visible {
                            s.apply_anchor_for_size(sz.0, sz.1, false);
                            s.publish_extruded_state(true, Some(sz));
                            let revealer_sliding = s.menu_revealer.reveals_child()
                                != s.menu_revealer.is_child_revealed();
                            if !revealer_sliding {
                                s.update_backdrop_input_region(false);
                            }
                        }
                    }
                });
            }
        });
    }

    {
        let st = Rc::clone(&state);
        backdrop.connect_size_allocate(move |backdrop_win, alloc| {
            let bw = alloc.width();
            let bh = alloc.height();
            let update = move |s: &mut DaemonState| {
                let revealer_sliding =
                    s.menu_revealer.reveals_child() != s.menu_revealer.is_child_revealed();
                let same_backdrop = s
                    .last_backdrop_input_shape
                    .is_some_and(|(lw, lh, _)| lw == bw && lh == bh);
                if !(revealer_sliding && same_backdrop) {
                    s.update_backdrop_input_region(false);
                }
            };
            let _ = backdrop_win;
            if let Ok(mut s) = st.try_borrow_mut() {
                update(&mut s);
            } else {
                let st_idle = Rc::clone(&st);
                glib::idle_add_local_once(move || {
                    if let Ok(mut s) = st_idle.try_borrow_mut() {
                        update(&mut s);
                    }
                });
            }
        });
    }

    // Mouse-wheel & continuous trackpad scrolling across Days / Months / Years
    {
        let st = Rc::clone(&state);
        cal_event_box.connect_scroll_event(move |_, ev| {
            let canvas = st.borrow().calendar_canvas.clone();
            if canvas.handle_scroll_event(ev) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }

    // Direct Month & Year picker buttons, Today jump, vertical ▲/▼ chevrons & footer Plans action
    {
        let st = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_toggles);
        month_pill_btn.connect_clicked(move |_| {
            if suppress.get() {
                return;
            }
            let canvas = st.borrow().calendar_canvas.clone();
            let target = if canvas.zoom() == CalendarZoom::Months {
                CalendarZoom::Days
            } else {
                CalendarZoom::Months
            };
            canvas.set_zoom(target, true);
        });
    }
    {
        let st = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_toggles);
        year_pill_btn.connect_clicked(move |_| {
            if suppress.get() {
                return;
            }
            let canvas = st.borrow().calendar_canvas.clone();
            let target = if canvas.zoom() == CalendarZoom::Years {
                CalendarZoom::Days
            } else {
                CalendarZoom::Years
            };
            canvas.set_zoom(target, true);
        });
    }
    {
        let st = Rc::clone(&state);
        today_btn.connect_clicked(move |_| {
            st.borrow_mut().jump_to_today();
        });
    }
    {
        let st = Rc::clone(&state);
        date_sub_btn.connect_clicked(move |_| {
            st.borrow_mut().jump_to_today();
        });
    }
    {
        let st = Rc::clone(&state);
        prev_btn.connect_clicked(move |_| {
            let canvas = st.borrow().calendar_canvas.clone();
            canvas.step_page(-1);
        });
    }
    {
        let st = Rc::clone(&state);
        next_btn.connect_clicked(move |_| {
            let canvas = st.borrow().calendar_canvas.clone();
            canvas.step_page(1);
        });
    }
    {
        let st = Rc::clone(&state);
        footer_plans_btn.connect_clicked(move |_| {
            st.borrow_mut().open_plans_for_selected_date();
        });
    }

    // Rail icon toggle buttons + subtle status dots
    for (btn, panel) in [
        (&rail_plans_btn, RailPanel::Plans),
        (&rail_timer_btn, RailPanel::Timer),
        (&rail_zones_btn, RailPanel::Zones),
    ] {
        let st = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_toggles);
        btn.connect_toggled(move |b| {
            if suppress.get() {
                return;
            }
            let mut s = st.borrow_mut();
            let next = if b.is_active() { Some(panel) } else { None };
            s.set_active_panel(next);
        });
    }
    // Draw rail status dots AFTER GTK's default button draw so they render cleanly above
    // hover and `:checked` backgrounds (pulsing smoothly on Timer while running when motion is on).
    {
        let st = Rc::clone(&state);
        rail_plans_btn.connect_local("draw", true, move |values| {
            if let (Some(btn), Some(cr)) = (
                values.first().and_then(|v| v.get::<Widget>().ok()),
                values.get(1).and_then(|v| v.get::<Context>().ok()),
            ) {
                if let Ok(s) = st.try_borrow() {
                    let show_dot = s.active_panel != Some(RailPanel::Plans)
                        && s.plans.active_count_for(s.today) > 0;
                    draw_rail_dot(&btn, &cr, show_dot, 0.95, s.anchor.rail_placement());
                }
            }
            Some(false.to_value())
        });
    }
    {
        let st = Rc::clone(&state);
        rail_timer_btn.connect_local("draw", true, move |values| {
            if let (Some(btn), Some(cr)) = (
                values.first().and_then(|v| v.get::<Widget>().ok()),
                values.get(1).and_then(|v| v.get::<Context>().ok()),
            ) {
                if let Ok(s) = st.try_borrow() {
                    let pulse = if animations_enabled() {
                        0.65 + 0.35 * s.timer_pulse_phase.sin()
                    } else {
                        1.0
                    };
                    draw_rail_dot(&btn, &cr, s.timer_running, pulse, s.anchor.rail_placement());
                }
            }
            Some(false.to_value())
        });
    }

    // Click outside the Plans time popover (anywhere else in the flyout window) dismisses it.
    {
        let st = Rc::clone(&state);
        popover_dismiss_gesture.connect_pressed(move |_, _, x, y| {
            if let Ok(mut s) = st.try_borrow_mut() {
                if !s.time_popover_open {
                    return;
                }
                let in_pop = widget_contains_window_point(&s.time_popover_box, &s.window, x, y);
                let in_pill = widget_contains_window_point(&s.time_pill_btn, &s.window, x, y);
                if !in_pop && !in_pill {
                    s.time_popover_open = false;
                    s.time_popover_revealer.set_reveal_child(false);
                }
            }
        });
    }

    // Restore Calendar back above the horizontal selector once the slide-out retracts cleanly.
    {
        let st = Rc::clone(&state);
        menu_revealer.connect_child_revealed_notify(move |rev| {
            if let Ok(mut s) = st.try_borrow_mut() {
                if !rev.is_child_revealed() && s.active_panel.is_none() {
                    s.cancel_menu_fade(true);
                    if s.anchor.rail_placement().is_horizontal() {
                        let returning_cal = s.cal_event_box.parent().as_ref()
                            != Some(s.dock_top_slot.upcast_ref::<Widget>());
                        s.apply_rail_orientation();
                        if returning_cal {
                            s.start_cal_fade_in();
                        }
                    }
                }
                if s.visible {
                    s.update_backdrop_input_region(false);
                }
            }
        });
    }

    // Plans composer & smart time catching
    {
        let st = Rc::clone(&state);
        plans_entry.connect_changed(move |_| {
            if let Ok(mut s) = st.try_borrow_mut() {
                s.on_plans_entry_changed();
            }
        });
    }
    {
        let st = Rc::clone(&state);
        plans_entry.connect_activate(move |_| {
            st.borrow_mut().submit_plan();
        });
    }
    {
        let st = Rc::clone(&state);
        plans_add_btn.connect_clicked(move |_| {
            st.borrow_mut().submit_plan();
        });
    }
    {
        let st = Rc::clone(&state);
        composer_mode_seg.connect_changed(move |index| {
            if let Ok(mut s) = st.try_borrow_mut() {
                if index == 1 {
                    if s.composer_mode == ComposerMode::Todo {
                        let now = LocalDateTime::now();
                        let (nh, nm) = next_full_hour(now.hour, now.minute);
                        s.composer_hour = nh;
                        s.composer_minute = nm;
                    }
                    s.composer_mode = ComposerMode::Scheduled;
                    s.composer_mode_manual = true;
                    s.composer_time_overridden = true;
                    s.reapply_entry_time_highlight();
                } else {
                    s.composer_mode = ComposerMode::Todo;
                    s.composer_mode_manual = true;
                    s.plans_entry.set_attributes(&AttrList::new());
                }
                s.sync_time_pill_label();
                s.sync_time_popover_entries_force();
                s.sync_time_popover_controls();
            }
        });
    }
    for (ent, is_hour, max_v) in [
        (&composer_h_entry, true, 23u8),
        (&composer_m_entry, false, 59u8),
    ] {
        let st = Rc::clone(&state);
        let guard = Rc::clone(&suppress_composer_hms);
        ent.connect_changed(move |e| {
            if guard.get() {
                return;
            }
            let parsed = sanitize_two_digit_entry(e, max_v, &guard);
            if let Ok(mut s) = st.try_borrow_mut() {
                if let Some(v) = parsed {
                    let was_todo = s.composer_mode == ComposerMode::Todo;
                    if is_hour {
                        s.composer_hour = v;
                        if was_todo {
                            s.composer_minute = 0;
                        }
                    } else {
                        if was_todo {
                            s.composer_hour = LocalDateTime::now().hour;
                        }
                        s.composer_minute = v;
                    }
                    // Typing a time automatically flips the tab from To-do to Scheduled.
                    s.composer_mode = ComposerMode::Scheduled;
                    s.composer_mode_manual = true;
                    s.composer_time_overridden = true;
                    s.reapply_entry_time_highlight();
                    s.sync_time_pill_label();
                    s.sync_time_popover_controls();
                } else if s.composer_mode == ComposerMode::Scheduled {
                    if is_hour {
                        s.composer_hour = 0;
                    } else {
                        s.composer_minute = 0;
                    }
                    s.composer_time_overridden = true;
                    s.reapply_entry_time_highlight();
                    s.sync_time_pill_label();
                    s.sync_time_popover_controls();
                }
            }
        });
        let st_scroll = Rc::clone(&state);
        let scroll_acc = Rc::new(Cell::new(0.0_f64));
        ent.connect_scroll_event(move |_, ev| {
            let step = scroll_step_from_event(ev, &scroll_acc);
            if step != 0 {
                if let Ok(mut s) = st_scroll.try_borrow_mut() {
                    if s.composer_mode == ComposerMode::Todo {
                        let now = LocalDateTime::now();
                        s.composer_hour = now.hour;
                        s.composer_minute = if is_hour { 0 } else { now.minute };
                    }
                    if is_hour {
                        s.composer_hour = (i32::from(s.composer_hour) + step).rem_euclid(24) as u8;
                    } else {
                        let next_m = if step > 0 {
                            ((i32::from(s.composer_minute) / 5 + 1) * 5).rem_euclid(60)
                        } else {
                            let cur = i32::from(s.composer_minute);
                            if cur % 5 == 0 {
                                (cur - 5).rem_euclid(60)
                            } else {
                                (cur / 5) * 5
                            }
                        };
                        s.composer_minute = next_m as u8;
                    }
                    s.composer_mode = ComposerMode::Scheduled;
                    s.composer_mode_manual = true;
                    s.composer_time_overridden = true;
                    s.reapply_entry_time_highlight();
                    s.sync_time_pill_label();
                    s.sync_time_popover_entries_force();
                    s.sync_time_popover_controls();
                }
            }
            glib::Propagation::Stop
        });
        let st_out = Rc::clone(&state);
        let guard_out = Rc::clone(&suppress_composer_hms);
        ent.connect_focus_out_event(move |e, _| {
            if let Ok(s) = st_out.try_borrow() {
                guard_out.set(true);
                if s.composer_mode == ComposerMode::Scheduled {
                    let v = if is_hour {
                        s.composer_hour
                    } else {
                        s.composer_minute
                    };
                    e.set_text(&format!("{v:02}"));
                } else {
                    e.set_text("");
                }
                guard_out.set(false);
            }
            glib::Propagation::Proceed
        });
        let st_act = Rc::clone(&state);
        ent.connect_activate(move |_| {
            let mut s = st_act.borrow_mut();
            s.time_popover_open = false;
            s.time_popover_revealer.set_reveal_child(false);
            s.plans_entry.grab_focus();
        });
    }
    // Compact duration input + scroll wheel stepping
    {
        let st = Rc::clone(&state);
        let guard = Rc::clone(&suppress_composer_hms);
        composer_dur_entry.connect_changed(move |e| {
            if guard.get() {
                return;
            }
            let dur = sanitize_three_digit_entry(e, MAX_EVENT_DURATION_MIN, &guard).unwrap_or(0);
            if let Ok(mut s) = st.try_borrow_mut() {
                s.composer_duration_min = dur;
                if dur > 0 {
                    if s.composer_mode == ComposerMode::Todo {
                        let now = LocalDateTime::now();
                        let (nh, nm) = next_full_hour(now.hour, now.minute);
                        s.composer_hour = nh;
                        s.composer_minute = nm;
                    }
                    s.composer_mode = ComposerMode::Scheduled;
                    s.composer_mode_manual = true;
                    s.composer_time_overridden = true;
                    s.reapply_entry_time_highlight();
                }
                s.sync_time_pill_label();
                s.sync_time_popover_controls();
            }
        });
        let hb_in = composer_dur_box.clone();
        composer_dur_entry.connect_focus_in_event(move |_, _| {
            hb_in.style_context().add_class("focused");
            glib::Propagation::Proceed
        });
        let hb_out = composer_dur_box.clone();
        let st_out = Rc::clone(&state);
        let guard_out = Rc::clone(&suppress_composer_hms);
        composer_dur_entry.connect_focus_out_event(move |e, _| {
            hb_out.style_context().remove_class("focused");
            if let Ok(s) = st_out.try_borrow() {
                guard_out.set(true);
                if s.composer_duration_min > 0 {
                    e.set_text(&s.composer_duration_min.to_string());
                } else {
                    e.set_text("");
                }
                guard_out.set(false);
            }
            glib::Propagation::Proceed
        });
        let st_act = Rc::clone(&state);
        composer_dur_entry.connect_activate(move |_| {
            let mut s = st_act.borrow_mut();
            s.time_popover_open = false;
            s.time_popover_revealer.set_reveal_child(false);
            s.plans_entry.grab_focus();
        });
        let dur_acc = Rc::new(Cell::new(0.0_f64));
        for scroll_target in [
            composer_dur_entry.upcast_ref::<Widget>(),
            composer_dur_ev.upcast_ref::<Widget>(),
        ] {
            let st_s = Rc::clone(&state);
            let acc_s = Rc::clone(&dur_acc);
            scroll_target.connect_scroll_event(move |_, ev| {
                let step = scroll_step_from_event(ev, &acc_s);
                if step != 0 {
                    if let Ok(mut s) = st_s.try_borrow_mut() {
                        s.composer_duration_min =
                            step_duration_minutes(s.composer_duration_min, step);
                        if s.composer_duration_min > 0 {
                            if s.composer_mode == ComposerMode::Todo {
                                let now = LocalDateTime::now();
                                let (nh, nm) = next_full_hour(now.hour, now.minute);
                                s.composer_hour = nh;
                                s.composer_minute = nm;
                            }
                            s.composer_mode = ComposerMode::Scheduled;
                            s.composer_mode_manual = true;
                            s.composer_time_overridden = true;
                            s.reapply_entry_time_highlight();
                        }
                        s.sync_time_pill_label();
                        s.sync_time_popover_entries_force();
                        s.sync_time_popover_controls();
                    }
                }
                glib::Propagation::Stop
            });
        }
    }
    {
        let st = Rc::clone(&state);
        time_pill_btn.connect_clicked(move |_| {
            let focus_h = {
                let mut s = st.borrow_mut();
                s.time_popover_open = !s.time_popover_open;
                if s.time_popover_open {
                    s.sync_time_popover_entries_force();
                    s.sync_time_popover_controls();
                    s.time_popover_revealer.set_reveal_child(true);
                    Some(s.composer_h_entry.clone())
                } else {
                    s.time_popover_revealer.set_reveal_child(false);
                    if s.active_panel == Some(RailPanel::Plans) {
                        s.plans_entry.grab_focus();
                    }
                    None
                }
            };
            if let Some(h_ent) = focus_h {
                glib::idle_add_local_once(move || {
                    if h_ent.is_mapped() {
                        h_ent.grab_focus();
                        h_ent.select_region(0, -1);
                    }
                });
            }
        });
    }

    // Timer inline custom H/M/S inputs + scroll wheel stepping (inactive while running)
    for (ent, hms_box, ev_box, max_v, unit, step_secs) in [
        (
            &timer_custom_h,
            &timer_custom_h_box,
            &timer_custom_h_ev,
            23u8,
            'h',
            3600i64,
        ),
        (
            &timer_custom_m,
            &timer_custom_m_box,
            &timer_custom_m_ev,
            99u8,
            'm',
            60i64,
        ),
        (
            &timer_custom_s,
            &timer_custom_s_box,
            &timer_custom_s_ev,
            99u8,
            's',
            1i64,
        ),
    ] {
        let st_chg = Rc::clone(&state);
        let guard_chg = Rc::clone(&suppress_custom_hms);
        ent.connect_changed(move |e| {
            if guard_chg.get() {
                return;
            }
            let _ = sanitize_two_digit_entry(e, max_v, &guard_chg);
            if let Ok(mut s) = st_chg.try_borrow_mut() {
                s.apply_custom_timer_hms();
            }
        });
        let hb_in = hms_box.clone();
        ent.connect_focus_in_event(move |_, _| {
            hb_in.style_context().add_class("focused");
            glib::Propagation::Proceed
        });
        let hb_out = hms_box.clone();
        let st_out = Rc::clone(&state);
        let guard_out = Rc::clone(&suppress_custom_hms);
        ent.connect_focus_out_event(move |e, _| {
            hb_out.style_context().remove_class("focused");
            if let Ok(s) = st_out.try_borrow() {
                let v = match unit {
                    'h' => (s.timer_total_secs / 3600).min(23),
                    'm' => (s.timer_total_secs % 3600) / 60,
                    _ => s.timer_total_secs % 60,
                };
                guard_out.set(true);
                e.set_text(&format!("{v:02}"));
                guard_out.set(false);
            }
            glib::Propagation::Proceed
        });
        let st_act = Rc::clone(&state);
        ent.connect_activate(move |_| {
            let mut s = st_act.borrow_mut();
            if !s.timer_running && s.timer_total_secs > 0 {
                s.start_timer_tick();
                s.sync_timer_controls();
                s.timer_ring_area.queue_draw();
                s.sync_rail_buttons();
            }
        });
        let acc = Rc::new(Cell::new(0.0_f64));
        for scroll_target in [ent.upcast_ref::<Widget>(), ev_box.upcast_ref::<Widget>()] {
            let st_s = Rc::clone(&state);
            let acc_s = Rc::clone(&acc);
            scroll_target.connect_scroll_event(move |_, ev| {
                let step = scroll_step_from_event(ev, &acc_s);
                if step != 0 {
                    if let Ok(mut s) = st_s.try_borrow_mut() {
                        s.adjust_timer_by_secs(i64::from(step) * step_secs);
                    }
                }
                glib::Propagation::Stop
            });
        }
    }

    // Timer ring hover segment tracking & scroll wheel adjustment (inactive while running)
    {
        let st = Rc::clone(&state);
        let hover_seg = Rc::clone(&timer_ring_hover_seg);
        timer_ring_area.connect_motion_notify_event(move |area, ev| {
            let next = if st.try_borrow().is_ok_and(|s| !s.timer_running) {
                let (x, _) = ev.position();
                Some(timer_ring_segment_at_x(
                    x,
                    f64::from(area.allocated_width()),
                ))
            } else {
                None
            };
            if hover_seg.get() != next {
                hover_seg.set(next);
                area.queue_draw();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let hover_seg = Rc::clone(&timer_ring_hover_seg);
        timer_ring_area.connect_leave_notify_event(move |area, _| {
            if hover_seg.replace(None).is_some() {
                area.queue_draw();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let st = Rc::clone(&state);
        let ring_acc = Rc::new(Cell::new(0.0_f64));
        timer_ring_area.connect_scroll_event(move |area, ev| {
            let step = scroll_step_from_event(ev, &ring_acc);
            if step != 0 {
                let (x, _) = ev.position();
                let seg = timer_ring_segment_at_x(x, f64::from(area.allocated_width()));
                let unit_secs = match seg {
                    0 => 3600i64,
                    2 => 1i64,
                    _ => 60i64,
                };
                if let Ok(mut s) = st.try_borrow_mut() {
                    s.adjust_timer_by_secs(i64::from(step) * unit_secs);
                }
            }
            glib::Propagation::Stop
        });
    }

    // Timer Cairo progress ring draw (always displays HH:MM:SS)
    {
        let st = Rc::clone(&state);
        timer_ring_area.connect_draw(move |area, cr| {
            let Ok(s) = st.try_borrow() else {
                return glib::Propagation::Proceed;
            };
            let w = f64::from(area.allocated_width());
            let h = f64::from(area.allocated_height());
            let cx = w / 2.0;
            let cy = h / 2.0;
            let radius = (w.min(h) / 2.0) - 8.0;

            let ctx = area.style_context();
            let border = ctx
                .lookup_color("kanso_border")
                .unwrap_or_else(|| RGBA::new(1.0, 1.0, 1.0, 0.14));
            let accent = lookup_accent_rgba(area);

            // Track circle
            cr.set_line_width(4.0);
            cr.set_source_rgba(
                border.red(),
                border.green(),
                border.blue(),
                border.alpha().max(0.16),
            );
            cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
            let _ = cr.stroke();

            // Smooth sub-second progress arc while running
            let frac = if s.timer_total_secs > 0 {
                if s.timer_running {
                    let rem_secs = s
                        .timer_deadline
                        .map_or(f64::from(s.timer_remaining_secs), |dl| {
                            dl.saturating_duration_since(Instant::now()).as_secs_f64()
                        });
                    rem_secs / f64::from(s.timer_total_secs)
                } else {
                    f64::from(s.timer_remaining_secs) / f64::from(s.timer_total_secs)
                }
            } else {
                0.0
            };
            if frac > 0.001 {
                cr.set_line_cap(LineCap::Round);
                cr.set_source_rgba(accent.red(), accent.green(), accent.blue(), 1.0);
                cr.arc(
                    cx,
                    cy,
                    radius,
                    -PI / 2.0,
                    -PI / 2.0 + 2.0 * PI * frac.clamp(0.0, 1.0),
                );
                let _ = cr.stroke();
            }

            // Centered monospace HH:MM:SS digits rendered via Pango
            let digits = format_countdown_hms(s.timer_remaining_secs);
            let layout = area.create_pango_layout(Some(&digits));
            let mut desc = ctx.font(StateFlags::NORMAL);
            desc.set_family("monospace");
            let base_sz = if desc.size() > 0 {
                f64::from(desc.size())
            } else {
                13.0 * f64::from(PANGO_SCALE)
            };
            let scaled_sz = (base_sz * 1.46).round() as i32;
            if desc.is_size_absolute() {
                desc.set_absolute_size(f64::from(scaled_sz));
            } else {
                desc.set_size(scaled_sz);
            }
            layout.set_font_description(Some(&desc));
            let attrs = AttrList::new();
            attrs.insert(AttrFontFeatures::new("tnum"));
            if !s.timer_running {
                if let Some(seg) = s.timer_ring_hover_seg.get() {
                    let (start, end) = match seg {
                        0 => (0u32, 2u32),
                        1 => (3u32, 5u32),
                        _ => (6u32, 8u32),
                    };
                    let hi = lookup_accent_text_rgba(area);
                    let mut col = AttrColor::new_foreground(
                        rgba_to_pango_u16(hi.red()),
                        rgba_to_pango_u16(hi.green()),
                        rgba_to_pango_u16(hi.blue()),
                    );
                    col.set_start_index(start);
                    col.set_end_index(end);
                    attrs.insert(col);
                }
            }
            layout.set_attributes(Some(&attrs));
            let (tw, th) = layout.pixel_size();
            gtk::render_layout(
                &ctx,
                cr,
                cx - f64::from(tw) / 2.0,
                cy - f64::from(th) / 2.0,
                &layout,
            );
            glib::Propagation::Stop
        });
    }

    // Timer controls & preset editor buttons
    {
        let st = Rc::clone(&state);
        timer_start_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            if s.timer_running {
                s.stop_timer_tick();
            } else if s.timer_total_secs > 0 {
                s.start_timer_tick();
            }
            s.sync_timer_controls();
            s.timer_ring_area.queue_draw();
            s.sync_rail_buttons();
        });
    }
    {
        let st = Rc::clone(&state);
        timer_reset_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.stop_timer_tick();
            s.timer_remaining_secs = s.timer_total_secs;
            s.sync_timer_controls();
            s.timer_ring_area.queue_draw();
            s.sync_rail_buttons();
        });
    }
    {
        let st = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_toggles);
        timer_gear_toggle.connect_toggled(move |active| {
            if suppress.get() {
                return;
            }
            let mut s = st.borrow_mut();
            if s.timer_editing == active {
                return;
            }
            s.timer_editing = active;
            if !s.timer_editing {
                s.config.prune_empty_timer_presets();
                s.save_config();
            }
            s.rebuild_timer_presets_ui();
        });
    }
    {
        let st = Rc::clone(&state);
        timer_done_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            let had_kb = s.window.gets_focus_visible();
            s.timer_editing = false;
            s.config.prune_empty_timer_presets();
            s.save_config();
            s.rebuild_timer_presets_ui();
            s.timer_gear_toggle.button().grab_focus();
            if had_kb {
                s.window.set_focus_visible(true);
            }
        });
    }
    {
        let st = Rc::clone(&state);
        timer_add_preset_btn.connect_clicked(move |_| {
            let (scroll, list) = {
                let mut s = st.borrow_mut();
                s.config.timer_presets.push(TimerPreset::zero());
                s.rebuild_timer_presets_ui();
                (s.timer_edit_scroll.clone(), s.timer_edit_list.clone())
            };
            glib::idle_add_local_once(move || {
                let vadj = scroll.vadjustment();
                vadj.set_value((vadj.upper() - vadj.page_size()).max(0.0));
                // Focus the minutes field of the newly appended preset row (wrapped in EventBox).
                if let Some(last_row) = list
                    .children()
                    .into_iter()
                    .last()
                    .and_then(|w| w.downcast::<EventBox>().ok())
                    .and_then(|ev| ev.child())
                    .and_then(|w| w.downcast::<GtkBox>().ok())
                {
                    if let Some(fields) = last_row
                        .children()
                        .into_iter()
                        .next()
                        .and_then(|w| w.downcast::<GtkBox>().ok())
                    {
                        if let Some(min_box) = fields
                            .children()
                            .into_iter()
                            .nth(1)
                            .and_then(|w| w.downcast::<GtkBox>().ok())
                        {
                            if let Some(ent) = min_box
                                .children()
                                .into_iter()
                                .next()
                                .and_then(|w| w.downcast::<Entry>().ok())
                            {
                                ent.grab_focus();
                                ent.select_region(0, -1);
                            }
                        }
                    }
                }
            });
        });
    }
    {
        let st = Rc::clone(&state);
        timer_defaults_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.config.timer_presets = default_timer_presets();
            s.save_config();
            s.rebuild_timer_presets_ui();
        });
    }

    state
}

pub fn run_daemon(paths: KansoCalendarPaths, show_on_start: bool) -> ExitCode {
    let (_socket_guard, listener) = match kanso_ipc::bind_nonblocking(&paths.socket_path()) {
        Ok(bound) => bound,
        Err(err) => {
            eprintln!("[FAIL] kanso-calendar-daemon: IPC bind failed: {err}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(err) = gtk::init() {
        eprintln!("[FAIL] kanso-calendar-daemon: GTK init failed: {err}");
        return ExitCode::FAILURE;
    }

    let state = build_daemon_ui(paths.clone());
    state.borrow().warm_up();

    // 1-second GLib clock & zones tick
    {
        let st = Rc::clone(&state);
        glib::timeout_add_seconds_local(1, move || {
            st.borrow_mut().tick_one_second();
            glib::ControlFlow::Continue
        });
    }

    // Graceful teardown on SIGTERM (15) / SIGINT (2) so service restarts clear extruded state
    for sig in [2i32, 15i32] {
        let st = Rc::clone(&state);
        glib::unix_signal_add_local(sig, move || {
            if let Ok(mut s) = st.try_borrow_mut() {
                s.stop_timer_tick();
                s.publish_extruded_state(false, None);
            }
            gtk::main_quit();
            glib::ControlFlow::Break
        });
    }

    // The canvas and in-entry Pango time highlight also cache palette values.
    attach_file_monitors(&state);

    // Event-driven Unix IPC socket listener
    attach_ipc_listener(&state, listener);

    if show_on_start {
        state.borrow_mut().show(None, None);
    }

    gtk::main();

    let _ = fs::remove_file(paths.extruded_state_path());
    ExitCode::SUCCESS
}

fn attach_file_monitors(state: &Rc<RefCell<DaemonState>>) {
    let dirs = {
        let s = state.borrow();
        vec![
            s.paths.kanso_config_dir(),
            s.paths.sfwbar_config_dir(),
            s.paths.gtk3_config_dir(),
        ]
    };
    let mut monitors = Vec::new();
    for dir in dirs {
        if !dir.exists() {
            continue;
        }
        let gfile = File::for_path(&dir);
        if let Ok(mon) = gfile.monitor_directory(FileMonitorFlags::WATCH_MOVES, Cancellable::NONE) {
            let st_weak = Rc::downgrade(state);
            mon.connect_changed(move |_, file, other_file, _| {
                let is_interesting = |f: &File| -> bool {
                    let Some(name) = f.basename().and_then(|b| b.to_str().map(str::to_owned))
                    else {
                        return false;
                    };
                    matches!(
                        name.as_str(),
                        "tokens.css"
                            | "tokens-dark.css"
                            | "tokens-light.css"
                            | "theme-state"
                            | "typography.css"
                            | "extruded.css"
                            | "geometry.css"
                            | "appearance.ini"
                            | "calendar.ini"
                            | "sfwbar.config"
                            | "settings.ini"
                            | "gtk.css"
                    )
                };
                let is_cal_ini = |f: &File| -> bool {
                    f.basename()
                        .and_then(|b| b.to_str().map(|s| s == "calendar.ini"))
                        .unwrap_or(false)
                };
                if !is_interesting(file) && !other_file.is_some_and(is_interesting) {
                    return;
                }
                if let Some(st) = st_weak.upgrade() {
                    if let Ok(mut s) = st.try_borrow_mut() {
                        // Ignore our own writes to calendar.ini so typing in Timer Presets or
                        // adding/removing Zones never rebuilds the focused UI underneath the user.
                        if (is_cal_ini(file) || other_file.is_some_and(is_cal_ini))
                            && (s.timer_editing
                                || s.last_self_config_write
                                    .is_some_and(|t| t.elapsed() < Duration::from_millis(600)))
                        {
                            return;
                        }
                        if let Some(old) = s.reload_timer.take() {
                            old.remove();
                        }
                        let st2 = Rc::downgrade(&st);
                        let id =
                            glib::timeout_add_local_once(Duration::from_millis(100), move || {
                                if let Some(rc) = st2.upgrade() {
                                    let mut inner = rc.borrow_mut();
                                    inner.reload_timer = None;
                                    inner.reload_all();
                                }
                            });
                        s.reload_timer = Some(id);
                    }
                }
            });
            monitors.push(mon);
        }
    }

    // Watch /etc/localtime so live timezone changes via `timedatectl set-timezone` update immediately.
    let localtime_file = File::for_path("/etc/localtime");
    if let Ok(mon) = localtime_file.monitor_file(FileMonitorFlags::WATCH_MOVES, Cancellable::NONE) {
        let st_weak = Rc::downgrade(state);
        mon.connect_changed(move |_, _, _, _| {
            if let Some(st) = st_weak.upgrade() {
                if let Ok(mut s) = st.try_borrow_mut() {
                    if let Some(old) = s.reload_timer.take() {
                        old.remove();
                    }
                    let st2 = Rc::downgrade(&st);
                    let id = glib::timeout_add_local_once(Duration::from_millis(120), move || {
                        if let Some(rc) = st2.upgrade() {
                            let mut inner = rc.borrow_mut();
                            inner.reload_timer = None;
                            inner.reload_all();
                        }
                    });
                    s.reload_timer = Some(id);
                }
            }
        });
        monitors.push(mon);
    }

    // Watch $XDG_RUNTIME_DIR for sibling Kanso extruded popups opening (e.g. launcher or volume)
    // so kanso-calendar automatically dismisses itself for clean mutual exclusion.
    let runtime_dir = state.borrow().paths.runtime_dir.clone();
    if runtime_dir.exists() {
        let rt_file = File::for_path(&runtime_dir);
        if let Ok(mon) = rt_file.monitor_directory(FileMonitorFlags::WATCH_MOVES, Cancellable::NONE)
        {
            let st_weak = Rc::downgrade(state);
            mon.connect_changed(move |_, file, other_file, _| {
                let is_sibling_state = |f: &File| -> bool {
                    let Some(name) = f.basename().and_then(|b| b.to_str().map(str::to_owned))
                    else {
                        return false;
                    };
                    matches!(
                        name.as_str(),
                        "kanso-extruded-launcher.json"
                            | "kanso-extruded-volume.json"
                            | "kanso-extruded-notifications.json"
                    )
                };
                let target_file = if is_sibling_state(file) {
                    Some(file)
                } else {
                    other_file.filter(|f| is_sibling_state(f))
                };
                let Some(f) = target_file else {
                    return;
                };
                let Some(path) = f.path() else {
                    return;
                };
                let Ok(raw) = fs::read_to_string(&path) else {
                    return;
                };
                let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
                    return;
                };
                if val.get("visible").and_then(|v| v.as_bool()) == Some(true) {
                    if let Some(st) = st_weak.upgrade() {
                        if let Ok(mut s) = st.try_borrow_mut() {
                            if s.visible && !s.extrude_anim.is_closing() {
                                s.hide();
                            }
                        }
                    }
                }
            });
            monitors.push(mon);
        }
    }

    state.borrow_mut()._monitors = monitors;
}

fn attach_ipc_listener(state: &Rc<RefCell<DaemonState>>, listener: UnixListener) {
    let raw_fd = listener.as_raw_fd();
    let listener_rc = Rc::new(listener);
    let st = Rc::clone(state);

    glib::unix_fd_add_local(raw_fd, glib::IOCondition::IN, move |_, _| {
        while let Ok((mut stream, _)) = listener_rc.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
            let mut reader = BufReader::new(match stream.try_clone() {
                Ok(s) => s,
                Err(_) => continue,
            });
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            let req: IpcRequest = match serde_json::from_str(line.trim()) {
                Ok(r) => r,
                Err(err) => {
                    let resp = IpcResponse {
                        ok: false,
                        visible: false,
                        active_panel: None,
                        timer_running: false,
                        timer_remaining_secs: 0,
                        active_plans: 0,
                        zone_count: 0,
                        message: Some(format!("invalid request: {err}")),
                    };
                    if let Ok(out) = serde_json::to_string(&resp) {
                        let _ = writeln!(stream, "{out}");
                    }
                    continue;
                }
            };

            let mut should_quit = false;
            let resp = {
                let mut s = st.borrow_mut();
                match req {
                    IpcRequest::Toggle { output } => {
                        s.toggle(output);
                        s.status_response()
                    }
                    IpcRequest::Show { output, panel } => {
                        s.show(output, panel);
                        s.status_response()
                    }
                    IpcRequest::Hide => {
                        s.hide();
                        s.status_response()
                    }
                    IpcRequest::Reload => {
                        s.reload_all();
                        s.status_response()
                    }
                    IpcRequest::Status => s.status_response(),
                    IpcRequest::Quit => {
                        s.publish_extruded_state(false, None);
                        should_quit = true;
                        IpcResponse {
                            ok: true,
                            visible: false,
                            active_panel: None,
                            timer_running: false,
                            timer_remaining_secs: 0,
                            active_plans: 0,
                            zone_count: 0,
                            message: Some("quitting".to_string()),
                        }
                    }
                }
            };

            if let Ok(out) = serde_json::to_string(&resp) {
                let _ = writeln!(stream, "{out}");
                let _ = stream.flush();
            }

            if should_quit {
                gtk::main_quit();
                return glib::ControlFlow::Break;
            }
        }
        glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_fade_alpha_is_monotonic_and_bounded() {
        assert_eq!(menu_fade_alpha(-0.5), 0.0);
        assert_eq!(menu_fade_alpha(0.0), 0.0);
        assert_eq!(menu_fade_alpha(1.0), 1.0);
        assert_eq!(menu_fade_alpha(1.5), 1.0);
        let a25 = menu_fade_alpha(0.25);
        let a50 = menu_fade_alpha(0.5);
        let a75 = menu_fade_alpha(0.75);
        assert!(0.0 < a25 && a25 < a50 && a50 < a75 && a75 < 1.0);
        assert!((a50 - 0.5).abs() < 1e-9);

        assert_eq!(cal_return_fade_alpha(-0.5), 0.0);
        assert_eq!(cal_return_fade_alpha(0.0), 0.0);
        assert_eq!(cal_return_fade_alpha(1.0), 1.0);
        assert_eq!(cal_return_fade_alpha(1.5), 1.0);
        let c25 = cal_return_fade_alpha(0.25);
        let c50 = cal_return_fade_alpha(0.5);
        let c75 = cal_return_fade_alpha(0.75);
        assert!(0.0 < c25 && c25 < c50 && c50 < c75 && c75 < 1.0);
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn plans_widgets_share_controls_and_preserve_user_text() {
        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let _style = create_provider(&KansoCalendarPaths::detect());
        let (row, time, entry, add) = plans_composer();
        let host = gtk::OffscreenWindow::new();
        host.set_default_size(MENU_PANE_WIDTH_PX, 64);
        host.add(&row);
        host.show_all();
        assert_eq!(add.allocated_width(), add.allocated_height());
        assert_eq!(add.allocated_width(), 36);
        assert!(time.allocated_height() < entry.allocated_height());
        assert_eq!(time.valign(), Align::Center);
        host.hide();

        let text = "<b>tea & coffee</b>";
        for done in [false, true] {
            let check = todo_checkbox(text, done);
            assert!(check.style_context().has_class("ku-extruded"));
            assert_eq!(check.is_active(), done);
            let label = check.child().and_downcast::<Label>().unwrap();
            assert_eq!(label.text(), text);
            assert_eq!(label.style_context().has_class("ku-muted"), done);
        }
        let scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        ui::style_scroll(&scroll);
        scroll.set_policy(PolicyType::Never, PolicyType::Always);
        scroll.set_min_content_height(60);
        let tall = GtkBox::new(Orientation::Vertical, 4);
        for n in 0..12 {
            tall.add(&Label::new(Some(&format!("Plan {n}"))));
        }
        scroll.add(&tall);
        let scroll_host = gtk::OffscreenWindow::new();
        scroll_host.set_default_size(MENU_PANE_WIDTH_PX, 80);
        scroll_host.add(&scroll);
        scroll_host.show_all();
        scroll_host.check_resize();
        assert!(!scroll.is_overlay_scrolling());
        assert!(scroll.style_context().has_class("ku-scroll"));
        let vbar = scroll.vscrollbar().unwrap();
        assert!(vbar.style_context().has_class("ku-scrollbar-drag"));
        assert_eq!(vbar.allocated_width(), 14);
        scroll_host.hide();
        drop(_style);

        assert_shared_controls_keyboard_escape_sensitivity_and_reduced_motion();
    }

    fn assert_shared_controls_keyboard_escape_sensitivity_and_reduced_motion() {
        use gtk::gdk::{self, keys::constants as keys, EventType, ModifierType};
        use gtk::glib::translate::ToGlibPtr;
        use std::path::PathBuf;

        let settings = gtk::Settings::default().unwrap();
        settings.set_gtk_enable_animations(false);

        let runtime_root = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
        let test_root = runtime_root.join(format!("kanso-cal-ui-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&test_root);
        let cfg_root = test_root.join("config");
        let state_root = test_root.join("state");
        let run_root = test_root.join("run");
        fs::create_dir_all(&cfg_root).unwrap();
        fs::create_dir_all(&state_root).unwrap();
        fs::create_dir_all(&run_root).unwrap();

        let paths = KansoCalendarPaths::from_roots(cfg_root, state_root, run_root);
        let state = build_daemon_ui(paths);

        let flush = || {
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
        };

        let send_key = |win: &Window, key: gdk::keys::Key| {
            let target = win.window().expect("mapped window");
            let keyboard = target.display().default_seat().unwrap().keyboard();
            let keymap = gdk::Keymap::for_display(&target.display()).unwrap();
            let mut event = gdk::Event::new(EventType::KeyPress);
            event.set_device(keyboard.as_ref());
            let k = event.downcast_mut::<gdk::EventKey>().unwrap().as_mut();
            k.window = target.to_glib_full();
            k.keyval = *key;
            k.hardware_keycode = keymap
                .entries_for_keyval(*key)
                .first()
                .map(|e| e.keycode() as u16)
                .unwrap_or(0);
            k.state = ModifierType::empty().bits();
            gtk::main_do_event(&mut event);
            flush();
        };

        state.borrow_mut().show(None, None);
        flush();

        // 1. Verify shared controls, focusability, accessible names & reduced-motion open snap
        {
            let st = state.borrow();
            assert!(st.visible);
            assert!(st.extrude_anim.is_idle());
            assert_eq!(st.extrude_anim.progress(), 1.0);

            assert!(st
                .timer_gear_toggle
                .widget()
                .style_context()
                .has_class("ku-toggle"));
            assert!(st
                .timer_gear_toggle
                .widget()
                .style_context()
                .has_class("ku-compact"));
            assert!(st
                .timer_gear_toggle
                .button()
                .style_context()
                .has_class("ku-button"));
            assert!(st
                .timer_gear_toggle
                .button()
                .style_context()
                .has_class("ku-compact"));
            assert!(st.timer_gear_toggle.button().can_focus());

            assert!(st
                .composer_mode_seg
                .widget()
                .style_context()
                .has_class("ku-segmented"));
            assert!(st
                .composer_mode_seg
                .widget()
                .style_context()
                .has_class("ku-compact"));
            assert!(st.composer_mode_seg.buttons().iter().all(|b| b.can_focus()));

            assert!(st.time_popover_box.style_context().has_class("ku-panel"));
            assert!(st.time_pill_btn.style_context().has_class("ku-secondary"));
            assert!(st.time_pill_btn.style_context().has_class("ku-compact"));
            assert!(st.time_pill_btn.can_focus());
            assert_eq!(st.icon_rail.orientation(), Orientation::Vertical);
            assert!(!st.rail_plans_label.is_visible());
            assert!(
                !st.footer_plans_btn.is_visible(),
                "footer + Add plan button must stay hidden when day has no plans"
            );

            for btn in [&st.rail_plans_btn, &st.rail_timer_btn, &st.rail_zones_btn] {
                assert!(btn.style_context().has_class("ku-button"));
                assert!(btn.style_context().has_class("ku-quiet"));
                assert!(btn.style_context().has_class("ku-icon"));
                assert!(btn.can_focus());
            }
            for btn in [&st.month_pill_btn, &st.year_pill_btn] {
                assert!(btn.style_context().has_class("ku-button"));
                assert!(btn.style_context().has_class("ku-quiet"));
                assert!(btn.style_context().has_class("ku-compact"));
                assert!(btn.can_focus());
            }
            for btn in [&st.prev_btn, &st.next_btn] {
                assert!(btn.style_context().has_class("ku-button"));
                assert!(btn.style_context().has_class("ku-icon"));
                assert!(btn.style_context().has_class("ku-compact"));
                assert!(btn.can_focus());
            }
            assert!(st.today_btn.style_context().has_class("ku-secondary"));
            assert!(st.today_btn.style_context().has_class("ku-compact"));
            assert!(st.today_btn.can_focus());
            assert!(st.date_sub_btn.style_context().has_class("ku-quiet"));
            assert!(st.date_sub_btn.style_context().has_class("ku-compact"));
            assert!(st.date_sub_btn.can_focus());
            assert!(st.footer_plans_btn.style_context().has_class("ku-quiet"));
            assert!(st.footer_plans_btn.style_context().has_class("ku-compact"));
            assert!(st.footer_plans_btn.can_focus());
            assert!(st.plans_add_btn.can_focus());
            assert!(!st.plans_add_btn.is_sensitive());
            assert!(st.timer_start_btn.can_focus());
            assert!(st.timer_reset_btn.can_focus());
            assert!(!st.timer_reset_btn.is_sensitive());

            assert!(st.calendar_canvas.widget().can_focus());
            assert_eq!(
                st.calendar_canvas
                    .widget()
                    .accessible()
                    .and_then(|a| a.accessible_name())
                    .as_deref(),
                Some("Calendar date grid")
            );
            assert_eq!(
                st.timer_ring_area
                    .accessible()
                    .and_then(|a| a.accessible_name())
                    .as_deref(),
                Some("Timer countdown")
            );
            assert_eq!(
                st.plans_entry
                    .accessible()
                    .and_then(|a| a.accessible_name())
                    .as_deref(),
                Some("New event or task")
            );

            for scroll in [
                &st.plans_scroll,
                &st.timer_presets_scroll,
                &st.timer_edit_scroll,
                &st.zones_scroll,
            ] {
                assert!(!scroll.can_focus());
                assert!(scroll.style_context().has_class("ku-scroll"));
            }
        }

        // 2. Month & Year ToggleButtons switch zoom without double-firing + 1-row wheel step
        {
            let (month_btn, year_btn) = {
                let st = state.borrow();
                (st.month_pill_btn.clone(), st.year_pill_btn.clone())
            };
            let start_row = state.borrow().calendar_canvas.scroll_row();
            state.borrow().calendar_canvas.step_week_rows(1);
            flush();
            assert!((state.borrow().calendar_canvas.scroll_row() - (start_row + 1.0)).abs() < 1e-6);
            state.borrow().calendar_canvas.step_week_rows(-1);
            flush();
            assert!((state.borrow().calendar_canvas.scroll_row() - start_row).abs() < 1e-6);

            month_btn.emit_clicked();
            flush();
            assert_eq!(state.borrow().calendar_canvas.zoom(), CalendarZoom::Months);
            assert!(month_btn.is_active());
            assert!(!year_btn.is_active());

            year_btn.emit_clicked();
            flush();
            assert_eq!(state.borrow().calendar_canvas.zoom(), CalendarZoom::Years);
            assert!(!month_btn.is_active());
            assert!(year_btn.is_active());

            year_btn.emit_clicked();
            flush();
            assert_eq!(state.borrow().calendar_canvas.zoom(), CalendarZoom::Days);
            assert!(!month_btn.is_active());
            assert!(!year_btn.is_active());
        }

        // 3. Plans: auto-focus entry on open, tabs + auto-switch on typing time/dur, todo focus
        {
            let rail_plans = state.borrow().rail_plans_btn.clone();
            rail_plans.emit_clicked();
            flush();
            assert_eq!(state.borrow().active_panel, Some(RailPanel::Plans));
            assert!(rail_plans.is_active());
            assert!(
                state.borrow().plans_entry.is_focus(),
                "opening Plans must immediately focus the text input"
            );

            let (entry, add_btn, time_btn, mode_seg, h_ent, m_ent, dur_ent) = {
                let st = state.borrow();
                (
                    st.plans_entry.clone(),
                    st.plans_add_btn.clone(),
                    st.time_pill_btn.clone(),
                    st.composer_mode_seg.clone(),
                    st.composer_h_entry.clone(),
                    st.composer_m_entry.clone(),
                    st.composer_dur_entry.clone(),
                )
            };
            assert!(!add_btn.is_sensitive());
            entry.set_text("   ");
            flush();
            assert!(!add_btn.is_sensitive());

            // Opening time popover keeps To-do tab with empty HH/MM inputs showing greyed-out
            // current time placeholders; switching to Scheduled fills the nearest next full hour;
            // typing a time auto-switches to Scheduled; clicking To-do clears back to placeholders.
            time_btn.emit_clicked();
            flush();
            assert!(state.borrow().time_popover_open);
            assert_eq!(state.borrow().composer_mode, ComposerMode::Todo);
            assert!(gtk::prelude::WidgetExt::is_visible(&h_ent));
            assert!(gtk::prelude::WidgetExt::is_visible(&dur_ent));
            assert_eq!(h_ent.text(), "");
            assert_eq!(m_ent.text(), "");
            assert_eq!(h_ent.placeholder_text().map(|s| s.len()), Some(2));
            assert_eq!(m_ent.placeholder_text().map(|s| s.len()), Some(2));

            let now_before_tab = LocalDateTime::now();
            let (exp_h, exp_m) = next_full_hour(now_before_tab.hour, now_before_tab.minute);
            mode_seg.buttons()[1].emit_clicked();
            flush();
            let now_after_tab = LocalDateTime::now();
            let (exp_h2, exp_m2) = next_full_hour(now_after_tab.hour, now_after_tab.minute);
            assert_eq!(state.borrow().composer_mode, ComposerMode::Scheduled);
            assert_eq!(mode_seg.active(), 1);
            assert!(
                (state.borrow().composer_hour, state.borrow().composer_minute) == (exp_h, exp_m)
                    || (state.borrow().composer_hour, state.borrow().composer_minute)
                        == (exp_h2, exp_m2),
                "switching to Scheduled tab must default to the nearest next full hour"
            );
            assert_eq!(h_ent.text(), format!("{:02}", state.borrow().composer_hour));
            assert_eq!(m_ent.text(), "00");

            mode_seg.buttons()[0].emit_clicked();
            flush();
            assert_eq!(state.borrow().composer_mode, ComposerMode::Todo);
            assert_eq!(h_ent.text(), "");
            assert_eq!(m_ent.text(), "");
            assert!(time_btn.style_context().has_class("ku-secondary"));

            h_ent.set_text("14");
            flush();
            assert_eq!(state.borrow().composer_mode, ComposerMode::Scheduled);
            assert_eq!(mode_seg.active(), 1);
            assert_eq!(m_ent.text(), "00");
            assert!(time_btn.style_context().has_class("ku-primary"));

            dur_ent.set_text("45");
            flush();
            assert_eq!(state.borrow().composer_duration_min, 45);

            mode_seg.buttons()[0].emit_clicked();
            flush();
            assert_eq!(state.borrow().composer_mode, ComposerMode::Todo);
            assert_eq!(h_ent.text(), "");
            assert_eq!(m_ent.text(), "");
            assert!(time_btn.style_context().has_class("ku-secondary"));

            // Close time popover and verify smart time catch still toggles Scheduled/To-do
            time_btn.emit_clicked();
            flush();
            assert!(!state.borrow().time_popover_open);
            state.borrow_mut().composer_mode_manual = false;
            state.borrow_mut().composer_duration_min = 0;

            entry.set_text("17:30 Standup");
            flush();
            assert!(add_btn.is_sensitive());
            assert!(time_btn.style_context().has_class("ku-primary"));
            assert_eq!(mode_seg.active(), 1);

            entry.set_text("Buy tea");
            flush();
            assert!(add_btn.is_sensitive());
            assert!(time_btn.style_context().has_class("ku-secondary"));
            assert_eq!(mode_seg.active(), 0);

            add_btn.emit_clicked();
            flush();
            assert_eq!(entry.text(), "");
            assert!(!add_btn.is_sensitive());

            // Focus the created todo checkbox, toggle it, and confirm focus stays on the rebuilt check.
            let first_todo_check = || -> Option<gtk::CheckButton> {
                for child in state.borrow().plans_list_box.children() {
                    if let Ok(ev) = child.downcast::<EventBox>() {
                        if let Some(row) = ev.child().and_then(|w| w.downcast::<GtkBox>().ok()) {
                            for item in row.children() {
                                if let Ok(chk) = item.downcast::<gtk::CheckButton>() {
                                    return Some(chk);
                                }
                            }
                        }
                    }
                }
                None
            };
            let chk = first_todo_check().expect("todo checkbox");
            chk.grab_focus();
            flush();
            chk.set_active(true);
            flush();
            let rebuilt_chk = first_todo_check().expect("rebuilt todo checkbox");
            assert!(rebuilt_chk.is_active());
            assert!(rebuilt_chk.is_focus());

            // Delete that todo while focused on its delete button -> focus falls back to plans_entry.
            let todo_del = {
                let st = state.borrow();
                st.plans_list_box
                    .children()
                    .into_iter()
                    .find_map(|c| {
                        let ev = c.downcast::<EventBox>().ok()?;
                        let row = ev.child()?.downcast::<GtkBox>().ok()?;
                        row.children().into_iter().find_map(|w| {
                            (!w.is::<gtk::CheckButton>())
                                .then(|| w.downcast::<Button>().ok())
                                .flatten()
                        })
                    })
                    .expect("todo delete button")
            };
            todo_del.grab_focus();
            flush();
            todo_del.emit_clicked();
            flush();
            assert!(state.borrow().plans_entry.is_focus());
        }

        // 4. Timer: reset sensitivity, stable Start/Pause width, Toggle edit mode + Escape restore
        {
            let rail_timer = state.borrow().rail_timer_btn.clone();
            rail_timer.emit_clicked();
            flush();
            assert_eq!(state.borrow().active_panel, Some(RailPanel::Timer));

            let (start_btn, reset_btn, gear_btn, window) = {
                let st = state.borrow();
                (
                    st.timer_start_btn.clone(),
                    st.timer_reset_btn.clone(),
                    st.timer_gear_toggle.button().clone(),
                    st.window.clone(),
                )
            };
            assert!(!reset_btn.is_sensitive());
            window.check_resize();
            assert!(start_btn.allocated_width() > 1);
            let start_w = start_btn.allocated_width();
            start_btn.emit_clicked();
            flush();
            assert_eq!(start_btn.label().as_deref(), Some("Pause"));
            assert!(reset_btn.is_sensitive());
            window.check_resize();
            assert_eq!(start_btn.allocated_width(), start_w);

            reset_btn.grab_focus();
            flush();
            reset_btn.emit_clicked();
            flush();
            assert!(!reset_btn.is_sensitive());
            assert!(start_btn.is_focus());

            // Preset chips live in a single horizontal scrollable row (horizontal scrollbar only)
            {
                let st = state.borrow();
                assert_eq!(st.timer_presets_row.orientation(), Orientation::Horizontal);
                assert_eq!(
                    st.timer_presets_scroll.policy(),
                    (PolicyType::Automatic, PolicyType::Never)
                );
            }
            let first_chip = state
                .borrow()
                .timer_preset_chips
                .borrow()
                .first()
                .map(|(_, b)| b.clone())
                .expect("at least one timer preset chip");
            assert!(first_chip.can_focus());
            assert!(first_chip.style_context().has_class("ku-compact"));

            // Arbitrary custom time input updates countdown directly without creating a preset
            let presets_before = state.borrow().config.timer_presets.len();
            let (ch, cm, cs) = {
                let st = state.borrow();
                (
                    st.timer_custom_h.clone(),
                    st.timer_custom_m.clone(),
                    st.timer_custom_s.clone(),
                )
            };
            ch.set_text("00");
            cm.set_text("07");
            cs.set_text("19");
            flush();
            {
                let st = state.borrow();
                assert_eq!(st.timer_total_secs, 7 * 60 + 19);
                assert_eq!(st.timer_remaining_secs, 7 * 60 + 19);
                assert_eq!(
                    st.timer_ring_area
                        .accessible()
                        .and_then(|a| a.description())
                        .as_deref(),
                    Some("00:07:19 remaining")
                );
                assert_eq!(st.config.timer_presets.len(), presets_before);
                assert!(
                    st.timer_preset_chips
                        .borrow()
                        .iter()
                        .all(|(_, b)| !b.is_active()),
                    "arbitrary custom duration should not force any preset active"
                );
            }
            // Overflow normalization: 99m -> 01:39:00, 59m 90s -> 01:00:30, capped at 23:59:59
            ch.set_text("00");
            cs.set_text("00");
            cm.set_text("99");
            flush();
            assert_eq!(ch.text(), "01");
            assert_eq!(cm.text(), "39");
            assert_eq!(cs.text(), "00");
            assert_eq!(state.borrow().timer_total_secs, 99 * 60);

            ch.set_text("00");
            cm.set_text("59");
            cs.set_text("90");
            flush();
            assert_eq!(ch.text(), "01");
            assert_eq!(cm.text(), "00");
            assert_eq!(cs.text(), "30");
            assert_eq!(state.borrow().timer_total_secs, 3630);

            ch.set_text("23");
            cm.set_text("99");
            flush();
            assert_eq!(ch.text(), "23");
            assert_eq!(cm.text(), "59");
            assert_eq!(cs.text(), "59");
            assert_eq!(state.borrow().timer_total_secs, MAX_TIMER_SECS);

            // Restore 00:07:19 before testing scroll stepping
            ch.set_text("00");
            cm.set_text("07");
            cs.set_text("19");
            flush();

            // Scroll wheel helper adjusts timer while stopped, and ignores input while running
            state.borrow_mut().adjust_timer_by_secs(60);
            flush();
            assert_eq!(state.borrow().timer_total_secs, 8 * 60 + 19);
            assert_eq!(cm.text(), "08");

            // Running timer disables custom H/M/S row & ignores scroll adjustments; reset re-enables
            start_btn.emit_clicked();
            flush();
            assert!(!state.borrow().timer_custom_row.is_sensitive());
            state.borrow_mut().adjust_timer_by_secs(60);
            assert_eq!(state.borrow().timer_total_secs, 8 * 60 + 19);
            reset_btn.emit_clicked();
            flush();
            assert!(state.borrow().timer_custom_row.is_sensitive());

            // Toggle preset editor on -> tooltip & accessible name update; Escape closes & restores focus
            gear_btn.set_active(true);
            flush();
            assert!(state.borrow().timer_editing);
            assert_eq!(
                gear_btn.tooltip_text().as_deref(),
                Some("Done editing timer presets")
            );
            assert_eq!(
                gear_btn
                    .accessible()
                    .and_then(|a| a.accessible_name())
                    .as_deref(),
                Some("Done editing timer presets")
            );

            send_key(&window, keys::Escape);
            assert!(!state.borrow().timer_editing);
            assert!(!gear_btn.is_active());
            assert_eq!(
                gear_btn.tooltip_text().as_deref(),
                Some("Edit timer presets")
            );
            assert!(gear_btn.is_focus());
        }

        // 5. Zones: columnar UTC/GMT & time alignment across +1d/-1d shifts, .ku-choices & Escape
        {
            let (rail_zones, window) = {
                let st = state.borrow();
                (st.rail_zones_btn.clone(), st.window.clone())
            };
            // Include Pacific/Kiritimati (+14) and Pacific/Niue (-11) so at least one city
            // always crosses midnight relative to local time, proving aligned columns.
            {
                let mut st = state.borrow_mut();
                st.config.zones = vec![
                    "UTC".to_string(),
                    "Pacific/Kiritimati".to_string(),
                    "Pacific/Niue".to_string(),
                ];
            }
            rail_zones.emit_clicked();
            flush();
            window.check_resize();
            flush();
            assert_eq!(state.borrow().active_panel, Some(RailPanel::Zones));

            {
                let st = state.borrow();
                let zone_rows: Vec<GtkBox> = st
                    .zones_list_box
                    .children()
                    .into_iter()
                    .filter_map(|c| c.downcast::<EventBox>().ok())
                    .filter_map(|ev| ev.child()?.downcast::<GtkBox>().ok())
                    .collect();
                assert!(zone_rows.len() >= 3);
                // Row columns: [0]=city, [1]=zone(UTC/GMT), [2]=mid_spacer, [3]=time, ...
                // Every row's zone column starts at the exact same X coordinate in the middle
                // with generous spacing before the aligned time column even with +1d/-1d shifts.
                let ref_cols = zone_rows[0].children();
                let ref_zone_x = ref_cols[1].allocation().x();
                let ref_zone_right = ref_zone_x + ref_cols[1].allocation().width();
                let ref_time_x = ref_cols[3].allocation().x();
                let ref_time_right = ref_time_x + ref_cols[3].allocation().width();
                assert!(
                    ref_time_x - ref_zone_right >= 16,
                    "timezone column must sit comfortably separated from time column (zone_right={ref_zone_right}, time_x={ref_time_x})"
                );
                for row in &zone_rows[1..] {
                    let cols = row.children();
                    assert_eq!(
                        cols[1].allocation().x(),
                        ref_zone_x,
                        "UTC/GMT abbreviation column must align vertically"
                    );
                    assert_eq!(
                        cols[3].allocation().x() + cols[3].allocation().width(),
                        ref_time_right,
                        "time column right edge must stay aligned even with +1d/-1d day shifts"
                    );
                }
            }

            let add_btn = state
                .borrow()
                .zones_add_btn
                .clone()
                .expect("Add timezone button");
            add_btn.emit_clicked();
            flush();
            assert!(state.borrow().zone_search_open);

            let (search_entry, results_list) = {
                let st = state.borrow();
                (
                    st.zone_search_entry.clone().expect("zone search entry"),
                    st.zones_results_list.clone().expect("zone results list"),
                )
            };
            assert!(results_list.style_context().has_class("ku-choices"));
            assert_eq!(
                search_entry
                    .accessible()
                    .and_then(|a| a.accessible_name())
                    .as_deref(),
                Some("Search city or timezone")
            );
            if let Some(first_row) = results_list.row_at_index(0) {
                assert!(first_row.style_context().has_class("ku-side-mark"));
            }

            // Empty search shows Clear search recovery button
            search_entry.set_text("zzzz-no-such-city");
            flush();
            assert!(!results_list.is_visible());
            let clear_btn = state
                .borrow()
                .zone_empty_clear_btn
                .clone()
                .expect("Clear search recovery button");
            assert!(clear_btn.style_context().has_class("ku-quiet"));
            assert!(clear_btn.style_context().has_class("ku-compact"));
            clear_btn.emit_clicked();
            flush();
            assert_eq!(search_entry.text(), "");
            assert!(state.borrow().zone_empty_clear_btn.is_none());

            // Escape clears non-empty search first, second Escape closes search & restores focus to Add timezone,
            // third Escape closes Zones panel & restores focus to rail_zones_btn!
            search_entry.set_text("Tokyo");
            flush();
            send_key(&window, keys::Escape);
            assert_eq!(search_entry.text(), "");
            assert!(state.borrow().zone_search_open);

            send_key(&window, keys::Escape);
            assert!(!state.borrow().zone_search_open);
            let rebuilt_add = state
                .borrow()
                .zones_add_btn
                .clone()
                .expect("rebuilt Add timezone button");
            assert!(rebuilt_add.is_focus());

            send_key(&window, keys::Escape);
            assert_eq!(state.borrow().active_panel, None);
            assert!(rail_zones.is_focus());
        }

        // 6. Scoped calendar shortcuts (no hijacking buttons), RTL mirroring & Tab traversal
        {
            let (window, rail_plans, cal_widget, footer_plans) = {
                let st = state.borrow();
                (
                    st.window.clone(),
                    st.rail_plans_btn.clone(),
                    st.calendar_canvas.widget(),
                    st.footer_plans_btn.clone(),
                )
            };
            let initial_date = state.borrow().selected_date;

            rail_plans.grab_focus();
            flush();
            send_key(&window, keys::Right);
            assert_eq!(
                state.borrow().selected_date,
                initial_date,
                "arrow key must not hijack focused rail button"
            );

            cal_widget.grab_focus();
            flush();
            send_key(&window, keys::Right);
            assert_eq!(state.borrow().selected_date, initial_date.add_days(1));
            assert!(window.style_context().has_class("keyboard-focus"));

            window.set_direction(gtk::TextDirection::Rtl);
            flush();
            send_key(&window, keys::Right);
            assert_eq!(
                state.borrow().selected_date,
                initial_date,
                "Right arrow should step backward in RTL"
            );
            window.set_direction(gtk::TextDirection::Ltr);
            flush();

            send_key(&window, keys::Tab);
            assert!(
                rail_plans.is_focus(),
                "Tab from calendar canvas on empty day should advance straight to rail toggle"
            );

            // Adaptive rail switches to horizontal bottom screen-edge bar on vertical Right taskbar;
            // opening any sub-widget places it directly above the selector while Calendar slides
            // aside, keeping overall vertical window height strictly constant (zero drop/realign).
            {
                let mut st = state.borrow_mut();
                st.taskbar_hints.edge = TaskbarEdge::Right;
                st.widget_hint = None;
                st.apply_anchor_for_size(CAL_PANE_WIDTH_PX, 420, true);
            }
            flush();
            window.check_resize();
            flush();
            let collapsed_h = window.allocated_height();
            {
                let st = state.borrow();
                assert_eq!(st.anchor.rail_placement(), RailPlacement::Bottom);
                assert_eq!(st.icon_rail.orientation(), Orientation::Horizontal);
                assert!(st.rail_plans_label.is_visible());
                assert!(st.rail_plans_btn.style_context().has_class("ku-compact"));
                assert!(!st.rail_plans_btn.style_context().has_class("ku-icon"));
                assert_eq!(st.collapsed_width_px(), CAL_PANE_WIDTH_PX);
                assert_eq!(
                    st.icon_rail.parent().as_ref(),
                    Some(st.dock_column.upcast_ref::<gtk::Widget>())
                );
                assert_eq!(
                    st.cal_event_box.parent().as_ref(),
                    Some(st.dock_top_slot.upcast_ref::<gtk::Widget>())
                );
            }

            let (rail_timer, rail_zones, time_btn) = {
                let st = state.borrow();
                (
                    st.rail_timer_btn.clone(),
                    st.rail_zones_btn.clone(),
                    st.time_pill_btn.clone(),
                )
            };

            rail_plans.emit_clicked();
            flush();
            window.check_resize();
            flush();
            {
                let st = state.borrow();
                assert_eq!(st.active_panel, Some(RailPanel::Plans));
                assert_eq!(
                    st.menu_pane.parent().as_ref(),
                    Some(st.dock_top_slot.upcast_ref::<gtk::Widget>()),
                    "sub-widget must appear directly above the horizontal selector bar"
                );
                assert_eq!(
                    st.cal_event_box.parent().as_ref(),
                    Some(st.menu_revealer.upcast_ref::<gtk::Widget>()),
                    "calendar must slide out to the side in menu_revealer"
                );
                assert!(!st.menu_pane.style_context().has_class("rail-left"));
                assert_eq!(
                    window.allocated_height(),
                    collapsed_h,
                    "opening Plans must not change vertical flyout height"
                );
            }

            // Opening the Plans time popover inside Plans also preserves vertical height
            time_btn.emit_clicked();
            flush();
            window.check_resize();
            flush();
            assert_eq!(
                window.allocated_height(),
                collapsed_h,
                "opening Plans time popover must not change vertical flyout height"
            );

            // Switching to Timer & Zones preserves the exact same vertical height
            rail_timer.emit_clicked();
            flush();
            window.check_resize();
            flush();
            assert_eq!(
                window.allocated_height(),
                collapsed_h,
                "switching to Timer must not change vertical flyout height"
            );

            rail_zones.emit_clicked();
            flush();
            window.check_resize();
            flush();
            assert_eq!(
                window.allocated_height(),
                collapsed_h,
                "switching to Zones must not change vertical flyout height"
            );

            rail_zones.emit_clicked();
            flush();
            window.check_resize();
            flush();
            {
                let st = state.borrow();
                assert_eq!(st.active_panel, None);
                assert_eq!(
                    st.cal_event_box.parent().as_ref(),
                    Some(st.dock_top_slot.upcast_ref::<gtk::Widget>()),
                    "closing sub-widget restores calendar cleanly above the selector bar"
                );
                assert_eq!(
                    window.allocated_height(),
                    collapsed_h,
                    "closing sub-widget must preserve vertical flyout height"
                );
                assert!(
                    (st.menu_pane.opacity() - 1.0).abs() < 1e-6,
                    "reduced-motion fade must leave menu pane opaque"
                );
            }

            // With animations enabled, first selecting a sub-widget starts a smooth 0 -> 1 fade-in
            // on menu_pane while Calendar slides aside, settles at full opacity, and does NOT reset
            // opacity when switching directly to another sub-widget.
            settings.set_gtk_enable_animations(true);
            rail_plans.emit_clicked();
            {
                let st = state.borrow();
                assert_eq!(st.active_panel, Some(RailPanel::Plans));
                assert!(
                    st.menu_pane.opacity() < 0.05,
                    "first sub-widget reveal must start faded out (opacity={})",
                    st.menu_pane.opacity()
                );
                assert!(
                    st.menu_fade_tick.is_some(),
                    "first sub-widget reveal must attach a VSync fade tick callback"
                );
            }
            let fade_deadline = Instant::now() + Duration::from_millis(MENU_FADE_IN_MS + 350);
            while Instant::now() < fade_deadline {
                flush();
                if state.borrow().menu_fade_tick.is_none()
                    && state.borrow().menu_fade_watchdog.is_none()
                {
                    break;
                }
                thread::sleep(Duration::from_millis(12));
            }
            {
                let st = state.borrow();
                assert!(
                    (st.menu_pane.opacity() - 1.0).abs() < 1e-6,
                    "fade-in must complete cleanly to full opacity (got {})",
                    st.menu_pane.opacity()
                );
            }

            // Switching to Timer while already expanded crossfades without resetting menu_pane opacity
            rail_timer.emit_clicked();
            {
                let st = state.borrow();
                assert_eq!(st.active_panel, Some(RailPanel::Timer));
                assert!(
                    (st.menu_pane.opacity() - 1.0).abs() < 1e-6,
                    "switching between open sub-widgets must not re-zero menu_pane opacity"
                );
            }

            // Closing the open sub-widget smoothly fades menu_pane out toward 0.0 while
            // retracting, then restores Calendar cleanly above the selector at full opacity.
            rail_timer.emit_clicked();
            {
                let st = state.borrow();
                assert_eq!(st.active_panel, None);
                assert!(
                    st.menu_fade_tick.is_some(),
                    "closing an open sub-widget must start a VSync fade-out tick callback"
                );
            }
            let mut min_close_opacity = 1.0_f64;
            let close_deadline = Instant::now()
                + Duration::from_millis(u64::from(MENU_SLIDE_MS) + CAL_RETURN_FADE_MS + 450);
            while Instant::now() < close_deadline {
                flush();
                let (op, done) = {
                    let st = state.borrow();
                    let still_revealing = st.menu_revealer.is_child_revealed();
                    let op = if still_revealing {
                        st.menu_pane.opacity()
                    } else {
                        min_close_opacity
                    };
                    let done = !still_revealing
                        && st.menu_fade_tick.is_none()
                        && st.menu_fade_watchdog.is_none()
                        && st.cal_fade_tick.is_none()
                        && st.cal_fade_watchdog.is_none();
                    (op, done)
                };
                if op < min_close_opacity {
                    min_close_opacity = op;
                }
                if done {
                    break;
                }
                thread::sleep(Duration::from_millis(12));
            }
            {
                let st = state.borrow();
                assert!(
                    min_close_opacity < 0.1,
                    "sub-widget must fade away toward 0.0 while closing (min observed={min_close_opacity})"
                );
                assert_eq!(
                    st.cal_event_box.parent().as_ref(),
                    Some(st.dock_top_slot.upcast_ref::<gtk::Widget>()),
                    "calendar must return above horizontal selector after fade-out retract"
                );
                assert!(
                    (st.cal_event_box.opacity() - 1.0).abs() < 1e-6,
                    "returning calendar must finish at full opacity (got {})",
                    st.cal_event_box.opacity()
                );
                assert!(
                    (st.menu_pane.opacity() - 1.0).abs() < 1e-6,
                    "detached menu pane must reset cleanly to full opacity (got {})",
                    st.menu_pane.opacity()
                );
            }
            settings.set_gtk_enable_animations(false);
            state.borrow_mut().reset_transient_submenus_instant();
            flush();
            assert!((state.borrow().menu_pane.opacity() - 1.0).abs() < 1e-6);
            assert!((state.borrow().cal_event_box.opacity() - 1.0).abs() < 1e-6);
            let _ = footer_plans;
        }

        // 7. Reduced-motion ExtrudeAnimator snaps immediately on close & Escape hides window
        {
            let (window, anim) = {
                let st = state.borrow();
                (st.window.clone(), Rc::clone(&st.extrude_anim))
            };
            let closed_cb = Rc::new(Cell::new(None));
            let closed_cb_ref = Rc::clone(&closed_cb);
            anim.close(ExtrudeSeam::Bottom, move |opened| {
                closed_cb_ref.set(Some(opened));
            });
            assert!(anim.is_idle());
            assert_eq!(anim.progress(), 0.0);
            assert_eq!(closed_cb.get(), Some(false));

            anim.open(ExtrudeSeam::Bottom);
            assert!(anim.is_idle());
            assert_eq!(anim.progress(), 1.0);

            send_key(&window, keys::Escape);
            assert!(!state.borrow().visible);
            assert!(!window.is_visible());
        }

        // 8. Startup warm-up, re-entrant date click (no RefCell panic), and animated extrude pacing
        {
            state.borrow().warm_up();
            state.borrow_mut().show(None, None);
            flush();

            // Clicking a date cell invokes `on_date_select` -> `select_date_and_follow` ->
            // `calendar_canvas.sync_dates` re-entrantly; must never panic with RefCell borrow conflict.
            let (canvas, w, h) = {
                let st = state.borrow();
                let widget = st.calendar_canvas.widget();
                (
                    st.calendar_canvas.clone(),
                    f64::from(widget.allocated_width()),
                    f64::from(widget.allocated_height()),
                )
            };
            assert!(w > 100.0 && h > 100.0);
            canvas.handle_click(w * 0.25, h * 0.35, false);
            flush();
            canvas.handle_click(w * 0.65, h * 0.55, true);
            flush();
            assert_eq!(
                state.borrow().active_panel,
                Some(RailPanel::Plans),
                "double-clicking a date cell must select it and open Plans without RefCell panic"
            );

            // Animated extrude from hidden seeds a visible leading edge on Frame 0 (no blank frame)
            // and reaches progress=1.0 smoothly, while closing begins moving immediately.
            state.borrow_mut().hide();
            flush();
            assert!(!state.borrow().visible);

            settings.set_gtk_enable_animations(true);
            state.borrow_mut().show(None, None);
            assert!(
                !state.borrow().extrude_anim.is_idle(),
                "animated open must start an active VSync extrusion"
            );
            let mut saw_mid_open = false;
            let open_deadline = Instant::now() + Duration::from_millis(600);
            while Instant::now() < open_deadline {
                flush();
                let p = state.borrow().extrude_anim.progress();
                if p > 0.01 && p < 0.99 {
                    saw_mid_open = true;
                }
                if state.borrow().extrude_anim.is_idle() {
                    break;
                }
                thread::sleep(Duration::from_millis(12));
            }
            assert!(
                saw_mid_open,
                "animated open must advance through intermediate progress values"
            );
            assert!(
                state.borrow().extrude_anim.is_idle()
                    && (state.borrow().extrude_anim.progress() - 1.0).abs() < 1e-6,
                "animated open must settle cleanly at progress=1.0"
            );

            state.borrow_mut().hide();
            assert!(
                state.borrow().extrude_anim.is_closing(),
                "animated close must enter Closing phase"
            );
            let mut saw_mid_close = false;
            let close_deadline = Instant::now() + Duration::from_millis(600);
            while Instant::now() < close_deadline {
                flush();
                let p = state.borrow().extrude_anim.progress();
                if p > 0.01 && p < 0.99 {
                    saw_mid_close = true;
                }
                if !state.borrow().window.is_visible() && state.borrow().extrude_anim.is_idle() {
                    break;
                }
                thread::sleep(Duration::from_millis(12));
            }
            assert!(
                saw_mid_close,
                "animated close must advance through intermediate progress values"
            );
            assert!(!state.borrow().visible);
            assert!(!state.borrow().window.is_visible());
            settings.set_gtk_enable_animations(false);
        }

        let _ = fs::remove_dir_all(&test_root);
    }
}
