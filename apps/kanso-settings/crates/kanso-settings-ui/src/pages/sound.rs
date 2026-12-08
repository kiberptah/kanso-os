use crate::pages::{
    add_card_separator, bind_setting_label_highlight, disable_scroll_wheel, make_card,
    make_page_scaffold_with_undo, make_setting_row, BuiltPage, DropdownButton, EditableSlider,
    NumericValueField, PageUndoHandle, UndoFooter,
};
use crate::window::navigate_to_page;
use gtk::cairo;
use gtk::gdk::RGBA;
use gtk::glib::{self, SourceId};
use gtk::pango::EllipsizeMode;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DrawingArea, FlowBox, IconSize, Image, Label, Orientation, Scale,
    SelectionMode, StateFlags, Switch, ToggleButton, Widget,
};
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::sound::{
    apply_sound_preferences, card_device_icon, format_balance, format_bus_badge, format_db,
    format_latency_ms, format_sample_spec_pretty, input_volume_icon, load_sound_preferences,
    output_volume_icon, sink_device_icon, source_device_icon, AudioCard, AudioSink, AudioSource,
    AudioStream, LiveSoundClient, MicTestState, PortDirection, SoundMeters, SoundPreferences,
    SoundSnapshot, MAX_LATENCY_OFFSET_MS, MIN_LATENCY_OFFSET_MS, STANDARD_MAX_VOLUME_PERCENT,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::f64::consts::PI;
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

const METER_TICK_MS: u64 = 33;
const ECHO_SUPPRESS_MS: u64 = 240;
const PEAK_HOLD_MS: u64 = 480;
const SWEEP_STEP_MS: u64 = 740;

/* ── Smooth Ballistic Cairo VU Meter ──────────────────────────────────────── */

#[derive(Clone)]
struct MeterBallistics {
    level: f64,
    peak_hold: f64,
    peak_hold_at: Instant,
    muted: bool,
    warn_clip: bool,
}

impl MeterBallistics {
    fn new(warn_clip: bool) -> Self {
        Self {
            level: 0.0,
            peak_hold: 0.0,
            peak_hold_at: Instant::now(),
            muted: false,
            warn_clip,
        }
    }

    /// Advances smooth visual ballistics toward `target` (0.0..=1.0). Returns true if redraw needed.
    fn step(&mut self, target: f64, muted: bool) -> bool {
        let prev_level = self.level;
        let prev_hold = self.peak_hold;
        let prev_muted = self.muted;
        self.muted = muted;

        let clamped = if muted { 0.0 } else { target.clamp(0.0, 1.0) };

        if clamped >= self.level {
            // Fast attack for responsive visual feedback
            self.level = self.level * 0.35 + clamped * 0.65;
        } else {
            // Smooth decay
            self.level *= 0.84;
            if self.level < 0.004 {
                self.level = 0.0;
            }
        }

        let now = Instant::now();
        if self.level >= self.peak_hold {
            self.peak_hold = self.level;
            self.peak_hold_at = now;
        } else if now.duration_since(self.peak_hold_at) > Duration::from_millis(PEAK_HOLD_MS) {
            self.peak_hold = (self.peak_hold - 0.025).max(self.level);
            if self.peak_hold < 0.004 {
                self.peak_hold = 0.0;
            }
        }

        (self.level - prev_level).abs() > 0.002
            || (self.peak_hold - prev_hold).abs() > 0.002
            || self.muted != prev_muted
    }
}

#[derive(Clone)]
struct LevelMeterWidget {
    area: DrawingArea,
    state: Rc<RefCell<MeterBallistics>>,
}

impl LevelMeterWidget {
    fn new(height_px: i32, warn_clip: bool) -> Self {
        let area = DrawingArea::new();
        area.set_hexpand(true);
        area.set_size_request(80, height_px);
        area.style_context().add_class("kanso-sound-meter");

        let state = Rc::new(RefCell::new(MeterBallistics::new(warn_clip)));
        {
            let state = Rc::clone(&state);
            area.connect_draw(move |widget, cr| {
                let alloc = widget.allocation();
                let w = alloc.width() as f64;
                let h = alloc.height() as f64;
                if w <= 2.0 || h <= 1.0 {
                    return glib::Propagation::Proceed;
                }

                let ctx = widget.style_context();
                let accent = lookup_rgba(&ctx, "kanso_accent", RGBA::new(0.45, 0.56, 0.96, 1.0));
                let urgent = lookup_rgba(&ctx, "kanso_urgent", RGBA::new(0.92, 0.38, 0.38, 1.0));
                let track = lookup_rgba(&ctx, "kanso_hover", RGBA::new(0.5, 0.5, 0.5, 0.16));
                let border = lookup_rgba(&ctx, "kanso_border", RGBA::new(0.5, 0.5, 0.5, 0.28));
                let fg_muted = lookup_rgba(&ctx, "kanso_fg_muted", RGBA::new(0.6, 0.6, 0.6, 0.5));

                let st = state.borrow();
                let radius = (h * 0.5).min(5.0);

                // Background rounded track
                rounded_rect_path(cr, 0.5, 0.5, (w - 1.0).max(1.0), (h - 1.0).max(1.0), radius);
                cr.set_source_rgba(
                    track.red(),
                    track.green(),
                    track.blue(),
                    track.alpha().max(0.18),
                );
                let _ = cr.fill_preserve();
                cr.set_line_width(1.0);
                cr.set_source_rgba(
                    border.red(),
                    border.green(),
                    border.blue(),
                    border.alpha() * 0.75,
                );
                let _ = cr.stroke();

                let inner_w = (w - 2.0).max(0.0);
                let inner_h = (h - 2.0).max(1.0);

                // Clip inside track for crisp pill fill
                let _ = cr.save();
                rounded_rect_path(cr, 1.0, 1.0, inner_w, inner_h, (radius - 0.5).max(1.0));
                cr.clip();

                // Subtle tick notches at 25%, 50%, 75% on tall meters
                if h >= 8.0 {
                    cr.set_line_width(1.0);
                    cr.set_source_rgba(
                        border.red(),
                        border.green(),
                        border.blue(),
                        border.alpha() * 0.55,
                    );
                    for frac in [0.25, 0.50, 0.75] {
                        let tx = (1.0 + inner_w * frac).round() + 0.5;
                        cr.move_to(tx, 1.0);
                        cr.line_to(tx, 1.0 + inner_h);
                        let _ = cr.stroke();
                    }
                }

                // Active fill bar
                let fill_w = (inner_w * st.level).clamp(0.0, inner_w);
                if fill_w > 0.5 {
                    let is_clip = st.warn_clip && st.level > 0.90;
                    let fill_col = if st.muted {
                        fg_muted
                    } else if is_clip {
                        urgent
                    } else {
                        accent
                    };
                    let grad = cairo::LinearGradient::new(1.0, 0.0, 1.0 + inner_w, 0.0);
                    grad.add_color_stop_rgba(
                        0.0,
                        fill_col.red(),
                        fill_col.green(),
                        fill_col.blue(),
                        0.72,
                    );
                    grad.add_color_stop_rgba(
                        0.85,
                        fill_col.red(),
                        fill_col.green(),
                        fill_col.blue(),
                        0.96,
                    );
                    if st.warn_clip && !st.muted {
                        grad.add_color_stop_rgba(
                            1.0,
                            urgent.red(),
                            urgent.green(),
                            urgent.blue(),
                            0.98,
                        );
                    }
                    let _ = cr.set_source(&grad);
                    cr.rectangle(1.0, 1.0, fill_w, inner_h);
                    let _ = cr.fill();
                }

                // Peak-hold marker needle
                if st.peak_hold > 0.02 && !st.muted && h >= 7.0 {
                    let px = (1.0 + inner_w * st.peak_hold).clamp(2.0, inner_w - 1.0);
                    let hold_col = if st.warn_clip && st.peak_hold > 0.90 {
                        urgent
                    } else {
                        accent
                    };
                    cr.set_source_rgba(hold_col.red(), hold_col.green(), hold_col.blue(), 0.95);
                    cr.rectangle(px - 1.0, 1.0, 2.0, inner_h);
                    let _ = cr.fill();
                }

                let _ = cr.restore();
                glib::Propagation::Proceed
            });
        }

        Self { area, state }
    }

    fn update(&self, target: f64, muted: bool) {
        if self.state.borrow_mut().step(target, muted) {
            self.area.queue_draw();
        }
    }
}

fn lookup_rgba(ctx: &gtk::StyleContext, name: &str, fallback: RGBA) -> RGBA {
    ctx.lookup_color(name).unwrap_or(fallback)
}

fn rounded_rect_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI * 0.5);
    cr.arc(x + r, y + h - r, r, PI * 0.5, PI);
    cr.arc(x + r, y + r, r, PI, PI * 1.5);
    cr.close_path();
}

/// Draws a subtle reference tick mark on a horizontal `Scale` (used for 100% boost ceiling
/// and 0.0 Center balance mark).
fn attach_scale_tick(scale: &Scale, tick_value: Rc<Cell<Option<f64>>>) {
    scale.connect_draw(move |sc, cr| {
        let Some(mark) = tick_value.get() else {
            return glib::Propagation::Proceed;
        };
        let adj = sc.adjustment();
        let min = adj.lower();
        let max = adj.upper();
        if max <= min || mark <= min || mark >= max {
            return glib::Propagation::Proceed;
        }
        let rr = sc.range_rect();
        if rr.width() <= 4 {
            return glib::Propagation::Proceed;
        }
        let frac = ((mark - min) / (max - min)).clamp(0.0, 1.0);
        let x = (rr.x() as f64 + rr.width() as f64 * frac).round() + 0.5;
        let alloc = sc.allocation();
        let cy = rr.y() as f64 + rr.height() as f64 * 0.5;
        let half_h = (alloc.height() as f64 * 0.5 - 4.0).clamp(7.0, 11.0);
        let fg = sc.style_context().color(StateFlags::NORMAL);
        let alpha = if sc.is_sensitive() { 0.38 } else { 0.16 };

        let _ = cr.save();
        cr.set_line_width(1.0);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_source_rgba(fg.red(), fg.green(), fg.blue(), alpha);
        cr.move_to(x, (cy - half_h).round());
        cr.line_to(x, (cy + half_h).round());
        let _ = cr.stroke();
        let _ = cr.restore();
        glib::Propagation::Proceed
    });
}

/* ── Undo State ───────────────────────────────────────────────────────────── */

#[derive(Debug, Clone, PartialEq)]
struct SoundUndoState {
    prefs: SoundPreferences,
    default_sink: String,
    default_source: String,
    sink_states: BTreeMap<u32, (u32, bool, i32)>,
    source_states: BTreeMap<u32, (u32, bool, i32)>,
    card_profiles: BTreeMap<u32, String>,
}

impl SoundUndoState {
    fn from_live(prefs: &SoundPreferences, snap: &SoundSnapshot) -> Self {
        let mut sink_states = BTreeMap::new();
        for s in &snap.sinks {
            sink_states.insert(
                s.index,
                (
                    s.volume_percent,
                    s.muted,
                    (s.balance * 100.0).round() as i32,
                ),
            );
        }
        let mut source_states = BTreeMap::new();
        for s in &snap.sources {
            source_states.insert(
                s.index,
                (
                    s.volume_percent,
                    s.muted,
                    (s.balance * 100.0).round() as i32,
                ),
            );
        }
        let mut card_profiles = BTreeMap::new();
        for c in &snap.cards {
            if let Some(p) = c.active_profile.as_ref() {
                card_profiles.insert(c.index, p.clone());
            }
        }
        Self {
            prefs: prefs.clone(),
            default_sink: snap.server.default_sink_name.clone(),
            default_source: snap.server.default_source_name.clone(),
            sink_states,
            source_states,
            card_profiles,
        }
    }
}

/* ── Persistent Per-App Mixer Row Widgets (Zero Grab Loss During Drag) ────── */

struct StreamRowWidgets {
    root: GtkBox,
    name_lbl: Label,
    sub_lbl: Label,
    paused_badge: Label,
    route_dd: DropdownButton,
    route_target_ids: Rc<RefCell<Vec<u32>>>,
    mute_btn: Button,
    mute_icon: Image,
    scale: Scale,
    pct_lbl: Label,
    meter: Option<LevelMeterWidget>,
    dragging: Rc<Cell<bool>>,
    last_write: Rc<Cell<Option<Instant>>>,
    programmatic: Rc<Cell<bool>>,
    muted_cell: Rc<Cell<bool>>,
    device_sig: String,
}

type ChannelSliderRow = (Scale, Label, Rc<Cell<bool>>, Rc<Cell<Option<Instant>>>);

/* ── Page Shared Model & Widget Handles ───────────────────────────────────── */

struct SoundPageState {
    paths: KansoPaths,
    prefs: SoundPreferences,
    snapshot: SoundSnapshot,
    client: Option<Rc<LiveSoundClient>>,
    footer: UndoFooter,
    history: UndoStack<SoundUndoState>,
    history_initialized: bool,
    suppress_ui: Rc<Cell<bool>>,
    visible: bool,

    /* Echo-suppression guards for primary output & input sliders */
    out_dragging: Rc<Cell<bool>>,
    out_last_write: Rc<Cell<Option<Instant>>>,
    out_bal_dragging: Rc<Cell<bool>>,
    out_bal_last_write: Rc<Cell<Option<Instant>>>,
    in_dragging: Rc<Cell<bool>>,
    in_last_write: Rc<Cell<Option<Instant>>>,
    in_bal_dragging: Rc<Cell<bool>>,
    in_bal_last_write: Rc<Cell<Option<Instant>>>,

    /* Active channel test sweep timer */
    sweep_timer: Option<SourceId>,
    sweep_queue: Vec<(String, i32)>,
    meter_timer: Option<SourceId>,

    /* Top disconnected notice */
    disconnected_box: GtkBox,

    /* Output card widgets */
    out_state_badge: Label,
    out_db_lbl: Label,
    out_meter: LevelMeterWidget,
    out_devices_box: GtkBox,
    out_devices_sig: String,
    out_controls_box: GtkBox,
    out_mute_btn: Button,
    out_mute_icon: Image,
    out_scale: Scale,
    out_scale_tick: Rc<Cell<Option<f64>>>,
    out_vol_field: NumericValueField,
    out_port_row: GtkBox,
    out_port_dd: DropdownButton,
    out_port_names: Rc<RefCell<Vec<String>>>,
    out_port_sig: String,
    out_bal_row: GtkBox,
    out_bal_scale: Scale,
    out_bal_lbl: Label,
    out_channels_toggle_row: GtkBox,
    out_channels_toggle: ToggleButton,
    out_channels_box: GtkBox,
    out_channels_sig: String,
    out_channel_sliders: Vec<ChannelSliderRow>,
    out_test_row: GtkBox,
    out_test_flow: FlowBox,
    out_test_sweep_btn: Button,
    out_test_buttons: Vec<(i32, Button)>,
    out_test_sig: String,

    /* Input card widgets */
    in_state_badge: Label,
    in_db_lbl: Label,
    in_mic_test_btn: Button,
    in_mic_test_status: Label,
    in_meter: LevelMeterWidget,
    in_devices_box: GtkBox,
    in_devices_sig: String,
    in_controls_box: GtkBox,
    in_mute_btn: Button,
    in_mute_icon: Image,
    in_scale: Scale,
    in_scale_tick: Rc<Cell<Option<f64>>>,
    in_vol_field: NumericValueField,
    in_port_row: GtkBox,
    in_port_dd: DropdownButton,
    in_port_names: Rc<RefCell<Vec<String>>>,
    in_port_sig: String,
    in_bal_row: GtkBox,
    in_bal_scale: Scale,
    in_bal_lbl: Label,
    in_channels_toggle_row: GtkBox,
    in_channels_toggle: ToggleButton,
    in_channels_box: GtkBox,
    in_channels_sig: String,
    in_channel_sliders: Vec<ChannelSliderRow>,

