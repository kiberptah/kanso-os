//! VSync-locked Cairo + Pango continuous calendar canvas for `kanso-calendar`.
//!
//! Renders the Days continuous week-strip, Months 4x3 picker, and Years 4x3 picker with:
//! - Zero widget allocation/teardown on scroll or day selection
//! - Buttery 1-notch-per-month eased vertical glide on mouse wheel (chaining rapid ticks)
//! - 1:1 native-framerate touchpad scrolling with directional magnetic month snap on release
//! - Borderless circular day geometry with solid accent Today disc, circular accent-ring selection,
//!   smooth month-prominence crossfading, architectural month-boundary contours, and soft edge
//!   feathering while scrolling
//! - Smooth scale + crossfade transitions between Days, Months, and Years pickers
//! - Zero steady-state CPU: the frame-clock tick callback runs strictly while animating.

use gtk::cairo::{Context, Format, ImageSurface, LinearGradient, Operator};
use gtk::gdk::{Cursor, EventMask, EventScroll, EventType, InputSource, ScrollDirection, RGBA};
use gtk::glib::{self, ControlFlow, SourceId};
use gtk::pango::{
    AttrColor, AttrFontFeatures, AttrInt, AttrList, FontDescription, Layout, Weight,
    SCALE as PANGO_SCALE,
};
use gtk::prelude::*;
use gtk::{DrawingArea, StateFlags, StyleContext, TickCallbackId};
use kanso_calendar_core::calendar::{step_month, CalendarLocaleNames, CivilDate};
use kanso_calendar_core::calendar_view::{
    clamped_glide_start, date_for_week_col, ease_out_cubic, ease_out_quart, month_anchor_week,
    row_iso_week_for_index, scroll_month_bracket, week_col_of, week_index_of, year_block_start,
    CalendarCanvasMetrics, CalendarZoom, CanvasRect,
};
use kanso_calendar_core::model::PlansStore;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Fixed logical height of the unified calendar canvas across Days, Months, and Years.
pub const CALENDAR_CANVAS_HEIGHT_PX: i32 = 264;

const GLIDE_DURATION_MS: u64 = 205;
const GLIDE_CHAIN_DURATION_MS: u64 = 235;
const ROW_STEP_DURATION_MS: u64 = 135;
const SNAP_DURATION_MS: u64 = 140;
const ZOOM_DURATION_MS: u64 = 165;
const PAGER_DURATION_MS: u64 = 175;
const TOUCHPAD_SETTLE_MS: u64 = 105;

/// Smooth touchpad scaling: ~1.0 week row per GDK scroll unit for controlled line-by-line gliding.
const TOUCHPAD_ROWS_PER_UNIT: f64 = 1.05;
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
    is_light: bool,
}

type HeaderChangeCb = Rc<dyn Fn(i32, u8, CalendarZoom)>;
type DateSelectCb = Rc<dyn Fn(CivilDate, bool)>;

struct CanvasStyleCache {
    palette: CanvasPalette,
    base_font: FontDescription,
    layout: Layout,
    scaled_fonts: Vec<(u16, Weight, FontDescription)>,
    last_font_key: Option<(u16, Weight)>,
}

impl CanvasStyleCache {
    fn new(area: &DrawingArea) -> Self {
        let ctx = area.style_context();
        let palette = resolve_palette(area);
        let base_font = ctx.font(StateFlags::NORMAL);
        let layout = area.create_pango_layout(None);
        Self {
            palette,
            base_font,
            layout,
            scaled_fonts: Vec::with_capacity(8),
            last_font_key: None,
        }
    }

