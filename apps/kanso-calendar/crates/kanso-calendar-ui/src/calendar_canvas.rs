//! VSync-locked Cairo + Pango continuous calendar canvas for `kanso-calendar`.
//!
//! Renders the Days continuous week-strip, Months 4x3 picker, and Years 4x3 picker with:
//! - Zero widget allocation/teardown on scroll or day selection
//! - Buttery 1-notch-per-month eased vertical glide on mouse wheel (chaining rapid ticks)
//! - 1:1 native-framerate touchpad scrolling with directional magnetic month snap on release
//! - Smooth month-prominence crossfading, sticky weekday headers, micro month tags on the 1st,
//!   soft top/bottom feather masking while scrolling, and subtle Fluent cursor spotlight
//! - Smooth scale + crossfade transitions between Days, Months, and Years pickers
//! - Zero steady-state CPU: the frame-clock tick callback runs strictly while animating.

use gtk::cairo::{Context, LinearGradient, Operator};
use gtk::gdk::{Cursor, EventMask, EventScroll, EventType, InputSource, ScrollDirection, RGBA};
use gtk::glib::{self, ControlFlow, SourceId};
use gtk::pango::{
    AttrColor, AttrFontFeatures, AttrInt, AttrList, FontDescription, Weight, SCALE as PANGO_SCALE,
};
use gtk::prelude::*;
use gtk::{DrawingArea, StateFlags, TickCallbackId};
use kanso_calendar_core::calendar::{step_month, CalendarLocaleNames, CivilDate};
use kanso_calendar_core::calendar_view::{
    clamped_glide_start, date_for_week_col, ease_out_cubic, ease_out_quart, month_anchor_week,
    row_iso_week_for_index, scroll_month_bracket, snap_month_for_scroll, week_col_of,
    week_index_of, year_block_start, CalendarCanvasMetrics, CalendarZoom, CanvasRect,
};
use kanso_calendar_core::model::PlansStore;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Fixed logical height of the unified calendar canvas across Days, Months, and Years.
pub const CALENDAR_CANVAS_HEIGHT_PX: i32 = 218;

const GLIDE_DURATION_MS: u64 = 205;
const GLIDE_CHAIN_DURATION_MS: u64 = 235;
const SNAP_DURATION_MS: u64 = 175;
const ZOOM_DURATION_MS: u64 = 165;
const PAGER_DURATION_MS: u64 = 175;
const TOUCHPAD_SETTLE_MS: u64 = 105;

/// Smooth touchpad scaling: ~2.35 week rows per GDK scroll unit so a light two-finger swipe
/// effortlessly glides across a full month without tedious repeated gestures.
const TOUCHPAD_ROWS_PER_UNIT: f64 = 2.35;
/// Lower threshold for hi-res mouse wheels sending sub-unit smooth deltas (`|dy| < 0.65`).
const MOUSE_HIRES_THRESHOLD: f64 = 0.60;

#[derive(Debug, Clone, Copy)]
struct ScrollAnim {
    start_row: f64,
    target_row: f64,
    started_at: Instant,
    duration: Duration,
}

#[derive(Debug, Clone, Copy)]
struct ZoomAnim {
    from_zoom: CalendarZoom,
    to_zoom: CalendarZoom,
    from_year: i32,
    from_month: u8,
    from_scroll_row: f64,
    started_at: Instant,
    duration: Duration,
}

#[derive(Debug, Clone, Copy)]
struct PagerAnim {
    from_year: i32,
    direction: f64,
    started_at: Instant,
    duration: Duration,
}

#[derive(Debug, Clone, Copy)]
struct CanvasPalette {
    fg: RGBA,
    fg_muted: RGBA,
    accent: RGBA,
    accent_text: RGBA,
    accent_fg: RGBA,
    focus_ring: RGBA,
    active_bg: RGBA,
    hover_bg: RGBA,
    control_bg: RGBA,
    border: RGBA,
    subtle_border: RGBA,
    is_light: bool,
}

type HeaderChangeCb = Box<dyn Fn(i32, u8, CalendarZoom)>;
type DateSelectCb = Box<dyn Fn(CivilDate, bool)>;

struct CanvasInner {
    area: DrawingArea,
    today: CivilDate,
    selected_date: CivilDate,
    view_year: i32,
    view_month: u8,
    zoom: CalendarZoom,
    week_starts_on_sunday: bool,
    show_week_numbers: bool,
    locale_names: CalendarLocaleNames,

    // Lightweight plan indicator indices synced from PlansStore
    day_plan_counts: HashMap<CivilDate, usize>,
    month_has_plans: HashSet<(i32, u8)>,
    year_has_plans: HashSet<i32>,

    // Continuous scroll & animation state
    scroll_row: f64,
    scroll_anim: Option<ScrollAnim>,
    zoom_anim: Option<ZoomAnim>,
    pager_anim: Option<PagerAnim>,
    smooth_last_dy_rows: f64,
    mouse_scroll_accum: f64,
    snap_timer: Option<SourceId>,
    tick_id: Option<TickCallbackId>,

    // Hover & cursor spotlight state
    hover_pos: Option<(f64, f64)>,
    hover_day: Option<CivilDate>,
    hover_month: Option<u8>,
    hover_year: Option<i32>,
    pointer_cursor_active: bool,

    // Cached last emitted header tuple to avoid redundant UI label updates
    last_emitted_header: (i32, u8, CalendarZoom),

    on_header_change: Option<HeaderChangeCb>,
    on_date_select: Option<DateSelectCb>,
}

impl CanvasInner {
    fn is_animating(&self) -> bool {
        self.scroll_anim.is_some() || self.zoom_anim.is_some() || self.pager_anim.is_some()
    }

    fn animations_enabled() -> bool {
        gtk::Settings::default()
            .map(|s| s.is_gtk_enable_animations())
            .unwrap_or(true)
    }

    fn cancel_snap_timer(&mut self) {
        if let Some(src) = self.snap_timer.take() {
            src.remove();
        }
    }

    fn stop_tick(&mut self) {
        if let Some(tk) = self.tick_id.take() {
            tk.remove();
        }
    }

    fn header_ym(&self) -> (i32, u8) {
        if self.zoom == CalendarZoom::Days && self.scroll_anim.is_none() {
            scroll_month_bracket(self.scroll_row, self.week_starts_on_sunday).dominant_month()
        } else {
            (self.view_year, self.view_month)
        }
    }

    fn update_hover_from_pos(&mut self) {
        let Some((x, y)) = self.hover_pos else {
            self.hover_day = None;
            self.hover_month = None;
            self.hover_year = None;
            return;
        };
        let m = CalendarCanvasMetrics::new(
            f64::from(self.area.allocated_width()),
            f64::from(self.area.allocated_height()),
            self.show_week_numbers,
        );
        match self.zoom {
            CalendarZoom::Days => {
                self.hover_day = m.hit_test_day(x, y, self.scroll_row, self.week_starts_on_sunday);
                self.hover_month = None;
                self.hover_year = None;
            }
            CalendarZoom::Months => {
                self.hover_day = None;
                self.hover_month = m.hit_test_month(x, y);
                self.hover_year = None;
            }
            CalendarZoom::Years => {
                self.hover_day = None;
                self.hover_month = None;
                self.hover_year = m.hit_test_year(x, y, year_block_start(self.view_year));
            }
        }
    }

    fn sync_cursor(&mut self) {
        let over_cell =
            self.hover_day.is_some() || self.hover_month.is_some() || self.hover_year.is_some();
        if over_cell == self.pointer_cursor_active {
            return;
        }
        self.pointer_cursor_active = over_cell;
        if let Some(gdk_win) = self.area.window() {
            if over_cell {
                let cursor = Cursor::from_name(&gdk_win.display(), "pointer");
                gdk_win.set_cursor(cursor.as_ref());
            } else {
                gdk_win.set_cursor(None);
            }
        }
    }