    /* Applications mixer widgets */
    playback_empty_lbl: Label,
    playback_list_box: GtkBox,
    playback_rows: HashMap<u32, StreamRowWidgets>,
    recording_section_box: GtkBox,
    recording_list_box: GtkBox,
    recording_rows: HashMap<u32, StreamRowWidgets>,

    /* Hardware & profiles widgets */
    cards_box: GtkBox,
    cards_empty_lbl: Label,
    cards_sig: String,
    latency_toggle_row: GtkBox,
    latency_toggle: ToggleButton,
    latency_box: GtkBox,
    latency_sig: String,

    /* Preferences & engine summary widgets */
    boost_switch: Switch,
    monitors_switch: Switch,
    event_sounds_switch: Switch,
    feedback_sounds_switch: Switch,
    server_val_lbl: Label,
    format_val_lbl: Label,
}

fn recently_written(cell: &Cell<Option<Instant>>) -> bool {
    cell.get()
        .is_some_and(|t| t.elapsed() < Duration::from_millis(ECHO_SUPPRESS_MS))
}

fn clear_box_children(container: &GtkBox) {
    for child in container.children() {
        container.remove(&child);
    }
}

fn clear_flowbox_children(flow: &FlowBox) {
    for child in flow.children() {
        flow.remove(&child);
    }
}

fn set_mute_btn_style(btn: &Button, muted: bool) {
    let ctx = btn.style_context();
    if muted {
        ctx.add_class("kanso-sound-mute-active");
    } else {
        ctx.remove_class("kanso-sound-mute-active");
    }
}

fn update_slider_upper_bounds(st: &SoundPageState) {
    let max_v = st.prefs.max_volume_percent() as f64;
    let boost_tick = if st.prefs.over_amplification {
        Some(STANDARD_MAX_VOLUME_PERCENT as f64)
    } else {
        None
    };

    st.out_scale.adjustment().set_upper(max_v);
    st.out_scale_tick.set(boost_tick);
    st.out_scale.queue_draw();

    st.in_scale.adjustment().set_upper(max_v);
    st.in_scale_tick.set(boost_tick);
    st.in_scale.queue_draw();

    for (sc, _, _, _) in &st.out_channel_sliders {
        sc.adjustment().set_upper(max_v);
    }
    for (sc, _, _, _) in &st.in_channel_sliders {
        sc.adjustment().set_upper(max_v);
    }
    for row in st.playback_rows.values() {
        row.scale.adjustment().set_upper(max_v);
    }
    for row in st.recording_rows.values() {
        row.scale.adjustment().set_upper(max_v);
    }
}

fn make_device_row_button(
    icon_name: &str,
    title: &str,
    meta: &str,
    is_default: bool,
    on_activate: impl Fn() + 'static,
) -> Button {
    let btn = Button::new();
    btn.set_relief(gtk::ReliefStyle::None);
    btn.set_hexpand(true);
    btn.set_focus_on_click(false);
    btn.style_context().add_class("kanso-sound-device-row");
    if is_default {
        btn.style_context().add_class("kanso-sound-device-active");
    }

    let row = GtkBox::new(Orientation::Horizontal, 10);
    row.set_hexpand(true);

    let icon = Image::from_icon_name(Some(icon_name), IconSize::Menu);
    icon.set_pixel_size(18);
    icon.set_valign(Align::Center);

    let text_col = GtkBox::new(Orientation::Vertical, 2);
    text_col.set_hexpand(true);
    text_col.set_valign(Align::Center);

    let title_lbl = Label::new(Some(title));
    title_lbl.set_halign(Align::Start);
    title_lbl.set_xalign(0.0);
    title_lbl.set_ellipsize(EllipsizeMode::End);
    title_lbl.style_context().add_class("kanso-body-strong");
    title_lbl.style_context().add_class("kanso-setting-title");
    text_col.pack_start(&title_lbl, false, false, 0);

    if !meta.trim().is_empty() {
        let meta_lbl = Label::new(Some(meta));
        meta_lbl.set_halign(Align::Start);
        meta_lbl.set_xalign(0.0);
        meta_lbl.set_ellipsize(EllipsizeMode::End);
        meta_lbl.style_context().add_class("kanso-caption");
        meta_lbl.style_context().add_class("kanso-muted");
        text_col.pack_start(&meta_lbl, false, false, 0);
    }

    row.pack_start(&icon, false, false, 0);
    row.pack_start(&text_col, true, true, 0);

    if is_default {
        let badge = Label::new(Some("Default"));
        badge.set_valign(Align::Center);
        badge.style_context().add_class("kanso-micro-strong");
        badge.style_context().add_class("kanso-badge-accent");
        row.pack_end(&badge, false, false, 0);
    } else {
        let radio = Image::from_icon_name(Some("radio-symbolic"), IconSize::Menu);
        radio.set_pixel_size(14);
        radio.set_valign(Align::Center);
        radio.style_context().add_class("kanso-muted");
        row.pack_end(&radio, false, false, 0);
    }

    btn.add(&row);
    btn.connect_clicked(move |_| on_activate());
    btn
}

fn sink_meta_line(s: &AudioSink) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(bus) = format_bus_badge(&s.bus, &s.name, s.active_port.as_deref()) {
        parts.push(bus.to_string());
    }
    if let Some(port) = s.active_port_description() {
        if !s
            .description
            .to_ascii_lowercase()
            .contains(&port.to_ascii_lowercase())
        {
            parts.push(port.to_string());
        }
    }
    let spec = format_sample_spec_pretty(&s.sample_spec);
    if !spec.is_empty() {
        parts.push(spec);
    }
    if s.muted {
        parts.push("Muted".to_string());
    }
    parts.join(" • ")
}

fn source_meta_line(s: &AudioSource) -> String {
    let mut parts: Vec<String> = Vec::new();
    if s.is_monitor {
        parts.push("Loopback Monitor".to_string());
    } else if let Some(bus) = format_bus_badge(&s.bus, &s.name, s.active_port.as_deref()) {
        parts.push(bus.to_string());
    }
    if let Some(port) = s.active_port_description() {
        if !s
            .description
            .to_ascii_lowercase()
            .contains(&port.to_ascii_lowercase())
        {
            parts.push(port.to_string());
        }
    }
    let spec = format_sample_spec_pretty(&s.sample_spec);
    if !spec.is_empty() {
        parts.push(spec);
    }
    if s.muted {
        parts.push("Muted".to_string());
    }
    parts.join(" • ")
}

fn card_meta_line(c: &AudioCard) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(bus) = format_bus_badge(&c.bus, &c.name, None) {
        parts.push(bus.to_string());
    }
    if !c.driver.trim().is_empty() {
        parts.push(c.driver.to_ascii_uppercase());
    }
    if let Some(active) = c.active_profile.as_deref() {
        if let Some(prof) = c.profiles.iter().find(|p| p.name == active) {
            if prof.name == "off" {
                parts.push("Disabled".to_string());
            } else {
                let mut io = Vec::new();
                if prof.n_sinks > 0 {
                    io.push(format!("{} out", prof.n_sinks));
                }
                if prof.n_sources > 0 {
                    io.push(format!("{} in", prof.n_sources));
                }
                if !io.is_empty() {
                    parts.push(io.join(" / "));
                }
            }
        }
    }
    parts.join(" • ")
}

fn commit_undo_snapshot(state: &Rc<RefCell<SoundPageState>>) {
    let mut st = state.borrow_mut();
    let cur = SoundUndoState::from_live(&st.prefs, &st.snapshot);
    st.history.record(cur);
    let (u, r) = (st.history.can_undo(), st.history.can_redo());
    st.footer.update_sensitivity(u, r);
}

fn apply_undo_target(
    state: &Rc<RefCell<SoundPageState>>,
    target: SoundUndoState,
    status_msg: &str,
) {
    let (paths, client, old_prefs) = {
        let mut st = state.borrow_mut();
        st.suppress_ui.set(true);
        let old_p = st.prefs.clone();
        st.prefs = target.prefs.clone();
        st.boost_switch.set_active(st.prefs.over_amplification);
        st.monitors_switch.set_active(st.prefs.show_monitor_sources);
        st.event_sounds_switch
            .set_active(st.prefs.event_sounds_enabled);
        st.feedback_sounds_switch
            .set_active(st.prefs.input_feedback_sounds);
        update_slider_upper_bounds(&st);
        st.suppress_ui.set(false);
        (st.paths.clone(), st.client.clone(), old_p)
    };

    if old_prefs != target.prefs {
        let _ = apply_sound_preferences(&paths, &target.prefs, false);
    }
    if let Some(client) = client {
        if !target.default_sink.is_empty() {
            client.set_default_sink(&target.default_sink);
        }
        if !target.default_source.is_empty() {
            client.set_default_source(&target.default_source);
        }
        for (idx, (vol, muted, bal_pct)) in &target.sink_states {
            client.set_sink_volume(*idx, *vol);
            client.set_sink_mute(*idx, *muted);
            client.set_sink_balance(*idx, *bal_pct as f64 / 100.0);
        }
        for (idx, (vol, muted, bal_pct)) in &target.source_states {
            client.set_source_volume(*idx, *vol);
            client.set_source_mute(*idx, *muted);
            client.set_source_balance(*idx, *bal_pct as f64 / 100.0);
        }
        for (idx, prof) in &target.card_profiles {
            client.set_card_profile(*idx, prof);
        }
        client.refresh();
    }

    let st = state.borrow();
    st.footer
        .update_sensitivity(st.history.can_undo(), st.history.can_redo());
    st.footer.set_status_ok(status_msg);
}

fn stop_speaker_sweep(st: &mut SoundPageState) {
    if let Some(id) = st.sweep_timer.take() {
        id.remove();
    }
    st.sweep_queue.clear();
    if let Some(client) = st.client.as_ref() {
        client.stop_speaker_test();
    }
    st.out_test_sweep_btn.set_label("Test All");
    st.out_test_sweep_btn
        .style_context()
        .remove_class("kanso-btn-active");
    for (_, btn) in &st.out_test_buttons {
        btn.style_context()
            .remove_class("kanso-display-pill-active");
    }
}

fn start_next_sweep_step(state: &Rc<RefCell<SoundPageState>>) {
    let next_item = {
        let mut st = state.borrow_mut();
        st.sweep_timer = None;
        if st.sweep_queue.is_empty() {
            st.out_test_sweep_btn.set_label("Test All");
            st.out_test_sweep_btn
                .style_context()
                .remove_class("kanso-btn-active");
            None
        } else {
            Some(st.sweep_queue.remove(0))
        }
    };

    if let Some((sink_name, ch_pos)) = next_item {
        if let Some(client) = state.borrow().client.clone() {
            client.test_channel(Some(&sink_name), ch_pos);
        }
        let weak = Rc::downgrade(state);
        let id = glib::timeout_add_local_once(Duration::from_millis(SWEEP_STEP_MS), move || {
            if let Some(rc) = weak.upgrade() {
                start_next_sweep_step(&rc);
            }
        });
        state.borrow_mut().sweep_timer = Some(id);
    }
}

/* ── Live Snapshot Reconciliation ─────────────────────────────────────────── */

fn sync_snapshot_to_ui(state: &Rc<RefCell<SoundPageState>>, snap: SoundSnapshot) {
    let mut st = state.borrow_mut();
    st.snapshot = snap;
    st.suppress_ui.set(true);

    if !st.history_initialized && st.snapshot.connected {
        let baseline = SoundUndoState::from_live(&st.prefs, &st.snapshot);
        st.history.reset(baseline);
        st.history_initialized = true;
        st.footer.update_sensitivity(false, false);
    }

    let connected = st.snapshot.connected;
    st.disconnected_box.set_visible(!connected);

    if connected {
        let srv = if st.snapshot.server.server_name.is_empty() {
            "PipeWire Audio Server".to_string()
        } else {
            st.snapshot.server.server_name.clone()
        };
        st.server_val_lbl.set_text(&srv);
        let fmt = format_sample_spec_pretty(&st.snapshot.server.default_sample_spec);
        st.format_val_lbl.set_text(if fmt.is_empty() {
            "48 kHz • Stereo"
        } else {
            &fmt
        });
        st.footer.set_status_ok(&format!(
            "{srv} • {} output{}, {} input{}",
            st.snapshot.sinks.len(),
            if st.snapshot.sinks.len() == 1 {
                ""
            } else {
                "s"
            },
            st.snapshot
                .visible_sources(st.prefs.show_monitor_sources)
                .len(),
            if st
                .snapshot
                .visible_sources(st.prefs.show_monitor_sources)
                .len()
                == 1
            {
                ""
            } else {
                "s"
            }
        ));
    } else {
        st.server_val_lbl.set_text("Disconnected");
        st.format_val_lbl.set_text("—");
        st.footer
            .set_status_warn("PipeWire / PulseAudio audio server is currently unavailable.");
    }

    // ── 1. Output Devices & Controls ────────────────────────────────────────
    sync_output_section(state, &mut st);

    // ── 2. Input Devices & Controls ─────────────────────────────────────────
    sync_input_section(state, &mut st);

    // ── 3. Per-Application Playback & Recording Streams ─────────────────────
    sync_streams_section(state, &mut st);

    // ── 4. Hardware Cards, Profiles & Port Latency ──────────────────────────
    sync_hardware_section(state, &mut st);

    st.suppress_ui.set(false);
}