    fn set_layout_text_and_font(&mut self, text: &str, size_scale: f64, weight: Weight) {
        self.layout.set_text(text);
        let scale_milli = (size_scale * 1000.0).round().clamp(1.0, 65000.0) as u16;
        let key = (scale_milli, weight);
        if self.last_font_key == Some(key) {
            return;
        }
        let idx = if let Some(pos) = self
            .scaled_fonts
            .iter()
            .position(|(s, w, _)| *s == scale_milli && *w == weight)
        {
            pos
        } else {
            let mut desc = self.base_font.clone();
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
            self.scaled_fonts.push((scale_milli, weight, desc));
            self.scaled_fonts.len() - 1
        };
        self.layout
            .set_font_description(Some(&self.scaled_fonts[idx].2));
        self.last_font_key = Some(key);
    }
}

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

    // Cached palette, scaled font descriptions & reusable Pango layout (invalidated on style-updated)
    style_cache: Option<CanvasStyleCache>,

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
        area.set_vexpand(false);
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
            style_cache: None,
            on_header_change: None,
            on_date_select: None,
        }));

        let canvas = Self {
            inner: Rc::clone(&inner),
        };

        // Invalidate cached palette/fonts when theme, CSS tokens, or font size change.
        {
            let inner_style = Rc::clone(&inner);
            area.connect_style_updated(move |_| {
                if let Ok(mut st) = inner_style.try_borrow_mut() {
                    st.style_cache = None;
                }
            });
        }

        // Cairo render signal
        {
            let inner_draw = Rc::clone(&inner);
            area.connect_draw(move |da, cr| {
                if let Ok(mut st) = inner_draw.try_borrow_mut() {
                    let w = f64::from(da.allocated_width());
                    let h = f64::from(da.allocated_height());
                    draw_canvas_sized(da, cr, &mut st, w, h);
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
        st.on_header_change = Some(Rc::new(on_header_change));
        st.on_date_select = Some(Rc::new(on_date_select));
    }

    pub fn invalidate_style_cache(&self) {
        self.inner.borrow_mut().style_cache = None;
    }

    /// Pre-warms Pango/FreeType/Cairo font faces and glyph bitmaps into an offscreen surface
    /// at daemon startup so the very first flyout open never stalls mid-extrusion.
    pub fn warm_up(&self, width: i32, height: i32) {
        let w = width.max(1);
        let h = height.max(1);
        let Ok(mut st) = self.inner.try_borrow_mut() else {
            return;
        };
        let area = st.area.clone();
        let scale = area.scale_factor().max(1);
        let Ok(surface) = ImageSurface::create(Format::ARgb32, w * scale, h * scale) else {
            return;
        };
        surface.set_device_scale(f64::from(scale), f64::from(scale));
        let Ok(cr) = Context::new(&surface) else {
            return;
        };
        if let Some(opts) = area.screen().and_then(|s| s.font_options()) {
            cr.set_font_options(&opts);
        }
        // Pre-populate Cairo's scaled-font glyph cache grouped by weight BEFORE drawing the
        // grid so variable fonts (e.g. Google Sans VF) only configure each weight axis once
        // instead of re-parsing gvar tables across weekday/weekend weight transitions.
        let ctx = area.style_context();
        let mut cache = st
            .style_cache
            .take()
            .unwrap_or_else(|| CanvasStyleCache::new(&area));
        let palette = cache.palette;
        let box_rect = CanvasRect {
            x: 0.0,
            y: 0.0,
            w: f64::from(w),
            h: 32.0,
        };
        for (scale_f, weight, sample, tnum) in [
            (0.98, Weight::Normal, "0123456789", true),
            (0.98, Weight::Medium, "0123456789", true),
            (0.98, Weight::Bold, "0123456789", true),
            (0.76, Weight::Semibold, "MoTuWeThFrSaSu", false),
            (0.76, Weight::Bold, "MoTuWeThFrSaSu", false),
            (0.68, Weight::Normal, "0123456789W", true),
            (0.68, Weight::Semibold, "0123456789W", true),
            (
                0.94,
                Weight::Normal,
                "JanFebMarAprMayJunJulAugSepOctNovDec0123456789",
                true,
            ),
            (
                0.94,
                Weight::Semibold,
                "JanFebMarAprMayJunJulAugSepOctNovDec0123456789",
                true,
            ),
            (
                0.94,
                Weight::Bold,
                "JanFebMarAprMayJunJulAugSepOctNovDec0123456789",
                true,
            ),
        ] {
            draw_centered_text(
                &ctx, &cr, sample, box_rect, &mut cache, scale_f, weight, palette.fg, 1.0, tnum,
            );
        }
        st.style_cache = Some(cache);
        draw_canvas_sized(&area, &cr, &mut st, f64::from(w), f64::from(h));
    }

    pub fn is_resting_on(&self, today: CivilDate) -> bool {
        let st = self.inner.borrow();
        let target_row =
            month_anchor_week(today.year, today.month, st.week_starts_on_sunday) as f64;
        !st.is_animating()
            && st.zoom == CalendarZoom::Days
            && st.today == today
            && st.selected_date == today
            && st.view_year == today.year
            && st.view_month == today.month
            && (st.scroll_row - target_row).abs() < 1e-4
    }

    pub fn zoom(&self) -> CalendarZoom {
        self.inner.borrow().zoom
    }

    pub fn view_ym(&self) -> (i32, u8) {
        let st = self.inner.borrow();
        (st.view_year, st.view_month)
    }

    #[cfg(test)]
    pub fn scroll_row(&self) -> f64 {
        self.inner.borrow().scroll_row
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

    /// Smoothly scrolls the Days view by `delta_rows` week lines (chaining rapid wheel steps).
    pub fn step_week_rows(&self, delta_rows: i64) {
        if delta_rows == 0 {
            return;
        }
        let should_tick = {
            let mut st = self.inner.borrow_mut();
            if st.zoom != CalendarZoom::Days {
                return;
            }
            st.cancel_snap_timer();
            st.smooth_last_dy_rows = 0.0;
            let base = st
                .scroll_anim
                .map_or(st.scroll_row.round(), |a| a.target_row);
            let target_row = base + delta_rows as f64;
            let (dom_y, dom_m) =
                scroll_month_bracket(target_row, st.week_starts_on_sunday).dominant_month();
            st.view_year = dom_y;
            st.view_month = dom_m;

            if CanvasInner::animations_enabled() && st.area.is_mapped() {
                st.scroll_anim = Some(ScrollAnim {
                    start_row: st.scroll_row,
                    target_row,
                    started_at: Instant::now(),
                    duration: Duration::from_millis(ROW_STEP_DURATION_MS),
                });
                true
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
    /// - Mouse wheel: 1 week row (1 line) per detent in Days mode (1 year / 12 years in pickers).
    /// - Touchpad: direct 1:1 native-framerate vertical gliding snapping cleanly to week rows.
    pub fn handle_scroll_event(&self, ev: &EventScroll) -> bool {
        let zoom = self.inner.borrow().zoom;
        let is_touchpad = ev
            .device()
            .is_some_and(|d| d.source() == InputSource::Touchpad);

        let step_scroll = |delta: i32| {
            if zoom == CalendarZoom::Days {
                self.step_week_rows(i64::from(delta));
            } else {
                self.step_page(delta);
            }
        };

        match ev.direction() {
            ScrollDirection::Up => {
                self.inner.borrow_mut().mouse_scroll_accum = 0.0;
                step_scroll(-1);
                true
            }
            ScrollDirection::Down => {
                self.inner.borrow_mut().mouse_scroll_accum = 0.0;
                step_scroll(1);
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
                // framerate and snap cleanly to the nearest week row on release.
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
                    step_scroll(step);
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

            // Schedule a crisp week-row snap if no further scroll deltas arrive shortly.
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
            let target_row = st.scroll_row.round();
            st.smooth_last_dy_rows = 0.0;
            let (ty, tm) =
                scroll_month_bracket(target_row, st.week_starts_on_sunday).dominant_month();
            st.view_year = ty;
            st.view_month = tm;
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

    pub(crate) fn handle_click(&self, x: f64, y: f64, is_double: bool) {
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
                let cb = self.inner.borrow().on_date_select.clone();
                // Invoke callback with zero RefCell borrows held so callbacks may call
                // `sync_dates` / `glide_to_month` re-entrantly without panicking.
                if let Some(cb) = cb {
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
        let cb = self.inner.borrow().on_header_change.clone();
        if let Some(cb) = cb {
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
        is_light,
    }
}

fn draw_canvas_sized(area: &DrawingArea, cr: &Context, st: &mut CanvasInner, w: f64, h: f64) {
    if w <= 2.0 || h <= 2.0 {
        return;
    }

    let mut cache = st
        .style_cache
        .take()
        .unwrap_or_else(|| CanvasStyleCache::new(area));
    let palette = cache.palette;
    let metrics = CalendarCanvasMetrics::new(w, h, st.show_week_numbers);
    let ctx = area.style_context();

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
                &ctx,
                cr,
                st,
                &metrics,
                &palette,
                &mut cache,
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
                &ctx,
                cr,
                st,
                &metrics,
                &palette,
                &mut cache,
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
        st.style_cache = Some(cache);
        return;
    }

    draw_zoom_layer(
        area,
        &ctx,
        cr,
        st,
        &metrics,
        &palette,
        &mut cache,
        st.zoom,
        st.view_year,
        st.view_month,
        st.scroll_row,
        true,
    );
    st.style_cache = Some(cache);
}

#[allow(clippy::too_many_arguments)]
fn draw_zoom_layer(
    area: &DrawingArea,
    ctx: &StyleContext,
    cr: &Context,
    st: &CanvasInner,
    metrics: &CalendarCanvasMetrics,
    palette: &CanvasPalette,
    cache: &mut CanvasStyleCache,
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
                ctx,
                cr,
                st,
                metrics,
                palette,
                cache,
                scroll_row,
                interactive,
            );
        }
        CalendarZoom::Months | CalendarZoom::Years => {
            draw_picker_view(
                area,
                ctx,
                cr,
                st,
                metrics,
                palette,
                cache,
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
    ctx: &StyleContext,
    cr: &Context,
    st: &CanvasInner,
    metrics: &CalendarCanvasMetrics,
    palette: &CanvasPalette,
    cache: &mut CanvasStyleCache,
    scroll_row: f64,
    interactive: bool,
) {
    let bracket = scroll_month_bracket(scroll_row, st.week_starts_on_sunday);
    let (dom_y, dom_m) = bracket.dominant_month();
    let today_in_dom = dom_y == st.today.year && dom_m == st.today.month;
    let today_col = week_col_of(st.today, st.week_starts_on_sunday);

    // 1. Borderless Sticky Weekday Header Bar
    if metrics.show_week_numbers {
        draw_centered_text(
            ctx,
            cr,
            "W",
            CanvasRect {
                x: 0.0,
                y: 0.0,
                w: metrics.wk_col_w,
                h: metrics.header_h,
            },
            cache,
            0.68,
            Weight::Semibold,
            palette.fg_muted,
            0.42,
            false,
        );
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
            (palette.accent_text, 0.96, Weight::Bold)
        } else if is_weekend_col {
            (palette.fg_muted, 0.50, Weight::Semibold)
        } else {
            (palette.fg_muted, 0.80, Weight::Semibold)
        };
        draw_centered_text(
            ctx,
            cr,
            wd,
            CanvasRect {
                x: metrics.grid_x + f64::from(col) * metrics.col_w,
                y: 0.0,
                w: metrics.col_w,
                h: metrics.header_h,
            },
            cache,
            0.76,
            weight,
            color,
            alpha,
            false,
        );
    }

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

    // Subtle architectural contour separating adjacent months without micro-text clutter
    draw_month_boundary_contours(
        cr,
        metrics,
        palette,
        scroll_row,
        first_week,
        last_week,
        st.week_starts_on_sunday,
    );

    for w in first_week..=last_week {
        let row_top = metrics.grid_y + ((w as f64) - scroll_row) * metrics.row_h;
        if row_top + metrics.row_h < metrics.grid_y - 2.0 || row_top > metrics.height + 2.0 {
            continue;
        }

        // ISO week number on the quiet left column
        if metrics.show_week_numbers {
            let iso_wk = row_iso_week_for_index(w, st.week_starts_on_sunday);
            // Match the exact ISO week shown in the footer (even when week_starts_on_sunday
            // places Sunday in a different visual row from Mon-Sat of its ISO week).
            let is_sel_wk = iso_wk == selected_iso_week && (w - selected_week).abs() <= 1;
            let (wk_color, wk_alpha, wk_weight) = if is_sel_wk {
                (palette.fg, 0.78, Weight::Semibold)
            } else {
                (palette.fg_muted, 0.40, Weight::Normal)
            };
            let mut wk_buf = [0u8; 3];
            let wk_text = format_small_u8(iso_wk, &mut wk_buf);
            draw_centered_text(
                ctx,
                cr,
                wk_text,
                CanvasRect {
                    x: 0.0,
                    y: row_top,
                    w: metrics.wk_col_w,
                    h: metrics.row_h,
                },
                cache,
                0.68,
                wk_weight,
                wk_color,
                wk_alpha,
                true,
            );
        }

        for col in 0..7u8 {
            let date = date_for_week_col(w, col, st.week_starts_on_sunday);
            let slot = metrics.day_slot_rect(w, col, scroll_row);
            let pill = metrics.day_pill_rect(w, col, scroll_row);
            let cx = pill.x + pill.w * 0.5;
            let cy = pill.y + pill.h * 0.5;
            let circle_r = (pill.w.min(pill.h) * 0.5).max(1.0);
            let raw_prom = bracket.prominence_for(date.year, date.month);
            let prom = ((raw_prom - 0.36) / 0.28).clamp(0.0, 1.0);
            let is_today = date == st.today;
            let is_selected = date == st.selected_date;
            let is_hovered = interactive && st.hover_day == Some(date);
            let is_weekend = date.is_weekend();
            let plan_dots = st.day_plan_counts.get(&date).copied().unwrap_or(0).min(3);

            // Sculptural circular geometry: solid accent Today disc, circular accent-ring
            // selection for browsed dates, flat circular hover, zero boxy wireframes.
            if is_today {
                let today_fill_alpha = 0.78 + 0.22 * prom;
                cr.new_sub_path();
                cr.arc(cx, cy, circle_r, 0.0, 2.0 * PI);
                set_rgba(cr, palette.accent, today_fill_alpha);
                let _ = cr.fill();

                // Soft top specular glass sheen on the solid accent disc
                let sheen = LinearGradient::new(cx, cy - circle_r, cx, cy + circle_r * 0.35);
                let sheen_a = if palette.is_light { 0.20 } else { 0.16 };
                sheen.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, sheen_a * today_fill_alpha);
                sheen.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
                cr.new_sub_path();
                cr.arc(cx, cy, circle_r, 0.0, 2.0 * PI);
                let _ = cr.set_source(&sheen);
                let _ = cr.fill();

                if is_hovered {
                    cr.new_sub_path();
                    cr.arc(cx, cy, circle_r, 0.0, 2.0 * PI);
                    set_rgba(cr, palette.accent_fg, 0.10);
                    let _ = cr.fill();
                }
            } else if is_selected {
                let base_a = palette.active_bg.alpha().max(0.18) * (0.72 + 0.28 * prom);
                cr.new_sub_path();
                cr.arc(cx, cy, circle_r, 0.0, 2.0 * PI);
                set_rgba(
                    cr,
                    palette.active_bg,
                    if is_hovered {
                        (base_a + 0.07).min(0.40)
                    } else {
                        base_a
                    },
                );
                let _ = cr.fill();

                cr.new_sub_path();
                cr.arc(cx, cy, (circle_r - 0.9).max(1.0), 0.0, 2.0 * PI);
                cr.set_line_width(1.75);
                set_rgba(cr, palette.accent, if is_hovered { 1.0 } else { 0.92 });
                let _ = cr.stroke();
            } else if is_hovered {
                cr.new_sub_path();
                cr.arc(cx, cy, circle_r, 0.0, 2.0 * PI);
                set_rgba(cr, palette.hover_bg, palette.hover_bg.alpha().max(0.09));
                let _ = cr.fill();
            }

            // Crisp full-size tabular day numeral
            let (text_color, text_alpha, weight) = if is_today {
                (palette.accent_fg, 1.0, Weight::Bold)
            } else if is_selected {
                (palette.fg, 0.98, Weight::Bold)
            } else {
                let a = if is_weekend {
                    0.22 + 0.48 * prom
                } else {
                    0.26 + 0.72 * prom
                };
                let wgt = if prom >= 0.55 && !is_weekend {
                    Weight::Medium
                } else {
                    Weight::Normal
                };
                (palette.fg, a, wgt)
            };

            let num_y_shift = if plan_dots > 0 { -2.0 } else { 0.0 };
            let mut day_buf = [0u8; 3];
            let day_text = format_small_u8(date.day, &mut day_buf);
            draw_centered_text(
                ctx,
                cr,
                day_text,
                CanvasRect {
                    x: pill.x,
                    y: pill.y + num_y_shift,
                    w: pill.w,
                    h: pill.h,
                },
                cache,
                0.98,
                weight,
                text_color,
                text_alpha,
                true,
            );

            // Up to 3 active plan dots nestled inside the lower arc of the day circle
            if plan_dots > 0 {
                let dot_r = 1.5;
                let spacing = 4.6;
                let total_w = (plan_dots.saturating_sub(1) as f64) * spacing;
                let start_x = cx - total_w * 0.5;
                let dot_y = cy + circle_r - 5.2;
                let (dot_col, dot_a) = if is_today {
                    (palette.accent_fg, 0.88)
                } else {
                    (palette.accent, 0.42 + 0.58 * prom)
                };
                set_rgba(cr, dot_col, dot_a);
                for i in 0..plan_dots {
                    cr.new_sub_path();
                    cr.arc(start_x + (i as f64) * spacing, dot_y, dot_r, 0.0, 2.0 * PI);
                    let _ = cr.fill();
                }
            }

            if is_selected && show_focus_mark {
                draw_focus_underbar(cr, slot, palette.focus_ring);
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

/// Draws a delicate continuous contour separating consecutive calendar months in the
/// week strip (horizontal hairline with smooth rounded elbow when day 1 starts mid-week).
fn draw_month_boundary_contours(
    cr: &Context,
    metrics: &CalendarCanvasMetrics,
    palette: &CanvasPalette,
    scroll_row: f64,
    first_week: i64,
    last_week: i64,
    week_starts_on_sunday: bool,
) {
    let _ = cr.save();
    cr.set_line_width(1.0);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    let line_alpha = if palette.is_light {
        palette.border.alpha().clamp(0.10, 0.22) * 0.72
    } else {
        palette.border.alpha().clamp(0.10, 0.22) * 0.85
    };
    set_rgba(cr, palette.border, line_alpha);

    let x_left = metrics.grid_x + 4.0;
    let x_right = metrics.grid_x + metrics.grid_w - 4.0;
    let elbow = 6.0_f64.min(metrics.col_w * 0.28).min(metrics.row_h * 0.28);

    for w in first_week..=last_week {
        let mut first_col: Option<u8> = None;
        for col in 0..7u8 {
            if date_for_week_col(w, col, week_starts_on_sunday).day == 1 {
                first_col = Some(col);
                break;
            }
        }
        let Some(col) = first_col else {
            continue;
        };

        let y_top = (metrics.grid_y + ((w as f64) - scroll_row) * metrics.row_h).round() + 0.5;
        let y_bot =
            (metrics.grid_y + (((w + 1) as f64) - scroll_row) * metrics.row_h).round() + 0.5;

        if col == 0 {
            if y_top > metrics.grid_y + 2.0 && y_top < metrics.grid_y + metrics.grid_h - 2.0 {
                cr.move_to(x_left, y_top);
                cr.line_to(x_right, y_top);
                let _ = cr.stroke();
            }
        } else {
            let step_x = (metrics.grid_x + f64::from(col) * metrics.col_w).round() + 0.5;
            cr.move_to(x_left, y_bot);
            cr.line_to(step_x - elbow, y_bot);
            cr.curve_to(step_x, y_bot, step_x, y_bot, step_x, y_bot - elbow);
            cr.line_to(step_x, y_top + elbow);
            cr.curve_to(step_x, y_top, step_x, y_top, step_x + elbow, y_top);
            cr.line_to(x_right, y_top);
            let _ = cr.stroke();
        }
    }

    let _ = cr.restore();
}

#[allow(clippy::too_many_arguments)]
fn draw_picker_view(
    area: &DrawingArea,
    ctx: &StyleContext,
    cr: &Context,
    st: &CanvasInner,
    metrics: &CalendarCanvasMetrics,
    palette: &CanvasPalette,
    cache: &mut CanvasStyleCache,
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
                ctx,
                cr,
                st,
                metrics,
                palette,
                cache,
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
                ctx,
                cr,
                st,
                metrics,
                palette,
                cache,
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
        ctx,
        cr,
        st,
        metrics,
        palette,
        cache,
        zoom,
        view_year,
        view_month,
        interactive,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_picker_grid(
    area: &DrawingArea,
    ctx: &StyleContext,
    cr: &Context,
    st: &CanvasInner,
    metrics: &CalendarCanvasMetrics,
    palette: &CanvasPalette,
    cache: &mut CanvasStyleCache,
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

        if is_current {
            rounded_rect(cr, rect.x, rect.y, rect.w, rect.h, 12.0);
            set_rgba(cr, palette.accent, 1.0);
            let _ = cr.fill();

            let sheen = LinearGradient::new(rect.x, rect.y, rect.x, rect.y + rect.h * 0.55);
            let sheen_a = if palette.is_light { 0.18 } else { 0.14 };
            sheen.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, sheen_a);
            sheen.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
            rounded_rect(cr, rect.x, rect.y, rect.w, rect.h, 12.0);
            let _ = cr.set_source(&sheen);
            let _ = cr.fill();

            if is_hovered {
                rounded_rect(cr, rect.x, rect.y, rect.w, rect.h, 12.0);
                set_rgba(cr, palette.accent_fg, 0.10);
                let _ = cr.fill();
            }
        } else if is_viewed {
            rounded_rect(cr, rect.x, rect.y, rect.w, rect.h, 12.0);
            let base_a = palette.active_bg.alpha().max(0.20);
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
                rect.x + 0.9,
                rect.y + 0.9,
                rect.w - 1.8,
                rect.h - 1.8,
                11.2,
            );
            cr.set_line_width(1.75);
            set_rgba(cr, palette.accent, if is_hovered { 1.0 } else { 0.92 });
            let _ = cr.stroke();
        } else if is_hovered {
            rounded_rect(cr, rect.x, rect.y, rect.w, rect.h, 12.0);
            set_rgba(cr, palette.hover_bg, palette.hover_bg.alpha().max(0.10));
            let _ = cr.fill();
        } else {
            rounded_rect(cr, rect.x, rect.y, rect.w, rect.h, 12.0);
            set_rgba(cr, palette.control_bg, palette.control_bg.alpha());
            let _ = cr.fill();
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
            ctx,
            cr,
            &label,
            CanvasRect {
                x: rect.x,
                y: rect.y + y_shift,
                w: rect.w,
                h: rect.h,
            },
            cache,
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

fn format_small_u8(val: u8, buf: &mut [u8; 3]) -> &str {
    if val >= 100 {
        buf[0] = b'0' + (val / 100);
        buf[1] = b'0' + ((val / 10) % 10);
        buf[2] = b'0' + (val % 10);
        std::str::from_utf8(buf).unwrap_or("0")
    } else if val >= 10 {
        buf[0] = b'0' + (val / 10);
        buf[1] = b'0' + (val % 10);
        std::str::from_utf8(&buf[..2]).unwrap_or("0")
    } else {
        buf[0] = b'0' + val;
        std::str::from_utf8(&buf[..1]).unwrap_or("0")
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_centered_text(
    ctx: &StyleContext,
    cr: &Context,
    text: &str,
    rect: CanvasRect,
    cache: &mut CanvasStyleCache,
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

    cache.set_layout_text_and_font(text, size_scale, weight);
    let layout = &cache.layout;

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
    gtk::render_layout(ctx, cr, tx.round(), ty.round(), layout);
}

#[cfg(test)]
mod tests {
    use super::format_small_u8;

    #[test]
    fn format_small_u8_handles_one_two_and_three_digits() {
        let mut buf = [0u8; 3];
        assert_eq!(format_small_u8(0, &mut buf), "0");
        assert_eq!(format_small_u8(7, &mut buf), "7");
        assert_eq!(format_small_u8(31, &mut buf), "31");
        assert_eq!(format_small_u8(53, &mut buf), "53");
        assert_eq!(format_small_u8(128, &mut buf), "128");
    }
}