    fn clear_hover(&mut self) {
        let had = self.hover_pos.is_some()
            || self.hover_day.is_some()
            || self.hover_month.is_some()
            || self.hover_year.is_some();
        self.hover_pos = None;
        self.hover_day = None;
        self.hover_month = None;
        self.hover_year = None;
        self.pointer_cursor_active = false;
        if let Some(gdk_win) = self.area.window() {
            gdk_win.set_cursor(None);
        }
        if had {
            self.area.queue_draw();
        }
    }
}

#[derive(Clone)]
pub struct CalendarCanvas {
    inner: Rc<RefCell<CanvasInner>>,
}

impl CalendarCanvas {
    pub fn new(
        today: CivilDate,
        week_starts_on_sunday: bool,
        show_week_numbers: bool,
        locale_names: CalendarLocaleNames,
    ) -> Self {
        let area = DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_can_focus(true);
        area.set_size_request(-1, CALENDAR_CANVAS_HEIGHT_PX);
        if let Some(a) = area.accessible() {
            a.set_name("Calendar date grid");
        }
        area.add_events(
            EventMask::BUTTON_PRESS_MASK
                | EventMask::POINTER_MOTION_MASK
                | EventMask::LEAVE_NOTIFY_MASK
                | EventMask::SCROLL_MASK
                | EventMask::SMOOTH_SCROLL_MASK
                | EventMask::FOCUS_CHANGE_MASK,
        );

        let initial_row = month_anchor_week(today.year, today.month, week_starts_on_sunday) as f64;
        let inner = Rc::new(RefCell::new(CanvasInner {
            area: area.clone(),
            today,
            selected_date: today,
            view_year: today.year,
            view_month: today.month,
            zoom: CalendarZoom::Days,
            week_starts_on_sunday,
            show_week_numbers,
            locale_names,
            day_plan_counts: HashMap::new(),
            month_has_plans: HashSet::new(),
            year_has_plans: HashSet::new(),
            scroll_row: initial_row,
            scroll_anim: None,
            zoom_anim: None,
            pager_anim: None,
            smooth_last_dy_rows: 0.0,
            mouse_scroll_accum: 0.0,
            snap_timer: None,
            tick_id: None,
            hover_pos: None,
            hover_day: None,
            hover_month: None,
            hover_year: None,
            pointer_cursor_active: false,
            last_emitted_header: (today.year, today.month, CalendarZoom::Days),
            on_header_change: None,
            on_date_select: None,
        }));

        let canvas = Self {
            inner: Rc::clone(&inner),
        };

        // Cairo render signal
        {
            let inner_draw = Rc::clone(&inner);
            area.connect_draw(move |da, cr| {
                if let Ok(st) = inner_draw.try_borrow() {
                    draw_canvas(da, cr, &st);
                }
                glib::Propagation::Stop
            });
        }

        // Hover tracking & cursor spotlight
        {
            let inner_motion = Rc::clone(&inner);
            area.connect_motion_notify_event(move |_, ev| {
                let pos = ev.position();
                if let Ok(mut st) = inner_motion.try_borrow_mut() {
                    st.hover_pos = Some(pos);
                    st.update_hover_from_pos();
                    st.sync_cursor();
                    st.area.queue_draw();
                }
                glib::Propagation::Proceed
            });
        }
        {
            let inner_leave = Rc::clone(&inner);
            area.connect_leave_notify_event(move |_, _| {
                if let Ok(mut st) = inner_leave.try_borrow_mut() {
                    st.clear_hover();
                }
                glib::Propagation::Proceed
            });
        }
        {
            let inner_hide = Rc::clone(&inner);
            area.connect_hide(move |_| {
                if let Ok(mut st) = inner_hide.try_borrow_mut() {
                    st.clear_hover();
                }
            });
        }
        {
            let inner_unmap = Rc::clone(&inner);
            area.connect_unmap(move |_| {
                if let Ok(mut st) = inner_unmap.try_borrow_mut() {
                    st.clear_hover();
                }
            });
        }

        // Redraw when keyboard focus enters or leaves the date grid.
        area.connect_focus_in_event(|da, _| {
            da.queue_draw();
            glib::Propagation::Proceed
        });
        area.connect_focus_out_event(|da, _| {
            da.queue_draw();
            glib::Propagation::Proceed
        });

        // Click & double-click handling
        {
            let canvas_click = canvas.clone();
            area.connect_button_press_event(move |da, ev| {
                if ev.button() != 1 {
                    return glib::Propagation::Proceed;
                }
                // Move focus to the calendar canvas so arrow/Home/PageUp/Down shortcuts work immediately.
                da.grab_focus();
                let is_double = ev.event_type() == EventType::DoubleButtonPress;
                let (x, y) = ev.position();
                canvas_click.handle_click(x, y, is_double);
                glib::Propagation::Stop
            });
        }

        canvas
    }

    pub fn widget(&self) -> DrawingArea {
        self.inner.borrow().area.clone()
    }

    pub fn set_callbacks<H, S>(&self, on_header_change: H, on_date_select: S)
    where
        H: Fn(i32, u8, CalendarZoom) + 'static,
        S: Fn(CivilDate, bool) + 'static,
    {
        let mut st = self.inner.borrow_mut();
        st.on_header_change = Some(Box::new(on_header_change));
        st.on_date_select = Some(Box::new(on_date_select));
    }

    pub fn zoom(&self) -> CalendarZoom {
        self.inner.borrow().zoom
    }

    pub fn view_ym(&self) -> (i32, u8) {
        let st = self.inner.borrow();
        (st.view_year, st.view_month)
    }

    pub fn sync_config(
        &self,
        week_starts_on_sunday: bool,
        show_week_numbers: bool,
        locale_names: CalendarLocaleNames,
    ) {
        let mut st = self.inner.borrow_mut();
        let sun_changed = st.week_starts_on_sunday != week_starts_on_sunday;
        st.week_starts_on_sunday = week_starts_on_sunday;
        st.show_week_numbers = show_week_numbers;
        st.locale_names = locale_names;
        if sun_changed {
            st.scroll_anim = None;
            st.scroll_row =
                month_anchor_week(st.view_year, st.view_month, week_starts_on_sunday) as f64;
        }
        st.area.queue_draw();
    }

    pub fn sync_dates(&self, today: CivilDate, selected_date: CivilDate) {
        let mut st = self.inner.borrow_mut();
        st.today = today;
        st.selected_date = selected_date;
        st.area.queue_draw();
    }

    pub fn sync_plans(&self, plans: &PlansStore) {
        let mut st = self.inner.borrow_mut();
        st.day_plan_counts.clear();
        st.month_has_plans.clear();
        st.year_has_plans.clear();
        for (key, day) in &plans.days {
            let cnt = day.active_count();
            if cnt == 0 {
                continue;
            }
            if let Some(date) = CivilDate::parse_key(key) {
                st.day_plan_counts.insert(date, cnt);
                st.month_has_plans.insert((date.year, date.month));
                st.year_has_plans.insert(date.year);
            }
        }
        st.area.queue_draw();
    }

    /// Cancels animations and snaps cleanly to `(year, month)` in `Days` mode without animating
    /// (used when hiding/reopening the widget).
    pub fn reset_instant(&self, year: i32, month: u8, today: CivilDate, selected: CivilDate) {
        {
            let mut st = self.inner.borrow_mut();
            st.cancel_snap_timer();
            st.stop_tick();
            st.scroll_anim = None;
            st.zoom_anim = None;
            st.pager_anim = None;
            st.smooth_last_dy_rows = 0.0;
            st.mouse_scroll_accum = 0.0;
            st.today = today;
            st.selected_date = selected;
            st.view_year = year;
            st.view_month = month;
            st.zoom = CalendarZoom::Days;
            st.scroll_row = month_anchor_week(year, month, st.week_starts_on_sunday) as f64;
            st.clear_hover();
            st.area.queue_draw();
        }
        self.emit_header_if_changed(true);
    }

    /// Smoothly transitions to `target_zoom` (Days, Months, or Years) with scale + crossfade.
    pub fn set_zoom(&self, target_zoom: CalendarZoom, animate: bool) {
        self.set_zoom_with_origin(target_zoom, animate, None);
    }