fn sync_output_section(state: &Rc<RefCell<SoundPageState>>, st: &mut SoundPageState) {
    let default_name = st.snapshot.server.default_sink_name.clone();
    let sig: String = st
        .snapshot
        .sinks
        .iter()
        .map(|s| {
            format!(
                "{}|{}|{}|{}|{}|{};",
                s.index,
                s.name,
                s.description,
                s.active_port.as_deref().unwrap_or(""),
                s.muted,
                s.name == default_name
            )
        })
        .collect();

    if sig != st.out_devices_sig {
        st.out_devices_sig = sig;
        clear_box_children(&st.out_devices_box);
        if st.snapshot.sinks.is_empty() {
            let empty = Label::new(Some("No audio output devices detected."));
            empty.set_halign(Align::Start);
            empty.style_context().add_class("kanso-caption");
            empty.style_context().add_class("kanso-muted");
            st.out_devices_box.pack_start(&empty, false, false, 2);
            empty.show();
        } else {
            let active_idx = st.snapshot.default_sink().map(|s| s.index);
            for sink in &st.snapshot.sinks {
                let is_def = Some(sink.index) == active_idx;
                let sink_name = sink.name.clone();
                let desc = sink.description.clone();
                let desc_for_cb = desc.clone();
                let meta = sink_meta_line(sink);
                let icon = sink_device_icon(sink);
                let st_weak = Rc::downgrade(state);
                let row_btn = make_device_row_button(icon, &desc, &meta, is_def, move || {
                    if is_def {
                        return;
                    }
                    if let Some(rc) = st_weak.upgrade() {
                        commit_undo_snapshot(&rc);
                        let client = rc.borrow().client.clone();
                        if let Some(c) = client {
                            c.set_default_sink(&sink_name);
                        }
                        rc.borrow()
                            .footer
                            .set_status_ok(&format!("Output switched to {desc_for_cb}"));
                    }
                });
                st.out_devices_box.pack_start(&row_btn, false, false, 0);
                row_btn.show_all();
            }
        }
    }

    let Some(active) = st.snapshot.default_sink().cloned() else {
        st.out_controls_box.set_visible(false);
        st.out_state_badge.set_text("No Output");
        st.out_db_lbl.set_text("—");
        return;
    };
    st.out_controls_box.set_visible(true);
    st.out_state_badge.set_text(if active.muted {
        "Muted"
    } else {
        active.state.label()
    });
    st.out_db_lbl
        .set_text(&format_db(active.volume_db, active.muted));

    // Volume slider & editable percentage
    let max_pct = st.prefs.max_volume_percent();
    let clamped_pct = active.volume_percent.min(max_pct);
    st.out_mute_icon.set_from_icon_name(
        Some(output_volume_icon(clamped_pct, active.muted)),
        IconSize::Menu,
    );
    set_mute_btn_style(&st.out_mute_btn, active.muted);

    if !st.out_dragging.get() && !recently_written(&st.out_last_write) {
        st.out_scale.set_value(clamped_pct as f64);
        if !st.out_vol_field.entry.has_focus() {
            st.out_vol_field.entry.set_text(&clamped_pct.to_string());
        }
    }

    // Output port dropdown (shown when >= 2 ports)
    if active.ports.len() > 1 {
        st.out_port_row.set_visible(true);
        let port_sig: String = active
            .ports
            .iter()
            .map(|p| format!("{}|{:?};", p.name, p.available))
            .collect();
        let active_port_label = active
            .active_port
            .as_deref()
            .and_then(|ap| active.ports.iter().find(|p| p.name == ap))
            .map(|p| p.display_label())
            .unwrap_or_else(|| active.ports[0].display_label());
        if port_sig != st.out_port_sig {
            st.out_port_sig = port_sig;
            let labels: Vec<String> = active.ports.iter().map(|p| p.display_label()).collect();
            *st.out_port_names.borrow_mut() = active.ports.iter().map(|p| p.name.clone()).collect();
            st.out_port_dd.set_options(&labels, &active_port_label);
        } else {
            st.out_port_dd.set_label_quiet(&active_port_label);
        }
    } else {
        st.out_port_row.set_visible(false);
    }

    // Left/Right balance
    if active.supports_balance {
        st.out_bal_row.set_visible(true);
        if !st.out_bal_dragging.get() && !recently_written(&st.out_bal_last_write) {
            st.out_bal_scale.set_value(active.balance);
            st.out_bal_lbl.set_text(&format_balance(active.balance));
        }
    } else {
        st.out_bal_row.set_visible(false);
    }

    // Individual channel sliders (expandable)
    if active.channels.len() >= 2 {
        st.out_channels_toggle_row.set_visible(true);
        let ch_sig: String = format!(
            "{}:{}",
            active.index,
            active
                .channels
                .iter()
                .map(|c| format!("{}-{}", c.position, c.label))
                .collect::<Vec<_>>()
                .join(",")
        );
        if ch_sig != st.out_channels_sig {
            st.out_channels_sig = ch_sig;
            clear_box_children(&st.out_channels_box);
            st.out_channel_sliders.clear();

            for (ch_idx, ch) in active.channels.iter().enumerate() {
                let (row, ctrl) = make_setting_row(&ch.label, "");
                let sc = Scale::with_range(
                    Orientation::Horizontal,
                    0.0,
                    st.prefs.max_volume_percent() as f64,
                    1.0,
                );
                sc.set_draw_value(false);
                sc.set_width_request(150);
                sc.set_digits(0);
                sc.set_round_digits(0);
                sc.set_value(ch.volume_percent.min(max_pct) as f64);
                disable_scroll_wheel(&sc);

                let pct_lbl = Label::new(Some(&format!("{}%", ch.volume_percent.min(max_pct))));
                pct_lbl.set_width_chars(4);
                pct_lbl.set_xalign(1.0);
                pct_lbl.style_context().add_class("kanso-caption-strong");

                let dragging = Rc::new(Cell::new(false));
                let last_write: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
                {
                    let d = Rc::clone(&dragging);
                    sc.connect_button_press_event(move |_, _| {
                        d.set(true);
                        glib::Propagation::Proceed
                    });
                }
                {
                    let d = Rc::clone(&dragging);
                    let lw = Rc::clone(&last_write);
                    let st_weak = Rc::downgrade(state);
                    sc.connect_button_release_event(move |_, _| {
                        d.set(false);
                        lw.set(Some(Instant::now()));
                        if let Some(rc) = st_weak.upgrade() {
                            commit_undo_snapshot(&rc);
                        }
                        glib::Propagation::Proceed
                    });
                }
                {
                    let lw = Rc::clone(&last_write);
                    let lbl = pct_lbl.clone();
                    let suppress = Rc::clone(&st.suppress_ui);
                    let st_weak = Rc::downgrade(state);
                    let sink_idx = active.index;
                    let c_idx = ch_idx as u32;
                    sc.connect_value_changed(move |s| {
                        let pct = s.value().round().max(0.0) as u32;
                        lbl.set_text(&format!("{pct}%"));
                        if suppress.get() {
                            return;
                        }
                        let Some(rc) = st_weak.upgrade() else {
                            return;
                        };
                        lw.set(Some(Instant::now()));
                        let client = rc.borrow().client.clone();
                        if let Some(client) = client {
                            client.set_sink_channel_volume(sink_idx, c_idx, pct);
                        }
                    });
                }

                ctrl.pack_start(&sc, false, false, 0);
                ctrl.pack_start(&pct_lbl, false, false, 0);
                st.out_channels_box.pack_start(&row, false, false, 0);
                row.show_all();
                st.out_channel_sliders
                    .push((sc, pct_lbl, dragging, last_write));
            }
        } else {
            for (ch, (sc, lbl, dragging, last_write)) in
                active.channels.iter().zip(st.out_channel_sliders.iter())
            {
                if !dragging.get() && !recently_written(last_write) {
                    let v = ch.volume_percent.min(max_pct);
                    sc.set_value(v as f64);
                    lbl.set_text(&format!("{v}%"));
                }
            }
        }
    } else {
        st.out_channels_toggle_row.set_visible(false);
        st.out_channels_toggle.set_active(false);
        st.out_channels_box.set_visible(false);
    }

    // Speaker test channel pills
    if !active.channels.is_empty() {
        st.out_test_row.set_visible(true);
        let test_sig: String = format!(
            "{}:{}",
            active.name,
            active
                .channels
                .iter()
                .map(|c| format!("{}-{}", c.position, c.label))
                .collect::<Vec<_>>()
                .join(",")
        );
        if test_sig != st.out_test_sig {
            st.out_test_sig = test_sig;
            clear_flowbox_children(&st.out_test_flow);
            st.out_test_buttons.clear();

            for ch in &active.channels {
                let btn = Button::with_label(&ch.label);
                btn.set_focus_on_click(false);
                btn.style_context().add_class("kanso-display-pill");
                let sink_name = active.name.clone();
                let pos = ch.position;
                let st_weak = Rc::downgrade(state);
                btn.connect_clicked(move |_| {
                    if let Some(rc) = st_weak.upgrade() {
                        {
                            let mut s = rc.borrow_mut();
                            stop_speaker_sweep(&mut s);
                        }
                        if let Some(client) = rc.borrow().client.clone() {
                            client.test_channel(Some(&sink_name), pos);
                        }
                    }
                });
                st.out_test_flow.insert(&btn, -1);
                btn.show();
                st.out_test_buttons.push((ch.position, btn));
            }
        }
    } else {
        st.out_test_row.set_visible(false);
    }
}

fn sync_input_section(state: &Rc<RefCell<SoundPageState>>, st: &mut SoundPageState) {
    let show_monitors = st.prefs.show_monitor_sources;
    let visible_sources: Vec<AudioSource> = st
        .snapshot
        .visible_sources(show_monitors)
        .into_iter()
        .cloned()
        .collect();
    let default_source = st.snapshot.default_source(show_monitors).cloned();
    let active_idx = default_source.as_ref().map(|s| s.index);

    let sig: String = visible_sources
        .iter()
        .map(|s| {
            format!(
                "{}|{}|{}|{}|{}|{}|{};",
                s.index,
                s.name,
                s.description,
                s.active_port.as_deref().unwrap_or(""),
                s.muted,
                s.is_monitor,
                Some(s.index) == active_idx
            )
        })
        .collect();

    if sig != st.in_devices_sig {
        st.in_devices_sig = sig;
        clear_box_children(&st.in_devices_box);
        if visible_sources.is_empty() {
            let empty = Label::new(Some("No microphone or audio input devices detected."));
            empty.set_halign(Align::Start);
            empty.style_context().add_class("kanso-caption");
            empty.style_context().add_class("kanso-muted");
            st.in_devices_box.pack_start(&empty, false, false, 2);
            empty.show();
        } else {
            for src in &visible_sources {
                let is_def = Some(src.index) == active_idx;
                let src_name = src.name.clone();
                let desc = src.description.clone();
                let desc_for_cb = desc.clone();
                let meta = source_meta_line(src);
                let icon = source_device_icon(src);
                let st_weak = Rc::downgrade(state);
                let row_btn = make_device_row_button(icon, &desc, &meta, is_def, move || {
                    if is_def {
                        return;
                    }
                    if let Some(rc) = st_weak.upgrade() {
                        commit_undo_snapshot(&rc);
                        let client = rc.borrow().client.clone();
                        if let Some(c) = client {
                            c.set_default_source(&src_name);
                        }
                        rc.borrow()
                            .footer
                            .set_status_ok(&format!("Input switched to {desc_for_cb}"));
                    }
                });
                st.in_devices_box.pack_start(&row_btn, false, false, 0);
                row_btn.show_all();
            }
        }
    }

    let Some(active) = default_source else {
        st.in_controls_box.set_visible(false);
        st.in_mic_test_btn.set_sensitive(false);
        st.in_state_badge.set_text("No Input");
        st.in_db_lbl.set_text("—");
        return;
    };

    st.in_controls_box.set_visible(true);
    st.in_mic_test_btn.set_sensitive(true);
    st.in_state_badge.set_text(if active.muted {
        "Muted"
    } else {
        active.state.label()
    });
    st.in_db_lbl
        .set_text(&format_db(active.volume_db, active.muted));

    let max_pct = st.prefs.max_volume_percent();
    let clamped_pct = active.volume_percent.min(max_pct);
    st.in_mute_icon
        .set_from_icon_name(Some(input_volume_icon(active.muted)), IconSize::Menu);
    set_mute_btn_style(&st.in_mute_btn, active.muted);

    if !st.in_dragging.get() && !recently_written(&st.in_last_write) {
        st.in_scale.set_value(clamped_pct as f64);
        if !st.in_vol_field.entry.has_focus() {
            st.in_vol_field.entry.set_text(&clamped_pct.to_string());
        }
    }

    // Input port dropdown
    if active.ports.len() > 1 {
        st.in_port_row.set_visible(true);
        let port_sig: String = active
            .ports
            .iter()
            .map(|p| format!("{}|{:?};", p.name, p.available))
            .collect();
        let active_port_label = active
            .active_port
            .as_deref()
            .and_then(|ap| active.ports.iter().find(|p| p.name == ap))
            .map(|p| p.display_label())
            .unwrap_or_else(|| active.ports[0].display_label());
        if port_sig != st.in_port_sig {
            st.in_port_sig = port_sig;
            let labels: Vec<String> = active.ports.iter().map(|p| p.display_label()).collect();
            *st.in_port_names.borrow_mut() = active.ports.iter().map(|p| p.name.clone()).collect();
            st.in_port_dd.set_options(&labels, &active_port_label);
        } else {
            st.in_port_dd.set_label_quiet(&active_port_label);
        }
    } else {
        st.in_port_row.set_visible(false);
    }

    // Input balance
    if active.supports_balance {
        st.in_bal_row.set_visible(true);
        if !st.in_bal_dragging.get() && !recently_written(&st.in_bal_last_write) {
            st.in_bal_scale.set_value(active.balance);
            st.in_bal_lbl.set_text(&format_balance(active.balance));
        }
    } else {
        st.in_bal_row.set_visible(false);
    }

    // Individual input channel sliders
    if active.channels.len() >= 2 {
        st.in_channels_toggle_row.set_visible(true);
        let ch_sig: String = format!(
            "{}:{}",
            active.index,
            active
                .channels
                .iter()
                .map(|c| format!("{}-{}", c.position, c.label))
                .collect::<Vec<_>>()
                .join(",")
        );
        if ch_sig != st.in_channels_sig {
            st.in_channels_sig = ch_sig;
            clear_box_children(&st.in_channels_box);
            st.in_channel_sliders.clear();

            for (ch_idx, ch) in active.channels.iter().enumerate() {
                let (row, ctrl) = make_setting_row(&ch.label, "");
                let sc = Scale::with_range(
                    Orientation::Horizontal,
                    0.0,
                    st.prefs.max_volume_percent() as f64,
                    1.0,
                );
                sc.set_draw_value(false);
                sc.set_width_request(150);
                sc.set_digits(0);
                sc.set_round_digits(0);
                sc.set_value(ch.volume_percent.min(max_pct) as f64);
                disable_scroll_wheel(&sc);

                let pct_lbl = Label::new(Some(&format!("{}%", ch.volume_percent.min(max_pct))));
                pct_lbl.set_width_chars(4);
                pct_lbl.set_xalign(1.0);
                pct_lbl.style_context().add_class("kanso-caption-strong");

                let dragging = Rc::new(Cell::new(false));
                let last_write: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
                {
                    let d = Rc::clone(&dragging);
                    sc.connect_button_press_event(move |_, _| {
                        d.set(true);
                        glib::Propagation::Proceed
                    });
                }
                {
                    let d = Rc::clone(&dragging);
                    let lw = Rc::clone(&last_write);
                    let st_weak = Rc::downgrade(state);
                    sc.connect_button_release_event(move |_, _| {
                        d.set(false);
                        lw.set(Some(Instant::now()));
                        if let Some(rc) = st_weak.upgrade() {
                            commit_undo_snapshot(&rc);
                        }
                        glib::Propagation::Proceed
                    });
                }
                {
                    let lw = Rc::clone(&last_write);
                    let lbl = pct_lbl.clone();
                    let suppress = Rc::clone(&st.suppress_ui);
                    let st_weak = Rc::downgrade(state);
                    let src_idx = active.index;
                    let c_idx = ch_idx as u32;
                    sc.connect_value_changed(move |s| {
                        let pct = s.value().round().max(0.0) as u32;
                        lbl.set_text(&format!("{pct}%"));
                        if suppress.get() {
                            return;
                        }
                        let Some(rc) = st_weak.upgrade() else {
                            return;
                        };
                        lw.set(Some(Instant::now()));
                        let client = rc.borrow().client.clone();
                        if let Some(client) = client {
                            client.set_source_channel_volume(src_idx, c_idx, pct);
                        }
                    });
                }

                ctrl.pack_start(&sc, false, false, 0);
                ctrl.pack_start(&pct_lbl, false, false, 0);
                st.in_channels_box.pack_start(&row, false, false, 0);
                row.show_all();
                st.in_channel_sliders
                    .push((sc, pct_lbl, dragging, last_write));
            }
        } else {
            for (ch, (sc, lbl, dragging, last_write)) in
                active.channels.iter().zip(st.in_channel_sliders.iter())
            {
                if !dragging.get() && !recently_written(last_write) {
                    let v = ch.volume_percent.min(max_pct);
                    sc.set_value(v as f64);
                    lbl.set_text(&format!("{v}%"));
                }
            }
        }
    } else {
        st.in_channels_toggle_row.set_visible(false);
        st.in_channels_toggle.set_active(false);
        st.in_channels_box.set_visible(false);
    }
}

