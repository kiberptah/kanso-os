use crate::extrude::{apply_extruded_classes, ExtrudeAnimator, ExtrudeSeam};
use crate::glint::{self, GlintOptions};
use crate::layer_shell::{self, Edge, KeyboardMode};
use crate::style::{create_provider, reload_provider};
use gtk::cairo::{Context, LineCap, Operator, RectangleInt, Region};
use gtk::gdk::{Cursor, Display, EventMask, Monitor, NotifyType, ScrollDirection, RGBA};
use gtk::gio::{Cancellable, File, FileMonitor, FileMonitorFlags};
use gtk::glib;
use gtk::pango::{
    AttrColor, AttrInt, AttrList, EllipsizeMode, FontDescription, Weight, SCALE as PANGO_SCALE,
};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, CssProvider, DrawingArea, Entry, EventBox, FlowBox, Grid,
    IconSize, Image, Label, Orientation, Overlay, PolicyType, Revealer, RevealerTransitionType,
    ScrolledWindow, SelectionMode, Stack, StackTransitionType, StateFlags, Widget, Window,
    WindowType,
};
use kanso_calendar_core::calendar::{
    build_month_grid, row_iso_week, step_month, CalendarLocaleNames, CivilDate, LocalDateTime,
};
use kanso_calendar_core::ipc::{send_sibling_hide, IpcRequest, IpcResponse};
use kanso_calendar_core::model::{
    default_timer_presets, format_countdown, CalendarConfig, PlansStore, RailPanel, TimerPreset,
};
use kanso_calendar_core::paths::KansoCalendarPaths;
use kanso_calendar_core::smart_time::{
    find_time_in_text, format_duration_short, format_hm, strip_time_from_title,
};
use kanso_calendar_core::taskbar::{
    load_taskbar_hints, load_widget_anchor_hint, resolve_aligned_anchor_geometry,
    resolve_anchor_geometry, AnchorGeometry, ExtrudedSurfaceState, SurfaceRect, TaskbarEdge,
    TaskbarHints, WidgetAnchorHint,
};
use kanso_calendar_core::tz::{
    load_zone_catalog, resolve_zone_now, search_zones, ZoneCatalogEntry,
};
use std::cell::{Cell, RefCell};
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