    fn set_zoom_with_origin(
        &self,
        target_zoom: CalendarZoom,
        animate: bool,
        origin_ym: Option<(i32, u8)>,
    ) {
        let should_tick = {
            let mut st = self.inner.borrow_mut();
            if st.zoom == target_zoom {
                return;
            }
            st.cancel_snap_timer();
            st.pager_anim = None;
            st.mouse_scroll_accum = 0.0;

            let from_zoom = st.zoom;
            let (from_year, from_month) = origin_ym.unwrap_or((st.view_year, st.view_month));
            let from_scroll_row = st.scroll_row;

            if target_zoom == CalendarZoom::Days {
                st.scroll_anim = None;
                st.scroll_row =
                    month_anchor_week(st.view_year, st.view_month, st.week_starts_on_sunday) as f64;
            }

            st.zoom = target_zoom;
            if animate && CanvasInner::animations_enabled() && st.area.is_mapped() {
                st.zoom_anim = Some(ZoomAnim {
                    from_zoom,
                    to_zoom: target_zoom,
                    from_year,
                    from_month,
                    from_scroll_row,
                    started_at: Instant::now(),
                    duration: Duration::from_millis(ZOOM_DURATION_MS),
                });
                true
            } else {
                st.zoom_anim = None;
                false
            }
        };

        if should_tick {
            self.ensure_tick();
        }
        {
            let mut st = self.inner.borrow_mut();
            st.update_hover_from_pos();
            st.sync_cursor();
            st.area.queue_draw();
        }
        self.emit_header_if_changed(false);
    }

    /// Moves keyboard selection inside the 4x3 Months or Years picker by `delta` tiles
    /// (`-1`/`+1` horizontally, `-4`/`+4` vertically).
    pub fn step_picker_selection(&self, delta: i32) {
        if delta == 0 {
            return;
        }
        let should_tick = {
            let mut st = self.inner.borrow_mut();
            match st.zoom {
                CalendarZoom::Days => return,
                CalendarZoom::Months => {
                    let from_year = st.view_year;
                    let (ny, nm) = step_month(st.view_year, st.view_month, delta);
                    let ny = ny.clamp(1900, 2999);
                    st.view_year = ny;
                    st.view_month = nm;
                    if ny != from_year && CanvasInner::animations_enabled() && st.area.is_mapped() {
                        st.pager_anim = Some(PagerAnim {
                            from_year,
                            direction: if ny > from_year { 1.0 } else { -1.0 },
                            started_at: Instant::now(),
                            duration: Duration::from_millis(PAGER_DURATION_MS),
                        });
                        true
                    } else {
                        false
                    }
                }
                CalendarZoom::Years => {
                    let from_year = st.view_year;
                    let from_block = year_block_start(from_year);
                    let ny = (from_year + delta).clamp(1900, 2999);
                    if ny == from_year {
                        return;
                    }
                    st.view_year = ny;
                    let next_block = year_block_start(ny);
                    if next_block != from_block
                        && CanvasInner::animations_enabled()
                        && st.area.is_mapped()
                    {
                        st.pager_anim = Some(PagerAnim {
                            from_year,
                            direction: if next_block > from_block { 1.0 } else { -1.0 },
                            started_at: Instant::now(),
                            duration: Duration::from_millis(PAGER_DURATION_MS),
                        });
                        true
                    } else {
                        false
                    }
                }
            }
        };
        if should_tick {
            self.ensure_tick();
        }
        self.inner.borrow().area.queue_draw();
        self.emit_header_if_changed(false);
    }

    /// Confirms the currently highlighted Month or Year tile via Enter and glides back to Days.
    pub fn confirm_picker_selection(&self) {
        let (zoom, y, m) = {
            let st = self.inner.borrow();
            (st.zoom, st.view_year, st.view_month)
        };
        if zoom != CalendarZoom::Days {
            self.glide_to_month(y, m, true);
        }
    }

    /// Steps forward or backward by `delta` units according to active zoom:
    /// - Days: `delta` months (smooth vertical week-strip glide, chaining rapid steps!)
    /// - Months: `delta` years (smooth vertical page slide)
    /// - Years: `delta * 12` years (smooth vertical page slide)
    pub fn step_page(&self, delta: i32) {
        if delta == 0 {
            return;
        }
        let zoom = self.inner.borrow().zoom;
        match zoom {
            CalendarZoom::Days => {
                let (ny, nm) = {
                    let st = self.inner.borrow();
                    step_month(st.view_year, st.view_month, delta)
                };
                self.glide_to_month(ny, nm, true);
            }
            CalendarZoom::Months => {
                self.slide_picker_year(delta);
            }
            CalendarZoom::Years => {
                self.slide_picker_year(delta * 12);
            }
        }
    }

    /// Smoothly glides the Days view to `(year, month)` (switching out of Months/Years if needed).
    pub fn glide_to_month(&self, year: i32, month: u8, animate: bool) {
        let need_zoom_to_days = self.inner.borrow().zoom != CalendarZoom::Days;
        if need_zoom_to_days {
            let origin = {
                let mut st = self.inner.borrow_mut();
                let prev = (st.view_year, st.view_month);
                st.view_year = year;
                st.view_month = month;
                prev
            };
            self.set_zoom_with_origin(CalendarZoom::Days, animate, Some(origin));
            return;
        }

        let should_tick = {
            let mut st = self.inner.borrow_mut();
            st.cancel_snap_timer();
            st.smooth_last_dy_rows = 0.0;
            let was_gliding = st.scroll_anim.is_some();
            st.view_year = year;
            st.view_month = month;
            let target_row = month_anchor_week(year, month, st.week_starts_on_sunday) as f64;

            if animate && CanvasInner::animations_enabled() && st.area.is_mapped() {
                let start_row = clamped_glide_start(st.scroll_row, target_row);
                if (target_row - start_row).abs() < 0.01 {
                    st.scroll_row = target_row;
                    st.scroll_anim = None;
                    false
                } else {
                    st.scroll_row = start_row;
                    let dur_ms = if was_gliding {
                        GLIDE_CHAIN_DURATION_MS
                    } else {
                        GLIDE_DURATION_MS
                    };
                    st.scroll_anim = Some(ScrollAnim {
                        start_row,
                        target_row,
                        started_at: Instant::now(),
                        duration: Duration::from_millis(dur_ms),
                    });
                    true
                }
            } else {
                st.scroll_row = target_row;
                st.scroll_anim = None;
                false
            }
        };

        if should_tick {
            self.ensure_tick();
        }
        self.inner.borrow().area.queue_draw();
        self.emit_header_if_changed(false);
    }