fn build_stream_row(
    state: &Rc<RefCell<SoundPageState>>,
    suppress_ui: &Rc<Cell<bool>>,
    stream: &AudioStream,
    is_playback: bool,
    targets: &[(u32, String)],
    max_pct: u32,
) -> StreamRowWidgets {
    let root = GtkBox::new(Orientation::Vertical, 6);
    root.style_context().add_class("kanso-sound-app-row");

    let top = GtkBox::new(Orientation::Horizontal, 8);
    top.set_hexpand(true);

    let icon = Image::from_icon_name(Some(&stream.icon_name), IconSize::Menu);
    icon.set_pixel_size(18);
    icon.set_valign(Align::Center);

    let text_col = GtkBox::new(Orientation::Vertical, 1);
    text_col.set_hexpand(true);
    text_col.set_valign(Align::Center);

    let title_row = GtkBox::new(Orientation::Horizontal, 6);
    let name_lbl = Label::new(Some(&stream.name));
    name_lbl.set_halign(Align::Start);
    name_lbl.set_xalign(0.0);
    name_lbl.set_ellipsize(EllipsizeMode::End);
    name_lbl.style_context().add_class("kanso-body-strong");
    name_lbl.style_context().add_class("kanso-setting-title");

    let paused_badge = Label::new(Some("Paused"));
    paused_badge.set_valign(Align::Center);
    paused_badge.style_context().add_class("kanso-micro");
    paused_badge
        .style_context()
        .add_class("kanso-badge-neutral");
    paused_badge.set_no_show_all(true);
    paused_badge.set_visible(stream.corked);

    title_row.pack_start(&name_lbl, false, true, 0);
    title_row.pack_start(&paused_badge, false, false, 0);
    text_col.pack_start(&title_row, false, false, 0);

    let sub_lbl = Label::new(stream.media_name.as_deref());
    sub_lbl.set_halign(Align::Start);
    sub_lbl.set_xalign(0.0);
    sub_lbl.set_ellipsize(EllipsizeMode::End);
    sub_lbl.style_context().add_class("kanso-caption");
    sub_lbl.style_context().add_class("kanso-muted");
    sub_lbl.set_no_show_all(true);
    sub_lbl.set_visible(stream.media_name.is_some());
    text_col.pack_start(&sub_lbl, false, false, 0);

    let target_labels: Vec<&str> = targets.iter().map(|(_, l)| l.as_str()).collect();
    let initial_target = targets
        .iter()
        .find(|(id, _)| *id == stream.device_index)
        .map(|(_, l)| l.as_str())
        .or_else(|| target_labels.first().copied())
        .unwrap_or("Default");
    let route_dd = DropdownButton::new(&target_labels, initial_target);
    route_dd.set_width(156);
    route_dd.button.set_tooltip_text(Some(if is_playback {
        "Route this application to a different output device"
    } else {
        "Choose microphone for this recording application"
    }));
    route_dd.button.set_visible(targets.len() > 1);
    let route_target_ids: Rc<RefCell<Vec<u32>>> =
        Rc::new(RefCell::new(targets.iter().map(|(id, _)| *id).collect()));

    {
        let ids = Rc::clone(&route_target_ids);
        let suppress = Rc::clone(suppress_ui);
        let st_weak = Rc::downgrade(state);
        let stream_idx = stream.index;
        route_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            let Some(dev_id) = ids.borrow().get(idx).copied() else {
                return;
            };
            let Some(rc) = st_weak.upgrade() else {
                return;
            };
            let client = rc.borrow().client.clone();
            if let Some(client) = client {
                if is_playback {
                    client.move_sink_input(stream_idx, dev_id);
                } else {
                    client.move_source_output(stream_idx, dev_id);
                }
            }
        });
    }

    top.pack_start(&icon, false, false, 0);
    top.pack_start(&text_col, true, true, 0);
    top.pack_end(&route_dd.button, false, false, 0);

    // Controls row: mute button + horizontal volume slider + % label
    let controls = GtkBox::new(Orientation::Horizontal, 8);
    controls.set_hexpand(true);

    let clamped_pct = stream.volume_percent.min(max_pct);
    let mute_btn = Button::new();
    mute_btn.set_relief(gtk::ReliefStyle::None);
    mute_btn.set_focus_on_click(false);
    mute_btn.set_tooltip_text(Some("Mute / Unmute application"));
    mute_btn.style_context().add_class("kanso-sound-mute-btn");
    set_mute_btn_style(&mute_btn, stream.muted);
    let mute_icon = Image::from_icon_name(
        Some(if is_playback {
            output_volume_icon(clamped_pct, stream.muted)
        } else {
            input_volume_icon(stream.muted)
        }),
        IconSize::Menu,
    );
    mute_icon.set_pixel_size(15);
    mute_btn.set_image(Some(&mute_icon));

    let scale = Scale::with_range(Orientation::Horizontal, 0.0, max_pct as f64, 1.0);
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    scale.set_digits(0);
    scale.set_round_digits(0);
    scale.set_value(clamped_pct as f64);
    scale.set_sensitive(stream.has_volume && stream.volume_writable);
    disable_scroll_wheel(&scale);

    let pct_lbl = Label::new(Some(&format!("{clamped_pct}%")));
    pct_lbl.set_width_chars(4);
    pct_lbl.set_xalign(1.0);
    pct_lbl.set_valign(Align::Center);
    pct_lbl.style_context().add_class("kanso-caption-strong");

    controls.pack_start(&mute_btn, false, false, 0);
    controls.pack_start(&scale, true, true, 0);
    controls.pack_end(&pct_lbl, false, false, 0);

    bind_setting_label_highlight(&name_lbl, &controls);
    bind_setting_label_highlight(&name_lbl, &route_dd.button);

    let dragging = Rc::new(Cell::new(false));
    let last_write: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
    let programmatic = Rc::new(Cell::new(false));
    let muted_cell = Rc::new(Cell::new(stream.muted));

    {
        let d = Rc::clone(&dragging);
        scale.connect_button_press_event(move |_, _| {
            d.set(true);
            glib::Propagation::Proceed
        });
    }
    {
        let d = Rc::clone(&dragging);
        let lw = Rc::clone(&last_write);
        scale.connect_button_release_event(move |_, _| {
            d.set(false);
            lw.set(Some(Instant::now()));
            glib::Propagation::Proceed
        });
    }
    {
        let prog = Rc::clone(&programmatic);
        let lw = Rc::clone(&last_write);
        let lbl = pct_lbl.clone();
        let m_icon = mute_icon.clone();
        let m_cell = Rc::clone(&muted_cell);
        let st_weak = Rc::downgrade(state);
        let stream_idx = stream.index;
        scale.connect_value_changed(move |s| {
            let pct = s.value().round().max(0.0) as u32;
            lbl.set_text(&format!("{pct}%"));
            if prog.get() {
                return;
            }
            lw.set(Some(Instant::now()));
            if is_playback {
                m_icon.set_from_icon_name(
                    Some(output_volume_icon(pct, m_cell.get())),
                    IconSize::Menu,
                );
            }
            if let Some(rc) = st_weak.upgrade() {
                if let Some(client) = rc.borrow().client.clone() {
                    if is_playback {
                        client.set_sink_input_volume(stream_idx, pct);
                    } else {
                        client.set_source_output_volume(stream_idx, pct);
                    }
                }
            }
        });
    }
    {
        let m_cell = Rc::clone(&muted_cell);
        let lw = Rc::clone(&last_write);
        let m_btn = mute_btn.clone();
        let m_icon = mute_icon.clone();
        let sc = scale.clone();
        let st_weak = Rc::downgrade(state);
        let stream_idx = stream.index;
        mute_btn.connect_clicked(move |_| {
            let next = !m_cell.get();
            m_cell.set(next);
            lw.set(Some(Instant::now()));
            set_mute_btn_style(&m_btn, next);
            let pct = sc.value().round().max(0.0) as u32;
            m_icon.set_from_icon_name(
                Some(if is_playback {
                    output_volume_icon(pct, next)
                } else {
                    input_volume_icon(next)
                }),
                IconSize::Menu,
            );
            if let Some(rc) = st_weak.upgrade() {
                if let Some(client) = rc.borrow().client.clone() {
                    if is_playback {
                        client.set_sink_input_mute(stream_idx, next);
                    } else {
                        client.set_source_output_mute(stream_idx, next);
                    }
                }
            }
        });
    }

    root.pack_start(&top, false, false, 0);
    root.pack_start(&controls, false, false, 0);

    let meter = if is_playback {
        let m = LevelMeterWidget::new(4, false);
        root.pack_start(&m.area, false, false, 0);
        Some(m)
    } else {
        None
    };

    let device_sig: String = targets.iter().map(|(id, l)| format!("{id}:{l};")).collect();

    root.show_all();
    StreamRowWidgets {
        root,
        name_lbl,
        sub_lbl,
        paused_badge,
        route_dd,
        route_target_ids,
        mute_btn,
        mute_icon,
        scale,
        pct_lbl,
        meter,
        dragging,
        last_write,
        programmatic,
        muted_cell,
        device_sig,
    }
}

fn update_stream_row(
    row: &mut StreamRowWidgets,
    stream: &AudioStream,
    is_playback: bool,
    targets: &[(u32, String)],
    max_pct: u32,
) {
    row.name_lbl.set_text(&stream.name);
    if let Some(sub) = stream.media_name.as_deref() {
        row.sub_lbl.set_text(sub);
        row.sub_lbl.set_visible(true);
    } else {
        row.sub_lbl.set_visible(false);
    }
    row.paused_badge.set_visible(stream.corked);

    let dev_sig: String = targets.iter().map(|(id, l)| format!("{id}:{l};")).collect();
    let cur_label = targets
        .iter()
        .find(|(id, _)| *id == stream.device_index)
        .map(|(_, l)| l.as_str())
        .or_else(|| targets.first().map(|(_, l)| l.as_str()))
        .unwrap_or("Default");
    row.route_dd.button.set_visible(targets.len() > 1);
    if dev_sig != row.device_sig {
        row.device_sig = dev_sig;
        let labels: Vec<String> = targets.iter().map(|(_, l)| l.clone()).collect();
        *row.route_target_ids.borrow_mut() = targets.iter().map(|(id, _)| *id).collect();
        row.route_dd.set_options(&labels, cur_label);
    } else {
        row.route_dd.set_label_quiet(cur_label);
    }

    row.scale.adjustment().set_upper(max_pct as f64);
    if !row.dragging.get() && !recently_written(&row.last_write) {
        let clamped = stream.volume_percent.min(max_pct);
        row.muted_cell.set(stream.muted);
        set_mute_btn_style(&row.mute_btn, stream.muted);
        row.mute_icon.set_from_icon_name(
            Some(if is_playback {
                output_volume_icon(clamped, stream.muted)
            } else {
                input_volume_icon(stream.muted)
            }),
            IconSize::Menu,
        );
        row.programmatic.set(true);
        row.scale.set_value(clamped as f64);
        row.pct_lbl.set_text(&format!("{clamped}%"));
        row.programmatic.set(false);
    }
}

fn sync_streams_section(state: &Rc<RefCell<SoundPageState>>, st: &mut SoundPageState) {
    let max_pct = st.prefs.max_volume_percent();

    // Playback streams
    let sink_targets: Vec<(u32, String)> = st
        .snapshot
        .sinks
        .iter()
        .map(|s| (s.index, s.description.clone()))
        .collect();
    let live_pb_ids: Vec<u32> = st
        .snapshot
        .playback_streams
        .iter()
        .map(|s| s.index)
        .collect();
    let stale_pb: Vec<u32> = st
        .playback_rows
        .keys()
        .copied()
        .filter(|id| !live_pb_ids.contains(id))
        .collect();
    for id in stale_pb {
        if let Some(row) = st.playback_rows.remove(&id) {
            st.playback_list_box.remove(&row.root);
        }
    }

    let pb_streams = st.snapshot.playback_streams.clone();
    st.playback_empty_lbl.set_visible(pb_streams.is_empty());
    for (pos, stream) in pb_streams.iter().enumerate() {
        if let Some(existing) = st.playback_rows.get_mut(&stream.index) {
            update_stream_row(existing, stream, true, &sink_targets, max_pct);
            st.playback_list_box
                .reorder_child(&existing.root, pos as i32);
        } else {
            let row =
                build_stream_row(state, &st.suppress_ui, stream, true, &sink_targets, max_pct);
            st.playback_list_box.pack_start(&row.root, false, false, 0);
            st.playback_list_box.reorder_child(&row.root, pos as i32);
            st.playback_rows.insert(stream.index, row);
        }
    }

    // Recording streams
    let show_monitors = st.prefs.show_monitor_sources;
    let source_targets: Vec<(u32, String)> = st
        .snapshot
        .visible_sources(show_monitors)
        .into_iter()
        .map(|s| (s.index, s.description.clone()))
        .collect();
    let live_rec_ids: Vec<u32> = st
        .snapshot
        .recording_streams
        .iter()
        .map(|s| s.index)
        .collect();
    let stale_rec: Vec<u32> = st
        .recording_rows
        .keys()
        .copied()
        .filter(|id| !live_rec_ids.contains(id))
        .collect();
    for id in stale_rec {
        if let Some(row) = st.recording_rows.remove(&id) {
            st.recording_list_box.remove(&row.root);
        }
    }

    let rec_streams = st.snapshot.recording_streams.clone();
    st.recording_section_box
        .set_visible(!rec_streams.is_empty());
    for (pos, stream) in rec_streams.iter().enumerate() {
        if let Some(existing) = st.recording_rows.get_mut(&stream.index) {
            update_stream_row(existing, stream, false, &source_targets, max_pct);
            st.recording_list_box
                .reorder_child(&existing.root, pos as i32);
        } else {
            let row = build_stream_row(
                state,
                &st.suppress_ui,
                stream,
                false,
                &source_targets,
                max_pct,
            );
            st.recording_list_box.pack_start(&row.root, false, false, 0);
            st.recording_list_box.reorder_child(&row.root, pos as i32);
            st.recording_rows.insert(stream.index, row);
        }
    }
}

fn sync_hardware_section(state: &Rc<RefCell<SoundPageState>>, st: &mut SoundPageState) {
    let cards_sig: String = st
        .snapshot
        .cards
        .iter()
        .map(|c| {
            let profs: String = c
                .profiles
                .iter()
                .map(|p| format!("{}|{};", p.name, p.available))
                .collect();
            format!(
                "{}|{}|{}|{};",
                c.index,
                c.description,
                c.active_profile.as_deref().unwrap_or(""),
                profs
            )
        })
        .collect();

    if cards_sig != st.cards_sig {
        st.cards_sig = cards_sig;
        clear_box_children(&st.cards_box);
        st.cards_empty_lbl.set_visible(st.snapshot.cards.is_empty());

        for (i, card) in st.snapshot.cards.iter().enumerate() {
            if i > 0 {
                add_card_separator(&st.cards_box);
            }
            let row = GtkBox::new(Orientation::Horizontal, 12);
            row.set_hexpand(true);

            let icon = Image::from_icon_name(Some(card_device_icon(card)), IconSize::Menu);
            icon.set_pixel_size(18);
            icon.set_valign(Align::Center);

            let left = GtkBox::new(Orientation::Vertical, 2);
            left.set_hexpand(true);
            left.set_valign(Align::Center);

            let title_lbl = Label::new(Some(&card.description));
            title_lbl.set_halign(Align::Start);
            title_lbl.set_xalign(0.0);
            title_lbl.set_ellipsize(EllipsizeMode::End);
            title_lbl.style_context().add_class("kanso-body-strong");
            title_lbl.style_context().add_class("kanso-setting-title");

            let meta_lbl = Label::new(Some(&card_meta_line(card)));
            meta_lbl.set_halign(Align::Start);
            meta_lbl.set_xalign(0.0);
            meta_lbl.set_ellipsize(EllipsizeMode::End);
            meta_lbl.style_context().add_class("kanso-caption");
            meta_lbl.style_context().add_class("kanso-muted");

            left.pack_start(&title_lbl, false, false, 0);
            left.pack_start(&meta_lbl, false, false, 0);

            let prof_labels: Vec<String> =
                card.profiles.iter().map(|p| p.display_label()).collect();
            let prof_refs: Vec<&str> = prof_labels.iter().map(String::as_str).collect();
            let prof_names: Vec<String> = card.profiles.iter().map(|p| p.name.clone()).collect();
            let active_label = card
                .active_profile
                .as_deref()
                .and_then(|ap| card.profiles.iter().find(|p| p.name == ap))
                .map(|p| p.display_label())
                .or_else(|| prof_labels.first().cloned())
                .unwrap_or_else(|| "Off".to_string());

            let dd = DropdownButton::new(&prof_refs, &active_label);
            dd.set_width(180);
            dd.button.set_valign(Align::Center);

            let card_idx = card.index;
            let card_desc = card.description.clone();
            let suppress = Rc::clone(&st.suppress_ui);
            let st_weak = Rc::downgrade(state);
            dd.connect_selected(move |idx, label| {
                if suppress.get() {
                    return;
                }
                let Some(pname) = prof_names.get(idx) else {
                    return;
                };
                let Some(rc) = st_weak.upgrade() else {
                    return;
                };
                commit_undo_snapshot(&rc);
                if let Some(client) = rc.borrow().client.clone() {
                    client.set_card_profile(card_idx, pname);
                }
                rc.borrow()
                    .footer
                    .set_status_ok(&format!("{card_desc}: {label}"));
            });

            bind_setting_label_highlight(&title_lbl, &dd.button);

            row.pack_start(&icon, false, false, 0);
            row.pack_start(&left, true, true, 0);
            row.pack_end(&dd.button, false, false, 0);
            st.cards_box.pack_start(&row, false, false, 0);
            row.show_all();
        }
    }

    // Expandable Port Latency Offsets for active card ports
    let mut latency_entries: Vec<(u32, String, String, String, i64)> = Vec::new();
    for card in &st.snapshot.cards {
        if card.active_profile.as_deref() == Some("off") {
            continue;
        }
        for port in &card.ports {
            if port.direction == PortDirection::Output {
                let title = format!("{} — {}", card.description, port.description);
                latency_entries.push((
                    card.index,
                    card.description.clone(),
                    port.name.clone(),
                    title,
                    port.latency_offset_usec,
                ));
            }
        }
    }

    st.latency_toggle_row
        .set_visible(!latency_entries.is_empty());
    if latency_entries.is_empty() {
        st.latency_toggle.set_active(false);
        st.latency_box.set_visible(false);
    }

    let lat_sig: String = latency_entries
        .iter()
        .map(|(cid, _, pname, _, _)| format!("{cid}:{pname};"))
        .collect();
    if lat_sig != st.latency_sig {
        st.latency_sig = lat_sig;
        clear_box_children(&st.latency_box);
        for (card_idx, _card_desc, port_name, title, offset_usec) in latency_entries {
            let init_ms = (offset_usec as f64 / 1000.0)
                .round()
                .clamp(MIN_LATENCY_OFFSET_MS as f64, MAX_LATENCY_OFFSET_MS as f64);
            let slider = EditableSlider::add_row(
                &st.latency_box,
                &title,
                &format!("Current offset: {}", format_latency_ms(offset_usec)),
                MIN_LATENCY_OFFSET_MS as f64,
                MAX_LATENCY_OFFSET_MS as f64,
                5.0,
                init_ms,
                1.0,
                0,
                Some("ms"),
            )
            .with_default(0.0);
            let suppress = Rc::clone(&st.suppress_ui);
            let st_weak = Rc::downgrade(state);
            slider.connect_changed(move |ms_val| {
                if suppress.get() {
                    return;
                }
                let Some(rc) = st_weak.upgrade() else {
                    return;
                };
                let usec = (ms_val.round() as i64) * 1000;
                let client = rc.borrow().client.clone();
                if let Some(client) = client {
                    client.set_card_port_latency(card_idx, &port_name, usec);
                }
            });
        }
        st.latency_box.show_all();
    }
}