const CAL_PANE_WIDTH_PX: i32 = 296;
const CAL_GRID_MIN_HEIGHT_PX: i32 = 236;
const MENU_PANE_WIDTH_PX: i32 = 312;
const RAIL_WIDTH_PX: i32 = 46;
const COLLAPSED_WIDTH_PX: i32 = CAL_PANE_WIDTH_PX + RAIL_WIDTH_PX;
const MENU_SLIDE_MS: u32 = 240;
const TIMER_TICK_MS: u64 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CalendarZoom {
    Days,
    Months,
    Years,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComposerMode {
    Todo,
    Scheduled,
}

fn set_css_class(widget: &impl IsA<Widget>, name: &str, active: bool) {
    let ctx = widget.style_context();
    if active {
        ctx.add_class(name);
    } else {
        ctx.remove_class(name);
    }
}

fn lookup_accent_rgba(widget: &impl IsA<Widget>) -> RGBA {
    widget
        .style_context()
        .lookup_color("kanso_accent")
        .unwrap_or_else(|| RGBA::new(0.906, 0.604, 0.831, 1.0))
}

fn rgba_to_pango_u16(c: f64) -> u16 {
    (c.clamp(0.0, 1.0) * 65535.0).round() as u16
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

/// Shows a hand (`pointer`) cursor strictly while hovering sensitive interactive controls,
/// resetting cleanly on leave, hide, unmap, or destroy so it never overrides the whole window.
fn set_hand_cursor(widget: &impl IsA<Widget>) {
    let w = widget.upcast_ref::<Widget>();
    w.add_events(EventMask::ENTER_NOTIFY_MASK | EventMask::LEAVE_NOTIFY_MASK);
    w.connect_enter_notify_event(|w, _| {
        set_widget_cursor(w, w.is_sensitive().then_some("pointer"));
        glib::Propagation::Proceed
    });
    w.connect_leave_notify_event(|w, ev| {
        if ev.detail() != NotifyType::Inferior {
            set_widget_cursor(w, None);
        }
        glib::Propagation::Proceed
    });
    w.connect_state_flags_changed(|w, _| {
        let flags = w.state_flags();
        if flags.contains(StateFlags::PRELIGHT) {
            set_widget_cursor(w, w.is_sensitive().then_some("pointer"));
        }
    });
    w.connect_hide(|w| {
        set_widget_cursor(w, None);
    });
    w.connect_unmap(|w| {
        set_widget_cursor(w, None);
    });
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

struct DaemonState {
    paths: KansoCalendarPaths,
    taskbar_hints: TaskbarHints,
    anchor: AnchorGeometry,
    widget_hint: Option<WidgetAnchorHint>,
    config: CalendarConfig,
    plans: PlansStore,
    zone_catalog: Vec<ZoneCatalogEntry>,
    locale_names: CalendarLocaleNames,

    provider: CssProvider,
    backdrop: Window,
    window: Window,
    frame: GtkBox,
    bevel_overlay: GtkBox,
    extrude_anim: Rc<ExtrudeAnimator>,
    self_weak: Weak<RefCell<DaemonState>>,

    // Top-level layout containers (reordered for left vs right rail)
    cal_event_box: EventBox,
    menu_revealer: Revealer,
    menu_pane: GtkBox,
    menu_stack: Stack,
    icon_rail: GtkBox,

    // Rail buttons
    rail_plans_btn: Button,
    rail_timer_btn: Button,
    rail_zones_btn: Button,
    active_panel: Option<RailPanel>,
    last_panel: RailPanel,

    // Calendar pane widgets & state
    today: CivilDate,
    view_year: i32,
    view_month: u8,
    selected_date: CivilDate,
    zoom: CalendarZoom,
    cal_scroll_accum: f64,
    clock_hm_label: Label,
    clock_sec_label: Label,
    date_sub_label: Label,
    month_nav_label: Label,
    today_btn: Button,
    grid_container: GtkBox,
    footer_week_label: Label,
    footer_status_label: Label,

    // Plans panel widgets & state
    plans_date_label: Label,
    plans_list_box: GtkBox,
    plans_entry: Entry,
    time_pill_btn: Button,
    time_popover_revealer: Revealer,
    time_popover_box: GtkBox,
    composer_mode: ComposerMode,
    composer_mode_manual: bool,
    composer_hour: u8,
    composer_minute: u8,
    composer_duration_min: u16,
    last_caught_token: Option<String>,
    time_popover_open: bool,
    suppress_entry_signal: bool,

    // Timer panel widgets & state
    timer_header_title: Label,
    timer_header_status: Label,
    timer_gear_btn: Button,
    timer_stack: Stack,
    timer_ring_area: DrawingArea,
    timer_presets_flow: FlowBox,
    timer_start_btn: Button,
    timer_edit_scroll: ScrolledWindow,
    timer_edit_list: GtkBox,
    timer_editing: bool,
    timer_total_secs: u32,
    timer_remaining_secs: u32,
    timer_running: bool,
    timer_deadline: Option<Instant>,
    timer_tick_source: Option<glib::SourceId>,
    timer_pulse_phase: f64,

    // Zones panel widgets & state
    zones_count_label: Label,
    zones_list_box: GtkBox,
    zone_search_open: bool,
    zone_search_query: String,
    last_zones_minute: Option<(CivilDate, u8, u8)>,

    // Visibility, output & monitors
    visible: bool,
    last_output: Option<String>,
    last_published_state: Option<ExtrudedSurfaceState>,
    last_backdrop_input_shape: Option<(i32, i32, SurfaceRect)>,
    reload_timer: Option<glib::SourceId>,
    _monitors: Vec<FileMonitor>,
}

impl DaemonState {
    fn current_popup_size(&self) -> (i32, i32) {
        let (_, nat) = self.window.preferred_size();
        if self.visible && self.window.is_mapped() {
            let alloc_w = self.window.allocated_width();
            let alloc_h = self.window.allocated_height();
            let w = if alloc_w > 1 {
                alloc_w
            } else {
                nat.width.max(COLLAPSED_WIDTH_PX)
            };
            let h = if alloc_h > 1 {
                alloc_h
            } else {
                nat.height.max(360)
            };
            (w.max(COLLAPSED_WIDTH_PX), h.max(1))
        } else {
            let min_w = if self.active_panel.is_some() {
                COLLAPSED_WIDTH_PX + MENU_PANE_WIDTH_PX
            } else {
                COLLAPSED_WIDTH_PX
            };
            (nat.width.max(min_w), nat.height.max(360))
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
        let bw = self.backdrop.allocated_width();
        let bh = self.backdrop.allocated_height();
        let (ww, wh) = self.current_popup_size();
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
        let rail_left = self.anchor.rail_on_left();
        set_css_class(&self.icon_rail, "rail-left", rail_left);
        set_css_class(&self.menu_pane, "rail-left", rail_left);

        if rail_left {
            self.frame.reorder_child(&self.icon_rail, 0);
            self.frame.reorder_child(&self.menu_revealer, 1);
            self.frame.reorder_child(&self.cal_event_box, 2);
            self.menu_revealer
                .set_transition_type(RevealerTransitionType::SlideRight);
        } else {
            self.frame.reorder_child(&self.cal_event_box, 0);
            self.frame.reorder_child(&self.menu_revealer, 1);
            self.frame.reorder_child(&self.icon_rail, 2);
            self.menu_revealer
                .set_transition_type(RevealerTransitionType::SlideLeft);
        }
    }

    fn apply_anchor_for_size(&mut self, popup_w: i32, popup_h: i32, force_classes: bool) {
        let geo = if self.widget_hint.is_some() {
            resolve_aligned_anchor_geometry(
                &self.taskbar_hints,
                self.widget_hint.as_ref(),
                popup_w,
                popup_h,
            )
        } else {
            resolve_anchor_geometry(&self.taskbar_hints)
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

    fn refresh_anchor(&mut self, output_override: Option<&str>) {
        self.taskbar_hints = load_taskbar_hints(&self.paths);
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
        self.apply_anchor_for_size(pw, ph, true);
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
        }
        if self.view_year == old_today.year && self.view_month == old_today.month {
            self.view_year = now_date.year;
            self.view_month = now_date.month;
        }
        true
    }

    /// Immediately collapses all transient submenus/sub-views (Plans/Timer/Zones
    /// rail drawer, Plans time popover, Timer preset editor, Zones search, and
    /// Months/Years calendar zoom) without animating, so reopening the widget
    /// always starts cleanly in the compact Calendar view.
    fn reset_transient_submenus_instant(&mut self) {
        if self.timer_editing {
            self.timer_editing = false;
            self.config.prune_empty_timer_presets();
            let _ = self.config.save(&self.paths);
        }
        self.time_popover_open = false;
        self.time_popover_revealer.set_transition_duration(0);
        self.time_popover_revealer.set_reveal_child(false);
        self.time_popover_revealer.set_transition_duration(140);

        self.zone_search_open = false;
        self.zone_search_query.clear();
        self.zoom = CalendarZoom::Days;

        let had_panel = self.active_panel.is_some();
        self.active_panel = None;
        self.menu_revealer.set_transition_duration(0);
        self.menu_revealer.set_reveal_child(false);
        self.menu_revealer.set_transition_duration(MENU_SLIDE_MS);
        if had_panel {
            self.window.resize(COLLAPSED_WIDTH_PX, 1);
        }
        self.sync_rail_buttons();
    }

    fn show(&mut self, output: Option<String>, panel: Option<RailPanel>) {
        // Mutual exclusion: dismiss sibling Kanso taskbar/shell popups if open.
        send_sibling_hide(&self.paths.launcher_socket_path());
        send_sibling_hide(&self.paths.volume_socket_path());
        send_sibling_hide(&self.paths.notifications_socket_path());

        let was_visible = self.visible;
        let was_closing = self.extrude_anim.is_closing();
        let now = LocalDateTime::now();
        self.sync_date_rollover(now.date);

        if let Some(p) = panel {
            self.set_active_panel(Some(p));
        } else if !was_visible || was_closing {
            // Reopening via clock click / `toggle` / `show` always lands on the
            // collapsed Calendar view without leaving previous submenus open.
            self.reset_transient_submenus_instant();
        }

        self.refresh_clock_labels();
        self.rebuild_calendar_grid();
        self.rebuild_plans_list();
        self.rebuild_timer_presets_ui();
        self.rebuild_zones_list();
        self.sync_rail_buttons();

        self.refresh_anchor(output.as_deref());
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
        self.update_backdrop_input_region(true);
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
            let _ = self.config.save(&self.paths);
            self.rebuild_timer_presets_ui();
        }
        if layer_shell::is_supported() {
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::None);
        }
        reset_window_cursor(&self.window);
        self.backdrop.hide();
        self.visible = false;
        self.last_backdrop_input_shape = None;

        if self.window.is_visible() && self.window.is_mapped() {
            let weak = self.self_weak.clone();
            let seam = ExtrudeSeam::from(self.anchor.edge);
            self.extrude_anim.close(seam, move |opened| {
                if !opened {
                    if let Some(rc) = weak.upgrade() {
                        let mut st = rc.borrow_mut();
                        if !st.visible {
                            st.finish_hide();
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
        self.config = CalendarConfig::load(&self.paths);
        self.plans = PlansStore::load(&self.paths);
        self.locale_names = CalendarLocaleNames::from_env();
        self.refresh_anchor(None);
        reload_provider(&self.provider, &self.paths, &self.anchor);
        self.refresh_clock_labels();
        self.rebuild_calendar_grid();
        self.rebuild_plans_list();
        self.reapply_entry_time_highlight();
        self.rebuild_timer_presets_ui();
        self.rebuild_zones_list();
        self.sync_rail_buttons();
        if self.visible {
            self.publish_extruded_state(true, None);
            self.update_backdrop_input_region(true);
        }
    }

    fn set_active_panel(&mut self, next: Option<RailPanel>) {
        // If leaving Timer while editing presets, prune zero-second rows and persist cleanly.
        if self.timer_editing && next != Some(RailPanel::Timer) {
            self.timer_editing = false;
            self.config.prune_empty_timer_presets();
            let _ = self.config.save(&self.paths);
        }
        if next != Some(RailPanel::Zones) && self.zone_search_open {
            self.zone_search_open = false;
            self.zone_search_query.clear();
        }
        self.active_panel = next;
        if let Some(panel) = next {
            self.last_panel = panel;
            self.menu_stack.set_visible_child_name(panel.as_str());
            self.menu_revealer.set_reveal_child(true);
            match panel {
                RailPanel::Plans => self.rebuild_plans_list(),
                RailPanel::Timer => {
                    self.rebuild_timer_presets_ui();
                    self.timer_ring_area.queue_draw();
                }
                RailPanel::Zones => self.rebuild_zones_list(),
            }
        } else {
            self.time_popover_open = false;
            self.time_popover_revealer.set_reveal_child(false);
            self.menu_revealer.set_reveal_child(false);
        }
        self.sync_rail_buttons();
        if self.visible {
            let target_w = if next.is_some() {
                COLLAPSED_WIDTH_PX + MENU_PANE_WIDTH_PX
            } else {
                COLLAPSED_WIDTH_PX
            };
            let (_, cur_h) = self.current_popup_size();
            self.apply_anchor_for_size(target_w, cur_h, false);
        }
    }

    fn sync_rail_buttons(&self) {
        set_css_class(
            &self.rail_plans_btn,
            "active",
            self.active_panel == Some(RailPanel::Plans),
        );
        set_css_class(
            &self.rail_timer_btn,
            "active",
            self.active_panel == Some(RailPanel::Timer),
        );
        set_css_class(
            &self.rail_zones_btn,
            "active",
            self.active_panel == Some(RailPanel::Zones),
        );
        self.rail_plans_btn.queue_draw();
        self.rail_timer_btn.queue_draw();
    }

    fn refresh_clock_labels(&mut self) {
        let now = LocalDateTime::now();
        self.clock_hm_label.set_text(&now.format_hm());
        self.clock_sec_label.set_text(&now.format_sec());
        if self.config.show_seconds {
            self.clock_sec_label.show();
        } else {
            self.clock_sec_label.hide();
        }
        self.date_sub_label
            .set_text(&self.locale_names.format_long_subtitle(now.date));

        if self.sync_date_rollover(now.date) {
            self.rebuild_calendar_grid();
            self.rebuild_plans_list();
            self.sync_rail_buttons();
        }
    }

    fn rebuild_calendar_grid(&self) {
        for child in self.grid_container.children() {
            self.grid_container.remove(&child);
        }

        let nav_title = match self.zoom {
            CalendarZoom::Days => format!(
                "{} {}",
                self.locale_names.month_name(self.view_month),
                self.view_year
            ),
            CalendarZoom::Months => format!("{}", self.view_year),
            CalendarZoom::Years => {
                let start = self.view_year.div_euclid(12) * 12;
                format!("{start}–{}", start + 11)
            }
        };
        self.month_nav_label.set_text(&nav_title);

        let show_today_btn = self.view_year != self.today.year
            || self.view_month != self.today.month
            || self.zoom != CalendarZoom::Days;
        if show_today_btn {
            self.today_btn.show();
        } else {
            self.today_btn.hide();
        }

        let grid = Grid::new();
        grid.set_column_spacing(2);
        grid.set_row_spacing(2);
        grid.set_hexpand(true);

        let weak = self.self_weak.clone();
        match self.zoom {
            CalendarZoom::Days => {
                let show_wk = self.config.show_week_numbers;
                let col_off: i32 = if show_wk { 1 } else { 0 };
                if show_wk {
                    let wk_hd = Label::new(Some("W"));
                    wk_hd.style_context().add_class("kanso-overline");
                    wk_hd.style_context().add_class("kanso-cal-wk");
                    grid.attach(&wk_hd, 0, 0, 1, 1);
                }
                let wd_names = self
                    .locale_names
                    .weekday_headers(self.taskbar_hints.week_starts_on_sunday);
                for (i, wd) in wd_names.iter().enumerate() {
                    let lbl = Label::new(Some(wd));
                    lbl.style_context().add_class("kanso-micro-strong");
                    lbl.style_context().add_class("kanso-cal-wd");
                    lbl.set_hexpand(true);
                    grid.attach(&lbl, col_off + i as i32, 0, 1, 1);
                }

                let cells = build_month_grid(
                    self.view_year,
                    self.view_month,
                    self.taskbar_hints.week_starts_on_sunday,
                );
                for (idx, cell) in cells.iter().enumerate() {
                    let row = (idx / 7) as i32 + 1;
                    let col = (idx % 7) as i32;

                    if show_wk && col == 0 {
                        let wk = row_iso_week(
                            &cells[idx..idx + 7],
                            self.taskbar_hints.week_starts_on_sunday,
                        );
                        let wk_lbl = Label::new(Some(&wk.to_string()));
                        wk_lbl.style_context().add_class("kanso-overline");
                        wk_lbl.style_context().add_class("kanso-cal-wk");
                        grid.attach(&wk_lbl, 0, row, 1, 1);
                    }

                    let btn = Button::new();
                    btn.set_relief(gtk::ReliefStyle::None);
                    btn.set_can_focus(false);
                    btn.set_hexpand(true);
                    btn.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);
                    let sc = btn.style_context();
                    sc.add_class("kanso-cal-day");
                    sc.add_class("kanso-caption");
                    if !cell.in_current_month {
                        sc.add_class("muted");
                    } else if cell.date.is_weekend() && cell.date != self.today {
                        sc.add_class("weekend");
                    }
                    if cell.date == self.today {
                        sc.add_class("today");
                    }
                    if cell.date == self.selected_date {
                        sc.add_class("selected");
                    }
                    set_hand_cursor(&btn);

                    let vbox = GtkBox::new(Orientation::Vertical, 2);
                    vbox.set_halign(Align::Center);
                    vbox.set_valign(Align::Center);
                    let num_lbl = Label::new(Some(&cell.date.day.to_string()));
                    vbox.pack_start(&num_lbl, false, false, 0);

                    let dots_box = GtkBox::new(Orientation::Horizontal, 2);
                    dots_box.set_halign(Align::Center);
                    dots_box.set_size_request(-1, 3);
                    let active_cnt = self.plans.active_count_for(cell.date);
                    for _ in 0..active_cnt.min(3) {
                        let dot = GtkBox::new(Orientation::Horizontal, 0);
                        dot.style_context().add_class("kanso-cal-dot");
                        dots_box.pack_start(&dot, false, false, 0);
                    }
                    vbox.pack_start(&dots_box, false, false, 0);
                    btn.add(&vbox);

                    let picked_date = cell.date;
                    let w_day = weak.clone();
                    btn.connect_clicked(move |_| {
                        if let Some(rc) = w_day.upgrade() {
                            let mut st = rc.borrow_mut();
                            st.selected_date = picked_date;
                            st.view_year = picked_date.year;
                            st.view_month = picked_date.month;
                            st.rebuild_calendar_grid();
                            st.rebuild_plans_list();
                        }
                    });

                    grid.attach(&btn, col_off + col, row, 1, 1);
                }
            }
            CalendarZoom::Months => {
                grid.set_column_spacing(6);
                grid.set_row_spacing(6);
                grid.set_row_homogeneous(true);
                grid.set_vexpand(true);
                for (idx, short) in self.locale_names.months_short.iter().enumerate() {
                    let m = (idx + 1) as u8;
                    let btn = Button::with_label(short);
                    btn.set_relief(gtk::ReliefStyle::None);
                    btn.set_can_focus(false);
                    btn.set_hexpand(true);
                    btn.set_vexpand(true);
                    btn.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);
                    let sc = btn.style_context();
                    sc.add_class("kanso-cal-zoom-cell");
                    sc.add_class("kanso-caption-strong");
                    if self.view_year == self.today.year && m == self.today.month {
                        sc.add_class("current");
                    }
                    set_hand_cursor(&btn);
                    let w_m = weak.clone();
                    btn.connect_clicked(move |_| {
                        if let Some(rc) = w_m.upgrade() {
                            let mut st = rc.borrow_mut();
                            st.view_month = m;
                            st.zoom = CalendarZoom::Days;
                            st.rebuild_calendar_grid();
                        }
                    });
                    grid.attach(&btn, (idx % 4) as i32, (idx / 4) as i32, 1, 1);
                }
            }
            CalendarZoom::Years => {
                grid.set_column_spacing(6);
                grid.set_row_spacing(6);
                grid.set_row_homogeneous(true);
                grid.set_vexpand(true);
                let start = self.view_year.div_euclid(12) * 12;
                for idx in 0..12 {
                    let yr = start + idx;
                    let btn = Button::with_label(&yr.to_string());
                    btn.set_relief(gtk::ReliefStyle::None);
                    btn.set_can_focus(false);
                    btn.set_hexpand(true);
                    btn.set_vexpand(true);
                    btn.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);
                    let sc = btn.style_context();
                    sc.add_class("kanso-cal-zoom-cell");
                    sc.add_class("kanso-caption-strong");
                    if yr == self.today.year {
                        sc.add_class("current");
                    }
                    set_hand_cursor(&btn);
                    let w_y = weak.clone();
                    btn.connect_clicked(move |_| {
                        if let Some(rc) = w_y.upgrade() {
                            let mut st = rc.borrow_mut();
                            st.view_year = yr;
                            st.zoom = CalendarZoom::Months;
                            st.rebuild_calendar_grid();
                        }
                    });
                    grid.attach(&btn, idx % 4, idx / 4, 1, 1);
                }
            }
        }

        self.grid_container.pack_start(&grid, true, true, 0);
        self.grid_container.show_all();

        self.footer_week_label
            .set_text(&format!("ISO W{}", self.selected_date.iso_week()));
        let active_cnt = self.plans.active_count_for(self.selected_date);
        let status = if active_cnt > 0 {
            format!(
                "{} · {active_cnt} active",
                self.locale_names.format_short(self.selected_date)
            )
        } else {
            format!(
                "{} · Clear",
                self.locale_names.format_short(self.selected_date)
            )
        };
        self.footer_status_label.set_text(&status);
    }

    fn rebuild_plans_list(&self) {
        self.plans_date_label
            .set_text(&self.locale_names.format_short(self.selected_date));

        for child in self.plans_list_box.children() {
            self.plans_list_box.remove(&child);
        }

        let day = self.plans.day(self.selected_date);
        let weak = self.self_weak.clone();
        let sel_date = self.selected_date;

        // Schedule section
        let sched_kicker = Label::new(Some("SCHEDULE"));
        sched_kicker.set_halign(Align::Start);
        sched_kicker.style_context().add_class("kanso-overline");
        sched_kicker.style_context().add_class("kanso-cal-kicker");
        self.plans_list_box
            .pack_start(&sched_kicker, false, false, 0);

        let events = day.map(|d| d.events.as_slice()).unwrap_or(&[]);
        if events.is_empty() {
            let empty = Label::new(Some("No scheduled events"));
            empty.set_halign(Align::Start);
            empty.style_context().add_class("kanso-micro");
            empty.style_context().add_class("kanso-cal-muted");
            self.plans_list_box.pack_start(&empty, false, false, 2);
        } else {
            for ev in events {
                let row = GtkBox::new(Orientation::Horizontal, 8);
                row.style_context().add_class("kanso-cal-event-row");

                let bar = GtkBox::new(Orientation::Vertical, 0);
                bar.style_context().add_class("kanso-cal-event-bar");
                row.pack_start(&bar, false, false, 0);

                let text_col = GtkBox::new(Orientation::Vertical, 1);
                text_col.set_hexpand(true);
                let title_lbl = Label::new(Some(&ev.title));
                title_lbl.set_halign(Align::Start);
                title_lbl.set_ellipsize(EllipsizeMode::End);
                title_lbl.style_context().add_class("kanso-caption-strong");

                let time_lbl = Label::new(Some(&ev.formatted_time()));
                time_lbl.set_halign(Align::Start);
                time_lbl.style_context().add_class("kanso-micro");
                time_lbl.style_context().add_class("kanso-cal-muted");
                time_lbl.style_context().add_class("kanso-cal-tnum");

                text_col.pack_start(&title_lbl, false, false, 0);
                text_col.pack_start(&time_lbl, false, false, 0);
                row.pack_start(&text_col, true, true, 0);

                let del_btn = Button::new();
                del_btn.set_relief(gtk::ReliefStyle::None);
                del_btn.set_can_focus(false);
                del_btn.style_context().add_class("kanso-cal-row-del");
                del_btn.set_tooltip_text(Some("Delete"));
                let del_img = Image::from_icon_name(Some("window-close-symbolic"), IconSize::Menu);
                del_img.set_pixel_size(12);
                del_btn.set_image(Some(&del_img));
                set_hand_cursor(&del_btn);
                let ev_id = ev.id;
                let w_del = weak.clone();
                del_btn.connect_clicked(move |_| {
                    if let Some(rc) = w_del.upgrade() {
                        let mut st = rc.borrow_mut();
                        if st.plans.remove_event(sel_date, ev_id) {
                            let _ = st.plans.save(&st.paths);
                            st.rebuild_plans_list();
                            st.rebuild_calendar_grid();
                            st.sync_rail_buttons();
                        }
                    }
                });
                row.pack_end(&del_btn, false, false, 0);

                let ev_wrap = wrap_hover_row(&row);
                self.plans_list_box.pack_start(&ev_wrap, false, false, 0);
            }
        }

        // To-Do section
        let todo_kicker = Label::new(Some("TO-DO"));
        todo_kicker.set_halign(Align::Start);
        todo_kicker.set_margin_top(6);
        todo_kicker.style_context().add_class("kanso-overline");
        todo_kicker.style_context().add_class("kanso-cal-kicker");
        self.plans_list_box
            .pack_start(&todo_kicker, false, false, 0);

        let todos = day.map(|d| d.todos.as_slice()).unwrap_or(&[]);
        if todos.is_empty() {
            let empty = Label::new(Some("No tasks for this day"));
            empty.set_halign(Align::Start);
            empty.style_context().add_class("kanso-micro");
            empty.style_context().add_class("kanso-cal-muted");
            self.plans_list_box.pack_start(&empty, false, false, 2);
        } else {
            for td in todos {
                let row = GtkBox::new(Orientation::Horizontal, 8);
                row.style_context().add_class("kanso-cal-todo-row");

                let chk = Button::new();
                chk.set_relief(gtk::ReliefStyle::None);
                chk.set_can_focus(false);
                chk.set_valign(Align::Center);
                chk.style_context().add_class("kanso-cal-todo-check");
                if td.done {
                    chk.style_context().add_class("done");
                    let ok_img =
                        Image::from_icon_name(Some("object-select-symbolic"), IconSize::Menu);
                    ok_img.set_pixel_size(11);
                    chk.set_image(Some(&ok_img));
                }
                set_hand_cursor(&chk);

                let tid = td.id;
                let w_tog = weak.clone();
                chk.connect_clicked(move |_| {
                    if let Some(rc) = w_tog.upgrade() {
                        let mut st = rc.borrow_mut();
                        if st.plans.toggle_todo(sel_date, tid).is_some() {
                            let _ = st.plans.save(&st.paths);
                            st.rebuild_plans_list();
                            st.rebuild_calendar_grid();
                            st.sync_rail_buttons();
                        }
                    }
                });
                row.pack_start(&chk, false, false, 0);

                let txt = Label::new(None);
                txt.set_halign(Align::Start);
                txt.set_xalign(0.0);
                txt.set_hexpand(true);
                txt.set_ellipsize(EllipsizeMode::End);
                txt.style_context().add_class("kanso-caption");
                if td.done {
                    txt.style_context().add_class("kanso-cal-todo-done");
                    let escaped = glib::markup_escape_text(&td.text);
                    txt.set_markup(&format!("<s>{escaped}</s>"));
                } else {
                    txt.set_text(&td.text);
                }
                let txt_btn = Button::new();
                txt_btn.set_relief(gtk::ReliefStyle::None);
                txt_btn.set_can_focus(false);
                txt_btn.set_hexpand(true);
                txt_btn.style_context().add_class("kanso-cal-todo-text");
                txt_btn.add(&txt);
                set_hand_cursor(&txt_btn);
                {
                    let w_tog_txt = weak.clone();
                    txt_btn.connect_clicked(move |_| {
                        if let Some(rc) = w_tog_txt.upgrade() {
                            let mut st = rc.borrow_mut();
                            if st.plans.toggle_todo(sel_date, tid).is_some() {
                                let _ = st.plans.save(&st.paths);
                                st.rebuild_plans_list();
                                st.rebuild_calendar_grid();
                                st.sync_rail_buttons();
                            }
                        }
                    });
                }
                row.pack_start(&txt_btn, true, true, 0);

                let del_btn = Button::new();
                del_btn.set_relief(gtk::ReliefStyle::None);
                del_btn.set_can_focus(false);
                del_btn.style_context().add_class("kanso-cal-row-del");
                del_btn.set_tooltip_text(Some("Delete"));
                let del_img = Image::from_icon_name(Some("window-close-symbolic"), IconSize::Menu);
                del_img.set_pixel_size(12);
                del_btn.set_image(Some(&del_img));
                set_hand_cursor(&del_btn);
                let w_del = weak.clone();
                del_btn.connect_clicked(move |_| {
                    if let Some(rc) = w_del.upgrade() {
                        let mut st = rc.borrow_mut();
                        if st.plans.remove_todo(sel_date, tid) {
                            let _ = st.plans.save(&st.paths);
                            st.rebuild_plans_list();
                            st.rebuild_calendar_grid();
                            st.sync_rail_buttons();
                        }
                    }
                });
                row.pack_end(&del_btn, false, false, 0);

                let ev_wrap = wrap_hover_row(&row);
                self.plans_list_box.pack_start(&ev_wrap, false, false, 0);
            }
        }

        self.plans_list_box.show_all();
    }

    fn sync_time_pill_label(&self) {
        match self.composer_mode {
            ComposerMode::Todo => {
                self.time_pill_btn.set_label("To-do");
                set_css_class(&self.time_pill_btn, "has-time", false);
            }
            ComposerMode::Scheduled => {
                let hm = format_hm(self.composer_hour, self.composer_minute);
                let label = if self.composer_duration_min > 0 {
                    format!(
                        "{hm} · {}",
                        format_duration_short(self.composer_duration_min)
                    )
                } else {
                    hm
                };
                self.time_pill_btn.set_label(&label);
                set_css_class(&self.time_pill_btn, "has-time", true);
            }
        }
    }

    fn rebuild_time_popover(&self) {
        for child in self.time_popover_box.children() {
            self.time_popover_box.remove(&child);
        }

        let weak = self.self_weak.clone();

        // Segmented mode toggle: To-do | Scheduled
        let mode_row = GtkBox::new(Orientation::Horizontal, 4);
        mode_row.set_homogeneous(true);
        let todo_btn = Button::with_label("To-do");
        todo_btn.set_relief(gtk::ReliefStyle::None);
        todo_btn.style_context().add_class("kanso-cal-seg-btn");
        todo_btn.style_context().add_class("kanso-micro-strong");
        set_css_class(
            &todo_btn,
            "active",
            self.composer_mode == ComposerMode::Todo,
        );
        set_hand_cursor(&todo_btn);
        {
            let w = weak.clone();
            todo_btn.connect_clicked(move |_| {
                if let Some(rc) = w.upgrade() {
                    let mut st = rc.borrow_mut();
                    st.composer_mode = ComposerMode::Todo;
                    st.composer_mode_manual = true;
                    st.plans_entry.set_attributes(&AttrList::new());
                    st.sync_time_pill_label();
                    st.rebuild_time_popover();
                }
            });
        }

        let sched_btn = Button::with_label("Scheduled");
        sched_btn.set_relief(gtk::ReliefStyle::None);
        sched_btn.style_context().add_class("kanso-cal-seg-btn");
        sched_btn.style_context().add_class("kanso-micro-strong");
        set_css_class(
            &sched_btn,
            "active",
            self.composer_mode == ComposerMode::Scheduled,
        );
        set_hand_cursor(&sched_btn);
        {
            let w = weak.clone();
            sched_btn.connect_clicked(move |_| {
                if let Some(rc) = w.upgrade() {
                    let mut st = rc.borrow_mut();
                    st.composer_mode = ComposerMode::Scheduled;
                    st.composer_mode_manual = true;
                    st.reapply_entry_time_highlight();
                    st.sync_time_pill_label();
                    st.rebuild_time_popover();
                }
            });
        }

        mode_row.pack_start(&todo_btn, true, true, 0);
        mode_row.pack_start(&sched_btn, true, true, 0);
        self.time_popover_box.pack_start(&mode_row, false, false, 0);

        if self.composer_mode == ComposerMode::Scheduled {
            // HH : MM manual inputs
            let hm_row = GtkBox::new(Orientation::Horizontal, 6);
            hm_row.set_halign(Align::Center);
            hm_row.set_margin_top(6);

            let h_entry = Entry::new();
            h_entry.set_width_chars(3);
            h_entry.set_max_length(2);
            h_entry.set_alignment(0.5);
            h_entry.set_text(&format!("{:02}", self.composer_hour));
            h_entry.style_context().add_class("kanso-cal-entry");
            h_entry.style_context().add_class("kanso-monospace");
            {
                let w = weak.clone();
                let guard = Rc::new(Cell::new(false));
                let guard_chg = Rc::clone(&guard);
                h_entry.connect_changed(move |ent| {
                    if let Some(v) = sanitize_two_digit_entry(ent, 23, &guard_chg) {
                        if let Some(rc) = w.upgrade() {
                            if let Ok(mut st) = rc.try_borrow_mut() {
                                st.composer_hour = v;
                                st.composer_mode_manual = true;
                                st.sync_time_pill_label();
                            }
                        }
                    }
                });
                let w_out = weak.clone();
                let guard_out = Rc::clone(&guard);
                h_entry.connect_focus_out_event(move |ent, _| {
                    if let Some(rc) = w_out.upgrade() {
                        if let Ok(st) = rc.try_borrow() {
                            guard_out.set(true);
                            ent.set_text(&format!("{:02}", st.composer_hour));
                            guard_out.set(false);
                        }
                    }
                    glib::Propagation::Proceed
                });
                let w_act = weak.clone();
                h_entry.connect_activate(move |_| {
                    if let Some(rc) = w_act.upgrade() {
                        let mut st = rc.borrow_mut();
                        st.time_popover_open = false;
                        st.time_popover_revealer.set_reveal_child(false);
                        st.plans_entry.grab_focus();
                    }
                });
            }

            let colon = Label::new(Some(":"));
            colon.style_context().add_class("kanso-monospace");
            colon.style_context().add_class("kanso-cal-muted");

            let m_entry = Entry::new();
            m_entry.set_width_chars(3);
            m_entry.set_max_length(2);
            m_entry.set_alignment(0.5);
            m_entry.set_text(&format!("{:02}", self.composer_minute));
            m_entry.style_context().add_class("kanso-cal-entry");
            m_entry.style_context().add_class("kanso-monospace");
            {
                let w = weak.clone();
                let guard = Rc::new(Cell::new(false));
                let guard_chg = Rc::clone(&guard);
                m_entry.connect_changed(move |ent| {
                    if let Some(v) = sanitize_two_digit_entry(ent, 59, &guard_chg) {
                        if let Some(rc) = w.upgrade() {
                            if let Ok(mut st) = rc.try_borrow_mut() {
                                st.composer_minute = v;
                                st.composer_mode_manual = true;
                                st.sync_time_pill_label();
                            }
                        }
                    }
                });
                let w_out = weak.clone();
                let guard_out = Rc::clone(&guard);
                m_entry.connect_focus_out_event(move |ent, _| {
                    if let Some(rc) = w_out.upgrade() {
                        if let Ok(st) = rc.try_borrow() {
                            guard_out.set(true);
                            ent.set_text(&format!("{:02}", st.composer_minute));
                            guard_out.set(false);
                        }
                    }
                    glib::Propagation::Proceed
                });
                let w_act = weak.clone();
                m_entry.connect_activate(move |_| {
                    if let Some(rc) = w_act.upgrade() {
                        let mut st = rc.borrow_mut();
                        st.time_popover_open = false;
                        st.time_popover_revealer.set_reveal_child(false);
                        st.plans_entry.grab_focus();
                    }
                });
            }

            hm_row.pack_start(&h_entry, false, false, 0);
            hm_row.pack_start(&colon, false, false, 0);
            hm_row.pack_start(&m_entry, false, false, 0);
            self.time_popover_box.pack_start(&hm_row, false, false, 0);

            // Duration chips
            let dur_lbl = Label::new(Some("DURATION"));
            dur_lbl.set_halign(Align::Start);
            dur_lbl.style_context().add_class("kanso-overline");
            dur_lbl.style_context().add_class("kanso-cal-kicker");
            self.time_popover_box.pack_start(&dur_lbl, false, false, 0);

            let dur_flow = FlowBox::new();
            dur_flow.set_selection_mode(SelectionMode::None);
            dur_flow.set_column_spacing(4);
            dur_flow.set_row_spacing(4);
            dur_flow.set_max_children_per_line(6);

            for dur in [0u16, 15, 30, 45, 60, 120] {
                let text = if dur == 0 {
                    "None".to_string()
                } else {
                    format_duration_short(dur)
                };
                let chip = Button::with_label(&text);
                chip.set_relief(gtk::ReliefStyle::None);
                chip.style_context().add_class("kanso-cal-chip");
                chip.style_context().add_class("kanso-micro-strong");
                set_css_class(&chip, "active", self.composer_duration_min == dur);
                set_hand_cursor(&chip);
                let w = weak.clone();
                chip.connect_clicked(move |_| {
                    if let Some(rc) = w.upgrade() {
                        let mut st = rc.borrow_mut();
                        st.composer_duration_min = dur;
                        st.sync_time_pill_label();
                        st.rebuild_time_popover();
                    }
                });
                dur_flow.add(&chip);
            }
            self.time_popover_box.pack_start(&dur_flow, false, false, 0);
        } else {
            let hint = Label::new(Some("Saves to To-Do list without a time"));
            hint.set_margin_top(4);
            hint.style_context().add_class("kanso-micro");
            hint.style_context().add_class("kanso-cal-muted");
            self.time_popover_box.pack_start(&hint, false, false, 0);
        }

        self.time_popover_box.show_all();
    }

    fn reapply_entry_time_highlight(&self) {
        let attrs = AttrList::new();
        if self.composer_mode == ComposerMode::Scheduled {
            let text = self.plans_entry.text().to_string();
            if let Some(hit) = find_time_in_text(&text) {
                let accent = lookup_accent_rgba(&self.plans_entry);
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
        let text = self.plans_entry.text().to_string();

        if let Some(hit) = find_time_in_text(&text) {
            if self.last_caught_token.as_deref() != Some(hit.token.as_str()) {
                self.last_caught_token = Some(hit.token);
                self.composer_mode = ComposerMode::Scheduled;
                self.composer_mode_manual = false;
                self.composer_hour = hit.hour;
                self.composer_minute = hit.minute;
                self.sync_time_pill_label();
                if self.time_popover_open {
                    self.rebuild_time_popover();
                }
                // Fire Kanso's canonical 24-degree diagonal glare highlight on the time selector!
                glint::trigger_with_options(
                    &self.time_pill_btn,
                    GlintOptions::default()
                        .with_delay_ms(0)
                        .with_corner_radius(6.0)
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
                if self.time_popover_open {
                    self.rebuild_time_popover();
                }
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

        self.suppress_entry_signal = true;
        self.plans_entry.set_text("");
        self.plans_entry.set_attributes(&AttrList::new());
        self.suppress_entry_signal = false;

        self.composer_mode = ComposerMode::Todo;
        self.composer_mode_manual = false;
        self.composer_duration_min = 0;
        self.last_caught_token = None;
        self.time_popover_open = false;
        self.time_popover_revealer.set_reveal_child(false);
        self.sync_time_pill_label();
        self.rebuild_plans_list();
        self.rebuild_calendar_grid();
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
            self.timer_pulse_phase = (self.timer_pulse_phase + 0.36) % (2.0 * PI);
            self.rail_timer_btn.queue_draw();
        }

        if new_rem == 0 {
            self.timer_running = false;
            self.timer_deadline = None;
            self.timer_tick_source = None;
            let done_label = format_countdown(self.timer_total_secs);
            spawn_timer_done_notification(done_label);
            self.rebuild_timer_presets_ui();
            self.sync_rail_buttons();
            if self.visible && self.active_panel == Some(RailPanel::Timer) {
                self.timer_ring_area.queue_draw();
            }
            return glib::ControlFlow::Break;
        }

        if changed && self.visible && self.active_panel == Some(RailPanel::Timer) {
            self.timer_ring_area.queue_draw();
        }
        glib::ControlFlow::Continue
    }

    fn rebuild_timer_presets_ui(&self) {
        // 1. Update header & gear active state
        if self.timer_editing {
            self.timer_header_title.set_text("Timer Presets");
            self.timer_header_status.hide();
            self.timer_stack.set_visible_child_name("edit");
        } else {
            self.timer_header_title.set_text("Timer");
            let status_txt = if self.timer_running {
                "Running"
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
        set_css_class(&self.timer_gear_btn, "active", self.timer_editing);
        self.timer_start_btn
            .set_label(if self.timer_running { "Pause" } else { "Start" });

        // 2. Quick preset chips in ring view
        for child in self.timer_presets_flow.children() {
            self.timer_presets_flow.remove(&child);
        }
        let weak = self.self_weak.clone();
        for preset in &self.config.timer_presets {
            let secs = preset.total_seconds();
            if secs == 0 {
                continue;
            }
            let chip = Button::with_label(&preset.format_chip());
            chip.set_relief(gtk::ReliefStyle::None);
            chip.set_can_focus(false);
            chip.style_context().add_class("kanso-cal-chip");
            chip.style_context().add_class("kanso-micro-strong");
            set_css_class(&chip, "active", self.timer_total_secs == secs);
            set_hand_cursor(&chip);
            let w = weak.clone();
            chip.connect_clicked(move |_| {
                if let Some(rc) = w.upgrade() {
                    let mut st = rc.borrow_mut();
                    st.stop_timer_tick();
                    st.timer_total_secs = secs;
                    st.timer_remaining_secs = secs;
                    st.rebuild_timer_presets_ui();
                    st.timer_ring_area.queue_draw();
                    st.sync_rail_buttons();
                }
            });
            self.timer_presets_flow.add(&chip);
        }
        self.timer_presets_flow.show_all();

        // 3. One-column H/M/S preset editor list
        for child in self.timer_edit_list.children() {
            self.timer_edit_list.remove(&child);
        }
        let can_delete = self.config.timer_presets.len() > 1;
        for (idx, preset) in self.config.timer_presets.iter().enumerate() {
            let row = GtkBox::new(Orientation::Horizontal, 6);
            row.style_context().add_class("kanso-cal-preset-row");

            let fields = GtkBox::new(Orientation::Horizontal, 5);
            fields.set_homogeneous(true);
            fields.set_hexpand(true);

            for (unit, val, max_v) in [
                ('h', preset.hours, 23u8),
                ('m', preset.minutes, 59u8),
                ('s', preset.seconds, 59u8),
            ] {
                let hms_box = GtkBox::new(Orientation::Horizontal, 2);
                hms_box.style_context().add_class("kanso-cal-hms-box");

                let ent = Entry::new();
                ent.set_width_chars(2);
                ent.set_max_length(2);
                ent.set_alignment(1.0);
                ent.set_hexpand(true);
                ent.set_text(&format!("{val:02}"));
                ent.style_context().add_class("kanso-cal-hms-entry");
                ent.style_context().add_class("kanso-monospace");
                let guard = Rc::new(Cell::new(false));
                {
                    let w_e = weak.clone();
                    let g_chg = Rc::clone(&guard);
                    ent.connect_changed(move |e| {
                        let parsed = sanitize_two_digit_entry(e, max_v, &g_chg).unwrap_or(0);
                        if let Some(rc) = w_e.upgrade() {
                            if let Ok(mut st) = rc.try_borrow_mut() {
                                if let Some(p) = st.config.timer_presets.get_mut(idx) {
                                    match unit {
                                        'h' => p.hours = parsed,
                                        'm' => p.minutes = parsed,
                                        _ => p.seconds = parsed,
                                    }
                                    let _ = st.config.save(&st.paths);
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
                    let g_out = Rc::clone(&guard);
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

                let unit_lbl = Label::new(Some(&unit.to_string()));
                unit_lbl.style_context().add_class("kanso-micro-strong");
                unit_lbl.style_context().add_class("kanso-cal-hms-unit");

                hms_box.pack_start(&ent, true, true, 0);
                hms_box.pack_end(&unit_lbl, false, false, 0);
                fields.pack_start(&hms_box, true, true, 0);
            }

            row.pack_start(&fields, true, true, 0);

            if can_delete {
                let del = Button::new();
                del.set_relief(gtk::ReliefStyle::None);
                del.set_can_focus(false);
                del.style_context().add_class("kanso-cal-row-del");
                let img = Image::from_icon_name(Some("window-close-symbolic"), IconSize::Menu);
                img.set_pixel_size(12);
                del.set_image(Some(&img));
                set_hand_cursor(&del);
                let w_d = weak.clone();
                del.connect_clicked(move |_| {
                    if let Some(rc) = w_d.upgrade() {
                        let mut st = rc.borrow_mut();
                        if st.config.timer_presets.len() > 1 && idx < st.config.timer_presets.len()
                        {
                            st.config.timer_presets.remove(idx);
                            let _ = st.config.save(&st.paths);
                            st.rebuild_timer_presets_ui();
                        }
                    }
                });
                row.pack_end(&del, false, false, 0);
            }

            self.timer_edit_list.pack_start(&row, false, false, 0);
        }
        self.timer_edit_list.show_all();
    }

    fn rebuild_zones_list(&mut self) {
        for child in self.zones_list_box.children() {
            self.zones_list_box.remove(&child);
        }

        let weak = self.self_weak.clone();
        let now = LocalDateTime::now();
        self.last_zones_minute = Some((now.date, now.hour, now.minute));

        // Pinned Local row
        let local_row = GtkBox::new(Orientation::Horizontal, 6);
        local_row.style_context().add_class("kanso-cal-zone-row");
        let l_left = GtkBox::new(Orientation::Horizontal, 5);
        l_left.set_hexpand(true);
        let l_city = Label::new(Some("Local"));
        l_city.style_context().add_class("kanso-caption-strong");
        let l_off = Label::new(Some(&now.format_utc_offset()));
        l_off.style_context().add_class("kanso-micro");
        l_off.style_context().add_class("kanso-cal-muted");
        l_left.pack_start(&l_city, false, false, 0);
        l_left.pack_start(&l_off, false, false, 0);
        let l_time = Label::new(Some(&now.format_hm()));
        l_time.style_context().add_class("kanso-caption-heading");
        l_time.style_context().add_class("kanso-monospace");
        local_row.pack_start(&l_left, true, true, 0);
        local_row.pack_end(&l_time, false, false, 0);
        let local_wrap = wrap_hover_row(&local_row);
        self.zones_list_box.pack_start(&local_wrap, false, false, 0);

        // User-added IANA cities
        let mut rendered_cities: usize = 1;
        for iana in &self.config.zones {
            let Some(zc) = resolve_zone_now(iana) else {
                continue;
            };
            rendered_cities += 1;
            let row = GtkBox::new(Orientation::Horizontal, 6);
            row.style_context().add_class("kanso-cal-zone-row");

            let left = GtkBox::new(Orientation::Horizontal, 5);
            left.set_hexpand(true);
            let city_lbl = Label::new(Some(&zc.city));
            city_lbl.set_ellipsize(EllipsizeMode::End);
            city_lbl.style_context().add_class("kanso-caption-strong");
            let abbr_lbl = Label::new(Some(&zc.abbrev));
            abbr_lbl.style_context().add_class("kanso-micro");
            abbr_lbl.style_context().add_class("kanso-cal-muted");
            left.pack_start(&city_lbl, false, false, 0);
            left.pack_start(&abbr_lbl, false, false, 0);

            let shift = zc.format_day_shift();
            let time_text = if shift.is_empty() {
                zc.format_hm()
            } else {
                format!("{} {shift}", zc.format_hm())
            };
            let time_lbl = Label::new(Some(&time_text));
            time_lbl.style_context().add_class("kanso-caption-heading");
            time_lbl.style_context().add_class("kanso-monospace");

            let del = Button::new();
            del.set_relief(gtk::ReliefStyle::None);
            del.set_can_focus(false);
            del.style_context().add_class("kanso-cal-row-del");
            let img = Image::from_icon_name(Some("window-close-symbolic"), IconSize::Menu);
            img.set_pixel_size(12);
            del.set_image(Some(&img));
            set_hand_cursor(&del);
            let z_id = iana.clone();
            let w_d = weak.clone();
            del.connect_clicked(move |_| {
                if let Some(rc) = w_d.upgrade() {
                    let mut st = rc.borrow_mut();
                    st.config.zones.retain(|z| z != &z_id);
                    let _ = st.config.save(&st.paths);
                    st.rebuild_zones_list();
                }
            });

            row.pack_start(&left, true, true, 0);
            row.pack_end(&del, false, false, 0);
            row.pack_end(&time_lbl, false, false, 2);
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
            let search_card = GtkBox::new(Orientation::Vertical, 6);
            search_card
                .style_context()
                .add_class("kanso-cal-search-card");

            let top = GtkBox::new(Orientation::Horizontal, 4);
            let entry = Entry::new();
            entry.set_width_chars(8);
            entry.set_hexpand(true);
            entry.set_placeholder_text(Some("Search city or timezone..."));
            entry.set_text(&self.zone_search_query);
            entry.style_context().add_class("kanso-cal-entry");
            entry.style_context().add_class("kanso-micro");

            let close_btn = Button::new();
            close_btn.set_relief(gtk::ReliefStyle::None);
            close_btn.set_can_focus(false);
            close_btn.style_context().add_class("kanso-cal-row-del");
            let close_img = Image::from_icon_name(Some("window-close-symbolic"), IconSize::Menu);
            close_img.set_pixel_size(12);
            close_btn.set_image(Some(&close_img));
            set_hand_cursor(&close_btn);
            {
                let w = weak.clone();
                close_btn.connect_clicked(move |_| {
                    if let Some(rc) = w.upgrade() {
                        let mut st = rc.borrow_mut();
                        st.zone_search_open = false;
                        st.zone_search_query.clear();
                        st.rebuild_zones_list();
                    }
                });
            }

            top.pack_start(&entry, true, true, 0);
            top.pack_end(&close_btn, false, false, 0);
            search_card.pack_start(&top, false, false, 0);

            let results_box = GtkBox::new(Orientation::Vertical, 2);
            populate_zone_results(
                &results_box,
                &self.zone_catalog,
                &self.zone_search_query,
                &self.config.zones,
                &weak,
            );
            search_card.pack_start(&results_box, false, false, 0);

            {
                let w = weak.clone();
                let res_ref = results_box.clone();
                entry.connect_changed(move |ent| {
                    if let Some(rc) = w.upgrade() {
                        if let Ok(mut st) = rc.try_borrow_mut() {
                            st.zone_search_query = ent.text().to_string();
                            populate_zone_results(
                                &res_ref,
                                &st.zone_catalog,
                                &st.zone_search_query,
                                &st.config.zones,
                                &w,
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
                            if !st.config.zones.contains(&iana) {
                                st.config.zones.push(iana);
                                let _ = st.config.save(&st.paths);
                            }
                            st.zone_search_open = false;
                            st.zone_search_query.clear();
                            st.rebuild_zones_list();
                        }
                    }
                });
            }

            self.zones_list_box
                .pack_start(&search_card, false, false, 2);
            self.zones_list_box.show_all();
            let ent_focus = entry.clone();
            glib::idle_add_local_once(move || {
                if ent_focus.is_mapped() {
                    ent_focus.grab_focus();
                }
            });
        } else {
            let add_btn = Button::new();
            add_btn.set_relief(gtk::ReliefStyle::None);
            add_btn.set_can_focus(false);
            add_btn.style_context().add_class("kanso-cal-add-dashed");
            add_btn.style_context().add_class("kanso-micro-strong");
            let inner = GtkBox::new(Orientation::Horizontal, 5);
            inner.set_halign(Align::Center);
            let plus = Image::from_icon_name(Some("list-add-symbolic"), IconSize::Menu);
            plus.set_pixel_size(13);
            let lbl = Label::new(Some("Add timezone"));
            inner.pack_start(&plus, false, false, 0);
            inner.pack_start(&lbl, false, false, 0);
            add_btn.add(&inner);
            set_hand_cursor(&add_btn);
            let w = weak.clone();
            add_btn.connect_clicked(move |_| {
                if let Some(rc) = w.upgrade() {
                    let mut st = rc.borrow_mut();
                    st.zone_search_open = true;
                    st.zone_search_query.clear();
                    st.rebuild_zones_list();
                }
            });
            self.zones_list_box.pack_start(&add_btn, false, false, 2);
            self.zones_list_box.show_all();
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
        IpcResponse {
            ok: true,
            visible: self.visible,
            active_panel: self.active_panel,
            timer_running: self.timer_running,
            timer_remaining_secs: self.timer_remaining_secs,
            active_plans: self.plans.total_active_count(),
            zone_count: 1 + self.config.zones.len(),
            message: None,
        }
    }
}

fn populate_zone_results(
    results_box: &GtkBox,
    catalog: &[ZoneCatalogEntry],
    query: &str,
    excluded: &[String],
    weak: &Weak<RefCell<DaemonState>>,
) {
    for child in results_box.children() {
        results_box.remove(&child);
    }
    let hits = search_zones(catalog, query, excluded, 6);
    if hits.is_empty() {
        let none = Label::new(Some("No matching cities"));
        none.set_halign(Align::Start);
        none.style_context().add_class("kanso-micro");
        none.style_context().add_class("kanso-cal-muted");
        results_box.pack_start(&none, false, false, 2);
    } else {
        for entry in hits {
            let btn = Button::new();
            btn.set_relief(gtk::ReliefStyle::None);
            btn.set_can_focus(false);
            btn.style_context().add_class("kanso-cal-zone-result");
            set_hand_cursor(&btn);

            let row = GtkBox::new(Orientation::Horizontal, 6);
            let city_lbl = Label::new(Some(&entry.city));
            city_lbl.set_halign(Align::Start);
            city_lbl.set_ellipsize(EllipsizeMode::End);
            city_lbl.style_context().add_class("kanso-micro-medium");
            row.pack_start(&city_lbl, false, false, 0);
            if !entry.region.is_empty() && entry.region != entry.city {
                let reg_lbl = Label::new(Some(&entry.region));
                reg_lbl.style_context().add_class("kanso-overline");
                reg_lbl.style_context().add_class("kanso-cal-muted");
                row.pack_start(&reg_lbl, false, false, 0);
            }

            if let Some(zc) = resolve_zone_now(&entry.iana) {
                let shift = zc.format_day_shift();
                let t = if shift.is_empty() {
                    zc.format_hm()
                } else {
                    format!("{} {shift}", zc.format_hm())
                };
                let t_lbl = Label::new(Some(&t));
                t_lbl.style_context().add_class("kanso-micro-strong");
                t_lbl.style_context().add_class("kanso-monospace");
                t_lbl.style_context().add_class("kanso-cal-accent-text");
                row.pack_end(&t_lbl, false, false, 0);
            }

            btn.add(&row);
            let iana = entry.iana.clone();
            let w = weak.clone();
            btn.connect_clicked(move |_| {
                if let Some(rc) = w.upgrade() {
                    let mut st = rc.borrow_mut();
                    if !st.config.zones.contains(&iana) {
                        st.config.zones.push(iana.clone());
                        let _ = st.config.save(&st.paths);
                    }
                    st.zone_search_open = false;
                    st.zone_search_query.clear();
                    st.rebuild_zones_list();
                }
            });
            results_box.pack_start(&btn, false, false, 0);
        }
    }
    results_box.show_all();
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

fn build_backdrop() -> Window {
    let win = Window::new(WindowType::Toplevel);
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
        layer_shell::set_layer(&win, layer_shell::Layer::Top);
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

fn draw_rail_dot(btn: &Button, cr: &Context, show: bool, alpha: f64) {
    if !show {
        return;
    }
    let w = f64::from(btn.allocated_width());
    let accent = lookup_accent_rgba(btn);
    let _ = cr.save();
    cr.arc(w - 7.0, 7.0, 2.7, 0.0, 2.0 * PI);
    cr.set_source_rgba(
        accent.red(),
        accent.green(),
        accent.blue(),
        alpha.clamp(0.25, 1.0),
    );
    let _ = cr.fill();
    let _ = cr.restore();
}

pub fn run_daemon(paths: KansoCalendarPaths, show_on_start: bool) -> ExitCode {
    if let Err(err) = gtk::init() {
        eprintln!("[FAIL] kanso-calendar-daemon: GTK init failed: {err}");
        return ExitCode::FAILURE;
    }

    let taskbar_hints = load_taskbar_hints(&paths);
    let widget_hint = load_widget_anchor_hint(&paths);
    let anchor = if widget_hint.is_some() {
        resolve_aligned_anchor_geometry(
            &taskbar_hints,
            widget_hint.as_ref(),
            COLLAPSED_WIDTH_PX,
            370,
        )
    } else {
        resolve_anchor_geometry(&taskbar_hints)
    };
    let config = CalendarConfig::load(&paths);
    let plans = PlansStore::load(&paths);
    let zone_catalog = load_zone_catalog();
    let provider = create_provider(&paths, &anchor);

    let backdrop = build_backdrop();

    let window = Window::new(WindowType::Toplevel);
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

    // ---- 1. Calendar Pane (wrapped in EventBox so wheel stepping works across the pane) ----
    let cal_event_box = EventBox::new();
    cal_event_box.set_visible_window(false);
    cal_event_box.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);
    let cal_pane = GtkBox::new(Orientation::Vertical, 0);
    cal_pane.set_size_request(CAL_PANE_WIDTH_PX, -1);
    cal_pane.style_context().add_class("kanso-cal-pane");
    cal_event_box.add(&cal_pane);

    let head_row = GtkBox::new(Orientation::Horizontal, 8);
    head_row.set_margin_bottom(10);
    let clock_box = GtkBox::new(Orientation::Horizontal, 1);
    let clock_hm_label = Label::new(Some("00:00"));
    clock_hm_label.style_context().add_class("kanso-cal-clock");
    let clock_sec_label = Label::new(Some(":00"));
    clock_sec_label.set_valign(Align::End);
    clock_sec_label
        .style_context()
        .add_class("kanso-cal-clock-sec");
    clock_box.pack_start(&clock_hm_label, false, false, 0);
    clock_box.pack_start(&clock_sec_label, false, false, 0);

    let date_sub_label = Label::new(Some(""));
    date_sub_label.set_valign(Align::Baseline);
    date_sub_label
        .style_context()
        .add_class("kanso-micro-medium");
    date_sub_label
        .style_context()
        .add_class("kanso-cal-date-sub");

    head_row.pack_start(&clock_box, false, false, 0);
    head_row.pack_end(&date_sub_label, false, false, 0);
    cal_pane.pack_start(&head_row, false, false, 0);

    // Month nav row
    let nav_row = GtkBox::new(Orientation::Horizontal, 4);
    nav_row.set_margin_bottom(7);
    let month_nav_btn = Button::new();
    month_nav_btn.set_relief(gtk::ReliefStyle::None);
    month_nav_btn.set_can_focus(false);
    month_nav_btn
        .style_context()
        .add_class("kanso-cal-month-btn");
    let month_nav_inner = GtkBox::new(Orientation::Horizontal, 4);
    let month_nav_label = Label::new(Some(""));
    month_nav_label
        .style_context()
        .add_class("kanso-body-strong");
    let month_chev = Image::from_icon_name(Some("pan-down-symbolic"), IconSize::Menu);
    month_chev.set_pixel_size(12);
    month_nav_inner.pack_start(&month_nav_label, false, false, 0);
    month_nav_inner.pack_start(&month_chev, false, false, 0);
    month_nav_btn.add(&month_nav_inner);
    set_hand_cursor(&month_nav_btn);

    let today_btn = Button::with_label("Today");
    today_btn.set_relief(gtk::ReliefStyle::None);
    today_btn.set_can_focus(false);
    today_btn.style_context().add_class("kanso-cal-ghost-pill");
    today_btn.style_context().add_class("kanso-micro-strong");
    set_hand_cursor(&today_btn);

    let prev_btn = Button::new();
    prev_btn.set_relief(gtk::ReliefStyle::None);
    prev_btn.set_can_focus(false);
    prev_btn.style_context().add_class("kanso-cal-icon-btn");
    let prev_img = Image::from_icon_name(Some("pan-start-symbolic"), IconSize::Menu);
    prev_img.set_pixel_size(14);
    prev_btn.set_image(Some(&prev_img));
    set_hand_cursor(&prev_btn);

    let next_btn = Button::new();
    next_btn.set_relief(gtk::ReliefStyle::None);
    next_btn.set_can_focus(false);
    next_btn.style_context().add_class("kanso-cal-icon-btn");
    let next_img = Image::from_icon_name(Some("pan-end-symbolic"), IconSize::Menu);
    next_img.set_pixel_size(14);
    next_btn.set_image(Some(&next_img));
    set_hand_cursor(&next_btn);

    nav_row.pack_start(&month_nav_btn, false, false, 0);
    nav_row.pack_end(&next_btn, false, false, 0);
    nav_row.pack_end(&prev_btn, false, false, 0);
    nav_row.pack_end(&today_btn, false, false, 4);
    cal_pane.pack_start(&nav_row, false, false, 0);

    let grid_container = GtkBox::new(Orientation::Vertical, 0);
    grid_container.set_size_request(-1, CAL_GRID_MIN_HEIGHT_PX);
    grid_container.set_vexpand(true);
    cal_pane.pack_start(&grid_container, true, true, 0);

    let cal_footer = GtkBox::new(Orientation::Horizontal, 6);
    cal_footer.style_context().add_class("kanso-cal-footer");
    let footer_week_label = Label::new(Some("ISO W1"));
    footer_week_label.style_context().add_class("kanso-micro");
    let footer_status_label = Label::new(Some(""));
    footer_status_label.style_context().add_class("kanso-micro");
    cal_footer.pack_start(&footer_week_label, false, false, 0);
    cal_footer.pack_end(&footer_status_label, false, false, 0);
    cal_pane.pack_end(&cal_footer, false, false, 0);

    // ---- 2. Slide-Over Menu Slot (Revealer) ----
    let menu_revealer = Revealer::new();
    menu_revealer.set_transition_duration(MENU_SLIDE_MS);
    menu_revealer.set_transition_type(RevealerTransitionType::SlideLeft);
    menu_revealer.set_reveal_child(false);

    let menu_pane = GtkBox::new(Orientation::Vertical, 0);
    menu_pane.set_size_request(MENU_PANE_WIDTH_PX, -1);
    menu_pane.style_context().add_class("kanso-cal-menu-pane");

    let menu_stack = Stack::new();
    menu_stack.set_transition_type(StackTransitionType::Crossfade);
    menu_stack.set_transition_duration(140);
    menu_stack.set_vexpand(true);
    menu_pane.pack_start(&menu_stack, true, true, 0);
    menu_revealer.add(&menu_pane);

    // ---- 2a. Plans View ----
    let plans_view = GtkBox::new(Orientation::Vertical, 0);
    let plans_head = GtkBox::new(Orientation::Horizontal, 6);
    plans_head
        .style_context()
        .add_class("kanso-cal-menu-header");
    let plans_title = Label::new(Some("Plans"));
    plans_title.style_context().add_class("kanso-body-strong");
    let plans_date_label = Label::new(Some(""));
    plans_date_label.style_context().add_class("kanso-micro");
    plans_date_label
        .style_context()
        .add_class("kanso-cal-muted");
    plans_head.pack_start(&plans_title, false, false, 0);
    plans_head.pack_end(&plans_date_label, false, false, 0);
    plans_view.pack_start(&plans_head, false, false, 0);

    let plans_scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    plans_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    plans_scroll.set_vexpand(true);
    plans_scroll.style_context().add_class("kanso-cal-scroll");
    let plans_list_box = GtkBox::new(Orientation::Vertical, 4);
    plans_scroll.add(&plans_list_box);
    plans_view.pack_start(&plans_scroll, true, true, 0);

    // Inline Time & Duration Popover (Revealer right above composer)
    let time_popover_revealer = Revealer::new();
    time_popover_revealer.set_transition_type(RevealerTransitionType::SlideUp);
    time_popover_revealer.set_transition_duration(140);
    time_popover_revealer.set_reveal_child(false);
    let time_popover_box = GtkBox::new(Orientation::Vertical, 4);
    time_popover_box
        .style_context()
        .add_class("kanso-cal-time-pop");
    time_popover_revealer.add(&time_popover_box);

    // Composer Row: [ Time Selector Pill ] [ "17:00 event or task..." ] [ + ]
    let composer_wrap = GtkBox::new(Orientation::Vertical, 0);
    composer_wrap
        .style_context()
        .add_class("kanso-cal-composer");
    composer_wrap.pack_start(&time_popover_revealer, false, false, 0);

    let composer_row = GtkBox::new(Orientation::Horizontal, 5);
    let time_pill_btn = Button::with_label("To-do");
    time_pill_btn.set_relief(gtk::ReliefStyle::None);
    time_pill_btn.set_can_focus(false);
    time_pill_btn
        .style_context()
        .add_class("kanso-cal-time-pill");
    time_pill_btn
        .style_context()
        .add_class("kanso-micro-strong");
    time_pill_btn.set_tooltip_text(Some("Toggle To-do / Scheduled time & duration"));
    set_hand_cursor(&time_pill_btn);

    let plans_entry = Entry::new();
    plans_entry.set_width_chars(8);
    plans_entry.set_hexpand(true);
    plans_entry.set_placeholder_text(Some("17:00 event or task..."));
    plans_entry.style_context().add_class("kanso-cal-entry");
    plans_entry.style_context().add_class("kanso-micro");

    let plans_add_btn = Button::with_label("+");
    plans_add_btn.set_relief(gtk::ReliefStyle::None);
    plans_add_btn.set_can_focus(false);
    plans_add_btn
        .style_context()
        .add_class("kanso-cal-ghost-pill");
    plans_add_btn
        .style_context()
        .add_class("kanso-caption-strong");
    set_hand_cursor(&plans_add_btn);

    composer_row.pack_start(&time_pill_btn, false, false, 0);
    composer_row.pack_start(&plans_entry, true, true, 0);
    composer_row.pack_end(&plans_add_btn, false, false, 0);
    composer_wrap.pack_start(&composer_row, false, false, 0);
    plans_view.pack_end(&composer_wrap, false, false, 0);

    menu_stack.add_named(&plans_view, "plans");

    // ---- 2b. Timer View (Ring + Inline One-Column H/M/S Preset Editor) ----
    let timer_view = GtkBox::new(Orientation::Vertical, 0);
    let timer_head = GtkBox::new(Orientation::Horizontal, 6);
    timer_head
        .style_context()
        .add_class("kanso-cal-menu-header");
    let timer_header_title = Label::new(Some("Timer"));
    timer_header_title
        .style_context()
        .add_class("kanso-body-strong");
    let timer_header_status = Label::new(Some("Ready"));
    timer_header_status.style_context().add_class("kanso-micro");
    timer_header_status
        .style_context()
        .add_class("kanso-cal-muted");

    let timer_gear_btn = Button::new();
    timer_gear_btn.set_relief(gtk::ReliefStyle::None);
    timer_gear_btn.set_can_focus(false);
    timer_gear_btn
        .style_context()
        .add_class("kanso-cal-icon-btn");
    timer_gear_btn.set_tooltip_text(Some("Edit timer presets"));
    let gear_img = Image::from_icon_name(Some("preferences-system-symbolic"), IconSize::Menu);
    gear_img.set_pixel_size(14);
    timer_gear_btn.set_image(Some(&gear_img));
    set_hand_cursor(&timer_gear_btn);

    timer_head.pack_start(&timer_header_title, false, false, 0);
    timer_head.pack_end(&timer_gear_btn, false, false, 0);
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
    timer_ring_area.set_size_request(132, 132);
    timer_ring_area.set_halign(Align::Center);
    timer_ring_page.pack_start(&timer_ring_area, false, false, 0);

    let timer_presets_flow = FlowBox::new();
    timer_presets_flow.set_selection_mode(SelectionMode::None);
    timer_presets_flow.set_halign(Align::Center);
    timer_presets_flow.set_column_spacing(5);
    timer_presets_flow.set_row_spacing(5);
    timer_presets_flow.set_max_children_per_line(4);
    timer_ring_page.pack_start(&timer_presets_flow, false, false, 0);

    let timer_actions = GtkBox::new(Orientation::Horizontal, 8);
    timer_actions.set_halign(Align::Center);
    let timer_start_btn = Button::with_label("Start");
    timer_start_btn.set_relief(gtk::ReliefStyle::None);
    timer_start_btn.set_can_focus(false);
    timer_start_btn
        .style_context()
        .add_class("kanso-cal-accent-pill");
    timer_start_btn
        .style_context()
        .add_class("kanso-micro-heading");
    set_hand_cursor(&timer_start_btn);

    let timer_reset_btn = Button::with_label("Reset");
    timer_reset_btn.set_relief(gtk::ReliefStyle::None);
    timer_reset_btn.set_can_focus(false);
    timer_reset_btn
        .style_context()
        .add_class("kanso-cal-ghost-pill");
    timer_reset_btn
        .style_context()
        .add_class("kanso-micro-strong");
    set_hand_cursor(&timer_reset_btn);

    timer_actions.pack_start(&timer_start_btn, false, false, 0);
    timer_actions.pack_start(&timer_reset_btn, false, false, 0);
    timer_ring_page.pack_start(&timer_actions, false, false, 0);

    // Timer Preset Editor subpage (One-column H/M/S list + bottom "+ Add preset")
    let timer_edit_page = GtkBox::new(Orientation::Vertical, 6);
    let timer_edit_scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    timer_edit_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    timer_edit_scroll.set_vexpand(true);
    timer_edit_scroll
        .style_context()
        .add_class("kanso-cal-scroll");
    let timer_edit_list = GtkBox::new(Orientation::Vertical, 5);
    timer_edit_scroll.add(&timer_edit_list);
    timer_edit_page.pack_start(&timer_edit_scroll, true, true, 0);

    let timer_add_preset_btn = Button::new();
    timer_add_preset_btn.set_relief(gtk::ReliefStyle::None);
    timer_add_preset_btn.set_can_focus(false);
    timer_add_preset_btn
        .style_context()
        .add_class("kanso-cal-add-dashed");
    timer_add_preset_btn
        .style_context()
        .add_class("kanso-micro-strong");
    let add_p_inner = GtkBox::new(Orientation::Horizontal, 5);
    add_p_inner.set_halign(Align::Center);
    let add_p_img = Image::from_icon_name(Some("list-add-symbolic"), IconSize::Menu);
    add_p_img.set_pixel_size(13);
    add_p_inner.pack_start(&add_p_img, false, false, 0);
    add_p_inner.pack_start(&Label::new(Some("Add preset")), false, false, 0);
    timer_add_preset_btn.add(&add_p_inner);
    set_hand_cursor(&timer_add_preset_btn);
    timer_edit_page.pack_start(&timer_add_preset_btn, false, false, 0);

    let timer_edit_foot = GtkBox::new(Orientation::Horizontal, 6);
    timer_edit_foot.set_margin_top(4);
    let timer_defaults_btn = Button::with_label("Defaults");
    timer_defaults_btn.set_relief(gtk::ReliefStyle::None);
    timer_defaults_btn
        .style_context()
        .add_class("kanso-cal-ghost-pill");
    timer_defaults_btn
        .style_context()
        .add_class("kanso-micro-strong");
    set_hand_cursor(&timer_defaults_btn);

    let timer_done_btn = Button::with_label("Done");
    timer_done_btn.set_relief(gtk::ReliefStyle::None);
    timer_done_btn
        .style_context()
        .add_class("kanso-cal-accent-pill");
    timer_done_btn
        .style_context()
        .add_class("kanso-micro-heading");
    set_hand_cursor(&timer_done_btn);

    timer_edit_foot.pack_start(&timer_defaults_btn, false, false, 0);
    timer_edit_foot.pack_end(&timer_done_btn, false, false, 0);
    timer_edit_page.pack_end(&timer_edit_foot, false, false, 0);

    timer_stack.add_named(&timer_ring_page, "ring");
    timer_stack.add_named(&timer_edit_page, "edit");
    timer_view.pack_start(&timer_stack, true, true, 0);

    menu_stack.add_named(&timer_view, "timer");

    // ---- 2c. Zones View (List + bottom "+ Add timezone" with search, no scrubber) ----
    let zones_view = GtkBox::new(Orientation::Vertical, 0);
    let zones_head = GtkBox::new(Orientation::Horizontal, 6);
    zones_head
        .style_context()
        .add_class("kanso-cal-menu-header");
    let zones_title = Label::new(Some("Zones"));
    zones_title.style_context().add_class("kanso-body-strong");
    let zones_count_label = Label::new(Some(""));
    zones_count_label.style_context().add_class("kanso-micro");
    zones_count_label
        .style_context()
        .add_class("kanso-cal-muted");
    zones_head.pack_start(&zones_title, false, false, 0);
    zones_head.pack_end(&zones_count_label, false, false, 0);
    zones_view.pack_start(&zones_head, false, false, 0);

    let zones_scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    zones_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    zones_scroll.set_vexpand(true);
    zones_scroll.style_context().add_class("kanso-cal-scroll");
    let zones_list_box = GtkBox::new(Orientation::Vertical, 5);
    zones_scroll.add(&zones_list_box);
    zones_view.pack_start(&zones_scroll, true, true, 0);

    menu_stack.add_named(&zones_view, "zones");

    // ---- 3. Integrated Transparent-BG Right Icon Rail ----
    let icon_rail = GtkBox::new(Orientation::Vertical, 6);
    icon_rail.set_size_request(RAIL_WIDTH_PX, -1);
    icon_rail.style_context().add_class("kanso-cal-rail");

    let make_rail_btn = |icon_name: &str, tooltip: &str| {
        let btn = Button::new();
        btn.set_relief(gtk::ReliefStyle::None);
        btn.set_can_focus(false);
        btn.set_tooltip_text(Some(tooltip));
        btn.style_context().add_class("kanso-cal-rail-btn");
        let img = Image::from_icon_name(Some(icon_name), IconSize::Menu);
        img.set_pixel_size(16);
        btn.set_image(Some(&img));
        set_hand_cursor(&btn);
        btn
    };

    let rail_plans_btn = make_rail_btn("x-office-calendar-symbolic", "Plans");
    let rail_timer_btn = make_rail_btn("alarm-symbolic", "Timer");
    let rail_zones_btn = make_rail_btn("preferences-desktop-locale-symbolic", "Zones");

    icon_rail.pack_start(&rail_plans_btn, false, false, 0);
    icon_rail.pack_start(&rail_timer_btn, false, false, 0);
    icon_rail.pack_start(&rail_zones_btn, false, false, 0);

    frame.pack_start(&cal_event_box, false, false, 0);
    frame.pack_start(&menu_revealer, false, false, 0);
    frame.pack_start(&icon_rail, false, false, 0);

    // Show internal hierarchy once at startup and protect conditionally hidden widgets so
    // `window.show()` never flashes or un-hides them on subsequent opens.
    overlay.show_all();
    clock_sec_label.set_no_show_all(true);
    today_btn.set_no_show_all(true);
    timer_header_status.set_no_show_all(true);

    let now = LocalDateTime::now();
    let initial_timer_secs = config
        .timer_presets
        .iter()
        .map(|p| p.total_seconds())
        .find(|&s| s > 0)
        .unwrap_or(1500);

    let state = Rc::new(RefCell::new(DaemonState {
        paths: paths.clone(),
        taskbar_hints,
        anchor,
        widget_hint,
        config,
        plans,
        zone_catalog,
        locale_names: CalendarLocaleNames::from_env(),
        provider,
        backdrop: backdrop.clone(),
        window: window.clone(),
        frame,
        bevel_overlay,
        extrude_anim,
        self_weak: Weak::new(),
        cal_event_box: cal_event_box.clone(),
        menu_revealer: menu_revealer.clone(),
        menu_pane,
        menu_stack,
        icon_rail,
        rail_plans_btn: rail_plans_btn.clone(),
        rail_timer_btn: rail_timer_btn.clone(),
        rail_zones_btn: rail_zones_btn.clone(),
        active_panel: None,
        last_panel: RailPanel::Plans,
        today: now.date,
        view_year: now.date.year,
        view_month: now.date.month,
        selected_date: now.date,
        zoom: CalendarZoom::Days,
        cal_scroll_accum: 0.0,
        clock_hm_label,
        clock_sec_label,
        date_sub_label,
        month_nav_label,
        today_btn: today_btn.clone(),
        grid_container,
        footer_week_label,
        footer_status_label,
        plans_date_label,
        plans_list_box,
        plans_entry: plans_entry.clone(),
        time_pill_btn: time_pill_btn.clone(),
        time_popover_revealer: time_popover_revealer.clone(),
        time_popover_box,
        composer_mode: ComposerMode::Todo,
        composer_mode_manual: false,
        composer_hour: 17,
        composer_minute: 0,
        composer_duration_min: 0,
        last_caught_token: None,
        time_popover_open: false,
        suppress_entry_signal: false,
        timer_header_title,
        timer_header_status,
        timer_gear_btn: timer_gear_btn.clone(),
        timer_stack,
        timer_ring_area: timer_ring_area.clone(),
        timer_presets_flow,
        timer_start_btn: timer_start_btn.clone(),
        timer_edit_scroll: timer_edit_scroll.clone(),
        timer_edit_list: timer_edit_list.clone(),
        timer_editing: false,
        timer_total_secs: initial_timer_secs,
        timer_remaining_secs: initial_timer_secs,
        timer_running: false,
        timer_deadline: None,
        timer_tick_source: None,
        timer_pulse_phase: 0.0,
        zones_count_label,
        zones_list_box,
        zone_search_open: false,
        zone_search_query: String::new(),
        last_zones_minute: None,
        visible: false,
        last_output: None,
        last_published_state: None,
        last_backdrop_input_shape: None,
        reload_timer: None,
        _monitors: Vec::new(),
    }));
    state.borrow_mut().self_weak = Rc::downgrade(&state);

    // Initial render of internal views
    {
        let mut st = state.borrow_mut();
        st.apply_rail_orientation();
        st.refresh_clock_labels();
        st.rebuild_calendar_grid();
        st.rebuild_plans_list();
        st.sync_time_pill_label();
        st.rebuild_time_popover();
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

    // Escape key dismisses active sub-editor first, then hides the flyout
    {
        let st = Rc::clone(&state);
        window.connect_key_press_event(move |_, ev| {
            if ev.keyval() == gtk::gdk::keys::constants::Escape {
                let mut s = st.borrow_mut();
                if s.time_popover_open {
                    s.time_popover_open = false;
                    s.time_popover_revealer.set_reveal_child(false);
                } else if s.zone_search_open {
                    s.zone_search_open = false;
                    s.zone_search_query.clear();
                    s.rebuild_zones_list();
                } else if s.timer_editing {
                    s.timer_editing = false;
                    s.config.prune_empty_timer_presets();
                    let _ = s.config.save(&s.paths);
                    s.rebuild_timer_presets_ui();
                } else {
                    s.hide();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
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
                    s.update_backdrop_input_region(false);
                }
            } else {
                let st_idle = Rc::clone(&st);
                glib::idle_add_local_once(move || {
                    if let Ok(mut s) = st_idle.try_borrow_mut() {
                        if s.visible {
                            s.apply_anchor_for_size(sz.0, sz.1, false);
                            s.publish_extruded_state(true, Some(sz));
                            s.update_backdrop_input_region(false);
                        }
                    }
                });
            }
        });
    }

    {
        let st = Rc::clone(&state);
        backdrop.connect_size_allocate(move |_, _| {
            if let Ok(mut s) = st.try_borrow_mut() {
                s.update_backdrop_input_region(false);
            } else {
                let st_idle = Rc::clone(&st);
                glib::idle_add_local_once(move || {
                    if let Ok(mut s) = st_idle.try_borrow_mut() {
                        s.update_backdrop_input_region(false);
                    }
                });
            }
        });
    }

    // Mouse-wheel & smooth trackpad stepping across Days / Months / Years
    {
        let st = Rc::clone(&state);
        cal_event_box.connect_scroll_event(move |_, ev| {
            let mut s = st.borrow_mut();
            let delta = match ev.direction() {
                ScrollDirection::Up => {
                    s.cal_scroll_accum = 0.0;
                    -1
                }
                ScrollDirection::Down => {
                    s.cal_scroll_accum = 0.0;
                    1
                }
                ScrollDirection::Smooth => {
                    let (_, dy) = ev.scroll_deltas().unwrap_or((0.0, 0.0));
                    if dy.abs() < 1e-4 {
                        0
                    } else {
                        if (dy > 0.0 && s.cal_scroll_accum < 0.0)
                            || (dy < 0.0 && s.cal_scroll_accum > 0.0)
                        {
                            s.cal_scroll_accum = 0.0;
                        }
                        s.cal_scroll_accum += dy;
                        if s.cal_scroll_accum <= -1.0 {
                            s.cal_scroll_accum = 0.0;
                            -1
                        } else if s.cal_scroll_accum >= 1.0 {
                            s.cal_scroll_accum = 0.0;
                            1
                        } else {
                            0
                        }
                    }
                }
                _ => 0,
            };
            if delta != 0 {
                match s.zoom {
                    CalendarZoom::Days => {
                        let (ny, nm) = step_month(s.view_year, s.view_month, delta);
                        s.view_year = ny;
                        s.view_month = nm;
                    }
                    CalendarZoom::Months => s.view_year += delta,
                    CalendarZoom::Years => s.view_year += delta * 12,
                }
                s.rebuild_calendar_grid();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }

    // Calendar navigation buttons
    {
        let st = Rc::clone(&state);
        month_nav_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.zoom = match s.zoom {
                CalendarZoom::Days => CalendarZoom::Months,
                CalendarZoom::Months => CalendarZoom::Years,
                CalendarZoom::Years => CalendarZoom::Days,
            };
            s.rebuild_calendar_grid();
        });
    }
    {
        let st = Rc::clone(&state);
        today_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            let now = LocalDateTime::now();
            s.today = now.date;
            s.view_year = now.date.year;
            s.view_month = now.date.month;
            s.selected_date = now.date;
            s.zoom = CalendarZoom::Days;
            s.rebuild_calendar_grid();
            s.rebuild_plans_list();
        });
    }
    {
        let st = Rc::clone(&state);
        prev_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            match s.zoom {
                CalendarZoom::Days => {
                    let (ny, nm) = step_month(s.view_year, s.view_month, -1);
                    s.view_year = ny;
                    s.view_month = nm;
                }
                CalendarZoom::Months => s.view_year -= 1,
                CalendarZoom::Years => s.view_year -= 12,
            }
            s.rebuild_calendar_grid();
        });
    }
    {
        let st = Rc::clone(&state);
        next_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            match s.zoom {
                CalendarZoom::Days => {
                    let (ny, nm) = step_month(s.view_year, s.view_month, 1);
                    s.view_year = ny;
                    s.view_month = nm;
                }
                CalendarZoom::Months => s.view_year += 1,
                CalendarZoom::Years => s.view_year += 12,
            }
            s.rebuild_calendar_grid();
        });
    }

    // Right rail icon toggle buttons + subtle status dots
    for (btn, panel) in [
        (&rail_plans_btn, RailPanel::Plans),
        (&rail_timer_btn, RailPanel::Timer),
        (&rail_zones_btn, RailPanel::Zones),
    ] {
        let st = Rc::clone(&state);
        btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            let next = if s.active_panel == Some(panel) {
                None
            } else {
                Some(panel)
            };
            s.set_active_panel(next);
        });
    }
    // Draw rail status dots AFTER GTK's default button draw so they render cleanly above
    // hover and `.active` backgrounds (pulsing smoothly on Timer while running).
    {
        let st = Rc::clone(&state);
        rail_plans_btn.connect_local("draw", true, move |values| {
            if let (Some(btn), Some(cr)) = (
                values.first().and_then(|v| v.get::<Button>().ok()),
                values.get(1).and_then(|v| v.get::<Context>().ok()),
            ) {
                if let Ok(s) = st.try_borrow() {
                    let show_dot = s.active_panel != Some(RailPanel::Plans)
                        && s.plans.active_count_for(s.today) > 0;
                    draw_rail_dot(&btn, &cr, show_dot, 0.95);
                }
            }
            Some(false.to_value())
        });
    }
    {
        let st = Rc::clone(&state);
        rail_timer_btn.connect_local("draw", true, move |values| {
            if let (Some(btn), Some(cr)) = (
                values.first().and_then(|v| v.get::<Button>().ok()),
                values.get(1).and_then(|v| v.get::<Context>().ok()),
            ) {
                if let Ok(s) = st.try_borrow() {
                    let pulse = 0.65 + 0.35 * s.timer_pulse_phase.sin();
                    draw_rail_dot(&btn, &cr, s.timer_running, pulse);
                }
            }
            Some(false.to_value())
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
        time_pill_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.time_popover_open = !s.time_popover_open;
            if s.time_popover_open {
                s.rebuild_time_popover();
            }
            s.time_popover_revealer
                .set_reveal_child(s.time_popover_open);
        });
    }

    // Timer Cairo progress ring draw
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

            // Progress arc
            let frac = if s.timer_total_secs > 0 {
                f64::from(s.timer_remaining_secs) / f64::from(s.timer_total_secs)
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

            // Centered monospace digits rendered via Pango (inherits Kanso fontconfig & theme fg)
            let digits = format_countdown(s.timer_remaining_secs);
            let layout = area.create_pango_layout(Some(&digits));
            let mut desc = FontDescription::from_string("JetBrains Mono Nerd Font, monospace");
            let px_size = if digits.len() > 5 { 19.0 } else { 24.0 };
            desc.set_absolute_size(px_size * f64::from(PANGO_SCALE));
            layout.set_font_description(Some(&desc));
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
            } else {
                s.start_timer_tick();
            }
            s.rebuild_timer_presets_ui();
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
            s.rebuild_timer_presets_ui();
            s.timer_ring_area.queue_draw();
            s.sync_rail_buttons();
        });
    }
    {
        let st = Rc::clone(&state);
        timer_gear_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.timer_editing = !s.timer_editing;
            if !s.timer_editing {
                s.config.prune_empty_timer_presets();
                let _ = s.config.save(&s.paths);
            }
            s.rebuild_timer_presets_ui();
        });
    }
    {
        let st = Rc::clone(&state);
        timer_done_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.timer_editing = false;
            s.config.prune_empty_timer_presets();
            let _ = s.config.save(&s.paths);
            s.rebuild_timer_presets_ui();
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
                // Focus the minutes field of the newly appended preset row.
                if let Some(last_row) = list
                    .children()
                    .into_iter()
                    .last()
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
            let _ = s.config.save(&s.paths);
            s.rebuild_timer_presets_ui();
        });
    }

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

    // Watch Kanso theme, GTK3 settings & sfwbar config directories for zero-restart reload
    attach_file_monitors(&state);

    // Event-driven Unix IPC socket listener
    if let Err(err) = attach_ipc_listener(&state, &paths) {
        eprintln!("[FAIL] kanso-calendar-daemon: IPC bind failed: {err}");
        return ExitCode::FAILURE;
    }

    if show_on_start {
        state.borrow_mut().show(None, None);
    }

    gtk::main();

    // Clean up socket and extruded state on clean exit
    let _ = fs::remove_file(paths.socket_path());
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
                            | "sfwbar.config"
                            | "settings.ini"
                            | "gtk.css"
                    )
                };
                if !is_interesting(file) && !other_file.is_some_and(is_interesting) {
                    return;
                }
                if let Some(st) = st_weak.upgrade() {
                    if let Ok(mut s) = st.try_borrow_mut() {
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
    state.borrow_mut()._monitors = monitors;
}

fn attach_ipc_listener(
    state: &Rc<RefCell<DaemonState>>,
    paths: &KansoCalendarPaths,
) -> std::io::Result<()> {
    let sock_path = paths.socket_path();
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)?;
    }
    if sock_path.exists() {
        let _ = fs::remove_file(&sock_path);
    }
    let listener = UnixListener::bind(&sock_path)?;
    listener.set_nonblocking(true)?;
    let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));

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

    Ok(())
}