    /// Handles mouse-wheel and trackpad scroll events over the calendar pane.
    ///
    /// - Mouse wheel: 1 smooth month glide per detent (minimal steps, chains rapid clicks).
    /// - Touchpad: direct 1:1 native-framerate vertical gliding with directional magnetic snap
    ///   to month on finger release.
    pub fn handle_scroll_event(&self, ev: &EventScroll) -> bool {
        let zoom = self.inner.borrow().zoom;
        let is_touchpad = ev
            .device()
            .is_some_and(|d| d.source() == InputSource::Touchpad);

        match ev.direction() {
            ScrollDirection::Up => {
                self.inner.borrow_mut().mouse_scroll_accum = 0.0;
                self.step_page(-1);
                true
            }
            ScrollDirection::Down => {
                self.inner.borrow_mut().mouse_scroll_accum = 0.0;
                self.step_page(1);
                true
            }
            ScrollDirection::Smooth => {
                if ev.is_scroll_stop_event() {
                    if zoom == CalendarZoom::Days {
                        self.snap_after_touchpad();
                    }
                    self.inner.borrow_mut().mouse_scroll_accum = 0.0;
                    return true;
                }
                let (_, dy) = ev.scroll_deltas().unwrap_or((0.0, 0.0));
                if dy.abs() < 1e-4 {
                    return false;
                }

                // In Days mode, genuine touchpads drive the week strip smoothly 1:1 at native
                // framerate and magnetically snap on release. High-res mouse wheels fall through
                // to the detent accumulator below so single wheel notches never rubber-band back.
                if zoom == CalendarZoom::Days && is_touchpad {
                    self.apply_touchpad_delta(dy);
                    return true;
                }

                // Physical mouse wheel (standard detent |dy| >= 0.60, or hi-res wheel accumulation).
                let step = {
                    let mut st = self.inner.borrow_mut();
                    if dy.abs() >= MOUSE_HIRES_THRESHOLD {
                        st.mouse_scroll_accum = 0.0;
                        if dy > 0.0 {
                            1
                        } else {
                            -1
                        }
                    } else {
                        if (dy > 0.0 && st.mouse_scroll_accum < 0.0)
                            || (dy < 0.0 && st.mouse_scroll_accum > 0.0)
                        {
                            st.mouse_scroll_accum = 0.0;
                        }
                        st.mouse_scroll_accum += dy;
                        if st.mouse_scroll_accum >= MOUSE_HIRES_THRESHOLD {
                            st.mouse_scroll_accum -= MOUSE_HIRES_THRESHOLD;
                            1
                        } else if st.mouse_scroll_accum <= -MOUSE_HIRES_THRESHOLD {
                            st.mouse_scroll_accum += MOUSE_HIRES_THRESHOLD;
                            -1
                        } else {
                            0
                        }
                    }
                };
                if step != 0 {
                    self.step_page(step);
                }
                true
            }
            _ => false,
        }
    }

    fn apply_touchpad_delta(&self, dy: f64) {
        let delta_rows = dy * TOUCHPAD_ROWS_PER_UNIT;
        {
            let mut st = self.inner.borrow_mut();
            st.scroll_anim = None;
            st.scroll_row += delta_rows;
            st.smooth_last_dy_rows = delta_rows;
            let (dom_y, dom_m) =
                scroll_month_bracket(st.scroll_row, st.week_starts_on_sunday).dominant_month();
            st.view_year = dom_y;
            st.view_month = dom_m;
            st.update_hover_from_pos();
            st.sync_cursor();
            st.area.queue_draw();

            // Schedule a crisp magnetic month snap if no further scroll deltas arrive shortly.
            st.cancel_snap_timer();
            let this = self.clone();
            st.snap_timer = Some(glib::timeout_add_local_once(
                Duration::from_millis(TOUCHPAD_SETTLE_MS),
                move || {
                    this.inner.borrow_mut().snap_timer = None;
                    this.snap_after_touchpad();
                },
            ));
        }
        self.emit_header_if_changed(false);
    }

    fn snap_after_touchpad(&self) {
        let should_tick = {
            let mut st = self.inner.borrow_mut();
            st.cancel_snap_timer();
            if st.zoom != CalendarZoom::Days {
                return;
            }
            let (ty, tm) = snap_month_for_scroll(
                st.scroll_row,
                st.smooth_last_dy_rows,
                st.week_starts_on_sunday,
            );
            st.smooth_last_dy_rows = 0.0;
            st.view_year = ty;
            st.view_month = tm;
            let target_row = month_anchor_week(ty, tm, st.week_starts_on_sunday) as f64;
            if (target_row - st.scroll_row).abs() < 0.01
                || !CanvasInner::animations_enabled()
                || !st.area.is_mapped()
            {
                st.scroll_row = target_row;
                st.scroll_anim = None;
                false
            } else {
                st.scroll_anim = Some(ScrollAnim {
                    start_row: st.scroll_row,
                    target_row,
                    started_at: Instant::now(),
                    duration: Duration::from_millis(SNAP_DURATION_MS),
                });
                true
            }
        };

        if should_tick {
            self.ensure_tick();
        }
        self.inner.borrow().area.queue_draw();
        self.emit_header_if_changed(false);
    }

    fn slide_picker_year(&self, year_delta: i32) {
        let should_tick = {
            let mut st = self.inner.borrow_mut();
            let from_year = st.view_year;
            st.view_year = (st.view_year + year_delta).clamp(1900, 2999);
            if st.view_year == from_year {
                return;
            }
            if CanvasInner::animations_enabled() && st.area.is_mapped() {
                st.pager_anim = Some(PagerAnim {
                    from_year,
                    direction: if year_delta > 0 { 1.0 } else { -1.0 },
                    started_at: Instant::now(),
                    duration: Duration::from_millis(PAGER_DURATION_MS),
                });
                true
            } else {
                st.pager_anim = None;
                false
            }
        };
        if should_tick {
            self.ensure_tick();
        }
        self.inner.borrow().area.queue_draw();
        self.emit_header_if_changed(false);
    }

    fn handle_click(&self, x: f64, y: f64, is_double: bool) {
        enum Action {
            None,
            PickDate(CivilDate, bool),
            PickMonth(u8),
            PickYear(i32),
        }

        let action = {
            let st = self.inner.borrow();
            let m = CalendarCanvasMetrics::new(
                f64::from(st.area.allocated_width()),
                f64::from(st.area.allocated_height()),
                st.show_week_numbers,
            );
            match st.zoom {
                CalendarZoom::Days => {
                    if let Some(date) =
                        m.hit_test_day(x, y, st.scroll_row, st.week_starts_on_sunday)
                    {
                        Action::PickDate(date, is_double)
                    } else {
                        Action::None
                    }
                }
                CalendarZoom::Months => {
                    if let Some(month) = m.hit_test_month(x, y) {
                        Action::PickMonth(month)
                    } else {
                        Action::None
                    }
                }
                CalendarZoom::Years => {
                    if let Some(yr) = m.hit_test_year(x, y, year_block_start(st.view_year)) {
                        Action::PickYear(yr)
                    } else {
                        Action::None
                    }
                }
            }
        };

        match action {
            Action::None => {}
            Action::PickDate(date, open_plans) => {
                let need_glide = {
                    let mut st = self.inner.borrow_mut();
                    st.selected_date = date;
                    date.year != st.view_year || date.month != st.view_month
                };
                if need_glide {
                    self.glide_to_month(date.year, date.month, true);
                } else {
                    self.inner.borrow().area.queue_draw();
                }
                let cb_rc = Rc::clone(&self.inner);
                // Invoke callback outside mutable borrow.
                let st = cb_rc.borrow();
                if let Some(cb) = st.on_date_select.as_ref() {
                    cb(date, open_plans);
                }
            }
            Action::PickMonth(month) => {
                let year = self.inner.borrow().view_year;
                self.glide_to_month(year, month, true);
            }
            Action::PickYear(yr) => {
                let month = self.inner.borrow().view_month;
                self.glide_to_month(yr, month, true);
            }
        }
    }

    fn ensure_tick(&self) {
        let mut st = self.inner.borrow_mut();
        if st.tick_id.is_some() {
            return;
        }
        let area = st.area.clone();
        let this = self.clone();
        let tick_id = area.add_tick_callback(move |_, _| this.on_tick());
        st.tick_id = Some(tick_id);
    }

    fn on_tick(&self) -> ControlFlow {
        let (keep_going, header_changed) = {
            let mut st = self.inner.borrow_mut();
            let now = Instant::now();

            if let Some(anim) = st.scroll_anim {
                let t = (now.saturating_duration_since(anim.started_at).as_secs_f64()
                    / anim.duration.as_secs_f64().max(0.001))
                .clamp(0.0, 1.0);
                if t >= 1.0 {
                    st.scroll_row = anim.target_row;
                    st.scroll_anim = None;
                } else {
                    let e = ease_out_quart(t);
                    st.scroll_row = anim.start_row + (anim.target_row - anim.start_row) * e;
                }
            }

            if let Some(anim) = st.zoom_anim {
                let t = (now.saturating_duration_since(anim.started_at).as_secs_f64()
                    / anim.duration.as_secs_f64().max(0.001))
                .clamp(0.0, 1.0);
                if t >= 1.0 {
                    st.zoom_anim = None;
                }
            }

            if let Some(anim) = st.pager_anim {
                let t = (now.saturating_duration_since(anim.started_at).as_secs_f64()
                    / anim.duration.as_secs_f64().max(0.001))
                .clamp(0.0, 1.0);
                if t >= 1.0 {
                    st.pager_anim = None;
                }
            }

            st.update_hover_from_pos();
            st.sync_cursor();
            st.area.queue_draw();

            let (hy, hm) = st.header_ym();
            let cur_header = (hy, hm, st.zoom);
            let h_changed = cur_header != st.last_emitted_header;

            let still = st.is_animating();
            if !still {
                st.tick_id = None;
            }
            (still, h_changed)
        };

        if header_changed {
            self.emit_header_if_changed(false);
        }

        if keep_going {
            ControlFlow::Continue
        } else {
            ControlFlow::Break
        }
    }