/* ── Live Meter & Test State Tick (30 FPS ONLY while visible) ─────────────── */

fn update_meters_tick(state: &Rc<RefCell<SoundPageState>>) {
    let (client_opt, out_muted, in_muted) = {
        let st = state.borrow();
        if !st.visible {
            return;
        }
        let om = st.snapshot.default_sink().is_some_and(|s| s.muted);
        let im = st
            .snapshot
            .default_source(st.prefs.show_monitor_sources)
            .is_some_and(|s| s.muted);
        (st.client.clone(), om, im)
    };

    let Some(client) = client_opt else {
        return;
    };
    let meters: SoundMeters = client.read_meters();

    let st = state.borrow();
    st.out_meter.update(meters.output_peak as f64, out_muted);
    st.in_meter.update(meters.input_peak as f64, in_muted);

    for (idx, row) in &st.playback_rows {
        if let Some(meter) = row.meter.as_ref() {
            let peak = meters.stream_peaks.get(idx).copied().unwrap_or(0.0) as f64;
            meter.update(peak, row.muted_cell.get());
        }
    }

    // Highlight actively sounding speaker test channel pill
    for (pos, btn) in &st.out_test_buttons {
        let ctx = btn.style_context();
        if meters.speaker_test_active && meters.speaker_test_channel == Some(*pos) {
            ctx.add_class("kanso-display-pill-active");
        } else {
            ctx.remove_class("kanso-display-pill-active");
        }
    }

    // Update Mic Test button & live status text
    match meters.mic_test_state {
        MicTestState::Idle => {
            st.in_mic_test_btn.set_label("Test Mic");
            st.in_mic_test_btn
                .style_context()
                .remove_class("kanso-btn-active");
            st.in_mic_test_status.set_visible(false);
        }
        MicTestState::Recording => {
            let secs = (meters.mic_test_progress * 4.0).clamp(0.0, 4.0);
            st.in_mic_test_btn.set_label("Play Now");
            st.in_mic_test_btn
                .style_context()
                .add_class("kanso-btn-active");
            st.in_mic_test_status
                .set_text(&format!("Recording sample… {secs:.1}s / 4.0s"));
            st.in_mic_test_status.set_visible(true);
        }
        MicTestState::Playing => {
            let pct = (meters.mic_test_progress * 100.0).round() as u32;
            st.in_mic_test_btn.set_label("Stop");
            st.in_mic_test_btn
                .style_context()
                .add_class("kanso-btn-active");
            st.in_mic_test_status
                .set_text(&format!("Playing back recording… {pct}%"));
            st.in_mic_test_status.set_visible(true);
        }
    }
}

/* ── Main Page Builder ────────────────────────────────────────────────────── */