    fn emit_header_if_changed(&self, force: bool) {
        let next = {
            let mut st = self.inner.borrow_mut();
            let (hy, hm) = st.header_ym();
            let tup = (hy, hm, st.zoom);
            if !force && tup == st.last_emitted_header {
                return;
            }
            st.last_emitted_header = tup;
            tup
        };
        let st = self.inner.borrow();
        if let Some(cb) = st.on_header_change.as_ref() {
            cb(next.0, next.1, next.2);
        }
    }
}

// =============================================================================
// Cairo + Pango Rendering
// =============================================================================

fn resolve_palette(area: &DrawingArea) -> CanvasPalette {
    let ctx = area.style_context();
    let bg = ctx
        .lookup_color("kanso_bg")
        .unwrap_or_else(|| RGBA::new(0.09, 0.09, 0.09, 0.5));
    let luma = 0.2126 * bg.red() + 0.7152 * bg.green() + 0.0722 * bg.blue();
    let is_light = luma > 0.52;

    let fg = ctx.lookup_color("kanso_fg").unwrap_or_else(|| {
        if is_light {
            RGBA::new(0.10, 0.10, 0.11, 1.0)
        } else {
            RGBA::new(0.95, 0.95, 0.95, 1.0)
        }
    });
    let fg_muted = ctx.lookup_color("kanso_fg_muted").unwrap_or_else(|| {
        if is_light {
            RGBA::new(0.40, 0.40, 0.44, 1.0)
        } else {
            RGBA::new(0.65, 0.65, 0.65, 1.0)
        }
    });
    let accent = ctx
        .lookup_color("kanso_accent")
        .unwrap_or_else(|| RGBA::new(0.894, 0.894, 0.906, 1.0));
    let accent_text = ctx
        .lookup_color("kanso_accent_text")
        .unwrap_or_else(|| RGBA::new(0.894, 0.894, 0.906, 1.0));
    let accent_fg = ctx
        .lookup_color("kanso_accent_fg")
        .unwrap_or_else(|| RGBA::new(0.08, 0.08, 0.08, 1.0));
    let focus_ring = ctx.lookup_color("kanso_focus_ring").unwrap_or_else(|| {
        if is_light {
            RGBA::new(0.251, 0.251, 0.251, 1.0)
        } else {
            RGBA::new(0.949, 0.949, 0.949, 1.0)
        }
    });
    let active_bg = ctx
        .lookup_color("kanso_active")
        .unwrap_or_else(|| RGBA::new(accent.red(), accent.green(), accent.blue(), 0.22));
    let hover_bg = ctx.lookup_color("kanso_hover").unwrap_or_else(|| {
        if is_light {
            RGBA::new(0.0, 0.0, 0.0, 0.07)
        } else {
            RGBA::new(1.0, 1.0, 1.0, 0.09)
        }
    });
    let border = ctx.lookup_color("kanso_border").unwrap_or_else(|| {
        if is_light {
            RGBA::new(0.0, 0.0, 0.0, 0.16)
        } else {
            RGBA::new(1.0, 1.0, 1.0, 0.11)
        }
    });
    let control_bg = ctx.lookup_color("kanso_control_bg").unwrap_or_else(|| {
        if is_light {
            RGBA::new(0.0, 0.0, 0.0, 0.045)
        } else {
            RGBA::new(1.0, 1.0, 1.0, 0.045)
        }
    });
    let subtle_border = ctx.lookup_color("kanso_subtle_border").unwrap_or_else(|| {
        if is_light {
            RGBA::new(0.0, 0.0, 0.0, 0.09)
        } else {
            RGBA::new(1.0, 1.0, 1.0, 0.05)
        }
    });

    CanvasPalette {
        fg,
        fg_muted,
        accent,
        accent_text,
        accent_fg,
        focus_ring,
        active_bg,
        hover_bg,
        control_bg,
        border,
        subtle_border,
        is_light,
    }
}

fn draw_canvas(area: &DrawingArea, cr: &Context, st: &CanvasInner) {
    let w = f64::from(area.allocated_width());
    let h = f64::from(area.allocated_height());
    if w <= 2.0 || h <= 2.0 {
        return;
    }

    let palette = resolve_palette(area);
    let metrics = CalendarCanvasMetrics::new(w, h, st.show_week_numbers);
    let ctx = area.style_context();
    let base_font = ctx.font(StateFlags::NORMAL);

    if let Some(anim) = st.zoom_anim {
        let t = (anim.started_at.elapsed().as_secs_f64() / anim.duration.as_secs_f64().max(0.001))
            .clamp(0.0, 1.0);
        let e = ease_out_cubic(t);
        let zoom_rank = |z: CalendarZoom| match z {
            CalendarZoom::Days => 0i32,
            CalendarZoom::Months => 1,
            CalendarZoom::Years => 2,
        };
        let zooming_out = zoom_rank(anim.to_zoom) > zoom_rank(anim.from_zoom);
        let out_scale = if zooming_out {
            1.0 - 0.065 * e
        } else {
            1.0 + 0.065 * e
        };
        let in_scale = if zooming_out {
            1.065 - 0.065 * e
        } else {
            0.935 + 0.065 * e
        };

        // Outgoing view
        let out_alpha = 1.0 - e;
        if out_alpha > 0.01 {
            let _ = cr.save();
            cr.push_group();
            apply_center_scale(cr, w, h, out_scale);
            draw_zoom_layer(
                area,
                cr,
                st,
                &metrics,
                &palette,
                &base_font,
                anim.from_zoom,
                anim.from_year,
                anim.from_month,
                anim.from_scroll_row,
                false,
            );
            let _ = cr.pop_group_to_source();
            let _ = cr.paint_with_alpha(out_alpha);
            let _ = cr.restore();
        }

        // Incoming view
        if e > 0.01 {
            let _ = cr.save();
            cr.push_group();
            apply_center_scale(cr, w, h, in_scale);
            draw_zoom_layer(
                area,
                cr,
                st,
                &metrics,
                &palette,
                &base_font,
                anim.to_zoom,
                st.view_year,
                st.view_month,
                st.scroll_row,
                true,
            );
            let _ = cr.pop_group_to_source();
            let _ = cr.paint_with_alpha(e);
            let _ = cr.restore();
        }
        return;
    }

    draw_zoom_layer(
        area,
        cr,
        st,
        &metrics,
        &palette,
        &base_font,
        st.zoom,
        st.view_year,
        st.view_month,
        st.scroll_row,
        true,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_zoom_layer(
    area: &DrawingArea,
    cr: &Context,
    st: &CanvasInner,
    metrics: &CalendarCanvasMetrics,
    palette: &CanvasPalette,
    base_font: &FontDescription,
    zoom: CalendarZoom,
    view_year: i32,
    view_month: u8,
    scroll_row: f64,
    interactive: bool,
) {
    match zoom {
        CalendarZoom::Days => {
            draw_days_view(
                area,
                cr,
                st,
                metrics,
                palette,
                base_font,
                scroll_row,
                interactive,
            );
        }
        CalendarZoom::Months | CalendarZoom::Years => {
            draw_picker_view(
                area,
                cr,
                st,
                metrics,
                palette,
                base_font,
                zoom,
                view_year,
                view_month,
                interactive,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_days_view(
    area: &DrawingArea,
    cr: &Context,
    st: &CanvasInner,
    metrics: &CalendarCanvasMetrics,
    palette: &CanvasPalette,
    base_font: &FontDescription,
    scroll_row: f64,
    interactive: bool,
) {
    let bracket = scroll_month_bracket(scroll_row, st.week_starts_on_sunday);
    let (dom_y, dom_m) = bracket.dominant_month();
    let today_in_dom = dom_y == st.today.year && dom_m == st.today.month;
    let today_col = week_col_of(st.today, st.week_starts_on_sunday);

    // 1. Sticky Weekday Header Bar
    if metrics.show_week_numbers {
        draw_centered_text(
            area,
            cr,
            "W",
            CanvasRect {
                x: 0.0,
                y: 0.0,
                w: metrics.wk_col_w,
                h: metrics.header_h,
            },
            base_font,
            0.70,
            Weight::Bold,
            palette.fg_muted,
            0.52,
            false,
        );

        // Subtle vertical rail divider separating ISO week numbers from day grid
        cr.set_line_width(1.0);
        set_rgba(cr, palette.border, palette.border.alpha().max(0.10) * 0.75);
        let div_x = (metrics.wk_col_w + 2.0).round() + 0.5;
        cr.move_to(div_x, 3.0);
        cr.line_to(div_x, metrics.height - 3.0);
        let _ = cr.stroke();
    }

    let wd_headers = st.locale_names.weekday_headers(st.week_starts_on_sunday);
    for (col_idx, wd) in wd_headers.iter().enumerate() {
        let col = col_idx as u8;
        let is_weekend_col = if st.week_starts_on_sunday {
            col == 0 || col == 6
        } else {
            col == 5 || col == 6
        };
        let is_today_col = today_in_dom && col == today_col;
        let (color, alpha, weight) = if is_today_col {
            (palette.accent_text, 0.92, Weight::Bold)
        } else if is_weekend_col {
            (palette.fg_muted, 0.62, Weight::Semibold)
        } else {
            (palette.fg_muted, 0.88, Weight::Semibold)
        };
        draw_centered_text(
            area,
            cr,
            wd,
            CanvasRect {
                x: metrics.grid_x + f64::from(col) * metrics.col_w,
                y: 0.0,
                w: metrics.col_w,
                h: metrics.header_h,
            },
            base_font,
            0.78,
            weight,
            color,
            alpha,
            false,
        );
    }

    // Crisp hairline under the sticky weekday header
    cr.set_line_width(1.0);
    set_rgba(cr, palette.border, palette.border.alpha().max(0.10) * 0.65);
    let line_y = (metrics.header_h + 0.5).floor() + 0.5;
    cr.move_to(metrics.grid_x + 2.0, line_y);
    cr.line_to(metrics.width - 2.0, line_y);
    let _ = cr.stroke();

    // 2. Clipped Continuous Week Rows
    let is_moving = (scroll_row - scroll_row.round()).abs() > 0.008 || st.scroll_anim.is_some();
    let show_focus_mark = interactive && area.has_visible_focus();

    let _ = cr.save();
    cr.rectangle(0.0, metrics.grid_y, metrics.width, metrics.grid_h);
    cr.clip();

    if is_moving {
        cr.push_group();
    }

    let selected_week = week_index_of(st.selected_date, st.week_starts_on_sunday);
    let selected_iso_week = st.selected_date.iso_week();
    let first_week = scroll_row.floor() as i64 - 1;
    let last_week = (scroll_row + CalendarCanvasMetrics::VISIBLE_ROWS as f64).ceil() as i64 + 1;

    for w in first_week..=last_week {
        let row_top = metrics.grid_y + ((w as f64) - scroll_row) * metrics.row_h;
        if row_top + metrics.row_h < metrics.grid_y - 2.0 || row_top > metrics.height + 2.0 {
            continue;
        }

        // ISO week number on the left rail
        if metrics.show_week_numbers {
            let iso_wk = row_iso_week_for_index(w, st.week_starts_on_sunday);
            // Match the exact ISO week shown in the footer (even when week_starts_on_sunday
            // places Sunday in a different visual row from Mon-Sat of its ISO week).
            let is_sel_wk = iso_wk == selected_iso_week && (w - selected_week).abs() <= 1;
            let (wk_color, wk_alpha, wk_weight) = if is_sel_wk {
                (palette.fg, 0.72, Weight::Semibold)
            } else {
                (palette.fg_muted, 0.45, Weight::Normal)
            };
            draw_centered_text(
                area,
                cr,
                &iso_wk.to_string(),
                CanvasRect {
                    x: 0.0,
                    y: row_top,
                    w: metrics.wk_col_w,
                    h: metrics.row_h,
                },
                base_font,
                0.70,
                wk_weight,
                wk_color,
                wk_alpha,
                true,
            );
        }

        for col in 0..7u8 {
            let date = date_for_week_col(w, col, st.week_starts_on_sunday);
            let pill = metrics.day_pill_rect(w, col, scroll_row);
            let prom = bracket.prominence_for(date.year, date.month);
            let is_today = date == st.today;
            let is_selected = date == st.selected_date;
            let is_hovered = interactive && st.hover_day == Some(date);
            let is_weekend = date.is_weekend();
            let plan_dots = st.day_plan_counts.get(&date).copied().unwrap_or(0).min(3);

            // Subtle Acrylic cursor spotlight on nearby cells
            if interactive && !is_today && !is_selected {
                if let Some((hx, hy)) = st.hover_pos {
                    let cx = pill.x + pill.w * 0.5;
                    let cy = pill.y + pill.h * 0.5;
                    let dist = ((hx - cx).powi(2) + (hy - cy).powi(2)).sqrt();
                    if dist < 64.0 {
                        let glow = (1.0 - dist / 64.0).powi(2);
                        rounded_rect(
                            cr,
                            pill.x + 0.5,
                            pill.y + 0.5,
                            pill.w - 1.0,
                            pill.h - 1.0,
                            8.0,
                        );
                        cr.set_line_width(1.0);
                        let rim_a = if palette.is_light { 0.14 } else { 0.18 };
                        set_rgba(cr, palette.fg, rim_a * glow);
                        let _ = cr.stroke();
                    }
                }
            }

            // Cell background & outline
            if is_today {
                let today_fill_alpha = 0.72 + 0.28 * prom;
                rounded_rect(cr, pill.x, pill.y, pill.w, pill.h, 8.0);
                set_rgba(cr, palette.accent, today_fill_alpha);
                let _ = cr.fill();

                if is_selected {
                    rounded_rect(
                        cr,
                        pill.x + 2.0,
                        pill.y + 2.0,
                        (pill.w - 4.0).max(1.0),
                        (pill.h - 4.0).max(1.0),
                        6.0,
                    );
                    cr.set_line_width(1.3);
                    set_rgba(cr, palette.accent_fg, 0.42);
                    let _ = cr.stroke();
                }
                if is_hovered {
                    rounded_rect(cr, pill.x, pill.y, pill.w, pill.h, 8.0);
                    set_rgba(cr, palette.accent_fg, 0.14);
                    let _ = cr.fill();
                }
            } else if is_selected {
                rounded_rect(cr, pill.x, pill.y, pill.w, pill.h, 8.0);
                let base_a = palette.active_bg.alpha().max(0.20) * (0.68 + 0.32 * prom);
                set_rgba(
                    cr,
                    palette.active_bg,
                    if is_hovered {
                        (base_a + 0.08).min(0.42)
                    } else {
                        base_a
                    },
                );
                let _ = cr.fill();

                rounded_rect(
                    cr,
                    pill.x + 0.7,
                    pill.y + 0.7,
                    pill.w - 1.4,
                    pill.h - 1.4,
                    7.5,
                );
                cr.set_line_width(1.35);
                set_rgba(cr, palette.accent, if is_hovered { 1.0 } else { 0.90 });
                let _ = cr.stroke();
            } else if is_hovered {
                rounded_rect(cr, pill.x, pill.y, pill.w, pill.h, 8.0);
                set_rgba(cr, palette.hover_bg, palette.hover_bg.alpha().max(0.09));
                let _ = cr.fill();

                rounded_rect(
                    cr,
                    pill.x + 0.5,
                    pill.y + 0.5,
                    pill.w - 1.0,
                    pill.h - 1.0,
                    7.5,
                );
                cr.set_line_width(1.0);
                set_rgba(cr, palette.border, palette.border.alpha().max(0.12));
                let _ = cr.stroke();
            }

            // Micro month tag on day 1 of adjacent/entering months, smoothly fading out as it
            // becomes the focal month so the numeral never pops vertically mid-glide.
            let tag_fade = if date.day == 1 && !is_today {
                (1.0 - prom * 1.45).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if tag_fade > 0.02 {
                let tag = st.locale_names.month_short(date.month);
                let tag_color = if is_moving {
                    palette.accent_text
                } else {
                    palette.fg_muted
                };
                let tag_alpha = (if is_moving { 0.84 } else { 0.64 }) * tag_fade;
                draw_centered_text(
                    area,
                    cr,
                    tag,
                    CanvasRect {
                        x: pill.x,
                        y: pill.y,
                        w: pill.w,
                        h: 9.0,
                    },
                    base_font,
                    0.56,
                    Weight::Bold,
                    tag_color,
                    tag_alpha,
                    false,
                );
            }

            // Day numeral
            let (text_color, text_alpha, weight) = if is_today {
                (palette.accent_fg, 1.0, Weight::Bold)
            } else if is_selected {
                (palette.fg, 0.98, Weight::Bold)
            } else {
                let a = if is_weekend {
                    0.30 + 0.44 * prom
                } else {
                    0.35 + 0.65 * prom
                };
                let wgt = if prom >= 0.55 && !is_weekend {
                    Weight::Medium
                } else {
                    Weight::Normal
                };
                (palette.fg, a, wgt)
            };

            let num_scale = 1.0 - 0.16 * tag_fade;
            draw_centered_text(
                area,
                cr,
                &date.day.to_string(),
                pill,
                base_font,
                num_scale,
                weight,
                text_color,
                text_alpha,
                true,
            );

            // Up to 3 active plan dots nestled cleanly at the bottom of the cell
            if plan_dots > 0 {
                let dot_r = if tag_fade > 0.02 { 1.35 } else { 1.6 };
                let spacing = 5.0;
                let total_w = (plan_dots.saturating_sub(1) as f64) * spacing;
                let start_x = pill.x + (pill.w - total_w) * 0.5;
                let dot_y = if is_selected && show_focus_mark {
                    pill.y + pill.h - 5.5
                } else {
                    pill.y + pill.h - 3.5
                };
                let (dot_col, dot_a) = if is_today {
                    (palette.accent_fg, 0.85)
                } else {
                    (palette.accent, 0.52 + 0.48 * prom)
                };
                set_rgba(cr, dot_col, dot_a);
                for i in 0..plan_dots {
                    cr.arc(start_x + (i as f64) * spacing, dot_y, dot_r, 0.0, 2.0 * PI);
                    let _ = cr.fill();
                }
            }

            if is_selected && show_focus_mark {
                let focus_col = if is_today {
                    palette.accent_fg
                } else {
                    palette.focus_ring
                };
                draw_focus_underbar(cr, pill, focus_col);
            }
        }
    }

    // Soft top & bottom edge feather while scrolling so rows melt organically into the Acrylic glass
    if is_moving {
        let feather = 13.0_f64.min(metrics.grid_h * 0.18);
        let mask = LinearGradient::new(0.0, metrics.grid_y, 0.0, metrics.grid_y + metrics.grid_h);
        let top_stop = (feather / metrics.grid_h).clamp(0.02, 0.25);
        let bot_stop = (1.0 - top_stop).clamp(0.75, 0.98);
        mask.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
        mask.add_color_stop_rgba(top_stop, 0.0, 0.0, 0.0, 1.0);
        mask.add_color_stop_rgba(bot_stop, 0.0, 0.0, 0.0, 1.0);
        mask.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);

        cr.set_operator(Operator::DestIn);
        let _ = cr.set_source(&mask);
        let _ = cr.paint();

        let _ = cr.pop_group_to_source();
        cr.set_operator(Operator::Over);
        let _ = cr.paint();
    }

    let _ = cr.restore();
}

#[allow(clippy::too_many_arguments)]
fn draw_picker_view(
    area: &DrawingArea,
    cr: &Context,
    st: &CanvasInner,
    metrics: &CalendarCanvasMetrics,
    palette: &CanvasPalette,
    base_font: &FontDescription,
    zoom: CalendarZoom,
    view_year: i32,
    view_month: u8,
    interactive: bool,
) {
    if let Some(anim) = st.pager_anim {
        let t = (anim.started_at.elapsed().as_secs_f64() / anim.duration.as_secs_f64().max(0.001))
            .clamp(0.0, 1.0);
        let e = ease_out_quart(t);
        let travel = 28.0;

        let _ = cr.save();
        cr.rectangle(0.0, 0.0, metrics.width, metrics.height);
        cr.clip();

        // Outgoing page
        if 1.0 - e > 0.01 {
            let _ = cr.save();
            cr.push_group();
            cr.translate(0.0, -anim.direction * travel * e);
            draw_picker_grid(
                area,
                cr,
                st,
                metrics,
                palette,
                base_font,
                zoom,
                anim.from_year,
                view_month,
                false,
            );
            let _ = cr.pop_group_to_source();
            let _ = cr.paint_with_alpha(1.0 - e);
            let _ = cr.restore();
        }

        // Incoming page
        if e > 0.01 {
            let _ = cr.save();
            cr.push_group();
            cr.translate(0.0, anim.direction * travel * (1.0 - e));
            draw_picker_grid(
                area,
                cr,
                st,
                metrics,
                palette,
                base_font,
                zoom,
                view_year,
                view_month,
                interactive,
            );
            let _ = cr.pop_group_to_source();
            let _ = cr.paint_with_alpha(e);
            let _ = cr.restore();
        }

        let _ = cr.restore();
        return;
    }

    draw_picker_grid(
        area,
        cr,
        st,
        metrics,
        palette,
        base_font,
        zoom,
        view_year,
        view_month,
        interactive,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_picker_grid(
    area: &DrawingArea,
    cr: &Context,
    st: &CanvasInner,
    metrics: &CalendarCanvasMetrics,
    palette: &CanvasPalette,
    base_font: &FontDescription,
    zoom: CalendarZoom,
    view_year: i32,
    view_month: u8,
    interactive: bool,
) {
    let block_start = year_block_start(view_year);
    let show_focus_mark = interactive && area.has_visible_focus();

    for idx in 0..12 {
        let rect = metrics.zoom_tile_rect(idx);
        let (label, is_current, is_viewed, is_hovered, has_plans) = match zoom {
            CalendarZoom::Months => {
                let m = (idx + 1) as u8;
                (
                    st.locale_names.month_short(m).to_string(),
                    view_year == st.today.year && m == st.today.month,
                    m == view_month,
                    interactive && st.hover_month == Some(m),
                    st.month_has_plans.contains(&(view_year, m)),
                )
            }
            CalendarZoom::Years => {
                let yr = block_start + idx as i32;
                (
                    yr.to_string(),
                    yr == st.today.year,
                    yr == view_year,
                    interactive && st.hover_year == Some(yr),
                    st.year_has_plans.contains(&yr),
                )
            }
            CalendarZoom::Days => continue,
        };

        // Subtle cursor spotlight on neighboring tiles
        if interactive && !is_current && !is_viewed {
            if let Some((hx, hy)) = st.hover_pos {
                let cx = rect.x + rect.w * 0.5;
                let cy = rect.y + rect.h * 0.5;
                let dist = ((hx - cx).powi(2) + (hy - cy).powi(2)).sqrt();
                if dist < 96.0 {
                    let glow = (1.0 - dist / 96.0).powi(2);
                    rounded_rect(
                        cr,
                        rect.x + 0.5,
                        rect.y + 0.5,
                        rect.w - 1.0,
                        rect.h - 1.0,
                        9.0,
                    );
                    cr.set_line_width(1.1);
                    let rim_a = if palette.is_light { 0.14 } else { 0.20 };
                    set_rgba(cr, palette.fg, rim_a * glow);
                    let _ = cr.stroke();
                }
            }
        }

        if is_current {
            rounded_rect(cr, rect.x, rect.y, rect.w, rect.h, 9.0);
            set_rgba(cr, palette.accent, 1.0);
            let _ = cr.fill();
            if is_viewed {
                rounded_rect(
                    cr,
                    rect.x + 2.0,
                    rect.y + 2.0,
                    (rect.w - 4.0).max(1.0),
                    (rect.h - 4.0).max(1.0),
                    7.0,
                );
                cr.set_line_width(1.3);
                set_rgba(cr, palette.accent_fg, 0.40);
                let _ = cr.stroke();
            }
            if is_hovered {
                rounded_rect(cr, rect.x, rect.y, rect.w, rect.h, 9.0);
                set_rgba(cr, palette.accent_fg, 0.14);
                let _ = cr.fill();
            }
        } else if is_viewed {
            rounded_rect(cr, rect.x, rect.y, rect.w, rect.h, 9.0);
            let base_a = palette.active_bg.alpha().max(0.22);
            set_rgba(
                cr,
                palette.active_bg,
                if is_hovered {
                    (base_a + 0.08).min(0.42)
                } else {
                    base_a
                },
            );
            let _ = cr.fill();
            rounded_rect(
                cr,
                rect.x + 0.7,
                rect.y + 0.7,
                rect.w - 1.4,
                rect.h - 1.4,
                8.5,
            );
            cr.set_line_width(1.35);
            set_rgba(cr, palette.accent, if is_hovered { 1.0 } else { 0.90 });
            let _ = cr.stroke();
        } else if is_hovered {
            rounded_rect(cr, rect.x, rect.y, rect.w, rect.h, 9.0);
            set_rgba(cr, palette.hover_bg, palette.hover_bg.alpha().max(0.10));
            let _ = cr.fill();
            rounded_rect(
                cr,
                rect.x + 0.5,
                rect.y + 0.5,
                rect.w - 1.0,
                rect.h - 1.0,
                8.5,
            );
            cr.set_line_width(1.0);
            set_rgba(cr, palette.border, palette.border.alpha().max(0.14));
            let _ = cr.stroke();
        } else {
            rounded_rect(cr, rect.x, rect.y, rect.w, rect.h, 9.0);
            set_rgba(cr, palette.control_bg, palette.control_bg.alpha());
            let _ = cr.fill();
            rounded_rect(
                cr,
                rect.x + 0.5,
                rect.y + 0.5,
                rect.w - 1.0,
                rect.h - 1.0,
                8.5,
            );
            cr.set_line_width(1.0);
            set_rgba(cr, palette.subtle_border, palette.subtle_border.alpha());
            let _ = cr.stroke();
        }

        let (text_col, weight) = if is_current {
            (palette.accent_fg, Weight::Bold)
        } else if is_viewed {
            (palette.fg, Weight::Bold)
        } else {
            (palette.fg, Weight::Semibold)
        };
        let y_shift = if has_plans { -2.5 } else { 0.0 };
        draw_centered_text(
            area,
            cr,
            &label,
            CanvasRect {
                x: rect.x,
                y: rect.y + y_shift,
                w: rect.w,
                h: rect.h,
            },
            base_font,
            0.94,
            weight,
            text_col,
            0.98,
            zoom == CalendarZoom::Years,
        );

        if has_plans {
            let dot_col = if is_current {
                palette.accent_fg
            } else {
                palette.accent
            };
            set_rgba(cr, dot_col, if is_current { 0.85 } else { 0.92 });
            let dot_y = if is_viewed && show_focus_mark {
                rect.y + rect.h - 10.5
            } else {
                rect.y + rect.h - 8.5
            };
            cr.arc(rect.x + rect.w * 0.5, dot_y, 2.0, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }

        if is_viewed && show_focus_mark {
            let focus_col = if is_current {
                palette.accent_fg
            } else {
                palette.focus_ring
            };
            draw_focus_underbar(cr, rect, focus_col);
        }
    }
}

fn draw_focus_underbar(cr: &Context, rect: CanvasRect, color: RGBA) {
    let bar_w = (rect.w * 0.48).clamp(12.0, 22.0);
    let x0 = rect.x + (rect.w - bar_w) * 0.5;
    let x1 = x0 + bar_w;
    let y = rect.y + rect.h - 2.0;
    if cr.save().is_ok() {
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        for (width, alpha) in [(6.0, 0.16), (2.5, 0.95)] {
            set_rgba(cr, color, color.alpha() * alpha);
            cr.set_line_width(width);
            cr.move_to(x0, y);
            cr.line_to(x1, y);
            let _ = cr.stroke();
        }
        let _ = cr.restore();
    }
}

fn apply_center_scale(cr: &Context, w: f64, h: f64, scale: f64) {
    cr.translate(w * 0.5, h * 0.5);
    cr.scale(scale, scale);
    cr.translate(-w * 0.5, -h * 0.5);
}

fn set_rgba(cr: &Context, c: RGBA, alpha: f64) {
    cr.set_source_rgba(c.red(), c.green(), c.blue(), alpha.clamp(0.0, 1.0));
}

fn rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let rad = r.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    if rad <= 0.1 {
        cr.rectangle(x, y, w, h);
        return;
    }
    cr.arc(x + w - rad, y + rad, rad, -FRAC_PI_2, 0.0);
    cr.arc(x + w - rad, y + h - rad, rad, 0.0, FRAC_PI_2);
    cr.arc(x + rad, y + h - rad, rad, FRAC_PI_2, PI);
    cr.arc(x + rad, y + rad, rad, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

fn rgba_u16(c: f64) -> u16 {
    (c.clamp(0.0, 1.0) * 65535.0).round() as u16
}

#[allow(clippy::too_many_arguments)]
fn draw_centered_text(
    area: &DrawingArea,
    cr: &Context,
    text: &str,
    rect: CanvasRect,
    base_font: &FontDescription,
    size_scale: f64,
    weight: Weight,
    color: RGBA,
    alpha: f64,
    tabular_nums: bool,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.005 {
        return;
    }

    let layout = area.create_pango_layout(Some(text));
    let mut desc = base_font.clone();
    let base_sz = if desc.size() > 0 {
        f64::from(desc.size())
    } else {
        13.0 * f64::from(PANGO_SCALE)
    };
    let scaled_sz = (base_sz * size_scale)
        .round()
        .max(6.0 * f64::from(PANGO_SCALE)) as i32;
    if desc.is_size_absolute() {
        desc.set_absolute_size(f64::from(scaled_sz));
    } else {
        desc.set_size(scaled_sz);
    }
    desc.set_weight(weight);
    layout.set_font_description(Some(&desc));

    let attrs = AttrList::new();
    attrs.insert(AttrColor::new_foreground(
        rgba_u16(color.red()),
        rgba_u16(color.green()),
        rgba_u16(color.blue()),
    ));
    // Pango treats alpha == 0 as "unset", so clamp non-zero alpha to [1, 65535].
    let alpha_u16 = (a * 65535.0).round().clamp(1.0, 65535.0) as u16;
    attrs.insert(AttrInt::new_foreground_alpha(alpha_u16));
    if tabular_nums {
        attrs.insert(AttrFontFeatures::new("tnum"));
    }
    layout.set_attributes(Some(&attrs));

    let (ink, _) = layout.pixel_extents();
    let (tx, ty) = rect.centered_origin(CanvasRect {
        x: f64::from(ink.x()),
        y: f64::from(ink.y()),
        w: f64::from(ink.width()),
        h: f64::from(ink.height()),
    });
    let ctx = area.style_context();
    gtk::render_layout(&ctx, cr, tx, ty, &layout);
}