pub fn build_sound_page(paths: KansoPaths) -> BuiltPage {
    let (container, scrolled, body, footer) = make_page_scaffold_with_undo(
        "Sound",
        "Control output and input devices, live audio levels, per-application volume routing, speaker tests, and hardware profiles.",
        "Connecting to PipeWire audio server…",
    );

    let initial_prefs = load_sound_preferences(&paths);
    let max_vol = initial_prefs.max_volume_percent() as f64;
    let init_tick = if initial_prefs.over_amplification {
        Some(STANDARD_MAX_VOLUME_PERCENT as f64)
    } else {
        None
    };

    // ── Disconnected Banner ─────────────────────────────────────────────────
    let disconnected_box = GtkBox::new(Orientation::Horizontal, 10);
    disconnected_box
        .style_context()
        .add_class("kanso-info-banner");
    disconnected_box
        .style_context()
        .add_class("kanso-info-banner-warn");
    disconnected_box.set_no_show_all(true);
    disconnected_box.set_visible(false);

    let disc_icon = Image::from_icon_name(Some("dialog-warning-symbolic"), IconSize::Menu);
    disc_icon.set_pixel_size(18);
    let disc_lbl = Label::new(Some(
        "Unable to connect to PipeWire / PulseAudio. Ensure pipewire.service and wireplumber.service are running.",
    ));
    disc_lbl.set_halign(Align::Start);
    disc_lbl.set_xalign(0.0);
    disc_lbl.set_hexpand(true);
    disc_lbl.set_line_wrap(true);
    disc_lbl.style_context().add_class("kanso-caption");

    let reconnect_btn = Button::with_label("Reconnect");
    reconnect_btn.set_valign(Align::Center);
    reconnect_btn
        .style_context()
        .add_class("kanso-btn-secondary");

    disconnected_box.pack_start(&disc_icon, false, false, 0);
    disconnected_box.pack_start(&disc_lbl, true, true, 0);
    disconnected_box.pack_end(&reconnect_btn, false, false, 0);
    disconnected_box.foreach(|w| w.show_all());
    body.pack_start(&disconnected_box, false, false, 0);

    // ── Card 1: Output (`#output`) ──────────────────────────────────────────
    let output_card = GtkBox::new(Orientation::Vertical, 12);
    output_card.style_context().add_class("kanso-card");

    let out_header = GtkBox::new(Orientation::Horizontal, 8);
    let out_heading = Label::new(Some("Output"));
    out_heading.set_halign(Align::Start);
    out_heading.set_xalign(0.0);
    out_heading.set_hexpand(true);
    out_heading.style_context().add_class("kanso-subheading");
    out_heading.style_context().add_class("kanso-card-title");

    let out_db_lbl = Label::new(Some("—"));
    out_db_lbl.set_valign(Align::Center);
    out_db_lbl.style_context().add_class("kanso-micro");
    out_db_lbl.style_context().add_class("kanso-muted");

    let out_state_badge = Label::new(Some("Connecting"));
    out_state_badge.set_valign(Align::Center);
    out_state_badge
        .style_context()
        .add_class("kanso-micro-strong");
    out_state_badge
        .style_context()
        .add_class("kanso-badge-neutral");

    out_header.pack_start(&out_heading, true, true, 0);
    out_header.pack_end(&out_state_badge, false, false, 0);
    out_header.pack_end(&out_db_lbl, false, false, 0);
    output_card.pack_start(&out_header, false, false, 0);

    let out_meter = LevelMeterWidget::new(9, false);
    output_card.pack_start(&out_meter.area, false, false, 0);

    let out_devices_box = GtkBox::new(Orientation::Vertical, 6);
    output_card.pack_start(&out_devices_box, false, false, 0);

    let out_controls_box = GtkBox::new(Orientation::Vertical, 12);
    add_card_separator(&out_controls_box);

    // Output Volume row
    let (out_vol_row, out_vol_ctrl) = make_setting_row(
        "Output Volume",
        "Master volume for the active output device",
    );
    let out_mute_btn = Button::new();
    out_mute_btn.set_relief(gtk::ReliefStyle::None);
    out_mute_btn.set_focus_on_click(false);
    out_mute_btn.set_tooltip_text(Some("Mute / Unmute output"));
    out_mute_btn
        .style_context()
        .add_class("kanso-sound-mute-btn");
    let out_mute_icon = Image::from_icon_name(Some("audio-volume-high-symbolic"), IconSize::Menu);
    out_mute_icon.set_pixel_size(16);
    out_mute_btn.set_image(Some(&out_mute_icon));

    let out_scale = Scale::with_range(Orientation::Horizontal, 0.0, max_vol, 1.0);
    out_scale.set_draw_value(false);
    out_scale.set_width_request(156);
    out_scale.set_digits(0);
    out_scale.set_round_digits(0);
    disable_scroll_wheel(&out_scale);
    let out_scale_tick = Rc::new(Cell::new(init_tick));
    attach_scale_tick(&out_scale, Rc::clone(&out_scale_tick));

    let out_vol_field = NumericValueField::new(Some("%"), 58);
    out_vol_field.entry.set_text("0");

    out_vol_ctrl.pack_start(&out_mute_btn, false, false, 0);
    out_vol_ctrl.pack_start(&out_scale, false, false, 0);
    out_vol_ctrl.pack_start(&out_vol_field.root, false, false, 0);
    out_controls_box.pack_start(&out_vol_row, false, false, 0);

    // Output Port dropdown (shown dynamically when >= 2 ports)
    let (out_port_row, out_port_ctrl) = make_setting_row(
        "Output Port",
        "Physical connector or jack on the active output device",
    );
    let out_port_dd = DropdownButton::new(&["Default"], "Default");
    out_port_dd.set_width(180);
    out_port_ctrl.pack_start(&out_port_dd.button, false, false, 0);
    out_port_row.set_no_show_all(true);
    out_port_row.foreach(|w| w.show_all());
    out_port_row.set_visible(false);
    out_controls_box.pack_start(&out_port_row, false, false, 0);

    // Output Balance slider
    let (out_bal_row, out_bal_ctrl) = make_setting_row(
        "Left / Right Balance",
        "Right-click slider to recenter balance",
    );
    let out_bal_scale = Scale::with_range(Orientation::Horizontal, -1.0, 1.0, 0.01);
    out_bal_scale.set_draw_value(false);
    out_bal_scale.set_width_request(156);
    out_bal_scale.set_value(0.0);
    disable_scroll_wheel(&out_bal_scale);
    attach_scale_tick(&out_bal_scale, Rc::new(Cell::new(Some(0.0))));

    let out_bal_lbl = Label::new(Some("Center"));
    out_bal_lbl.set_width_chars(10);
    out_bal_lbl.set_xalign(1.0);
    out_bal_lbl
        .style_context()
        .add_class("kanso-caption-strong");
    out_bal_lbl.style_context().add_class("kanso-value-badge");

    out_bal_ctrl.pack_start(&out_bal_scale, false, false, 0);
    out_bal_ctrl.pack_start(&out_bal_lbl, false, false, 0);
    out_bal_row.set_no_show_all(true);
    out_bal_row.foreach(|w| w.show_all());
    out_bal_row.set_visible(false);
    out_controls_box.pack_start(&out_bal_row, false, false, 0);

    // Expandable Individual Output Channels
    let (out_channels_toggle_row, out_channels_toggle_ctrl) = make_setting_row(
        "Individual Channels",
        "Unlock fine-grained per-channel output volumes",
    );
    let out_channels_toggle = ToggleButton::with_label("Show Channels");
    out_channels_toggle.set_focus_on_click(false);
    out_channels_toggle
        .style_context()
        .add_class("kanso-btn-secondary");
    out_channels_toggle_ctrl.pack_start(&out_channels_toggle, false, false, 0);
    out_channels_toggle_row.set_no_show_all(true);
    out_channels_toggle_row.foreach(|w| w.show_all());
    out_channels_toggle_row.set_visible(false);
    out_controls_box.pack_start(&out_channels_toggle_row, false, false, 0);

    let out_channels_box = GtkBox::new(Orientation::Vertical, 8);
    out_channels_box
        .style_context()
        .add_class("kanso-preview-box");
    out_channels_box.set_no_show_all(true);
    out_channels_box.set_visible(false);
    out_controls_box.pack_start(&out_channels_box, false, false, 0);

    // Inline Speaker Test Panel
    let out_test_row = GtkBox::new(Orientation::Vertical, 8);
    out_test_row.set_no_show_all(true);
    let (out_test_hdr, out_test_hdr_ctrl) = make_setting_row(
        "Test Speakers",
        "Play an isolated identification chime on any channel",
    );
    let out_test_sweep_btn = Button::with_label("Test All");
    out_test_sweep_btn.set_focus_on_click(false);
    out_test_sweep_btn
        .style_context()
        .add_class("kanso-btn-secondary");
    out_test_hdr_ctrl.pack_start(&out_test_sweep_btn, false, false, 0);
    out_test_row.pack_start(&out_test_hdr, false, false, 0);

    let out_test_flow = FlowBox::new();
    out_test_flow.set_selection_mode(SelectionMode::None);
    out_test_flow.set_column_spacing(6);
    out_test_flow.set_row_spacing(6);
    out_test_flow.set_homogeneous(false);
    out_test_flow.set_max_children_per_line(6);
    out_test_flow.style_context().add_class("kanso-pill-flow");
    out_test_row.pack_start(&out_test_flow, false, false, 0);
    out_test_row.foreach(|w| w.show_all());
    out_test_row.set_visible(false);
    out_controls_box.pack_start(&out_test_row, false, false, 0);

    output_card.pack_start(&out_controls_box, false, false, 0);
    body.pack_start(&output_card, false, false, 0);

    // ── Card 2: Input / Microphone (`#input`) ───────────────────────────────
    let input_card = GtkBox::new(Orientation::Vertical, 12);
    input_card.style_context().add_class("kanso-card");

    let in_header = GtkBox::new(Orientation::Horizontal, 8);
    let in_heading = Label::new(Some("Input"));
    in_heading.set_halign(Align::Start);
    in_heading.set_xalign(0.0);
    in_heading.set_hexpand(true);
    in_heading.style_context().add_class("kanso-subheading");
    in_heading.style_context().add_class("kanso-card-title");

    let in_db_lbl = Label::new(Some("—"));
    in_db_lbl.set_valign(Align::Center);
    in_db_lbl.style_context().add_class("kanso-micro");
    in_db_lbl.style_context().add_class("kanso-muted");

    let in_state_badge = Label::new(Some("Connecting"));
    in_state_badge.set_valign(Align::Center);
    in_state_badge
        .style_context()
        .add_class("kanso-micro-strong");
    in_state_badge
        .style_context()
        .add_class("kanso-badge-neutral");

    let in_mic_test_btn = Button::with_label("Test Mic");
    in_mic_test_btn.set_focus_on_click(false);
    in_mic_test_btn.set_tooltip_text(Some(
        "Record a short 4-second microphone sample and play it back cleanly without feedback",
    ));
    in_mic_test_btn
        .style_context()
        .add_class("kanso-btn-secondary");
    in_mic_test_btn.set_sensitive(false);

    in_header.pack_start(&in_heading, true, true, 0);
    in_header.pack_end(&in_mic_test_btn, false, false, 0);
    in_header.pack_end(&in_state_badge, false, false, 0);
    in_header.pack_end(&in_db_lbl, false, false, 0);
    input_card.pack_start(&in_header, false, false, 0);

    let in_meter = LevelMeterWidget::new(9, true);
    input_card.pack_start(&in_meter.area, false, false, 0);

    let in_mic_test_status = Label::new(None);
    in_mic_test_status.set_halign(Align::Start);
    in_mic_test_status.set_xalign(0.0);
    in_mic_test_status
        .style_context()
        .add_class("kanso-caption");
    in_mic_test_status
        .style_context()
        .add_class("kanso-status-ok");
    in_mic_test_status.set_no_show_all(true);
    in_mic_test_status.set_visible(false);
    input_card.pack_start(&in_mic_test_status, false, false, 0);

    let in_devices_box = GtkBox::new(Orientation::Vertical, 6);
    input_card.pack_start(&in_devices_box, false, false, 0);

    let in_controls_box = GtkBox::new(Orientation::Vertical, 12);
    add_card_separator(&in_controls_box);

    // Input Volume row
    let (in_vol_row, in_vol_ctrl) = make_setting_row(
        "Input Volume",
        "Microphone capture gain for the active input device",
    );
    let in_mute_btn = Button::new();
    in_mute_btn.set_relief(gtk::ReliefStyle::None);
    in_mute_btn.set_focus_on_click(false);
    in_mute_btn.set_tooltip_text(Some("Mute / Unmute microphone"));
    in_mute_btn
        .style_context()
        .add_class("kanso-sound-mute-btn");
    let in_mute_icon =
        Image::from_icon_name(Some("microphone-sensitivity-high-symbolic"), IconSize::Menu);
    in_mute_icon.set_pixel_size(16);
    in_mute_btn.set_image(Some(&in_mute_icon));

    let in_scale = Scale::with_range(Orientation::Horizontal, 0.0, max_vol, 1.0);
    in_scale.set_draw_value(false);
    in_scale.set_width_request(156);
    in_scale.set_digits(0);
    in_scale.set_round_digits(0);
    disable_scroll_wheel(&in_scale);
    let in_scale_tick = Rc::new(Cell::new(init_tick));
    attach_scale_tick(&in_scale, Rc::clone(&in_scale_tick));

    let in_vol_field = NumericValueField::new(Some("%"), 58);
    in_vol_field.entry.set_text("0");

    in_vol_ctrl.pack_start(&in_mute_btn, false, false, 0);
    in_vol_ctrl.pack_start(&in_scale, false, false, 0);
    in_vol_ctrl.pack_start(&in_vol_field.root, false, false, 0);
    in_controls_box.pack_start(&in_vol_row, false, false, 0);

    // Input Port dropdown
    let (in_port_row, in_port_ctrl) =
        make_setting_row("Input Port", "Physical microphone jack or line-in source");
    let in_port_dd = DropdownButton::new(&["Default"], "Default");
    in_port_dd.set_width(180);
    in_port_ctrl.pack_start(&in_port_dd.button, false, false, 0);
    in_port_row.set_no_show_all(true);
    in_port_row.foreach(|w| w.show_all());
    in_port_row.set_visible(false);
    in_controls_box.pack_start(&in_port_row, false, false, 0);

    // Input Balance
    let (in_bal_row, in_bal_ctrl) = make_setting_row(
        "Input Balance",
        "Right-click slider to recenter stereo capture",
    );
    let in_bal_scale = Scale::with_range(Orientation::Horizontal, -1.0, 1.0, 0.01);
    in_bal_scale.set_draw_value(false);
    in_bal_scale.set_width_request(156);
    in_bal_scale.set_value(0.0);
    disable_scroll_wheel(&in_bal_scale);
    attach_scale_tick(&in_bal_scale, Rc::new(Cell::new(Some(0.0))));

    let in_bal_lbl = Label::new(Some("Center"));
    in_bal_lbl.set_width_chars(10);
    in_bal_lbl.set_xalign(1.0);
    in_bal_lbl.style_context().add_class("kanso-caption-strong");
    in_bal_lbl.style_context().add_class("kanso-value-badge");

    in_bal_ctrl.pack_start(&in_bal_scale, false, false, 0);
    in_bal_ctrl.pack_start(&in_bal_lbl, false, false, 0);
    in_bal_row.set_no_show_all(true);
    in_bal_row.foreach(|w| w.show_all());
    in_bal_row.set_visible(false);
    in_controls_box.pack_start(&in_bal_row, false, false, 0);

    // Expandable Individual Input Channels
    let (in_channels_toggle_row, in_channels_toggle_ctrl) = make_setting_row(
        "Individual Input Channels",
        "Adjust left/right or multi-channel interface gain separately",
    );
    let in_channels_toggle = ToggleButton::with_label("Show Channels");
    in_channels_toggle.set_focus_on_click(false);
    in_channels_toggle
        .style_context()
        .add_class("kanso-btn-secondary");
    in_channels_toggle_ctrl.pack_start(&in_channels_toggle, false, false, 0);
    in_channels_toggle_row.set_no_show_all(true);
    in_channels_toggle_row.foreach(|w| w.show_all());
    in_channels_toggle_row.set_visible(false);
    in_controls_box.pack_start(&in_channels_toggle_row, false, false, 0);

    let in_channels_box = GtkBox::new(Orientation::Vertical, 8);
    in_channels_box
        .style_context()
        .add_class("kanso-preview-box");
    in_channels_box.set_no_show_all(true);
    in_channels_box.set_visible(false);
    in_controls_box.pack_start(&in_channels_box, false, false, 0);

    input_card.pack_start(&in_controls_box, false, false, 0);
    body.pack_start(&input_card, false, false, 0);

    // ── Card 3: Volume Mixer — Applications (`#apps`) ───────────────────────
    let apps_card = make_card(
        "Volume Mixer",
        Some("Control per-application playback volume, mute state, and live device routing."),
    );

    let playback_empty_lbl = Label::new(Some("No applications are currently playing audio."));
    playback_empty_lbl.set_halign(Align::Start);
    playback_empty_lbl.set_xalign(0.0);
    playback_empty_lbl
        .style_context()
        .add_class("kanso-caption");
    playback_empty_lbl.style_context().add_class("kanso-muted");
    apps_card.pack_start(&playback_empty_lbl, false, false, 0);

    let playback_list_box = GtkBox::new(Orientation::Vertical, 8);
    apps_card.pack_start(&playback_list_box, false, false, 0);

    let recording_section_box = GtkBox::new(Orientation::Vertical, 8);
    recording_section_box.set_no_show_all(true);
    add_card_separator(&recording_section_box);
    let rec_hdr = Label::new(Some("RECORDING APPLICATIONS"));
    rec_hdr.set_halign(Align::Start);
    rec_hdr.set_xalign(0.0);
    rec_hdr.style_context().add_class("kanso-overline");
    rec_hdr.style_context().add_class("kanso-muted");
    recording_section_box.pack_start(&rec_hdr, false, false, 0);
    let recording_list_box = GtkBox::new(Orientation::Vertical, 8);
    recording_section_box.pack_start(&recording_list_box, false, false, 0);
    recording_section_box.foreach(|w| w.show_all());
    recording_section_box.set_visible(false);
    apps_card.pack_start(&recording_section_box, false, false, 0);

    body.pack_start(&apps_card, false, false, 0);

    // ── Card 4: Hardware & Profiles (`#hardware`) ───────────────────────────
    let hardware_card = make_card(
        "Audio Hardware & Profiles",
        Some("Select audio card profiles (Stereo, Surround, HDMI, Bluetooth A2DP/HFP, Pro Audio, or Off) and tune port sync latency."),
    );

    let cards_empty_lbl = Label::new(Some("No audio hardware cards reported by PipeWire."));
    cards_empty_lbl.set_halign(Align::Start);
    cards_empty_lbl.style_context().add_class("kanso-caption");
    cards_empty_lbl.style_context().add_class("kanso-muted");
    hardware_card.pack_start(&cards_empty_lbl, false, false, 0);

    let cards_box = GtkBox::new(Orientation::Vertical, 10);
    hardware_card.pack_start(&cards_box, false, false, 0);

    let (latency_toggle_row, latency_toggle_ctrl) = make_setting_row(
        "Port Latency Offset",
        "Fine-tune audio/video lip-sync delay for Bluetooth headsets or HDMI displays",
    );
    let latency_toggle = ToggleButton::with_label("Configure");
    latency_toggle.set_focus_on_click(false);
    latency_toggle
        .style_context()
        .add_class("kanso-btn-secondary");
    latency_toggle_ctrl.pack_start(&latency_toggle, false, false, 0);
    latency_toggle_row.set_no_show_all(true);
    latency_toggle_row.foreach(|w| w.show_all());
    latency_toggle_row.set_visible(false);
    hardware_card.pack_start(&latency_toggle_row, false, false, 0);

    let latency_box = GtkBox::new(Orientation::Vertical, 10);
    latency_box.style_context().add_class("kanso-preview-box");
    latency_box.set_no_show_all(true);
    latency_box.set_visible(false);
    hardware_card.pack_start(&latency_box, false, false, 0);

    body.pack_start(&hardware_card, false, false, 0);

    // ── Card 5: Sound Preferences & System Audio (`#advanced`) ──────────────
    let advanced_card = make_card(
        "Sound Preferences & System Audio",
        Some(
            "System-wide volume ceiling, alert cues, loopback visibility, and audio engine status.",
        ),
    );

    let (boost_row, boost_ctrl) = make_setting_row(
        "Over-Amplification (Up to 150%)",
        "Unlock software volume boost above 100% for quiet media or headsets",
    );
    let boost_switch = Switch::new();
    boost_switch.set_active(initial_prefs.over_amplification);
    boost_ctrl.pack_start(&boost_switch, false, false, 0);
    advanced_card.pack_start(&boost_row, false, false, 0);

    let (monitors_row, monitors_ctrl) = make_setting_row(
        "Show Monitor (Loopback) Inputs",
        "Expose output monitor sources in Input Devices and recording routing menus",
    );
    let monitors_switch = Switch::new();
    monitors_switch.set_active(initial_prefs.show_monitor_sources);
    monitors_ctrl.pack_start(&monitors_switch, false, false, 0);
    advanced_card.pack_start(&monitors_row, false, false, 0);

    add_card_separator(&advanced_card);

    let (event_row, event_ctrl) = make_setting_row(
        "System Alert Sounds",
        "Play subtle audio cues for desktop notifications and dialog alerts",
    );
    let alert_preview_btn = Button::new();
    let alert_preview_box = GtkBox::new(Orientation::Horizontal, 6);
    let alert_preview_icon =
        Image::from_icon_name(Some("media-playback-start-symbolic"), IconSize::Menu);
    alert_preview_icon.set_pixel_size(14);
    let alert_preview_lbl = Label::new(Some("Preview"));
    alert_preview_box.pack_start(&alert_preview_icon, false, false, 0);
    alert_preview_box.pack_start(&alert_preview_lbl, false, false, 0);
    alert_preview_btn.add(&alert_preview_box);
    alert_preview_btn.set_focus_on_click(false);
    alert_preview_btn
        .style_context()
        .add_class("kanso-btn-secondary");

    let event_sounds_switch = Switch::new();
    event_sounds_switch.set_active(initial_prefs.event_sounds_enabled);
    event_ctrl.pack_start(&alert_preview_btn, false, false, 0);
    event_ctrl.pack_start(&event_sounds_switch, false, false, 0);
    advanced_card.pack_start(&event_row, false, false, 0);

    let (feedback_row, feedback_ctrl) = make_setting_row(
        "UI Interaction Feedback Sounds",
        "Play subtle click/focus sounds for GTK interface events when supported",
    );
    let feedback_sounds_switch = Switch::new();
    feedback_sounds_switch.set_active(initial_prefs.input_feedback_sounds);
    feedback_ctrl.pack_start(&feedback_sounds_switch, false, false, 0);
    advanced_card.pack_start(&feedback_row, false, false, 0);

    add_card_separator(&advanced_card);

    // Engine info + quick links
    let info_box = GtkBox::new(Orientation::Vertical, 6);
    info_box.style_context().add_class("kanso-preview-box");

    let srv_line = GtkBox::new(Orientation::Horizontal, 12);
    let srv_k = Label::new(Some("Audio Engine"));
    srv_k.set_halign(Align::Start);
    srv_k.set_hexpand(true);
    srv_k.style_context().add_class("kanso-caption");
    srv_k.style_context().add_class("kanso-muted");
    let server_val_lbl = Label::new(Some("Connecting…"));
    server_val_lbl.set_halign(Align::End);
    server_val_lbl.set_ellipsize(EllipsizeMode::End);
    server_val_lbl
        .style_context()
        .add_class("kanso-caption-strong");
    srv_line.pack_start(&srv_k, true, true, 0);
    srv_line.pack_end(&server_val_lbl, false, false, 0);

    let fmt_line = GtkBox::new(Orientation::Horizontal, 12);
    let fmt_k = Label::new(Some("Default Mix Format"));
    fmt_k.set_halign(Align::Start);
    fmt_k.set_hexpand(true);
    fmt_k.style_context().add_class("kanso-caption");
    fmt_k.style_context().add_class("kanso-muted");
    let format_val_lbl = Label::new(Some("—"));
    format_val_lbl.set_halign(Align::End);
    format_val_lbl.set_ellipsize(EllipsizeMode::End);
    format_val_lbl
        .style_context()
        .add_class("kanso-caption-strong");
    fmt_line.pack_start(&fmt_k, true, true, 0);
    fmt_line.pack_end(&format_val_lbl, false, false, 0);

    info_box.pack_start(&srv_line, false, false, 0);
    info_box.pack_start(&fmt_line, false, false, 0);
    advanced_card.pack_start(&info_box, false, false, 0);

    let actions_row = GtkBox::new(Orientation::Horizontal, 8);
    let bt_btn = Button::with_label("Bluetooth Devices");
    bt_btn.set_focus_on_click(false);
    bt_btn.style_context().add_class("kanso-btn-secondary");
    bt_btn.connect_clicked(|_| navigate_to_page("bluetooth"));

    let taskbar_btn = Button::with_label("Taskbar Audio Widget");
    taskbar_btn.set_focus_on_click(false);
    taskbar_btn.style_context().add_class("kanso-btn-secondary");
    taskbar_btn.connect_clicked(|_| navigate_to_page("taskbar#modules"));

    let reset_prefs_btn = Button::with_label("Reset Defaults");
    reset_prefs_btn.set_focus_on_click(false);
    reset_prefs_btn
        .style_context()
        .add_class("kanso-btn-secondary");

    actions_row.pack_start(&bt_btn, false, false, 0);
    actions_row.pack_start(&taskbar_btn, false, false, 0);
    actions_row.pack_end(&reset_prefs_btn, false, false, 0);
    advanced_card.pack_start(&actions_row, false, false, 0);

    body.pack_start(&advanced_card, false, false, 0);

    // ── Shared State Initialization ─────────────────────────────────────────
    let initial_undo = SoundUndoState::from_live(&initial_prefs, &SoundSnapshot::default());
    let suppress_ui = Rc::new(Cell::new(false));
    let out_dragging = Rc::new(Cell::new(false));
    let out_last_write: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
    let out_bal_dragging = Rc::new(Cell::new(false));
    let out_bal_last_write: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
    let in_dragging = Rc::new(Cell::new(false));
    let in_last_write: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
    let in_bal_dragging = Rc::new(Cell::new(false));
    let in_bal_last_write: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
    let out_port_names = Rc::new(RefCell::new(Vec::new()));
    let in_port_names = Rc::new(RefCell::new(Vec::new()));

    let state = Rc::new(RefCell::new(SoundPageState {
        paths: paths.clone(),
        prefs: initial_prefs,
        snapshot: SoundSnapshot::default(),
        client: None,
        footer: footer.clone(),
        history: UndoStack::new(initial_undo),
        history_initialized: false,
        suppress_ui: Rc::clone(&suppress_ui),
        visible: false,
        out_dragging: Rc::clone(&out_dragging),
        out_last_write: Rc::clone(&out_last_write),
        out_bal_dragging: Rc::clone(&out_bal_dragging),
        out_bal_last_write: Rc::clone(&out_bal_last_write),
        in_dragging: Rc::clone(&in_dragging),
        in_last_write: Rc::clone(&in_last_write),
        in_bal_dragging: Rc::clone(&in_bal_dragging),
        in_bal_last_write: Rc::clone(&in_bal_last_write),
        sweep_timer: None,
        sweep_queue: Vec::new(),
        meter_timer: None,
        disconnected_box: disconnected_box.clone(),
        out_state_badge,
        out_db_lbl,
        out_meter,
        out_devices_box,
        out_devices_sig: String::new(),
        out_controls_box,
        out_mute_btn: out_mute_btn.clone(),
        out_mute_icon: out_mute_icon.clone(),
        out_scale: out_scale.clone(),
        out_scale_tick,
        out_vol_field: out_vol_field.clone(),
        out_port_row,
        out_port_dd: out_port_dd.clone(),
        out_port_names: Rc::clone(&out_port_names),
        out_port_sig: String::new(),
        out_bal_row,
        out_bal_scale: out_bal_scale.clone(),
        out_bal_lbl: out_bal_lbl.clone(),
        out_channels_toggle_row,
        out_channels_toggle: out_channels_toggle.clone(),
        out_channels_box: out_channels_box.clone(),
        out_channels_sig: String::new(),
        out_channel_sliders: Vec::new(),
        out_test_row,
        out_test_flow,
        out_test_sweep_btn: out_test_sweep_btn.clone(),
        out_test_buttons: Vec::new(),
        out_test_sig: String::new(),
        in_state_badge,
        in_db_lbl,
        in_mic_test_btn: in_mic_test_btn.clone(),
        in_mic_test_status,
        in_meter,
        in_devices_box,
        in_devices_sig: String::new(),
        in_controls_box,
        in_mute_btn: in_mute_btn.clone(),
        in_mute_icon: in_mute_icon.clone(),
        in_scale: in_scale.clone(),
        in_scale_tick,
        in_vol_field: in_vol_field.clone(),
        in_port_row,
        in_port_dd: in_port_dd.clone(),
        in_port_names: Rc::clone(&in_port_names),
        in_port_sig: String::new(),
        in_bal_row,
        in_bal_scale: in_bal_scale.clone(),
        in_bal_lbl: in_bal_lbl.clone(),
        in_channels_toggle_row,
        in_channels_toggle: in_channels_toggle.clone(),
        in_channels_box: in_channels_box.clone(),
        in_channels_sig: String::new(),
        in_channel_sliders: Vec::new(),
        playback_empty_lbl,
        playback_list_box,
        playback_rows: HashMap::new(),
        recording_section_box,
        recording_list_box,
        recording_rows: HashMap::new(),
        cards_box,
        cards_empty_lbl,
        cards_sig: String::new(),
        latency_toggle_row,
        latency_toggle: latency_toggle.clone(),
        latency_box: latency_box.clone(),
        latency_sig: String::new(),
        boost_switch: boost_switch.clone(),
        monitors_switch: monitors_switch.clone(),
        event_sounds_switch: event_sounds_switch.clone(),
        feedback_sounds_switch: feedback_sounds_switch.clone(),
        server_val_lbl,
        format_val_lbl,
    }));

    // ── Connect Live PipeWire / PulseAudio Threaded Bridge (Zero Polling) ───
    let pending_snap: Arc<Mutex<Option<SoundSnapshot>>> = Arc::new(Mutex::new(None));
    let dispatch_scheduled = Arc::new(AtomicBool::new(false));
    let alive = Arc::new(AtomicBool::new(true));

    // Thread-local weak pointer to the GTK page state so the background PulseAudio thread
    // can schedule zero-polling main-thread snapshot delivery cleanly without `Send` widgets.
    thread_local! {
        static SOUND_PAGE_SLOTS: RefCell<HashMap<u64, std::rc::Weak<RefCell<SoundPageState>>>> =
            RefCell::new(HashMap::new());
    }
    static NEXT_SLOT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let slot_id = NEXT_SLOT_ID.fetch_add(1, Ordering::Relaxed);
    SOUND_PAGE_SLOTS.with(|m| {
        m.borrow_mut().insert(slot_id, Rc::downgrade(&state));
    });

    let client = {
        let pending = Arc::clone(&pending_snap);
        let scheduled = Arc::clone(&dispatch_scheduled);
        let alive_cb = Arc::clone(&alive);
        Rc::new(LiveSoundClient::new(move |snap| {
            if !alive_cb.load(Ordering::SeqCst) {
                return;
            }
            if let Ok(mut guard) = pending.lock() {
                *guard = Some(snap);
            }
            if !scheduled.swap(true, Ordering::SeqCst) {
                let pending_ui = Arc::clone(&pending);
                let scheduled_ui = Arc::clone(&scheduled);
                let alive_ui = Arc::clone(&alive_cb);
                glib::MainContext::default().invoke(move || {
                    scheduled_ui.store(false, Ordering::SeqCst);
                    if !alive_ui.load(Ordering::SeqCst) {
                        return;
                    }
                    let latest = pending_ui.lock().ok().and_then(|mut g| g.take());
                    if let Some(snap) = latest {
                        let target = SOUND_PAGE_SLOTS
                            .with(|m| m.borrow().get(&slot_id).and_then(|w| w.upgrade()));
                        if let Some(rc) = target {
                            sync_snapshot_to_ui(&rc, snap);
                        }
                    }
                });
            }
        }))
    };
    state.borrow_mut().client = Some(Rc::clone(&client));

    // ── Lifecycle: Activate Peak Meters ONLY When Sound Page Is Mapped ──────
    {
        let st_ref = Rc::clone(&state);
        container.connect_map(move |_| {
            let mut st = st_ref.borrow_mut();
            st.visible = true;
            if let Some(c) = st.client.as_ref() {
                c.set_meters_active(true);
                c.refresh();
            }
            if st.meter_timer.is_none() {
                let weak = Rc::downgrade(&st_ref);
                st.meter_timer = Some(glib::timeout_add_local(
                    Duration::from_millis(METER_TICK_MS),
                    move || {
                        let Some(rc) = weak.upgrade() else {
                            return glib::ControlFlow::Break;
                        };
                        if !rc.borrow().visible {
                            rc.borrow_mut().meter_timer = None;
                            return glib::ControlFlow::Break;
                        }
                        update_meters_tick(&rc);
                        glib::ControlFlow::Continue
                    },
                ));
            }
        });
    }
    {
        let st_ref = Rc::clone(&state);
        container.connect_unmap(move |_| {
            let mut st = st_ref.borrow_mut();
            st.visible = false;
            stop_speaker_sweep(&mut st);
            if let Some(id) = st.meter_timer.take() {
                id.remove();
            }
            if let Some(c) = st.client.as_ref() {
                c.set_meters_active(false);
            }
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let alive_destroy = Arc::clone(&alive);
        container.connect_destroy(move |_| {
            alive_destroy.store(false, Ordering::SeqCst);
            SOUND_PAGE_SLOTS.with(|m| {
                m.borrow_mut().remove(&slot_id);
            });
            let mut st = st_ref.borrow_mut();
            st.visible = false;
            stop_speaker_sweep(&mut st);
            if let Some(id) = st.meter_timer.take() {
                id.remove();
            }
            st.client = None;
        });
    }

    // ── Wire Reconnect Button ───────────────────────────────────────────────
    {
        let st_ref = Rc::clone(&state);
        reconnect_btn.connect_clicked(move |_| {
            if let Some(c) = st_ref.borrow().client.clone() {
                c.refresh();
            }
        });
    }

    // ── Wire Output Controls ────────────────────────────────────────────────
    {
        let d = Rc::clone(&out_dragging);
        out_scale.connect_button_press_event(move |_, _| {
            d.set(true);
            glib::Propagation::Proceed
        });
    }
    {
        let d = Rc::clone(&out_dragging);
        let lw = Rc::clone(&out_last_write);
        let st_ref = Rc::clone(&state);
        out_scale.connect_button_release_event(move |_, _| {
            d.set(false);
            lw.set(Some(Instant::now()));
            commit_undo_snapshot(&st_ref);
            glib::Propagation::Proceed
        });
    }
    {
        let lw = Rc::clone(&out_last_write);
        let suppress = Rc::clone(&suppress_ui);
        let st_ref = Rc::clone(&state);
        let field = out_vol_field.clone();
        let m_icon = out_mute_icon.clone();
        out_scale.connect_value_changed(move |sc| {
            let raw = sc.value().round().max(0.0) as u32;
            if suppress.get() {
                if !field.entry.has_focus() {
                    field.entry.set_text(&raw.to_string());
                }
                return;
            }
            let (max_v, over_amp, sink_opt, client) = {
                let s = st_ref.borrow();
                (
                    s.prefs.max_volume_percent(),
                    s.prefs.over_amplification,
                    s.snapshot.default_sink().cloned(),
                    s.client.clone(),
                )
            };
            // Subtle magnetic detent at 100% when Over-Amplification (150%) is active
            let pct = if over_amp && (98..=102).contains(&raw) {
                if raw != 100 {
                    suppress.set(true);
                    sc.set_value(100.0);
                    suppress.set(false);
                }
                100
            } else {
                raw.min(max_v)
            };

            if !field.entry.has_focus() {
                field.entry.set_text(&pct.to_string());
            }
            lw.set(Some(Instant::now()));
            if let Some(sink) = sink_opt {
                m_icon
                    .set_from_icon_name(Some(output_volume_icon(pct, sink.muted)), IconSize::Menu);
                if let Some(c) = client {
                    c.set_sink_volume(sink.index, pct);
                }
            }
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        let sc = out_scale.clone();
        let lw = Rc::clone(&out_last_write);
        let commit_field = Rc::new(move |entry: &gtk::Entry| {
            if suppress.get() {
                return;
            }
            let raw_txt = entry.text();
            let digits = raw_txt.trim().trim_end_matches('%').trim();
            let (max_v, sink_opt, client) = {
                let s = st_ref.borrow();
                (
                    s.prefs.max_volume_percent(),
                    s.snapshot.default_sink().cloned(),
                    s.client.clone(),
                )
            };
            if let Ok(parsed) = digits.parse::<f64>() {
                let pct = parsed.round().clamp(0.0, max_v as f64) as u32;
                lw.set(Some(Instant::now()));
                suppress.set(true);
                sc.set_value(pct as f64);
                entry.set_text(&pct.to_string());
                suppress.set(false);
                if let Some(sink) = sink_opt {
                    if let Some(c) = client {
                        c.set_sink_volume(sink.index, pct);
                    }
                    commit_undo_snapshot(&st_ref);
                }
            } else if let Some(sink) = sink_opt {
                entry.set_text(&sink.volume_percent.min(max_v).to_string());
            }
        });
        {
            let f = Rc::clone(&commit_field);
            out_vol_field.entry.connect_activate(move |e| f(e));
        }
        {
            let f = Rc::clone(&commit_field);
            out_vol_field.entry.connect_focus_out_event(move |e, _| {
                f(e);
                glib::Propagation::Proceed
            });
        }
    }
    {
        let st_ref = Rc::clone(&state);
        let lw = Rc::clone(&out_last_write);
        out_mute_btn.connect_clicked(move |_| {
            commit_undo_snapshot(&st_ref);
            lw.set(Some(Instant::now()));
            let (sink_opt, client) = {
                let s = st_ref.borrow();
                (s.snapshot.default_sink().cloned(), s.client.clone())
            };
            if let Some(sink) = sink_opt {
                let next = !sink.muted;
                if let Some(c) = client {
                    c.set_sink_mute(sink.index, next);
                }
            }
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        let pnames = Rc::clone(&out_port_names);
        out_port_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            let Some(port_name) = pnames.borrow().get(idx).cloned() else {
                return;
            };
            let (sink_opt, client) = {
                let s = st_ref.borrow();
                (s.snapshot.default_sink().cloned(), s.client.clone())
            };
            if let (Some(sink), Some(c)) = (sink_opt, client) {
                c.set_sink_port(sink.index, &port_name);
            }
        });
    }
    {
        let d = Rc::clone(&out_bal_dragging);
        let lw = Rc::clone(&out_bal_last_write);
        let st_ref = Rc::clone(&state);
        out_bal_scale.connect_button_press_event(move |sc, ev| {
            if ev.button() == 3 {
                lw.set(Some(Instant::now()));
                sc.set_value(0.0);
                commit_undo_snapshot(&st_ref);
                return glib::Propagation::Stop;
            }
            d.set(true);
            glib::Propagation::Proceed
        });
    }
    {
        let d = Rc::clone(&out_bal_dragging);
        let lw = Rc::clone(&out_bal_last_write);
        let st_ref = Rc::clone(&state);
        out_bal_scale.connect_button_release_event(move |_, _| {
            d.set(false);
            lw.set(Some(Instant::now()));
            commit_undo_snapshot(&st_ref);
            glib::Propagation::Proceed
        });
    }
    {
        let lw = Rc::clone(&out_bal_last_write);
        let suppress = Rc::clone(&suppress_ui);
        let st_ref = Rc::clone(&state);
        let lbl = out_bal_lbl.clone();
        out_bal_scale.connect_value_changed(move |sc| {
            let mut val = sc.value().clamp(-1.0, 1.0);
            if val.abs() < 0.045 {
                val = 0.0;
            }
            lbl.set_text(&format_balance(val));
            if suppress.get() {
                return;
            }
            lw.set(Some(Instant::now()));
            let (sink_opt, client) = {
                let s = st_ref.borrow();
                (s.snapshot.default_sink().cloned(), s.client.clone())
            };
            if let (Some(sink), Some(c)) = (sink_opt, client) {
                c.set_sink_balance(sink.index, val);
            }
        });
    }
    {
        let ch_box = out_channels_box.clone();
        out_channels_toggle.connect_toggled(move |btn| {
            let active = btn.is_active();
            ch_box.set_visible(active);
            btn.set_label(if active {
                "Hide Channels"
            } else {
                "Show Channels"
            });
        });
    }
    {
        let st_ref = Rc::clone(&state);
        out_test_sweep_btn.connect_clicked(move |btn| {
            let is_running = st_ref.borrow().sweep_timer.is_some();
            if is_running {
                stop_speaker_sweep(&mut st_ref.borrow_mut());
                return;
            }
            let queue: Vec<(String, i32)> = {
                let s = st_ref.borrow();
                match s.snapshot.default_sink() {
                    Some(sink) => sink
                        .channels
                        .iter()
                        .map(|ch| (sink.name.clone(), ch.position))
                        .collect(),
                    None => Vec::new(),
                }
            };
            if queue.is_empty() {
                return;
            }
            {
                let mut s = st_ref.borrow_mut();
                stop_speaker_sweep(&mut s);
                s.sweep_queue = queue;
            }
            btn.set_label("Stop");
            btn.style_context().add_class("kanso-btn-active");
            start_next_sweep_step(&st_ref);
        });
    }

    // ── Wire Input Controls ─────────────────────────────────────────────────
    {
        let st_ref = Rc::clone(&state);
        in_mic_test_btn.connect_clicked(move |_| {
            let (client_opt, src_name, sink_name) = {
                let s = st_ref.borrow();
                let src = s
                    .snapshot
                    .default_source(s.prefs.show_monitor_sources)
                    .map(|x| x.name.clone());
                let snk = s.snapshot.default_sink().map(|x| x.name.clone());
                (s.client.clone(), src, snk)
            };
            let Some(client) = client_opt else {
                return;
            };
            match client.read_meters().mic_test_state {
                MicTestState::Idle => {
                    client.start_mic_test(src_name.as_deref(), sink_name.as_deref());
                }
                MicTestState::Recording => {
                    client.finish_mic_recording();
                }
                MicTestState::Playing => {
                    client.stop_mic_test();
                }
            }
        });
    }
    {
        let d = Rc::clone(&in_dragging);
        in_scale.connect_button_press_event(move |_, _| {
            d.set(true);
            glib::Propagation::Proceed
        });
    }
    {
        let d = Rc::clone(&in_dragging);
        let lw = Rc::clone(&in_last_write);
        let st_ref = Rc::clone(&state);
        in_scale.connect_button_release_event(move |_, _| {
            d.set(false);
            lw.set(Some(Instant::now()));
            commit_undo_snapshot(&st_ref);
            glib::Propagation::Proceed
        });
    }
    {
        let lw = Rc::clone(&in_last_write);
        let suppress = Rc::clone(&suppress_ui);
        let st_ref = Rc::clone(&state);
        let field = in_vol_field.clone();
        in_scale.connect_value_changed(move |sc| {
            let raw = sc.value().round().max(0.0) as u32;
            if suppress.get() {
                if !field.entry.has_focus() {
                    field.entry.set_text(&raw.to_string());
                }
                return;
            }
            let (max_v, over_amp, src_opt, client) = {
                let s = st_ref.borrow();
                (
                    s.prefs.max_volume_percent(),
                    s.prefs.over_amplification,
                    s.snapshot
                        .default_source(s.prefs.show_monitor_sources)
                        .cloned(),
                    s.client.clone(),
                )
            };
            let pct = if over_amp && (98..=102).contains(&raw) {
                if raw != 100 {
                    suppress.set(true);
                    sc.set_value(100.0);
                    suppress.set(false);
                }
                100
            } else {
                raw.min(max_v)
            };

            if !field.entry.has_focus() {
                field.entry.set_text(&pct.to_string());
            }
            lw.set(Some(Instant::now()));
            if let (Some(src), Some(c)) = (src_opt, client) {
                c.set_source_volume(src.index, pct);
            }
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        let sc = in_scale.clone();
        let lw = Rc::clone(&in_last_write);
        let commit_field = Rc::new(move |entry: &gtk::Entry| {
            if suppress.get() {
                return;
            }
            let raw_txt = entry.text();
            let digits = raw_txt.trim().trim_end_matches('%').trim();
            let (max_v, src_opt, client) = {
                let s = st_ref.borrow();
                (
                    s.prefs.max_volume_percent(),
                    s.snapshot
                        .default_source(s.prefs.show_monitor_sources)
                        .cloned(),
                    s.client.clone(),
                )
            };
            if let Ok(parsed) = digits.parse::<f64>() {
                let pct = parsed.round().clamp(0.0, max_v as f64) as u32;
                lw.set(Some(Instant::now()));
                suppress.set(true);
                sc.set_value(pct as f64);
                entry.set_text(&pct.to_string());
                suppress.set(false);
                if let Some(src) = src_opt {
                    if let Some(c) = client {
                        c.set_source_volume(src.index, pct);
                    }
                    commit_undo_snapshot(&st_ref);
                }
            } else if let Some(src) = src_opt {
                entry.set_text(&src.volume_percent.min(max_v).to_string());
            }
        });
        {
            let f = Rc::clone(&commit_field);
            in_vol_field.entry.connect_activate(move |e| f(e));
        }
        {
            let f = Rc::clone(&commit_field);
            in_vol_field.entry.connect_focus_out_event(move |e, _| {
                f(e);
                glib::Propagation::Proceed
            });
        }
    }
    {
        let st_ref = Rc::clone(&state);
        let lw = Rc::clone(&in_last_write);
        in_mute_btn.connect_clicked(move |_| {
            commit_undo_snapshot(&st_ref);
            lw.set(Some(Instant::now()));
            let (src_opt, client) = {
                let s = st_ref.borrow();
                (
                    s.snapshot
                        .default_source(s.prefs.show_monitor_sources)
                        .cloned(),
                    s.client.clone(),
                )
            };
            if let (Some(src), Some(c)) = (src_opt, client) {
                c.set_source_mute(src.index, !src.muted);
            }
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        let pnames = Rc::clone(&in_port_names);
        in_port_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            let Some(port_name) = pnames.borrow().get(idx).cloned() else {
                return;
            };
            let (src_opt, client) = {
                let s = st_ref.borrow();
                (
                    s.snapshot
                        .default_source(s.prefs.show_monitor_sources)
                        .cloned(),
                    s.client.clone(),
                )
            };
            if let (Some(src), Some(c)) = (src_opt, client) {
                c.set_source_port(src.index, &port_name);
            }
        });
    }
    {
        let d = Rc::clone(&in_bal_dragging);
        let lw = Rc::clone(&in_bal_last_write);
        let st_ref = Rc::clone(&state);
        in_bal_scale.connect_button_press_event(move |sc, ev| {
            if ev.button() == 3 {
                lw.set(Some(Instant::now()));
                sc.set_value(0.0);
                commit_undo_snapshot(&st_ref);
                return glib::Propagation::Stop;
            }
            d.set(true);
            glib::Propagation::Proceed
        });
    }
    {
        let d = Rc::clone(&in_bal_dragging);
        let lw = Rc::clone(&in_bal_last_write);
        let st_ref = Rc::clone(&state);
        in_bal_scale.connect_button_release_event(move |_, _| {
            d.set(false);
            lw.set(Some(Instant::now()));
            commit_undo_snapshot(&st_ref);
            glib::Propagation::Proceed
        });
    }
    {
        let lw = Rc::clone(&in_bal_last_write);
        let suppress = Rc::clone(&suppress_ui);
        let st_ref = Rc::clone(&state);
        let lbl = in_bal_lbl.clone();
        in_bal_scale.connect_value_changed(move |sc| {
            let mut val = sc.value().clamp(-1.0, 1.0);
            if val.abs() < 0.045 {
                val = 0.0;
            }
            lbl.set_text(&format_balance(val));
            if suppress.get() {
                return;
            }
            lw.set(Some(Instant::now()));
            let (src_opt, client) = {
                let s = st_ref.borrow();
                (
                    s.snapshot
                        .default_source(s.prefs.show_monitor_sources)
                        .cloned(),
                    s.client.clone(),
                )
            };
            if let (Some(src), Some(c)) = (src_opt, client) {
                c.set_source_balance(src.index, val);
            }
        });
    }
    {
        let ch_box = in_channels_box.clone();
        in_channels_toggle.connect_toggled(move |btn| {
            let active = btn.is_active();
            ch_box.set_visible(active);
            btn.set_label(if active {
                "Hide Channels"
            } else {
                "Show Channels"
            });
        });
    }
    {
        let lbox = latency_box.clone();
        latency_toggle.connect_toggled(move |btn| {
            let active = btn.is_active();
            lbox.set_visible(active);
            btn.set_label(if active { "Hide" } else { "Configure" });
        });
    }

    // ── Wire Preferences & Alert Preview ────────────────────────────────────
    let save_prefs = {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        Rc::new(
            move |mutator: Box<dyn FnOnce(&mut SoundPreferences)>, msg: &str| {
                if suppress.get() {
                    return;
                }
                let (paths, new_prefs, snap) = {
                    let mut s = st_ref.borrow_mut();
                    suppress.set(true);
                    mutator(&mut s.prefs);
                    update_slider_upper_bounds(&s);
                    suppress.set(false);
                    (s.paths.clone(), s.prefs.clone(), s.snapshot.clone())
                };
                match apply_sound_preferences(&paths, &new_prefs, false) {
                    Ok(_) => {
                        commit_undo_snapshot(&st_ref);
                        sync_snapshot_to_ui(&st_ref, snap);
                        st_ref.borrow().footer.set_status_ok(msg);
                    }
                    Err(err) => {
                        st_ref
                            .borrow()
                            .footer
                            .set_status_warn(&format!("Failed to save sound preferences: {err}"));
                    }
                }
            },
        )
    };

    {
        let sp = Rc::clone(&save_prefs);
        let suppress = Rc::clone(&suppress_ui);
        let st_ref = Rc::clone(&state);
        boost_switch.connect_state_set(move |_, enabled| {
            if suppress.get() {
                return glib::Propagation::Proceed;
            }
            sp(
                Box::new(move |p| p.over_amplification = enabled),
                if enabled {
                    "Over-amplification enabled (up to 150%)"
                } else {
                    "Over-amplification disabled (100% ceiling)"
                },
            );
            // Clamp active output/input back to 100% if boost was turned off while above 100%
            if !enabled {
                let (sink, src, client) = {
                    let s = st_ref.borrow();
                    (
                        s.snapshot.default_sink().cloned(),
                        s.snapshot
                            .default_source(s.prefs.show_monitor_sources)
                            .cloned(),
                        s.client.clone(),
                    )
                };
                if let Some(c) = client {
                    if let Some(sk) = sink {
                        if sk.volume_percent > STANDARD_MAX_VOLUME_PERCENT {
                            c.set_sink_volume(sk.index, STANDARD_MAX_VOLUME_PERCENT);
                        }
                    }
                    if let Some(sr) = src {
                        if sr.volume_percent > STANDARD_MAX_VOLUME_PERCENT {
                            c.set_source_volume(sr.index, STANDARD_MAX_VOLUME_PERCENT);
                        }
                    }
                }
            }
            glib::Propagation::Proceed
        });
    }
    {
        let sp = Rc::clone(&save_prefs);
        monitors_switch.connect_state_set(move |_, enabled| {
            sp(
                Box::new(move |p| p.show_monitor_sources = enabled),
                if enabled {
                    "Showing loopback monitor sources"
                } else {
                    "Hiding loopback monitor sources"
                },
            );
            glib::Propagation::Proceed
        });
    }
    {
        let sp = Rc::clone(&save_prefs);
        event_sounds_switch.connect_state_set(move |_, enabled| {
            sp(
                Box::new(move |p| p.event_sounds_enabled = enabled),
                if enabled {
                    "System alert sounds enabled"
                } else {
                    "System alert sounds muted"
                },
            );
            glib::Propagation::Proceed
        });
    }
    {
        let sp = Rc::clone(&save_prefs);
        feedback_sounds_switch.connect_state_set(move |_, enabled| {
            sp(
                Box::new(move |p| p.input_feedback_sounds = enabled),
                if enabled {
                    "UI interaction feedback sounds enabled"
                } else {
                    "UI interaction feedback sounds disabled"
                },
            );
            glib::Propagation::Proceed
        });
    }
    {
        let st_ref = Rc::clone(&state);
        alert_preview_btn.connect_clicked(move |_| {
            let (sink_name, client) = {
                let s = st_ref.borrow();
                (
                    s.snapshot.default_sink().map(|x| x.name.clone()),
                    s.client.clone(),
                )
            };
            if let Some(c) = client {
                c.test_alert(sink_name.as_deref());
            }
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        reset_prefs_btn.connect_clicked(move |_| {
            let def = SoundPreferences::default();
            let (paths, sink, src, client, snap) = {
                let mut s = st_ref.borrow_mut();
                suppress.set(true);
                s.prefs = def.clone();
                s.boost_switch.set_active(def.over_amplification);
                s.monitors_switch.set_active(def.show_monitor_sources);
                s.event_sounds_switch.set_active(def.event_sounds_enabled);
                s.feedback_sounds_switch
                    .set_active(def.input_feedback_sounds);
                update_slider_upper_bounds(&s);
                suppress.set(false);
                (
                    s.paths.clone(),
                    s.snapshot.default_sink().cloned(),
                    s.snapshot.default_source(false).cloned(),
                    s.client.clone(),
                    s.snapshot.clone(),
                )
            };
            let _ = apply_sound_preferences(&paths, &def, false);
            if let Some(c) = client {
                if let Some(sk) = sink {
                    c.set_sink_balance(sk.index, 0.0);
                    if sk.volume_percent > STANDARD_MAX_VOLUME_PERCENT {
                        c.set_sink_volume(sk.index, STANDARD_MAX_VOLUME_PERCENT);
                    }
                }
                if let Some(sr) = src {
                    c.set_source_balance(sr.index, 0.0);
                    if sr.volume_percent > STANDARD_MAX_VOLUME_PERCENT {
                        c.set_source_volume(sr.index, STANDARD_MAX_VOLUME_PERCENT);
                    }
                }
            }
            commit_undo_snapshot(&st_ref);
            sync_snapshot_to_ui(&st_ref, snap);
            st_ref
                .borrow()
                .footer
                .set_status_ok("Sound preferences and balance reset to Kanso defaults");
        });
    }

    // ── Wire Undo / Redo Footer & Page Handle ───────────────────────────────
    let do_undo: Rc<dyn Fn() -> bool> = {
        let st_ref = Rc::clone(&state);
        Rc::new(move || {
            let next = st_ref.borrow_mut().history.undo();
            if let Some(target) = next {
                apply_undo_target(&st_ref, target, "Undid sound change");
                true
            } else {
                false
            }
        })
    };
    let do_redo: Rc<dyn Fn() -> bool> = {
        let st_ref = Rc::clone(&state);
        Rc::new(move || {
            let next = st_ref.borrow_mut().history.redo();
            if let Some(target) = next {
                apply_undo_target(&st_ref, target, "Redid sound change");
                true
            } else {
                false
            }
        })
    };
    let do_reset_undo: Rc<dyn Fn()> = {
        let st_ref = Rc::clone(&state);
        Rc::new(move || {
            let mut s = st_ref.borrow_mut();
            let base = SoundUndoState::from_live(&s.prefs, &s.snapshot);
            s.history.reset(base);
            s.footer.update_sensitivity(false, false);
        })
    };

    {
        let u = Rc::clone(&do_undo);
        footer.undo_btn.connect_clicked(move |_| {
            u();
        });
    }
    {
        let r = Rc::clone(&do_redo);
        footer.redo_btn.connect_clicked(move |_| {
            r();
        });
    }

    let reload_fn: Rc<dyn Fn()> = {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        Rc::new(move || {
            let fresh_prefs = load_sound_preferences(&st_ref.borrow().paths);
            {
                let mut s = st_ref.borrow_mut();
                suppress.set(true);
                s.prefs = fresh_prefs;
                s.boost_switch.set_active(s.prefs.over_amplification);
                s.monitors_switch.set_active(s.prefs.show_monitor_sources);
                s.event_sounds_switch
                    .set_active(s.prefs.event_sounds_enabled);
                s.feedback_sounds_switch
                    .set_active(s.prefs.input_feedback_sounds);
                update_slider_upper_bounds(&s);
                suppress.set(false);
            }
            if let Some(c) = st_ref.borrow().client.clone() {
                c.refresh();
            }
        })
    };

    let undo_handle = PageUndoHandle::new(
        {
            let u = Rc::clone(&do_undo);
            move || u()
        },
        {
            let r = Rc::clone(&do_redo);
            move || r()
        },
        {
            let x = Rc::clone(&do_reset_undo);
            move || x()
        },
    );

    BuiltPage {
        root: container.upcast::<Widget>(),
        scroller: scrolled,
        undo: Some(undo_handle),
        reload: Some(reload_fn),
        anchors: HashMap::new(),
    }
    .with_anchor("output", &output_card)
    .with_anchor("input", &input_card)
    .with_anchor("apps", &apps_card)
    .with_anchor("hardware", &hardware_card)
    .with_anchor("advanced", &advanced_card)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_ballistics_attack_decay_and_mute_cleanly() {
        let mut b = MeterBallistics::new(true);
        assert!(b.step(0.8, false));
        assert!(b.level > 0.45);
        assert!(b.peak_hold >= b.level);

        for _ in 0..40 {
            b.step(0.0, false);
        }
        assert!(b.level < 0.05);

        b.step(0.9, false);
        b.step(0.9, true);
        assert!(b.muted);
        assert!(b.level < 0.9);
    }
}
