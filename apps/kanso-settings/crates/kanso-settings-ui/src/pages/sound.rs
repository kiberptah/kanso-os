use crate::glint::{self, GlintOptions};
use crate::pages::sound_routing::{
    build_virtual_route_row, render_diagnostics_results, render_split_builder,
    render_virtual_add_panel, resolve_route_status_badge, SplitBuilderCallbacks, SplitBuilderDraft,
    VirtualAddCallbacks, VirtualAddView,
};
use crate::pages::{
    add_card_separator, bind_setting_label_highlight, disable_scroll_wheel,
    make_page_scaffold_with_undo, quiet_setting_row as make_setting_row, scroll_to_widget,
    BuiltPage, EditableSlider, NumericValueField, PageUndoHandle, UndoFooter,
};
use crate::window::navigate_to_page;
use gtk::cairo;
use gtk::gdk::RGBA;
use gtk::glib::{self, ControlFlow, SourceId};
use gtk::pango::EllipsizeMode;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DrawingArea, EventBox, FlowBox, IconSize, Image, Label,
    Orientation, Overlay, Scale, ScrolledWindow, SelectionMode, Separator, StateFlags, Switch,
    TickCallbackId, ToggleButton, Widget,
};
use kanso_settings_core::audio_routing::{
    apply_router_policy, build_default_stereo_pairs, clean_device_label, detect_patchbay_tool,
    detect_unsplit_multichannel_sinks, device_id_matches, enqueue_pending_split_volume_sync,
    evaluate_split_transition, find_card_for_pro_audio_preview, find_device_quirk,
    find_split_for_sink, get_mono_mic_mode, input_split_node_name, is_collapsed_split_parent,
    load_audio_routing_config, mark_sink_user_adjusted, mirror_node_name, query_router_status,
    reconcile_pending_split_volumes, reload_router, reset_wireplumber_state,
    rnnoise_ladspa_available, run_audio_diagnostics, save_audio_routing_config, set_mono_mic_mode,
    sort_output_sinks_for_display, split_channel_badge, split_pair_node_name, stable_card_match_id,
    stable_sink_device_match, stable_source_device_match, test_hardware_channels, unique_id,
    upsert_device_quirk, virtual_channel_node_name, AudioRoutingConfig, LatencyPreset, LdacQuality,
    MonoMicMode, PendingSplitVolumeSync, RouterStatus, SplitTransition, SplitTransitionStep,
    SplitVolumeAction,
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
use kanso_ui::{
    self as ui,
    settings::{disclosure, toggle, Summary},
    Action, Dropdown,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f64::consts::PI;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

thread_local! {
    static SOUND_PAGE_SLOTS: RefCell<HashMap<u64, std::rc::Weak<RefCell<SoundPageState>>>> =
        RefCell::new(HashMap::new());
}
static NEXT_SOUND_SLOT_ID: AtomicU64 = AtomicU64::new(1);

fn dispatch_to_sound_page(
    slot_id: u64,
    f: impl FnOnce(&Rc<RefCell<SoundPageState>>) + Send + 'static,
) {
    glib::idle_add_once(move || {
        let target = SOUND_PAGE_SLOTS.with(|m| m.borrow().get(&slot_id).and_then(|w| w.upgrade()));
        if let Some(rc) = target {
            f(&rc);
        }
    });
}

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
                let track = lookup_rgba(&ctx, "kanso_control_bg", RGBA::new(0.5, 0.5, 0.5, 0.12));
                let border = lookup_rgba(&ctx, "kanso_border", RGBA::new(0.5, 0.5, 0.5, 0.22));
                let subtle_border =
                    lookup_rgba(&ctx, "kanso_subtle_border", RGBA::new(0.5, 0.5, 0.5, 0.12));
                let fg_muted = lookup_rgba(&ctx, "kanso_fg_muted", RGBA::new(0.6, 0.6, 0.6, 0.5));

                let st = state.borrow();
                let radius = (h * 0.5).min(5.0);

                // Background rounded track
                rounded_rect_path(cr, 0.5, 0.5, (w - 1.0).max(1.0), (h - 1.0).max(1.0), radius);
                cr.set_source_rgba(track.red(), track.green(), track.blue(), track.alpha());
                let _ = cr.fill_preserve();
                cr.set_line_width(1.0);
                cr.set_source_rgba(border.red(), border.green(), border.blue(), border.alpha());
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
                        subtle_border.red(),
                        subtle_border.green(),
                        subtle_border.blue(),
                        subtle_border.alpha(),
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

/// Vsync-locked anti-aliased Cairo rotating loading ring drawn over frozen device lists.
/// Disconnects its frame-clock tick callback immediately when stopped so idle CPU is zero.
struct RotatingSpinner {
    area: DrawingArea,
    started_at: Rc<Cell<Option<Instant>>>,
    tick_id: RefCell<Option<TickCallbackId>>,
}

impl RotatingSpinner {
    fn new(size_px: i32) -> Self {
        let area = DrawingArea::new();
        area.set_size_request(size_px, size_px);
        area.set_halign(Align::Center);
        area.set_valign(Align::Center);

        let started_at: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        {
            let started = Rc::clone(&started_at);
            area.connect_draw(move |da, cr| {
                let w = da.allocated_width() as f64;
                let h = da.allocated_height() as f64;
                if w < 8.0 || h < 8.0 {
                    return glib::Propagation::Proceed;
                }

                let cx = w * 0.5;
                let cy = h * 0.5;
                let line_w = 2.8;
                let radius = (w.min(h) * 0.5 - line_w).max(5.0);

                let ctx = da.style_context();
                let accent = lookup_rgba(&ctx, "kanso_accent", RGBA::new(0.42, 0.54, 0.96, 1.0));
                let border = lookup_rgba(&ctx, "kanso_border", RGBA::new(0.55, 0.58, 0.65, 0.5));

                let elapsed = started
                    .get()
                    .map(|t0| t0.elapsed().as_secs_f64())
                    .unwrap_or(0.0);
                // Smooth 1.25 rev/sec rotation with subtle breathing arc sweep (120deg..240deg).
                let start_angle = elapsed * 2.0 * PI * 1.25 - PI * 0.5;
                let sweep = PI * (1.0 + 0.34 * (elapsed * 3.2).sin());

                let _ = cr.save();
                cr.set_line_width(line_w);

                // Subtle circular track ring
                cr.set_source_rgba(border.red(), border.green(), border.blue(), 0.45);
                cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
                let _ = cr.stroke();

                // Active rounded-cap rotating accent arc
                cr.set_line_cap(cairo::LineCap::Round);
                cr.set_source_rgba(accent.red(), accent.green(), accent.blue(), 0.96);
                cr.arc(cx, cy, radius, start_angle, start_angle + sweep);
                let _ = cr.stroke();

                let _ = cr.restore();
                glib::Propagation::Proceed
            });
        }

        Self {
            area,
            started_at,
            tick_id: RefCell::new(None),
        }
    }

    fn start(&self) {
        self.started_at.set(Some(Instant::now()));
        let anim_on = gtk::Settings::default()
            .map(|s| s.is_gtk_enable_animations())
            .unwrap_or(true);
        if anim_on && self.tick_id.borrow().is_none() {
            let tick = self.area.add_tick_callback(|w, _clock| {
                w.queue_draw();
                ControlFlow::Continue
            });
            *self.tick_id.borrow_mut() = Some(tick);
        }
        self.area.queue_draw();
    }

    fn stop(&self) {
        if let Some(tick) = self.tick_id.borrow_mut().take() {
            tick.remove();
        }
        self.started_at.set(None);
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
    routing: AudioRoutingConfig,
    default_sink: String,
    default_source: String,
    sink_states: BTreeMap<u32, (u32, bool, i32)>,
    source_states: BTreeMap<u32, (u32, bool, i32)>,
    card_profiles: BTreeMap<u32, String>,
}

impl SoundUndoState {
    fn from_live(
        prefs: &SoundPreferences,
        routing: &AudioRoutingConfig,
        snap: &SoundSnapshot,
    ) -> Self {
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
            routing: routing.clone(),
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
    route_dd: Dropdown,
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
    slot_id: u64,
    scrolled: ScrolledWindow,
    paths: KansoPaths,
    prefs: SoundPreferences,
    routing: AudioRoutingConfig,
    router_status: RouterStatus,
    snapshot: SoundSnapshot,
    client: Option<Rc<LiveSoundClient>>,
    footer: UndoFooter,
    history: UndoStack<SoundUndoState>,
    history_initialized: bool,
    suppress_ui: Rc<Cell<bool>>,
    visible: bool,
    show_raw_hardware: bool,
    split_draft: Rc<RefCell<Option<SplitBuilderDraft>>>,
    pending_split_volumes: Vec<PendingSplitVolumeSync>,
    split_transition: Option<SplitTransition>,
    split_transition_timer: Option<SourceId>,
    split_transition_completion_msg: Option<String>,
    pending_glint_sinks: HashSet<String>,
    pending_pro_audio_open: Option<(u32, String, Instant)>,
    virtual_add_view: VirtualAddView,
    expanded_quirk_cards: HashSet<String>,
    hardware_card_widgets: Vec<(String, String, GtkBox)>,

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
    out_raw_toggle: ToggleButton,
    out_summary: Summary,
    out_state_badge: Label,
    out_db_lbl: Label,
    out_meter: LevelMeterWidget,
    out_mc_banner: GtkBox,
    out_mc_title_lbl: Label,
    out_mc_target_sink: Rc<Cell<Option<u32>>>,
    out_split_builder_box: GtkBox,
    out_devices_box: GtkBox,
    out_loading_overlay: EventBox,
    out_loading_spinner: RotatingSpinner,
    out_devices_sig: String,
    out_options: gtk::Expander,
    out_mute_btn: Button,
    out_mute_icon: Image,
    out_scale: Scale,
    out_scale_tick: Rc<Cell<Option<f64>>>,
    out_vol_field: NumericValueField,
    out_port_row: GtkBox,
    out_port_dd: Dropdown,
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
    in_summary: Summary,
    in_state_badge: Label,
    in_db_lbl: Label,
    in_mic_test_btn: Button,
    in_mic_test_status: Label,
    in_meter: LevelMeterWidget,
    in_devices_box: GtkBox,
    in_devices_sig: String,
    in_options: gtk::Expander,
    in_mute_btn: Button,
    in_mute_icon: Image,
    in_scale: Scale,
    in_scale_tick: Rc<Cell<Option<f64>>>,
    in_vol_field: NumericValueField,
    in_port_row: GtkBox,
    in_port_dd: Dropdown,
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
    in_mono_mic_row: GtkBox,
    in_mono_mic_dd: Dropdown,
    in_mono_mic_target: Rc<RefCell<Option<(String, String)>>>,
    in_rnnoise_switch: Switch,
    in_vad_row: GtkBox,
    in_vad_slider: EditableSlider,
    in_aec_switch: Switch,
    in_bt_aec_warn: GtkBox,
    in_agc_block_switch: Switch,

    /* Applications mixer widgets */
    playback_empty_lbl: Label,
    playback_list_box: GtkBox,
    playback_rows: HashMap<u32, StreamRowWidgets>,
    recording_section_box: GtkBox,
    recording_list_box: GtkBox,
    recording_rows: HashMap<u32, StreamRowWidgets>,

    /* Virtual devices & routing widgets (#routing) */
    routing_add_toggle: ToggleButton,
    routing_add_panel: GtkBox,
    routing_empty_lbl: Label,
    routing_list_box: GtkBox,
    routing_sig: String,

    /* Hardware & profiles widgets */
    cards_box: GtkBox,
    cards_empty_lbl: Label,
    cards_sig: String,
    latency_toggle_row: GtkBox,
    latency_toggle: ToggleButton,
    latency_box: GtkBox,
    latency_sig: String,
    bt_policy_sep: Separator,
    bt_policy_toggle_row: GtkBox,
    bt_policy_toggle: ToggleButton,
    bt_policy_box: GtkBox,
    bt_hfp_switch: Switch,
    bt_ldac_dd: Dropdown,
    bt_le_disable_switch: Switch,

    /* Preferences & engine summary widgets */
    boost_switch: Switch,
    monitors_switch: Switch,
    event_sounds_switch: Switch,
    feedback_sounds_switch: Switch,
    latency_preset_dd: Dropdown,
    diag_run_btn: Button,
    diag_box: GtkBox,
    reset_audio_state_btn: Button,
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
    let btn = ui::styled(Button::new(), "ku-choice");
    btn.set_hexpand(true);
    ui::focus::side_mark(&btn);
    if is_default {
        btn.style_context().add_class("ku-current");
    }
    if let Some(a) = btn.accessible() {
        a.set_name(title);
        a.set_description(&if is_default {
            format!("Default device. {meta}")
        } else {
            meta.to_owned()
        });
    }
    let row = ui::row();
    let icon = ui::icon(icon_name);
    icon.set_pixel_size(18);
    row.add(&icon);
    let name = ui::label(title, "kanso-body-lg");
    name.set_ellipsize(EllipsizeMode::End);
    let details = ui::column(2);
    details.set_valign(Align::Center);
    details.add(&name);
    if !meta.is_empty() {
        let description = ui::label(meta, "kanso-caption ku-muted");
        description.set_ellipsize(EllipsizeMode::End);
        details.add(&description);
    }
    btn.set_tooltip_text(Some(&format!("{title}\n{meta}")));
    row.pack_start(&details, true, true, 0);
    if is_default {
        row.add(&ui::icon("object-select-symbolic"));
    }
    btn.add(&row);
    btn.connect_clicked(move |_| on_activate());
    btn
}

fn set_parent_card_highlight(
    state: &Rc<RefCell<SoundPageState>>,
    parent_match: &str,
    active: bool,
) {
    if parent_match.trim().is_empty() {
        return;
    }
    let st = state.borrow();
    for (bus_id, card_name, widget) in &st.hardware_card_widgets {
        if device_id_matches(parent_match, bus_id, card_name, "") {
            let ctx = widget.style_context();
            if active {
                ctx.add_class("kanso-sound-parent-highlight");
            } else {
                ctx.remove_class("kanso-sound-parent-highlight");
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn make_output_device_row(
    state: &Rc<RefCell<SoundPageState>>,
    icon_name: &str,
    title: &str,
    meta: &str,
    pill_badge: Option<&str>,
    parent_match: Option<String>,
    is_default: bool,
    on_activate: impl Fn() + 'static,
) -> Button {
    let caption = match pill_badge {
        Some(pill) => format!("{pill} · {meta}"),
        None => meta.to_owned(),
    };
    let btn = make_device_row_button(icon_name, title, &caption, is_default, on_activate);

    if let Some(pm) = parent_match {
        let pm_enter = pm.clone();
        let st_enter = Rc::downgrade(state);
        btn.connect_enter_notify_event(move |_, _| {
            if let Some(rc) = st_enter.upgrade() {
                set_parent_card_highlight(&rc, &pm_enter, true);
            }
            glib::Propagation::Proceed
        });
        let st_leave = Rc::downgrade(state);
        btn.connect_leave_notify_event(move |_, _| {
            if let Some(rc) = st_leave.upgrade() {
                set_parent_card_highlight(&rc, &pm, false);
            }
            glib::Propagation::Proceed
        });
    }

    btn
}

/// Builds a tree-grouped container for a split interface's output pairs:
/// a single parent header with one Edit button on top, indented child rows below,
/// and anti-aliased Cairo tree connector lines flowing from the header to each child.
fn build_split_output_tree_group(
    state: &Rc<RefCell<SoundPageState>>,
    split_id: String,
    device_label: &str,
    device_match: String,
    child_buttons: Vec<Button>,
) -> GtkBox {
    let group = GtkBox::new(Orientation::Vertical, 4);
    group.set_hexpand(true);
    group.style_context().add_class("kanso-sound-split-tree");

    let header_ev = EventBox::new();
    header_ev.set_visible_window(false);
    {
        let pm_enter = device_match.clone();
        let st_enter = Rc::downgrade(state);
        header_ev.connect_enter_notify_event(move |_, _| {
            if let Some(rc) = st_enter.upgrade() {
                set_parent_card_highlight(&rc, &pm_enter, true);
            }
            glib::Propagation::Proceed
        });
        let st_leave = Rc::downgrade(state);
        header_ev.connect_leave_notify_event(move |_, _| {
            if let Some(rc) = st_leave.upgrade() {
                set_parent_card_highlight(&rc, &device_match, false);
            }
            glib::Propagation::Proceed
        });
    }

    let header_row = GtkBox::new(Orientation::Horizontal, 8);
    header_row
        .style_context()
        .add_class("kanso-sound-split-tree-header");

    let header_icon = Image::from_icon_name(Some("view-dual-symbolic"), IconSize::Menu);
    header_icon.set_pixel_size(15);
    header_icon.set_margin_start(4);
    header_icon.set_valign(Align::Center);
    header_icon.style_context().add_class("kanso-muted");

    let title_text = if device_label.trim().is_empty() {
        "Split Audio Interface"
    } else {
        device_label.trim()
    };
    let title_lbl = Label::new(Some(title_text));
    title_lbl.set_halign(Align::Start);
    title_lbl.set_xalign(0.0);
    title_lbl.set_ellipsize(EllipsizeMode::End);
    title_lbl.style_context().add_class("kanso-caption-strong");

    let pair_count = child_buttons.len();
    let count_lbl = Label::new(Some(&format!(
        "· {} {}",
        pair_count,
        if pair_count == 1 { "pair" } else { "pairs" }
    )));
    count_lbl.set_halign(Align::Start);
    count_lbl.set_valign(Align::Center);
    count_lbl.style_context().add_class("kanso-caption");
    count_lbl.style_context().add_class("kanso-muted");

    let edit_btn = Button::new();
    edit_btn.set_relief(gtk::ReliefStyle::None);
    edit_btn.set_focus_on_click(false);
    edit_btn.set_valign(Align::Center);
    edit_btn.set_tooltip_text(Some("Edit stereo split pairs"));
    ui::set_action(&edit_btn, Action::Quiet);
    edit_btn.style_context().add_class("ku-icon");
    edit_btn.style_context().add_class("ku-compact");
    let edit_img = Image::from_icon_name(Some("document-edit-symbolic"), IconSize::Menu);
    edit_img.set_pixel_size(14);
    edit_btn.set_image(Some(&edit_img));
    {
        let st_weak = Rc::downgrade(state);
        edit_btn.connect_clicked(move |_| {
            if let Some(rc) = st_weak.upgrade() {
                open_split_builder_for_existing(&rc, &split_id);
            }
        });
    }

    header_row.pack_start(&header_icon, false, false, 0);
    header_row.pack_start(&title_lbl, false, true, 0);
    header_row.pack_start(&count_lbl, false, false, 0);
    header_row.pack_end(&edit_btn, false, false, 0);
    header_ev.add(&header_row);
    group.pack_start(&header_ev, false, false, 0);

    let children_box = GtkBox::new(Orientation::Vertical, 6);
    children_box.set_hexpand(true);
    for btn in &child_buttons {
        btn.set_margin_start(26);
        children_box.pack_start(btn, false, false, 0);
    }
    group.pack_start(&children_box, false, false, 0);

    // Draw continuous rounded-elbow tree connectors from beneath the header icon to each child row.
    {
        let icon_ref = header_icon.clone();
        let rows_ref = child_buttons;
        group.connect_draw(move |grp, cr| {
            let Some((ix, iy)) = icon_ref.translate_coordinates(grp, 0, 0) else {
                return glib::Propagation::Proceed;
            };
            let iw = icon_ref.allocated_width();
            let ih = icon_ref.allocated_height();
            if iw <= 0 || ih <= 0 {
                return glib::Propagation::Proceed;
            }

            let trunk_x = (ix as f64 + iw as f64 * 0.5).floor() + 0.5;
            let trunk_start_y = (iy as f64 + ih as f64 + 4.0).floor() + 0.5;

            let mut targets: Vec<(f64, f64)> = Vec::with_capacity(rows_ref.len());
            for row_btn in &rows_ref {
                if let Some((bx, by)) = row_btn.translate_coordinates(grp, 0, 0) {
                    let bh = row_btn.allocated_height();
                    if bh > 0 {
                        let end_x = (bx as f64).floor() - 1.0;
                        let mid_y = (by as f64 + bh as f64 * 0.5).floor() + 0.5;
                        if end_x > trunk_x + 2.0 && mid_y > trunk_start_y {
                            targets.push((end_x, mid_y));
                        }
                    }
                }
            }
            if targets.is_empty() {
                return glib::Propagation::Proceed;
            }

            let ctx = grp.style_context();
            let line_col = lookup_rgba(&ctx, "kanso_border_hi", RGBA::new(0.55, 0.58, 0.65, 0.72));
            let alpha = line_col.alpha().clamp(0.45, 0.82);

            let _ = cr.save();
            cr.set_source_rgba(line_col.red(), line_col.green(), line_col.blue(), alpha);
            cr.set_line_width(1.5);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_line_join(cairo::LineJoin::Round);

            let corner_r = 6.0_f64;
            let last_mid_y = targets[targets.len() - 1].1;
            let last_r = corner_r
                .min((targets[targets.len() - 1].0 - trunk_x).max(0.0))
                .min((last_mid_y - trunk_start_y).max(0.0));

            // Continuous vertical trunk from beneath header icon down to the final rounded elbow.
            let trunk_end_y = (last_mid_y - last_r).max(trunk_start_y);
            cr.move_to(trunk_x, trunk_start_y);
            cr.line_to(trunk_x, trunk_end_y);
            let _ = cr.stroke();

            // Rounded elbow branch (`├─` / `╰─`) into the vertical center of each child row.
            for &(end_x, mid_y) in &targets {
                let r = corner_r
                    .min((end_x - trunk_x).max(0.0))
                    .min((mid_y - trunk_start_y).max(0.0));
                if r >= 1.0 {
                    cr.move_to(trunk_x, mid_y - r);
                    cr.arc_negative(trunk_x + r, mid_y - r, r, PI, PI * 0.5);
                    cr.line_to(end_x, mid_y);
                } else {
                    cr.move_to(trunk_x, mid_y);
                    cr.line_to(end_x, mid_y);
                }
                let _ = cr.stroke();
            }

            let _ = cr.restore();
            glib::Propagation::Proceed
        });
    }

    group
}

fn sink_meta_line(s: &AudioSink, routing: &AudioRoutingConfig) -> String {
    let mut parts: Vec<String> = Vec::new();
    if s.kanso_managed {
        if let Some((sp, _)) = find_split_for_sink(s, routing) {
            if !sp.device_label.trim().is_empty() {
                parts.push(sp.device_label.clone());
            }
        } else if s.name.starts_with("kanso_mirror_") {
            parts.push("Simultaneous Output".to_string());
        } else if s.name.starts_with("kanso_vchan_") {
            parts.push("App Mixer Channel".to_string());
        } else {
            parts.push("Virtual".to_string());
        }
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
    record_sound_edit(state, |_| {});
}

// PulseAudio echoes a change asynchronously. Include the requested value in
// the history entry even when the last server snapshot still predates it.
fn record_sound_edit(state: &RefCell<SoundPageState>, edit: impl FnOnce(&mut SoundUndoState)) {
    let mut st = state.borrow_mut();
    let mut cur = SoundUndoState::from_live(&st.prefs, &st.routing, &st.snapshot);
    edit(&mut cur);
    st.history.record(cur);
    let (u, r) = (st.history.can_undo(), st.history.can_redo());
    st.footer.update_sensitivity(u, r);
}

enum LevelEdit {
    Volume(u32),
    Muted(bool),
    Balance(f64),
}

impl LevelEdit {
    fn apply(self, level: &mut (u32, bool, i32)) {
        match self {
            Self::Volume(v) => level.0 = v,
            Self::Muted(m) => level.1 = m,
            Self::Balance(b) => {
                level.2 = if b.abs() < 0.045 {
                    0
                } else {
                    (b * 100.).round() as i32
                }
            }
        }
    }
}

fn record_level(state: &RefCell<SoundPageState>, direction: PortDirection, edit: LevelEdit) {
    let index = {
        let st = state.borrow();
        match direction {
            PortDirection::Output => st.snapshot.default_sink().map(|s| s.index),
            PortDirection::Input => st
                .snapshot
                .default_source(st.prefs.show_monitor_sources)
                .map(|s| s.index),
        }
    };
    if let Some(index) = index {
        record_sound_edit(state, |next| {
            let levels = match direction {
                PortDirection::Output => &mut next.sink_states,
                PortDirection::Input => &mut next.source_states,
            };
            if let Some(level) = levels.get_mut(&index) {
                edit.apply(level);
            }
        });
    }
}

fn sync_routing_policy_widgets(st: &SoundPageState) {
    let vp = &st.routing.voice_processing;
    let rnnoise_on = vp.enabled && vp.noise_suppression;
    let aec_on = vp.enabled && vp.echo_cancel;
    st.in_rnnoise_switch.set_active(rnnoise_on);
    st.in_vad_row.set_visible(rnnoise_on);
    st.in_vad_slider.set_value_quiet(vp.vad_threshold as f64);
    st.in_aec_switch.set_active(aec_on);
    st.in_bt_aec_warn.set_visible(
        aec_on
            && st
                .snapshot
                .default_sink()
                .is_some_and(AudioSink::is_bluetooth),
    );
    st.in_agc_block_switch
        .set_active(st.routing.policy.block_webrtc_agc);

    st.bt_hfp_switch
        .set_active(st.routing.policy.bluetooth_autoswitch_hfp);
    st.bt_ldac_dd
        .set_label_quiet(LdacQuality::parse(&st.routing.policy.bluetooth_ldac_quality).label());
    st.bt_le_disable_switch
        .set_active(st.routing.policy.bluetooth_disable_le_audio);

    st.latency_preset_dd
        .set_label_quiet(LatencyPreset::parse(&st.routing.policy.latency_preset).label());
}

fn spawn_router_status_refresh(state: &Rc<RefCell<SoundPageState>>) {
    let (slot_id, is_live) = {
        let st = state.borrow();
        (st.slot_id, st.paths.is_live_home())
    };
    if !is_live {
        return;
    }
    thread::spawn(move || {
        let status = query_router_status();
        dispatch_to_sound_page(slot_id, move |rc| {
            {
                let mut st = rc.borrow_mut();
                st.router_status = status;
                st.routing_sig.clear();
            }
            let snap = rc.borrow().snapshot.clone();
            sync_snapshot_to_ui(rc, snap);
        });
    });
}

fn start_split_transition(
    state: &Rc<RefCell<SoundPageState>>,
    transition: SplitTransition,
    completion_msg: &str,
) {
    let status_lbl = transition.status_label.clone();
    {
        let mut st = state.borrow_mut();
        if !st.paths.is_live_home() {
            return;
        }
        if let Some(old_timer) = st.split_transition_timer.take() {
            old_timer.remove();
        }
        // Lock the devices list to its exact current height so WirePlumber teardown/re-enumeration
        // never shifts the page layout while the rotating loading overlay is displayed.
        let locked_h = st.out_devices_box.allocated_height();
        if locked_h > 0 {
            st.out_devices_box.set_size_request(-1, locked_h);
        }
        st.out_devices_box
            .style_context()
            .add_class("kanso-sound-devices-loading");
        st.out_loading_overlay.set_visible(true);
        st.out_loading_spinner.start();
        st.footer.set_status_ok(&status_lbl);
        st.split_transition = Some(transition);
        st.split_transition_completion_msg = Some(completion_msg.to_string());
    }

    let weak = Rc::downgrade(state);
    let tick_count = Cell::new(0u32);
    let timer_id = glib::timeout_add_local(Duration::from_millis(80), move || {
        let Some(rc) = weak.upgrade() else {
            return ControlFlow::Break;
        };
        let n = tick_count.get().wrapping_add(1);
        tick_count.set(n);

        let (step, refresh_client) = {
            let mut st = rc.borrow_mut();
            let st_mut = &mut *st;
            let step = evaluate_split_transition(
                &mut st_mut.split_transition,
                &st_mut.snapshot,
                &st_mut.pending_split_volumes,
                Instant::now(),
            );
            let client = if matches!(step, SplitTransitionStep::Pending) && n.is_multiple_of(5) {
                st_mut.client.clone()
            } else {
                None
            };
            (step, client)
        };

        if let Some(c) = refresh_client {
            c.refresh();
        }

        match step {
            SplitTransitionStep::Idle => {
                rc.borrow_mut().split_transition_timer = None;
                ControlFlow::Break
            }
            SplitTransitionStep::Pending => ControlFlow::Continue,
            SplitTransitionStep::Completed { highlight_nodes } => {
                rc.borrow_mut().split_transition_timer = None;
                complete_split_transition(&rc, highlight_nodes, true);
                ControlFlow::Break
            }
        }
    });
    state.borrow_mut().split_transition_timer = Some(timer_id);
}

fn teardown_split_transition_overlay(st: &mut SoundPageState, highlight_nodes: Vec<String>) {
    if let Some(timer) = st.split_transition_timer.take() {
        timer.remove();
    }
    st.split_transition = None;
    st.out_loading_spinner.stop();
    st.out_loading_overlay.set_visible(false);
    st.out_devices_box
        .style_context()
        .remove_class("kanso-sound-devices-loading");
    st.out_devices_box.set_size_request(-1, -1);
    st.pending_glint_sinks = highlight_nodes.into_iter().collect();
    st.out_devices_sig.clear();
    st.in_devices_sig.clear();
    st.routing_sig.clear();
    st.cards_sig.clear();
    st.out_channels_sig.clear();
    st.out_test_sig.clear();
}

fn complete_split_transition(
    state: &Rc<RefCell<SoundPageState>>,
    highlight_nodes: Vec<String>,
    refresh_ui: bool,
) {
    let (snap, completion_msg) = {
        let mut st = state.borrow_mut();
        teardown_split_transition_overlay(&mut st, highlight_nodes);
        (
            st.snapshot.clone(),
            st.split_transition_completion_msg.take(),
        )
    };
    if refresh_ui {
        sync_snapshot_to_ui(state, snap);
    }
    if let Some(msg) = completion_msg {
        state.borrow().footer.set_status_ok(&msg);
    }
}

fn persist_and_apply_routing(
    state: &Rc<RefCell<SoundPageState>>,
    apply_policy: bool,
    status_msg: &str,
) {
    let (paths, cfg, slot_id, snap, in_transition) = {
        let mut st = state.borrow_mut();
        let in_tr = st.split_transition.is_some();
        st.suppress_ui.set(true);
        sync_routing_policy_widgets(&st);
        if !in_tr {
            st.out_devices_sig.clear();
            st.routing_sig.clear();
        }
        st.suppress_ui.set(false);
        (
            st.paths.clone(),
            st.routing.clone(),
            st.slot_id,
            st.snapshot.clone(),
            in_tr,
        )
    };

    if let Err(err) = save_audio_routing_config(&paths, &cfg) {
        if in_transition {
            complete_split_transition(state, Vec::new(), false);
        }
        state
            .borrow()
            .footer
            .set_status_warn(&format!("Failed to save audio routing config: {err}"));
        return;
    }

    commit_undo_snapshot(state);
    if !in_transition {
        sync_snapshot_to_ui(state, snap);
        state.borrow().footer.set_status_ok(status_msg);
    }

    if !paths.is_live_home() {
        return;
    }

    let msg_owned = status_msg.to_string();
    thread::spawn(move || {
        let policy_res = if apply_policy {
            Some(apply_router_policy())
        } else {
            None
        };
        let reload_res = reload_router();
        let fresh_status = query_router_status();

        dispatch_to_sound_page(slot_id, move |rc| {
            let wp_changed = policy_res
                .as_ref()
                .is_some_and(|r| r.as_ref().is_ok_and(|m| m.contains("wp_changed=true")))
                || reload_res
                    .as_ref()
                    .is_ok_and(|m| m.contains("wp_changed=true"));
            let reload_ok = reload_res.is_ok();

            let aborted_transition = {
                let mut st = rc.borrow_mut();
                st.router_status = fresh_status;
                if let Some(tr) = st.split_transition.as_mut() {
                    tr.notify_policy_result(wp_changed, reload_ok, Instant::now());
                    !reload_ok
                } else {
                    st.routing_sig.clear();
                    st.out_devices_sig.clear();
                    false
                }
            };

            if aborted_transition {
                complete_split_transition(rc, Vec::new(), true);
            }

            if let Some(client) = rc.borrow().client.clone() {
                client.refresh();
            }

            let st = rc.borrow();
            if st.split_transition.is_none() {
                match (policy_res, reload_res) {
                    (Some(Err(_)), Err(_)) | (None, Err(_)) => {
                        st.footer.set_status_ok(&format!(
                            "{msg_owned} (saved; audio router daemon inactive)"
                        ));
                    }
                    _ => {
                        st.footer.set_status_ok(&msg_owned);
                    }
                }
            }
        });
    });
}

fn spawn_test_hardware_channels(
    state: &Rc<RefCell<SoundPageState>>,
    node_name: String,
    ch0: u32,
    ch1: u32,
    side: &'static str,
) {
    let slot_id = state.borrow().slot_id;
    let ch_num = if side == "right" { ch1 + 1 } else { ch0 + 1 };
    let side_lbl = if side == "right" { "Right" } else { "Left" };
    state
        .borrow()
        .footer
        .set_status_ok(&format!("Playing {side_lbl} test chime (Ch {ch_num})…"));

    thread::spawn(move || {
        let res = test_hardware_channels(&node_name, &[ch0, ch1], side);
        dispatch_to_sound_page(slot_id, move |rc| {
            let st = rc.borrow();
            match res {
                Ok(msg) => st.footer.set_status_ok(&msg),
                Err(_) => {
                    // Graceful fallback via direct libpulse channel test when router isn't installed
                    if let Some(client) = st.client.as_ref() {
                        let fallback_pos = if side == "right" { 2 } else { 1 };
                        client.test_channel(Some(&node_name), fallback_pos);
                        st.footer.set_status_ok(&format!(
                            "Played {side_lbl} preview chime (Ch {ch_num})"
                        ));
                    } else {
                        st.footer.set_status_warn(
                            "Channel test requires kanso-audio-router or an active audio server.",
                        );
                    }
                }
            }
        });
    });
}

fn open_split_builder_for_sink(state: &Rc<RefCell<SoundPageState>>, sink_index: u32) {
    let draft_opt = {
        let st = state.borrow();
        st.snapshot
            .sinks
            .iter()
            .find(|s| s.index == sink_index)
            .map(|sink| {
                let dev_match = stable_sink_device_match(sink);
                let pro_preview_card =
                    find_card_for_pro_audio_preview(&st.snapshot, &dev_match, sink.card_index)
                        .and_then(|c| c.active_profile.clone().map(|p| (c.index, p)));
                if let Some(existing) = st.routing.output_splits.iter().find(|sp| {
                    device_id_matches(
                        &sp.device_match,
                        &sink.device_bus_id,
                        &sink.name,
                        &sink.device_serial,
                    )
                }) {
                    let max_ch = existing
                        .pairs
                        .iter()
                        .flat_map(|p| p.channels.iter().copied())
                        .max()
                        .map(|m| (m + 1) as usize)
                        .unwrap_or(4);
                    SplitBuilderDraft {
                        editing_id: Some(existing.id.clone()),
                        device_match: existing.device_match.clone(),
                        device_label: existing.device_label.clone(),
                        test_node_name: sink.name.clone(),
                        channel_count: sink.channels.len().max(max_ch).max(4),
                        profile_mode: existing.profile_mode.clone(),
                        pairs: existing.pairs.clone(),
                        pro_audio_preview_card: pro_preview_card,
                        pro_audio_switching: false,
                        revert_profile_on_cancel: None,
                    }
                } else {
                    let default_split = build_default_stereo_pairs(
                        &dev_match,
                        &sink.description,
                        sink.channels.len(),
                    );
                    SplitBuilderDraft {
                        editing_id: None,
                        device_match: default_split.device_match,
                        device_label: default_split.device_label,
                        test_node_name: sink.name.clone(),
                        channel_count: sink.channels.len().max(4),
                        profile_mode: default_split.profile_mode,
                        pairs: default_split.pairs,
                        pro_audio_preview_card: pro_preview_card,
                        pro_audio_switching: false,
                        revert_profile_on_cancel: None,
                    }
                }
            })
    };

    if let Some(draft) = draft_opt {
        *state.borrow().split_draft.borrow_mut() = Some(draft);
        refresh_split_builder_ui(state);
        let (sc, target) = {
            let st = state.borrow();
            (
                st.scrolled.clone(),
                st.out_split_builder_box.upcast_ref::<Widget>().clone(),
            )
        };
        glib::idle_add_local_once(move || {
            let _ = scroll_to_widget(&sc, &target);
        });
    }
}

fn open_split_builder_for_existing(state: &Rc<RefCell<SoundPageState>>, split_id: &str) {
    let draft_opt = {
        let st = state.borrow();
        st.routing
            .output_splits
            .iter()
            .find(|sp| sp.id == split_id)
            .map(|sp| {
                let hw_sink = st.snapshot.sinks.iter().find(|s| {
                    !s.kanso_managed
                        && device_id_matches(
                            &sp.device_match,
                            &s.device_bus_id,
                            &s.name,
                            &s.device_serial,
                        )
                });
                let max_ch = sp
                    .pairs
                    .iter()
                    .flat_map(|p| p.channels.iter().copied())
                    .max()
                    .map(|m| (m + 1) as usize)
                    .unwrap_or(4);
                let test_node_name = hw_sink
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| sp.device_match.clone());
                let ch_count = hw_sink
                    .map(|s| s.channels.len())
                    .unwrap_or(max_ch)
                    .max(max_ch)
                    .max(4);
                let pro_preview_card = find_card_for_pro_audio_preview(
                    &st.snapshot,
                    &sp.device_match,
                    hw_sink.and_then(|s| s.card_index),
                )
                .and_then(|c| c.active_profile.clone().map(|p| (c.index, p)));
                SplitBuilderDraft {
                    editing_id: Some(sp.id.clone()),
                    device_match: sp.device_match.clone(),
                    device_label: sp.device_label.clone(),
                    test_node_name,
                    channel_count: ch_count,
                    profile_mode: sp.profile_mode.clone(),
                    pairs: sp.pairs.clone(),
                    pro_audio_preview_card: pro_preview_card,
                    pro_audio_switching: false,
                    revert_profile_on_cancel: None,
                }
            })
    };

    if let Some(draft) = draft_opt {
        *state.borrow().split_draft.borrow_mut() = Some(draft);
        refresh_split_builder_ui(state);
        let (sc, target) = {
            let st = state.borrow();
            (
                st.scrolled.clone(),
                st.out_split_builder_box.upcast_ref::<Widget>().clone(),
            )
        };
        glib::idle_add_local_once(move || {
            let _ = scroll_to_widget(&sc, &target);
        });
    }
}

fn refresh_split_builder_ui(state: &Rc<RefCell<SoundPageState>>) {
    let (builder_box, draft_cell) = {
        let st = state.borrow();
        (st.out_split_builder_box.clone(), Rc::clone(&st.split_draft))
    };

    let st_test = Rc::downgrade(state);
    let st_preview_pro = Rc::downgrade(state);
    let st_apply = Rc::downgrade(state);
    let st_remove = Rc::downgrade(state);
    let st_cancel = Rc::downgrade(state);

    render_split_builder(
        &builder_box,
        &draft_cell,
        SplitBuilderCallbacks {
            on_test_channel: Rc::new(move |node, ch0, ch1, side| {
                if let Some(rc) = st_test.upgrade() {
                    spawn_test_hardware_channels(&rc, node, ch0, ch1, side);
                }
            }),
            on_preview_pro_audio: Rc::new(move || {
                if let Some(rc) = st_preview_pro.upgrade() {
                    let preview_info = {
                        let mut st = rc.borrow_mut();
                        let info = {
                            let mut dguard = st.split_draft.borrow_mut();
                            if let Some(d) = dguard.as_mut() {
                                if let Some((card_idx, prev_prof)) =
                                    d.pro_audio_preview_card.clone()
                                {
                                    d.pro_audio_switching = true;
                                    d.profile_mode = "pro-audio".to_string();
                                    if d.revert_profile_on_cancel.is_none() {
                                        d.revert_profile_on_cancel =
                                            Some((card_idx, prev_prof.clone()));
                                    }
                                    Some((
                                        card_idx,
                                        d.device_match.clone(),
                                        d.test_node_name.clone(),
                                        d.device_label.clone(),
                                    ))
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        };
                        if let Some((card_idx, ref dev_match, ref test_node, ref label)) = info {
                            if let Some(sync) = PendingSplitVolumeSync::for_pro_audio_preview(
                                &st.snapshot,
                                dev_match,
                                Some(test_node.as_str()),
                                Instant::now(),
                            ) {
                                enqueue_pending_split_volume_sync(
                                    &mut st.pending_split_volumes,
                                    sync,
                                );
                            }
                            st.footer.set_status_ok(&format!(
                                "Switching {label} to Pro Audio to reveal all channels…"
                            ));
                            Some((card_idx, st.client.clone()))
                        } else {
                            None
                        }
                    };
                    if let Some((card_idx, client_opt)) = preview_info {
                        refresh_split_builder_ui(&rc);
                        if let Some(c) = client_opt {
                            c.set_card_profile(card_idx, "pro-audio");
                        }
                    }
                }
            }),
            on_apply: Rc::new(move |draft| {
                if let Some(rc) = st_apply.upgrade() {
                    let label = draft.device_label.clone();
                    let edit_id = draft.editing_id.clone();
                    let test_node = draft.test_node_name.clone();
                    let now = Instant::now();
                    let transition = {
                        let mut st = rc.borrow_mut();
                        let existing_ids: Vec<String> = st
                            .routing
                            .output_splits
                            .iter()
                            .map(|s| s.id.clone())
                            .collect();
                        let previous_split = edit_id
                            .as_deref()
                            .and_then(|eid| st.routing.output_splits.iter().find(|s| s.id == eid))
                            .cloned();
                        let built = draft.into_output_split(&existing_ids);
                        let tr = SplitTransition::for_applying(
                            &st.snapshot,
                            &built,
                            previous_split.as_ref(),
                            now,
                        );
                        if let Some(sync) = PendingSplitVolumeSync::for_split_applied(
                            &st.snapshot,
                            &built,
                            previous_split.as_ref(),
                            Some(test_node.as_str()),
                            st.routing.policy.hide_split_parent_nodes,
                            now,
                        ) {
                            enqueue_pending_split_volume_sync(&mut st.pending_split_volumes, sync);
                        }
                        if let Some(eid) = edit_id {
                            if let Some(slot) =
                                st.routing.output_splits.iter_mut().find(|s| s.id == eid)
                            {
                                *slot = built;
                            } else {
                                st.routing.output_splits.push(built);
                            }
                        } else {
                            st.routing.output_splits.push(built);
                        }
                        *st.split_draft.borrow_mut() = None;
                        tr
                    };
                    let status_msg = format!("Applied stereo split pairs for {label}");
                    refresh_split_builder_ui(&rc);
                    if let Some(tr) = transition {
                        start_split_transition(&rc, tr, &status_msg);
                    }
                    persist_and_apply_routing(&rc, true, &status_msg);
                }
            }),
            on_remove: Rc::new(move |split_id| {
                if let Some(rc) = st_remove.upgrade() {
                    let now = Instant::now();
                    let transition = {
                        let mut st = rc.borrow_mut();
                        let removed_split = st
                            .routing
                            .output_splits
                            .iter()
                            .find(|s| s.id == split_id)
                            .cloned();
                        let tr = removed_split.as_ref().and_then(|removed| {
                            if let Some(sync) = PendingSplitVolumeSync::for_split_removed(
                                &st.snapshot,
                                removed,
                                now,
                            ) {
                                enqueue_pending_split_volume_sync(
                                    &mut st.pending_split_volumes,
                                    sync,
                                );
                            }
                            SplitTransition::for_removing(&st.snapshot, removed, now)
                        });
                        st.routing.output_splits.retain(|s| s.id != split_id);
                        *st.split_draft.borrow_mut() = None;
                        tr
                    };
                    refresh_split_builder_ui(&rc);
                    if let Some(tr) = transition {
                        start_split_transition(&rc, tr, "Removed stereo output split");
                    }
                    persist_and_apply_routing(&rc, true, "Removed stereo output split");
                }
            }),
            on_cancel: Rc::new(move || {
                if let Some(rc) = st_cancel.upgrade() {
                    let revert = {
                        let st = rc.borrow();
                        let rev = st
                            .split_draft
                            .borrow()
                            .as_ref()
                            .and_then(|d| d.revert_profile_on_cancel.clone());
                        *st.split_draft.borrow_mut() = None;
                        rev.map(|(card_idx, prev_prof)| (card_idx, prev_prof, st.client.clone()))
                    };
                    refresh_split_builder_ui(&rc);
                    if let Some((card_idx, prev_prof, Some(c))) = revert {
                        c.set_card_profile(card_idx, &prev_prof);
                    }
                }
            }),
        },
    );
}

fn refresh_virtual_add_ui(state: &Rc<RefCell<SoundPageState>>) {
    let (panel, view, snap) = {
        let st = state.borrow();
        let active = !matches!(st.virtual_add_view, VirtualAddView::Hidden);
        st.suppress_ui.set(true);
        st.routing_add_toggle.set_active(active);
        st.suppress_ui.set(false);
        (
            st.routing_add_panel.clone(),
            st.virtual_add_view.clone(),
            st.snapshot.clone(),
        )
    };

    let st_view = Rc::downgrade(state);
    let st_split = Rc::downgrade(state);
    let st_switch_pro = Rc::downgrade(state);
    let st_mic = Rc::downgrade(state);
    let st_mirror = Rc::downgrade(state);
    let st_vchan = Rc::downgrade(state);

    render_virtual_add_panel(
        &panel,
        &view,
        &snap,
        VirtualAddCallbacks {
            on_change_view: Rc::new(move |next_view| {
                if let Some(rc) = st_view.upgrade() {
                    // Shortcut: if choosing Split Stereo Pairs and exactly 1 multi-channel sink exists, open builder directly!
                    if matches!(next_view, VirtualAddView::PickSplitDevice) {
                        let single_idx = {
                            let st = rc.borrow();
                            let cands: Vec<u32> = st
                                .snapshot
                                .sinks
                                .iter()
                                .filter(|s| !s.kanso_managed && s.channels.len() >= 4)
                                .map(|s| s.index)
                                .collect();
                            if cands.len() == 1 {
                                Some(cands[0])
                            } else {
                                None
                            }
                        };
                        if let Some(idx) = single_idx {
                            rc.borrow_mut().virtual_add_view = VirtualAddView::Hidden;
                            refresh_virtual_add_ui(&rc);
                            open_split_builder_for_sink(&rc, idx);
                            return;
                        }
                    }
                    rc.borrow_mut().virtual_add_view = next_view;
                    refresh_virtual_add_ui(&rc);
                }
            }),
            on_open_split_for_sink: Rc::new(move |sink_idx| {
                if let Some(rc) = st_split.upgrade() {
                    rc.borrow_mut().virtual_add_view = VirtualAddView::Hidden;
                    refresh_virtual_add_ui(&rc);
                    open_split_builder_for_sink(&rc, sink_idx);
                }
            }),
            on_switch_card_pro_audio: Rc::new(move |card_idx| {
                if let Some(rc) = st_switch_pro.upgrade() {
                    let client_opt = {
                        let mut st = rc.borrow_mut();
                        let card_info =
                            st.snapshot
                                .cards
                                .iter()
                                .find(|c| c.index == card_idx)
                                .map(|c| {
                                    (
                                        stable_card_match_id(c),
                                        clean_device_label(&c.description),
                                        c.active_profile.clone().unwrap_or_default(),
                                    )
                                });
                        if let Some((dev_match, label, prev_prof)) = card_info {
                            if let Some(sync) = PendingSplitVolumeSync::for_pro_audio_preview(
                                &st.snapshot,
                                &dev_match,
                                None,
                                Instant::now(),
                            ) {
                                enqueue_pending_split_volume_sync(
                                    &mut st.pending_split_volumes,
                                    sync,
                                );
                            }
                            st.pending_pro_audio_open = Some((card_idx, prev_prof, Instant::now()));
                            st.footer.set_status_ok(&format!(
                                "Switching {label} to Pro Audio to reveal all channels…"
                            ));
                            st.client.clone()
                        } else {
                            None
                        }
                    };
                    if let Some(c) = client_opt {
                        c.set_card_profile(card_idx, "pro-audio");
                    }
                }
            }),
            on_create_mono_mic: Rc::new(move |mut split| {
                if let Some(rc) = st_mic.upgrade() {
                    let name = split.name.clone();
                    {
                        let mut st = rc.borrow_mut();
                        let ids: Vec<String> = st
                            .routing
                            .input_splits
                            .iter()
                            .map(|i| i.id.clone())
                            .collect();
                        split.id = unique_id(&split.id, &ids);
                        st.routing.input_splits.push(split);
                        st.virtual_add_view = VirtualAddView::Hidden;
                    }
                    refresh_virtual_add_ui(&rc);
                    persist_and_apply_routing(&rc, false, &format!("Created mono mic '{name}'"));
                }
            }),
            on_save_mirror: Rc::new(move |editing_id, mut mirror| {
                if let Some(rc) = st_mirror.upgrade() {
                    let name = mirror.name.clone();
                    {
                        let mut st = rc.borrow_mut();
                        if let Some(eid) = editing_id {
                            if let Some(slot) = st.routing.mirrors.iter_mut().find(|m| m.id == eid)
                            {
                                mirror.id = eid;
                                *slot = mirror;
                            } else {
                                st.routing.mirrors.push(mirror);
                            }
                        } else {
                            let ids: Vec<String> =
                                st.routing.mirrors.iter().map(|m| m.id.clone()).collect();
                            mirror.id = unique_id(&mirror.id, &ids);
                            st.routing.mirrors.push(mirror);
                        }
                        st.virtual_add_view = VirtualAddView::Hidden;
                    }
                    refresh_virtual_add_ui(&rc);
                    persist_and_apply_routing(
                        &rc,
                        false,
                        &format!("Saved simultaneous output '{name}'"),
                    );
                }
            }),
            on_save_vchan: Rc::new(move |editing_id, mut vchan| {
                if let Some(rc) = st_vchan.upgrade() {
                    let name = vchan.name.clone();
                    {
                        let mut st = rc.borrow_mut();
                        if let Some(eid) = editing_id {
                            if let Some(slot) =
                                st.routing.virtual_channels.iter_mut().find(|v| v.id == eid)
                            {
                                vchan.id = eid;
                                *slot = vchan;
                            } else {
                                st.routing.virtual_channels.push(vchan);
                            }
                        } else {
                            let ids: Vec<String> = st
                                .routing
                                .virtual_channels
                                .iter()
                                .map(|v| v.id.clone())
                                .collect();
                            vchan.id = unique_id(&vchan.id, &ids);
                            st.routing.virtual_channels.push(vchan);
                        }
                        st.virtual_add_view = VirtualAddView::Hidden;
                    }
                    refresh_virtual_add_ui(&rc);
                    persist_and_apply_routing(
                        &rc,
                        false,
                        &format!("Saved virtual mixer channel '{name}'"),
                    );
                }
            }),
        },
    );
}

fn spawn_run_diagnostics(state: &Rc<RefCell<SoundPageState>>) {
    let (slot_id, paths, snap) = {
        let st = state.borrow();
        st.diag_run_btn.set_sensitive(false);
        clear_box_children(&st.diag_box);
        let loading = Label::new(Some("Running audio diagnostics…"));
        loading.set_halign(Align::Start);
        loading.style_context().add_class("kanso-caption");
        loading.style_context().add_class("kanso-muted");
        st.diag_box.pack_start(&loading, false, false, 0);
        st.diag_box.foreach(|child| child.show_all());
        st.diag_box.set_visible(true);
        (st.slot_id, st.paths.clone(), st.snapshot.clone())
    };

    thread::spawn(move || {
        let diag = run_audio_diagnostics(&paths, Some(&snap));
        dispatch_to_sound_page(slot_id, move |rc| {
            let st = rc.borrow();
            st.diag_run_btn.set_sensitive(true);
            render_diagnostics_results(&st.diag_box, &diag);
            st.diag_box.set_visible(true);
            st.footer.set_status_ok(&format!(
                "Diagnostics complete ({} check(s), {} warning(s))",
                diag.checks.len(),
                diag.warnings.len()
            ));
        });
    });
}

fn spawn_reset_audio_state(state: &Rc<RefCell<SoundPageState>>) {
    let slot_id = {
        let st = state.borrow();
        st.reset_audio_state_btn.set_sensitive(false);
        st.footer
            .set_status_ok("Clearing WirePlumber saved state and reloading wireplumber…");
        st.slot_id
    };
    thread::spawn(move || {
        let res = reset_wireplumber_state();
        dispatch_to_sound_page(slot_id, move |rc| {
            {
                let st = rc.borrow();
                st.reset_audio_state_btn.set_sensitive(true);
                match res {
                    Ok(msg) => st.footer.set_status_ok(&msg),
                    Err(err) => st.footer.set_status_warn(&err),
                }
            }
            if let Some(c) = rc.borrow().client.clone() {
                c.refresh();
            }
            spawn_router_status_refresh(rc);
        });
    });
}

fn apply_undo_target(
    state: &Rc<RefCell<SoundPageState>>,
    previous: &SoundUndoState,
    target: SoundUndoState,
    status_msg: &str,
) {
    let (paths, client, old_prefs, old_routing, slot_id) = {
        let mut st = state.borrow_mut();
        st.suppress_ui.set(true);
        for last in [
            &st.in_last_write,
            &st.out_last_write,
            &st.in_bal_last_write,
            &st.out_bal_last_write,
        ] {
            last.set(None);
        }
        let old_p = st.prefs.clone();
        let old_r = st.routing.clone();
        st.prefs = target.prefs.clone();
        st.routing = target.routing.clone();
        st.pending_split_volumes.clear();
        if st.split_transition.is_some() {
            teardown_split_transition_overlay(&mut st, Vec::new());
            st.split_transition_completion_msg = None;
        }
        st.boost_switch.set_active(st.prefs.over_amplification);
        st.monitors_switch.set_active(st.prefs.show_monitor_sources);
        st.event_sounds_switch
            .set_active(st.prefs.event_sounds_enabled);
        st.feedback_sounds_switch
            .set_active(st.prefs.input_feedback_sounds);
        update_slider_upper_bounds(&st);
        sync_routing_policy_widgets(&st);
        st.out_devices_sig.clear();
        st.routing_sig.clear();
        st.cards_sig.clear();
        st.suppress_ui.set(false);
        (
            st.paths.clone(),
            st.client.clone(),
            old_p,
            old_r,
            st.slot_id,
        )
    };

    if old_prefs != target.prefs {
        let _ = apply_sound_preferences(&paths, &target.prefs, false);
    }
    if old_routing != target.routing {
        let _ = save_audio_routing_config(&paths, &target.routing);
        if paths.is_live_home() {
            thread::spawn(move || {
                let _ = apply_router_policy();
                let _ = reload_router();
                let status = query_router_status();
                dispatch_to_sound_page(slot_id, move |rc| {
                    {
                        let mut st = rc.borrow_mut();
                        st.router_status = status;
                        st.routing_sig.clear();
                    }
                    let snap = rc.borrow().snapshot.clone();
                    sync_snapshot_to_ui(rc, snap);
                });
            });
        }
    }
    if let Some(client) = client {
        // Restore only the controls affected by this step. In particular,
        // undoing a mute must leave unrelated devices and app volume changes alone.
        if previous.default_sink != target.default_sink && !target.default_sink.is_empty() {
            client.set_default_sink(&target.default_sink);
        }
        for (idx, (vol, muted, bal_pct)) in &target.sink_states {
            let Some(old) = previous.sink_states.get(idx) else {
                continue;
            };
            if *vol != old.0 {
                client.set_sink_volume(*idx, *vol);
            }
            if *muted != old.1 {
                client.set_sink_mute(*idx, *muted);
            }
            if *bal_pct != old.2 {
                client.set_sink_balance(*idx, *bal_pct as f64 / 100.0);
            }
        }
        if previous.default_source != target.default_source && !target.default_source.is_empty() {
            client.set_default_source(&target.default_source);
        }
        for (idx, (vol, muted, bal_pct)) in &target.source_states {
            let Some(old) = previous.source_states.get(idx) else {
                continue;
            };
            if *vol != old.0 {
                client.set_source_volume(*idx, *vol);
            }
            if *muted != old.1 {
                client.set_source_mute(*idx, *muted);
            }
            if *bal_pct != old.2 {
                client.set_source_balance(*idx, *bal_pct as f64 / 100.0);
            }
        }
        for (idx, prof) in &target.card_profiles {
            if previous
                .card_profiles
                .get(idx)
                .is_some_and(|old| old != prof)
            {
                client.set_card_profile(*idx, prof);
            }
        }
        client.refresh();
    }

    let snap = state.borrow().snapshot.clone();
    sync_snapshot_to_ui(state, snap);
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
    st.out_test_sweep_btn.set_label("Test all");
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
            st.out_test_sweep_btn.set_label("Test all");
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

    // Immediately inherit original sink volumes on newly appeared split/unsplit sinks
    // before rebuilding GTK widgets so PipeWire applies the target level right away.
    if !st.pending_split_volumes.is_empty() && st.snapshot.connected {
        let st_mut = &mut *st;
        let actions = reconcile_pending_split_volumes(
            &mut st_mut.pending_split_volumes,
            &st_mut.snapshot,
            Instant::now(),
        );
        if !actions.is_empty() {
            if let Some(client) = st.client.clone() {
                for action in actions {
                    match action {
                        SplitVolumeAction::ApplySinkVolume {
                            sink_index,
                            volume_percent,
                            muted,
                            balance,
                            ..
                        } => {
                            client.set_sink_volume(sink_index, volume_percent);
                            if balance.abs() > 0.01 {
                                client.set_sink_balance(sink_index, balance);
                            }
                            client.set_sink_mute(sink_index, muted);
                        }
                        SplitVolumeAction::SetDefaultSink { sink_name } => {
                            client.set_default_sink(&sink_name);
                        }
                        SplitVolumeAction::NormalizeParentUnity { sink_index, .. } => {
                            client.set_sink_balance(sink_index, 0.0);
                            client.set_sink_volume(sink_index, STANDARD_MAX_VOLUME_PERCENT);
                            client.set_sink_mute(sink_index, false);
                        }
                    }
                }
                if !st.pending_split_volumes.is_empty() {
                    let weak = Rc::downgrade(state);
                    glib::timeout_add_local_once(Duration::from_millis(250), move || {
                        if let Some(rc) = weak.upgrade() {
                            let client_opt = {
                                let s = rc.borrow();
                                if s.pending_split_volumes.is_empty() {
                                    None
                                } else {
                                    s.client.clone()
                                }
                            };
                            if let Some(c) = client_opt {
                                c.refresh();
                            }
                        }
                    });
                }
            }
        }
    }

    // Hold the visible devices list frozen behind the rotating loading overlay while a
    // split-apply or split-remove transition is waiting for WirePlumber & router to settle.
    let mut transition_completion_msg: Option<String> = None;
    if st.split_transition.is_some() {
        let st_mut = &mut *st;
        match evaluate_split_transition(
            &mut st_mut.split_transition,
            &st_mut.snapshot,
            &st_mut.pending_split_volumes,
            Instant::now(),
        ) {
            SplitTransitionStep::Pending => {
                return;
            }
            SplitTransitionStep::Completed { highlight_nodes } => {
                teardown_split_transition_overlay(st_mut, highlight_nodes);
                transition_completion_msg = st_mut.split_transition_completion_msg.take();
            }
            SplitTransitionStep::Idle => {}
        }
    }

    st.suppress_ui.set(true);

    // A fresh server can reuse indices for completely different devices.
    if st.history_initialized != st.snapshot.connected {
        let baseline = SoundUndoState::from_live(&st.prefs, &st.routing, &st.snapshot);
        st.history.reset(baseline);
        st.history_initialized = st.snapshot.connected;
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

    // ── 4. Virtual Devices & Routing ────────────────────────────────────────
    sync_routing_section(state, &mut st);

    // ── 5. Hardware Cards, Profiles, Quirks, Bluetooth & Port Latency ───────
    sync_hardware_section(state, &mut st);

    sync_routing_policy_widgets(&st);

    // Keep an open Split Builder draft synced if its hardware card switched into Pro Audio
    // (updating available channels & test node live and hiding the inline Pro Audio prompt).
    let mut need_refresh_split_builder = false;
    {
        let mut dguard = st.split_draft.borrow_mut();
        if let Some(draft) = dguard.as_mut() {
            let hw_sink = st.snapshot.sinks.iter().find(|s| {
                !s.kanso_managed
                    && device_id_matches(
                        &draft.device_match,
                        &s.device_bus_id,
                        &s.name,
                        &s.device_serial,
                    )
            });
            if let Some(hw) = hw_sink {
                let next_preview = find_card_for_pro_audio_preview(
                    &st.snapshot,
                    &draft.device_match,
                    hw.card_index,
                )
                .and_then(|c| c.active_profile.clone().map(|p| (c.index, p)));
                let now_pro = hw.name.contains(".pro-output-") || next_preview.is_none();
                let ch_changed = hw.channels.len() > draft.channel_count
                    || (draft.pro_audio_switching && now_pro);
                if ch_changed || draft.pro_audio_preview_card != next_preview {
                    draft.test_node_name = hw.name.clone();
                    if hw.channels.len() >= 4 {
                        draft.channel_count = hw.channels.len();
                    }
                    draft.pro_audio_preview_card = next_preview;
                    if now_pro {
                        draft.pro_audio_switching = false;
                    }
                    need_refresh_split_builder = true;
                }
            }
        }
    }

    // Complete pending "Apply Pro Audio" from PickSplitDevice once `pro-output-*` appears.
    let mut open_split_after_pro: Option<(u32, u32, String)> = None;
    let mut refresh_picker_only = false;
    if let Some((card_idx, prev_prof, started_at)) = st.pending_pro_audio_open.clone() {
        if started_at.elapsed() >= Duration::from_secs(6) {
            st.pending_pro_audio_open = None;
        } else if let Some((pro_idx, pro_ch_len, pro_desc)) = st
            .snapshot
            .sinks
            .iter()
            .find(|s| {
                !s.kanso_managed
                    && s.card_index == Some(card_idx)
                    && s.name.contains(".pro-output-")
            })
            .map(|s| (s.index, s.channels.len(), s.description.clone()))
        {
            st.pending_pro_audio_open = None;
            if pro_ch_len >= 4 {
                open_split_after_pro = Some((pro_idx, card_idx, prev_prof));
            } else {
                st.footer.set_status_ok(&format!(
                    "{} exposes {} output channel(s) in Pro Audio (4+ needed to split)",
                    clean_device_label(&pro_desc),
                    pro_ch_len
                ));
                refresh_picker_only = true;
            }
        }
    }

    if let Some(msg) = transition_completion_msg {
        st.footer.set_status_ok(&msg);
    }

    st.suppress_ui.set(false);
    drop(st);

    if need_refresh_split_builder {
        refresh_split_builder_ui(state);
    }
    if let Some((sink_idx, card_idx, prev_prof)) = open_split_after_pro {
        state.borrow_mut().virtual_add_view = VirtualAddView::Hidden;
        refresh_virtual_add_ui(state);
        open_split_builder_for_sink(state, sink_idx);
        if !prev_prof.is_empty() {
            if let Some(d) = state.borrow().split_draft.borrow_mut().as_mut() {
                d.revert_profile_on_cancel = Some((card_idx, prev_prof));
            }
        }
    } else if refresh_picker_only {
        refresh_virtual_add_ui(state);
    }
}

fn output_icon(sink: &AudioSink, routing: &AudioRoutingConfig) -> &'static str {
    if let Some((_, pair)) = find_split_for_sink(sink, routing) {
        if pair.icon == "audio-headphones-symbolic" {
            "audio-headphones-symbolic"
        } else {
            "audio-speakers-symbolic"
        }
    } else {
        sink_device_icon(sink)
    }
}

fn sync_output_section(state: &Rc<RefCell<SoundPageState>>, st: &mut SoundPageState) {
    // Contextual multi-channel detection banner
    let unsplit = detect_unsplit_multichannel_sinks(&st.snapshot, &st.routing);
    if let Some(first_mc) = unsplit.first() {
        let clean_name = clean_device_label(&first_mc.description);
        st.out_mc_title_lbl.set_text(&format!(
            "Multi-channel interface detected ({clean_name} · {} outputs)",
            first_mc.channels.len()
        ));
        st.out_mc_target_sink.set(Some(first_mc.index));
        st.out_mc_banner.set_visible(true);
    } else {
        st.out_mc_target_sink.set(None);
        st.out_mc_banner.set_visible(false);
    }

    let collapsed_count = st
        .snapshot
        .sinks
        .iter()
        .filter(|s| is_collapsed_split_parent(s, &st.routing))
        .count();
    let non_collapsed_count = st.snapshot.sinks.len().saturating_sub(collapsed_count);
    let can_collapse = collapsed_count > 0 && non_collapsed_count > 0;
    st.out_raw_toggle.set_visible(can_collapse);
    if !can_collapse && st.show_raw_hardware {
        st.show_raw_hardware = false;
        st.out_raw_toggle.set_active(false);
    }

    let mut visible_sinks: Vec<AudioSink> = st
        .snapshot
        .sinks
        .iter()
        .filter(|s| {
            !can_collapse || st.show_raw_hardware || !is_collapsed_split_parent(s, &st.routing)
        })
        .cloned()
        .collect();
    sort_output_sinks_for_display(&mut visible_sinks, &st.routing);

    let default_name = st.snapshot.server.default_sink_name.clone();
    let sig: String = format!(
        "raw={}:splits={}:{}",
        st.show_raw_hardware,
        st.routing.output_splits.len(),
        visible_sinks
            .iter()
            .map(|s| {
                let badge = split_channel_badge(s, &st.routing).unwrap_or_default();
                format!(
                    "{}|{}|{}|{}|{}|{}|{};",
                    s.index,
                    s.name,
                    s.description,
                    s.active_port.as_deref().unwrap_or(""),
                    s.muted,
                    s.name == default_name,
                    badge
                )
            })
            .collect::<String>()
    );

    if sig != st.out_devices_sig {
        st.out_devices_sig = sig;
        clear_box_children(&st.out_devices_box);
        if visible_sinks.is_empty() {
            let empty = Label::new(Some("No audio output devices detected."));
            empty.set_halign(Align::Start);
            empty.style_context().add_class("kanso-caption");
            empty.style_context().add_class("kanso-muted");
            st.out_devices_box.pack_start(&empty, false, false, 2);
            empty.show();
        } else {
            let active_idx = st.snapshot.default_sink().map(|s| s.index);
            let mut glint_stagger: u64 = 0;

            let build_row = |sink: &AudioSink| -> Button {
                let is_def = Some(sink.index) == active_idx;
                let sink_name = sink.name.clone();
                let desc = sink.description.clone();
                let desc_for_cb = desc.clone();
                let meta = sink_meta_line(sink, &st.routing);
                let icon = output_icon(sink, &st.routing);
                let badge = split_channel_badge(sink, &st.routing);
                let split_info = find_split_for_sink(sink, &st.routing);
                let parent_match =
                    split_info
                        .map(|(sp, _)| sp.device_match.clone())
                        .or_else(|| {
                            if !sink.kanso_parent_node.is_empty() {
                                Some(sink.kanso_parent_node.clone())
                            } else {
                                None
                            }
                        });

                let st_weak = Rc::downgrade(state);
                make_output_device_row(
                    state,
                    icon,
                    &desc,
                    &meta,
                    badge.as_deref(),
                    parent_match,
                    is_def,
                    move || {
                        if is_def {
                            return;
                        }
                        if let Some(rc) = st_weak.upgrade() {
                            record_sound_edit(&rc, |next| next.default_sink = sink_name.clone());
                            let client = rc.borrow().client.clone();
                            if let Some(c) = client {
                                c.set_default_sink(&sink_name);
                            }
                            rc.borrow()
                                .footer
                                .set_status_ok(&format!("Output switched to {desc_for_cb}"));
                        }
                    },
                )
            };

            let mut idx = 0usize;
            while idx < visible_sinks.len() {
                if let Some((sp, _)) = find_split_for_sink(&visible_sinks[idx], &st.routing) {
                    let split_id = sp.id.clone();
                    let device_label = sp.device_label.clone();
                    let device_match = sp.device_match.clone();
                    let mut group_rows: Vec<(String, Button)> = Vec::new();
                    while idx < visible_sinks.len() {
                        let belongs = find_split_for_sink(&visible_sinks[idx], &st.routing)
                            .is_some_and(|(other_sp, _)| other_sp.id == split_id);
                        if !belongs {
                            break;
                        }
                        let s = &visible_sinks[idx];
                        group_rows.push((s.name.clone(), build_row(s)));
                        idx += 1;
                    }
                    let buttons: Vec<Button> = group_rows.iter().map(|(_, b)| b.clone()).collect();
                    let tree_group = build_split_output_tree_group(
                        state,
                        split_id,
                        &device_label,
                        device_match,
                        buttons,
                    );
                    st.out_devices_box.pack_start(&tree_group, false, false, 0);
                    tree_group.show_all();
                    for (sname, row_btn) in group_rows {
                        if st.pending_glint_sinks.contains(&sname) {
                            glint::trigger_with_options(
                                &row_btn,
                                GlintOptions::default()
                                    .with_delay_ms(70 + glint_stagger * 90)
                                    .with_duration_ms(740)
                                    .with_corner_radius(10.0)
                                    .with_intensity(1.3),
                            );
                            glint_stagger += 1;
                        }
                    }
                } else {
                    let sink = &visible_sinks[idx];
                    let row_btn = build_row(sink);
                    st.out_devices_box.pack_start(&row_btn, false, false, 0);
                    row_btn.show_all();
                    if st.pending_glint_sinks.contains(&sink.name) {
                        glint::trigger_with_options(
                            &row_btn,
                            GlintOptions::default()
                                .with_delay_ms(70 + glint_stagger * 90)
                                .with_duration_ms(740)
                                .with_corner_radius(10.0)
                                .with_intensity(1.3),
                        );
                        glint_stagger += 1;
                    }
                    idx += 1;
                }
            }
            st.pending_glint_sinks.clear();
        }
    }

    let Some(active) = st.snapshot.default_sink().cloned() else {
        st.out_summary.panel.set_sensitive(false);
        st.out_summary
            .set_device("audio-volume-muted-symbolic", "No output device");
        st.out_scale.set_value(0.);
        st.out_vol_field.entry.set_text("0");
        st.out_options.set_visible(false);
        st.out_state_badge.set_text("No output");
        st.out_db_lbl.set_text("—");
        return;
    };
    st.out_summary
        .set_device(output_icon(&active, &st.routing), &active.description);
    st.out_summary.panel.set_sensitive(true);
    st.out_options
        .set_visible(active.ports.len() > 1 || !active.channels.is_empty());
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
                let sc = ui::range(0.0, st.prefs.max_volume_percent() as f64, 1.0, &ch.label);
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
                ui::set_action(&btn, Action::Secondary);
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
                        record_sound_edit(&rc, |next| next.default_source = src_name.clone());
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
        st.in_summary.panel.set_sensitive(false);
        st.in_summary
            .set_device("microphone-sensitivity-muted-symbolic", "No input device");
        st.in_scale.set_value(0.);
        st.in_vol_field.entry.set_text("0");
        st.in_options.set_visible(false);
        st.in_mic_test_btn.set_sensitive(false);
        st.in_state_badge.set_text("No input");
        st.in_db_lbl.set_text("—");
        sync_mono_mic_row(st, None);
        return;
    };

    sync_mono_mic_row(st, Some(&active));

    st.in_summary
        .set_device(source_device_icon(&active), &active.description);
    st.in_summary.panel.set_sensitive(true);
    st.in_options
        .set_visible(active.ports.len() > 1 || active.channels.len() >= 2);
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
                let sc = ui::range(0.0, st.prefs.max_volume_percent() as f64, 1.0, &ch.label);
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

fn sync_mono_mic_row(st: &mut SoundPageState, active: Option<&AudioSource>) {
    // Pick the active >=2ch hardware source, or parent of active managed mono mic, or any connected >=2ch USB/hardware source
    let target: Option<(String, String)> = active
        .and_then(|src| {
            if !src.is_monitor && !src.kanso_managed && src.channels.len() >= 2 {
                Some((
                    stable_source_device_match(src),
                    clean_device_label(&src.description),
                ))
            } else if src.kanso_managed {
                st.routing
                    .input_splits
                    .iter()
                    .find(|sp| input_split_node_name(&sp.id) == src.name)
                    .map(|sp| (sp.device_match.clone(), sp.device_label.clone()))
            } else {
                None
            }
        })
        .or_else(|| {
            st.snapshot
                .sources
                .iter()
                .find(|s| {
                    !s.is_monitor && !s.kanso_managed && s.channels.len() >= 2 && s.bus == "usb"
                })
                .or_else(|| {
                    st.snapshot
                        .sources
                        .iter()
                        .find(|s| !s.is_monitor && !s.kanso_managed && s.channels.len() >= 2)
                })
                .map(|s| {
                    (
                        stable_source_device_match(s),
                        clean_device_label(&s.description),
                    )
                })
        })
        .or_else(|| {
            st.routing
                .input_splits
                .iter()
                .find(|sp| sp.mode == "mono")
                .map(|sp| (sp.device_match.clone(), sp.device_label.clone()))
        });

    if let Some((dev_match, dev_label)) = target {
        let mode = get_mono_mic_mode(&st.routing, &dev_match);
        *st.in_mono_mic_target.borrow_mut() = Some((dev_match, dev_label));
        st.in_mono_mic_dd.set_label_quiet(mode.label());
        st.in_mono_mic_row.set_visible(true);
    } else {
        *st.in_mono_mic_target.borrow_mut() = None;
        st.in_mono_mic_row.set_visible(false);
    }
}

fn friendly_sink_label(snap: &SoundSnapshot, node_name: &str) -> String {
    if node_name.trim().is_empty() {
        return "Default Output".to_string();
    }
    if let Some(s) = snap.sinks.iter().find(|s| s.name == node_name) {
        return s.description.clone();
    }
    clean_device_label(node_name)
}

fn sync_routing_section(state: &Rc<RefCell<SoundPageState>>, st: &mut SoundPageState) {
    let sig = format!(
        "{:?}|{:?}|{}|{}",
        st.routing,
        st.router_status.routes,
        st.router_status.daemon_running,
        st.snapshot
            .sinks
            .iter()
            .filter(|s| s.kanso_managed)
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join(",")
    );
    if sig == st.routing_sig {
        return;
    }
    st.routing_sig = sig;
    clear_box_children(&st.routing_list_box);

    let mut total_rows = 0usize;

    // 1. Output Splits
    for sp in &st.routing.output_splits {
        total_rows += 1;
        let expected_nodes: Vec<String> = sp
            .pairs
            .iter()
            .map(|p| split_pair_node_name(&sp.id, &p.id))
            .collect();
        let (badge_txt, badge_cls) = resolve_route_status_badge(
            sp.enabled,
            &sp.id,
            &expected_nodes,
            &st.router_status,
            &st.snapshot,
        );
        let pairs_desc: Vec<String> = sp
            .pairs
            .iter()
            .map(|p| {
                let c0 = p.channels.first().copied().unwrap_or(0) + 1;
                let c1 = p.channels.get(1).copied().unwrap_or(1) + 1;
                format!("Ch {c0}–{c1}")
            })
            .collect();
        let sub = format!(
            "{} stereo pair{} • {} ({})",
            sp.pairs.len(),
            if sp.pairs.len() == 1 { "" } else { "s" },
            pairs_desc.join(", "),
            if sp.profile_mode == "current" || sp.profile_mode == "keep" {
                "Keep Profile"
            } else {
                "Pro Audio"
            }
        );

        let sp_id_tog = sp.id.clone();
        let sp_id_edit = sp.id.clone();
        let sp_id_del = sp.id.clone();
        let st_tog = Rc::downgrade(state);
        let st_edit = Rc::downgrade(state);
        let st_del = Rc::downgrade(state);
        let suppress_tog = Rc::clone(&st.suppress_ui);

        let row = build_virtual_route_row(
            "view-dual-symbolic",
            &format!("{} — Stereo Split", sp.device_label),
            &sub,
            badge_txt,
            badge_cls,
            sp.enabled,
            true,
            move |enabled| {
                if suppress_tog.get() {
                    return;
                }
                if let Some(rc) = st_tog.upgrade() {
                    let now = Instant::now();
                    let transition = {
                        let mut st = rc.borrow_mut();
                        let prev_split = st
                            .routing
                            .output_splits
                            .iter()
                            .find(|s| s.id == sp_id_tog)
                            .cloned();
                        if let Some(slot) = st
                            .routing
                            .output_splits
                            .iter_mut()
                            .find(|s| s.id == sp_id_tog)
                        {
                            slot.enabled = enabled;
                        }
                        if let Some(prev) = prev_split {
                            if enabled && !prev.enabled {
                                let mut next_sp = prev.clone();
                                next_sp.enabled = true;
                                if let Some(sync) = PendingSplitVolumeSync::for_split_applied(
                                    &st.snapshot,
                                    &next_sp,
                                    Some(&prev),
                                    None,
                                    st.routing.policy.hide_split_parent_nodes,
                                    now,
                                ) {
                                    enqueue_pending_split_volume_sync(
                                        &mut st.pending_split_volumes,
                                        sync,
                                    );
                                }
                                SplitTransition::for_applying(
                                    &st.snapshot,
                                    &next_sp,
                                    Some(&prev),
                                    now,
                                )
                            } else if !enabled && prev.enabled {
                                if let Some(sync) = PendingSplitVolumeSync::for_split_removed(
                                    &st.snapshot,
                                    &prev,
                                    now,
                                ) {
                                    enqueue_pending_split_volume_sync(
                                        &mut st.pending_split_volumes,
                                        sync,
                                    );
                                }
                                SplitTransition::for_removing(&st.snapshot, &prev, now)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    };
                    let msg = if enabled {
                        "Enabled stereo output split"
                    } else {
                        "Disabled stereo output split"
                    };
                    if let Some(tr) = transition {
                        start_split_transition(&rc, tr, msg);
                    }
                    persist_and_apply_routing(&rc, true, msg);
                }
            },
            Some(Box::new(move || {
                if let Some(rc) = st_edit.upgrade() {
                    open_split_builder_for_existing(&rc, &sp_id_edit);
                }
            })),
            move || {
                if let Some(rc) = st_del.upgrade() {
                    let now = Instant::now();
                    let transition = {
                        let mut st = rc.borrow_mut();
                        let removed_split = st
                            .routing
                            .output_splits
                            .iter()
                            .find(|s| s.id == sp_id_del)
                            .cloned();
                        let tr = removed_split.as_ref().and_then(|removed| {
                            if let Some(sync) = PendingSplitVolumeSync::for_split_removed(
                                &st.snapshot,
                                removed,
                                now,
                            ) {
                                enqueue_pending_split_volume_sync(
                                    &mut st.pending_split_volumes,
                                    sync,
                                );
                            }
                            SplitTransition::for_removing(&st.snapshot, removed, now)
                        });
                        st.routing.output_splits.retain(|s| s.id != sp_id_del);
                        tr
                    };
                    if let Some(tr) = transition {
                        start_split_transition(&rc, tr, "Removed stereo output split");
                    }
                    persist_and_apply_routing(&rc, true, "Removed stereo output split");
                }
            },
        );
        st.routing_list_box.pack_start(&row, false, false, 0);
    }

    // 2. Input Splits (Mono Mic Extractors)
    for isp in &st.routing.input_splits {
        total_rows += 1;
        let expected = vec![input_split_node_name(&isp.id)];
        let (badge_txt, badge_cls) = resolve_route_status_badge(
            isp.enabled,
            &isp.id,
            &expected,
            &st.router_status,
            &st.snapshot,
        );
        let ch = isp.channels.first().copied().unwrap_or(0) + 1;
        let sub = format!("{} • Channel {ch} → Mono", isp.device_label);

        let id_tog = isp.id.clone();
        let id_del = isp.id.clone();
        let st_tog = Rc::downgrade(state);
        let st_del = Rc::downgrade(state);
        let suppress_tog = Rc::clone(&st.suppress_ui);

        let row = build_virtual_route_row(
            "audio-input-microphone-symbolic",
            &isp.name,
            &sub,
            badge_txt,
            badge_cls,
            isp.enabled,
            false,
            move |enabled| {
                if suppress_tog.get() {
                    return;
                }
                if let Some(rc) = st_tog.upgrade() {
                    if let Some(slot) = rc
                        .borrow_mut()
                        .routing
                        .input_splits
                        .iter_mut()
                        .find(|s| s.id == id_tog)
                    {
                        slot.enabled = enabled;
                    }
                    persist_and_apply_routing(
                        &rc,
                        false,
                        if enabled {
                            "Enabled mono mic extractor"
                        } else {
                            "Disabled mono mic extractor"
                        },
                    );
                }
            },
            None,
            move || {
                if let Some(rc) = st_del.upgrade() {
                    rc.borrow_mut()
                        .routing
                        .input_splits
                        .retain(|s| s.id != id_del);
                    persist_and_apply_routing(&rc, false, "Removed mono mic extractor");
                }
            },
        );
        st.routing_list_box.pack_start(&row, false, false, 0);
    }

    // 3. Simultaneous Output Mirrors
    for mir in &st.routing.mirrors {
        total_rows += 1;
        let expected = vec![mirror_node_name(&mir.id)];
        let (badge_txt, badge_cls) = resolve_route_status_badge(
            mir.enabled,
            &mir.id,
            &expected,
            &st.router_status,
            &st.snapshot,
        );
        let target_names: Vec<String> = mir
            .targets
            .iter()
            .map(|t| friendly_sink_label(&st.snapshot, t))
            .collect();
        let sub = format!(
            "Mirror: {}{}",
            target_names.join(" + "),
            if mir.latency_compensate {
                " • Latency synced"
            } else {
                ""
            }
        );

        let id_tog = mir.id.clone();
        let mir_edit = mir.clone();
        let id_del = mir.id.clone();
        let st_tog = Rc::downgrade(state);
        let st_edit = Rc::downgrade(state);
        let st_del = Rc::downgrade(state);
        let suppress_tog = Rc::clone(&st.suppress_ui);

        let row = build_virtual_route_row(
            "audio-speakers-symbolic",
            &mir.name,
            &sub,
            badge_txt,
            badge_cls,
            mir.enabled,
            true,
            move |enabled| {
                if suppress_tog.get() {
                    return;
                }
                if let Some(rc) = st_tog.upgrade() {
                    if let Some(slot) = rc
                        .borrow_mut()
                        .routing
                        .mirrors
                        .iter_mut()
                        .find(|m| m.id == id_tog)
                    {
                        slot.enabled = enabled;
                    }
                    persist_and_apply_routing(
                        &rc,
                        false,
                        if enabled {
                            "Enabled simultaneous output mirror"
                        } else {
                            "Disabled simultaneous output mirror"
                        },
                    );
                }
            },
            Some(Box::new(move || {
                if let Some(rc) = st_edit.upgrade() {
                    rc.borrow_mut().virtual_add_view = VirtualAddView::MirrorForm {
                        editing_id: Some(mir_edit.id.clone()),
                        name: mir_edit.name.clone(),
                        targets: mir_edit.targets.clone(),
                        latency_compensate: mir_edit.latency_compensate,
                    };
                    refresh_virtual_add_ui(&rc);
                }
            })),
            move || {
                if let Some(rc) = st_del.upgrade() {
                    rc.borrow_mut().routing.mirrors.retain(|m| m.id != id_del);
                    persist_and_apply_routing(&rc, false, "Removed simultaneous output mirror");
                }
            },
        );
        st.routing_list_box.pack_start(&row, false, false, 0);
    }

    // 4. Voice Processing Virtual Microphone (when active)
    if st.routing.voice_processing.enabled
        && (st.routing.voice_processing.noise_suppression
            || st.routing.voice_processing.echo_cancel)
    {
        total_rows += 1;
        let expected = vec![
            "kanso_voice_clean".to_string(),
            "kanso_voice_aec".to_string(),
            "kanso_voice_cleaned_mic".to_string(),
        ];
        let (badge_txt, badge_cls) = resolve_route_status_badge(
            true,
            "voice-processing",
            &expected,
            &st.router_status,
            &st.snapshot,
        );
        let mut stages = Vec::new();
        if st.routing.voice_processing.echo_cancel {
            stages.push("WebRTC Echo Cancel".to_string());
        }
        if st.routing.voice_processing.noise_suppression {
            stages.push(format!(
                "RNNoise ({}% VAD)",
                st.routing.voice_processing.vad_threshold
            ));
        }
        let st_tog = Rc::downgrade(state);
        let st_del = Rc::downgrade(state);
        let suppress_tog = Rc::clone(&st.suppress_ui);
        let row = build_virtual_route_row(
            "microphone-sensitivity-high-symbolic",
            "Voice Cleanup Virtual Mic",
            &stages.join(" → "),
            badge_txt,
            badge_cls,
            true,
            false,
            move |enabled| {
                if suppress_tog.get() {
                    return;
                }
                if let Some(rc) = st_tog.upgrade() {
                    rc.borrow_mut().routing.voice_processing.enabled = enabled;
                    persist_and_apply_routing(
                        &rc,
                        false,
                        if enabled {
                            "Enabled voice cleanup virtual mic"
                        } else {
                            "Disabled voice cleanup virtual mic"
                        },
                    );
                }
            },
            None,
            move || {
                if let Some(rc) = st_del.upgrade() {
                    {
                        let mut s = rc.borrow_mut();
                        s.routing.voice_processing.enabled = false;
                        s.routing.voice_processing.echo_cancel = false;
                    }
                    persist_and_apply_routing(&rc, false, "Disabled voice cleanup virtual mic");
                }
            },
        );
        st.routing_list_box.pack_start(&row, false, false, 0);
    }

    // 5. Virtual Mixer Channels
    for vch in &st.routing.virtual_channels {
        total_rows += 1;
        let expected = vec![virtual_channel_node_name(&vch.id)];
        let (badge_txt, badge_cls) = resolve_route_status_badge(
            vch.enabled,
            &vch.id,
            &expected,
            &st.router_status,
            &st.snapshot,
        );
        let target_label = if vch.target_sink.trim().is_empty() {
            "Follow Default Output".to_string()
        } else {
            friendly_sink_label(&st.snapshot, &vch.target_sink)
        };
        let sub = format!("App Mixer Bus → {target_label}");

        let id_tog = vch.id.clone();
        let vch_edit = vch.clone();
        let id_del = vch.id.clone();
        let st_tog = Rc::downgrade(state);
        let st_edit = Rc::downgrade(state);
        let st_del = Rc::downgrade(state);
        let suppress_tog = Rc::clone(&st.suppress_ui);

        let row = build_virtual_route_row(
            "applications-games-symbolic",
            &vch.name,
            &sub,
            badge_txt,
            badge_cls,
            vch.enabled,
            true,
            move |enabled| {
                if suppress_tog.get() {
                    return;
                }
                if let Some(rc) = st_tog.upgrade() {
                    if let Some(slot) = rc
                        .borrow_mut()
                        .routing
                        .virtual_channels
                        .iter_mut()
                        .find(|v| v.id == id_tog)
                    {
                        slot.enabled = enabled;
                    }
                    persist_and_apply_routing(
                        &rc,
                        false,
                        if enabled {
                            "Enabled virtual mixer channel"
                        } else {
                            "Disabled virtual mixer channel"
                        },
                    );
                }
            },
            Some(Box::new(move || {
                if let Some(rc) = st_edit.upgrade() {
                    rc.borrow_mut().virtual_add_view = VirtualAddView::VirtualChannelForm {
                        editing_id: Some(vch_edit.id.clone()),
                        name: vch_edit.name.clone(),
                        role: vch_edit.role.clone(),
                        target_sink: vch_edit.target_sink.clone(),
                    };
                    refresh_virtual_add_ui(&rc);
                }
            })),
            move || {
                if let Some(rc) = st_del.upgrade() {
                    rc.borrow_mut()
                        .routing
                        .virtual_channels
                        .retain(|v| v.id != id_del);
                    persist_and_apply_routing(&rc, false, "Removed virtual mixer channel");
                }
            },
        );
        st.routing_list_box.pack_start(&row, false, false, 0);
    }

    st.routing_empty_lbl.set_visible(total_rows == 0);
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

    let app_icon =
        if gtk::IconTheme::default().is_some_and(|theme| theme.has_icon(&stream.icon_name)) {
            &stream.icon_name
        } else if is_playback {
            "audio-x-generic-symbolic"
        } else {
            "audio-input-microphone-symbolic"
        };
    let icon = Image::from_icon_name(Some(app_icon), IconSize::Menu);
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
    let route_dd = Dropdown::new(&target_labels, initial_target);
    route_dd.set_width(204);
    route_dd.button.set_tooltip_text(Some(if is_playback {
        "Route this application to a different output device"
    } else {
        "Choose microphone for this recording application"
    }));
    route_dd.button.set_no_show_all(true);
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
    let mute_btn = ui::icon_button("audio-volume-high-symbolic", "Mute or unmute application");
    mute_btn.set_relief(gtk::ReliefStyle::None);
    mute_btn.set_focus_on_click(false);
    mute_btn.set_tooltip_text(Some("Mute / Unmute application"));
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

    let scale = ui::range(0., max_pct as f64, 1., &stream.name);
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

    // Playback streams (omit collapsed raw split parents unless raw mode or stream uses it)
    let has_non_collapsed = st
        .snapshot
        .sinks
        .iter()
        .any(|s| !is_collapsed_split_parent(s, &st.routing));
    let sink_targets: Vec<(u32, String)> = st
        .snapshot
        .sinks
        .iter()
        .filter(|s| {
            st.show_raw_hardware
                || !has_non_collapsed
                || !is_collapsed_split_parent(s, &st.routing)
                || st
                    .snapshot
                    .playback_streams
                    .iter()
                    .any(|p| p.device_index == s.index)
        })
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
        st.hardware_card_widgets.clear();
        st.cards_empty_lbl.set_visible(st.snapshot.cards.is_empty());

        for (i, card) in st.snapshot.cards.iter().enumerate() {
            if i > 0 {
                add_card_separator(&st.cards_box);
            }
            let card_container = GtkBox::new(Orientation::Vertical, 8);
            card_container
                .style_context()
                .add_class("kanso-sound-hw-row");

            let row = GtkBox::new(Orientation::Horizontal, 10);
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

            let dd = Dropdown::new(&prof_refs, &active_label);
            dd.set_width(176);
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
                record_sound_edit(&rc, |next| {
                    next.card_profiles.insert(card_idx, pname.clone());
                });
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

            let mut quirks_box_opt: Option<GtkBox> = None;
            if !card.is_bluetooth {
                let match_id = stable_card_match_id(card);
                let cur_quirk = find_device_quirk(&st.routing, &match_id)
                    .cloned()
                    .unwrap_or_default();
                let is_expanded = st.expanded_quirk_cards.contains(&match_id);

                let quirks_btn = ToggleButton::new();
                quirks_btn.set_focus_on_click(false);
                quirks_btn.set_valign(Align::Center);
                quirks_btn.set_active(is_expanded);
                quirks_btn.set_tooltip_text(Some("Per-device ALSA quirks & compatibility fixes"));
                ui::set_action(&quirks_btn, Action::Quiet);
                quirks_btn.style_context().add_class("ku-icon");
                quirks_btn.style_context().add_class("ku-compact");
                let q_img =
                    Image::from_icon_name(Some("applications-system-symbolic"), IconSize::Menu);
                q_img.set_pixel_size(14);
                quirks_btn.set_image(Some(&q_img));
                row.pack_end(&quirks_btn, false, false, 0);

                let qbox = GtkBox::new(Orientation::Vertical, 8);
                qbox.style_context().add_class("kanso-preview-box");
                qbox.set_no_show_all(true);

                // 1. Fix Volume Curve (soft_mixer + ignore_db)
                let (vc_row, vc_ctrl) = make_setting_row(
                    "Fix Volume Curve (Software Mixer / Ignore dB)",
                    "Bypass broken hardware dB tables on USB DACs & headsets",
                );
                let vc_sw = toggle(cur_quirk.soft_mixer || cur_quirk.ignore_db);
                {
                    let mid = match_id.clone();
                    let desc_c = card.description.clone();
                    let sup = Rc::clone(&st.suppress_ui);
                    let w = Rc::downgrade(state);
                    vc_sw.connect_state_set(move |_, active| {
                        if sup.get() {
                            return glib::Propagation::Proceed;
                        }
                        if let Some(rc) = w.upgrade() {
                            {
                                let mut s = rc.borrow_mut();
                                let q = upsert_device_quirk(&mut s.routing, &mid, &desc_c);
                                q.soft_mixer = active;
                                q.ignore_db = active;
                            }
                            persist_and_apply_routing(
                                &rc,
                                true,
                                &format!("{desc_c}: updated volume curve quirk"),
                            );
                        }
                        glib::Propagation::Proceed
                    });
                }
                vc_ctrl.pack_start(&vc_sw, false, false, 0);
                qbox.pack_start(&vc_row, false, false, 0);

                // 2. USB Stability Headroom
                let (hr_row, hr_ctrl) = make_setting_row(
                    "USB Stability Headroom",
                    "Extra ALSA buffer samples to prevent clicks or crackling",
                );
                let hr_vals = [0u32, 256, 512, 1024, 2048];
                let hr_labels = ["Default (0)", "256", "512", "1024", "2048"];
                let cur_hr_lbl = hr_vals
                    .iter()
                    .position(|v| *v == cur_quirk.headroom)
                    .map(|i| hr_labels[i])
                    .unwrap_or("Default (0)");
                let hr_dd = Dropdown::new(&hr_labels, cur_hr_lbl);
                hr_dd.set_width(126);
                {
                    let mid = match_id.clone();
                    let desc_c = card.description.clone();
                    let sup = Rc::clone(&st.suppress_ui);
                    let w = Rc::downgrade(state);
                    hr_dd.connect_selected(move |idx, _| {
                        if sup.get() {
                            return;
                        }
                        let val = hr_vals.get(idx).copied().unwrap_or(0);
                        if let Some(rc) = w.upgrade() {
                            {
                                let mut s = rc.borrow_mut();
                                let q = upsert_device_quirk(&mut s.routing, &mid, &desc_c);
                                q.headroom = val;
                            }
                            persist_and_apply_routing(
                                &rc,
                                true,
                                &format!("{desc_c}: USB headroom set to {val}"),
                            );
                        }
                    });
                }
                hr_ctrl.pack_start(&hr_dd.button, false, false, 0);
                qbox.pack_start(&hr_row, false, false, 0);

                // 3. Disable ALSA Batch Mode
                let (bm_row, bm_ctrl) = make_setting_row(
                    "Disable ALSA Batch Mode",
                    "Advanced USB troubleshooting for timing drift or choppy playback",
                );
                let bm_sw = toggle(cur_quirk.disable_batch);
                {
                    let mid = match_id.clone();
                    let desc_c = card.description.clone();
                    let sup = Rc::clone(&st.suppress_ui);
                    let w = Rc::downgrade(state);
                    bm_sw.connect_state_set(move |_, active| {
                        if sup.get() {
                            return glib::Propagation::Proceed;
                        }
                        if let Some(rc) = w.upgrade() {
                            {
                                let mut s = rc.borrow_mut();
                                let q = upsert_device_quirk(&mut s.routing, &mid, &desc_c);
                                q.disable_batch = active;
                            }
                            persist_and_apply_routing(
                                &rc,
                                true,
                                &format!("{desc_c}: updated ALSA batch mode quirk"),
                            );
                        }
                        glib::Propagation::Proceed
                    });
                }
                bm_ctrl.pack_start(&bm_sw, false, false, 0);
                qbox.pack_start(&bm_row, false, false, 0);

                // 4. Hide Unused Device
                let (hd_row, hd_ctrl) = make_setting_row(
                    "Hide Unused Device",
                    "Keep this hardware device out of Output / Input selection lists",
                );
                let hd_sw = toggle(cur_quirk.hidden);
                {
                    let mid = match_id.clone();
                    let desc_c = card.description.clone();
                    let sup = Rc::clone(&st.suppress_ui);
                    let w = Rc::downgrade(state);
                    hd_sw.connect_state_set(move |_, active| {
                        if sup.get() {
                            return glib::Propagation::Proceed;
                        }
                        if let Some(rc) = w.upgrade() {
                            {
                                let mut s = rc.borrow_mut();
                                let q = upsert_device_quirk(&mut s.routing, &mid, &desc_c);
                                q.hidden = active;
                            }
                            let msg = if active {
                                format!("Hidden device {desc_c}")
                            } else {
                                format!("Unhidden device {desc_c}")
                            };
                            persist_and_apply_routing(&rc, true, &msg);
                        }
                        glib::Propagation::Proceed
                    });
                }
                hd_ctrl.pack_start(&hd_sw, false, false, 0);
                qbox.pack_start(&hd_row, false, false, 0);

                qbox.foreach(|w| w.show_all());
                qbox.set_visible(is_expanded);

                {
                    let qb = qbox.clone();
                    let mid = match_id;
                    let w = Rc::downgrade(state);
                    quirks_btn.connect_toggled(move |btn| {
                        let open = btn.is_active();
                        qb.set_visible(open);
                        if let Some(rc) = w.upgrade() {
                            let mut s = rc.borrow_mut();
                            if open {
                                s.expanded_quirk_cards.insert(mid.clone());
                            } else {
                                s.expanded_quirk_cards.remove(&mid);
                            }
                        }
                    });
                }
                quirks_box_opt = Some(qbox);
            }

            row.pack_end(&dd.button, false, false, 0);
            card_container.pack_start(&row, false, false, 0);
            if let Some(qb) = quirks_box_opt {
                card_container.pack_start(&qb, false, false, 0);
            }
            st.cards_box.pack_start(&card_container, false, false, 0);
            card_container.show_all();
            st.hardware_card_widgets.push((
                card.device_bus_id.clone(),
                card.name.clone(),
                card_container,
            ));
        }
    }

    // Bluetooth Audio Policy subsection visibility (auto-expanded when any BT card is present)
    let has_bt_card = st.snapshot.cards.iter().any(|c| c.is_bluetooth);
    st.bt_policy_sep.set_visible(true);
    if has_bt_card {
        st.bt_policy_toggle_row.set_visible(false);
        st.bt_policy_box.set_visible(true);
    } else {
        st.bt_policy_toggle_row.set_visible(true);
        st.bt_policy_box
            .set_visible(st.bt_policy_toggle.is_active());
    }

    // Expandable Port Latency Offsets for BOTH Output and Input active card ports
    let mut latency_entries: Vec<(u32, String, String, String, i64)> = Vec::new();
    for card in &st.snapshot.cards {
        if card.active_profile.as_deref() == Some("off") {
            continue;
        }
        for port in &card.ports {
            let dir_tag = match port.direction {
                PortDirection::Output => "Output",
                PortDirection::Input => "Input",
            };
            let port_desc = if port.description.trim().is_empty() {
                port.name.as_str()
            } else {
                port.description.as_str()
            };
            let title = format!("{} — {} ({dir_tag})", card.description, port_desc);
            latency_entries.push((
                card.index,
                card.description.clone(),
                port.name.clone(),
                title,
                port.latency_offset_usec,
            ));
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
        st.latency_box.foreach(|child| child.show_all());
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
            st.in_mic_test_btn.set_label("Test mic");
            st.in_mic_test_btn
                .style_context()
                .remove_class("kanso-btn-active");
            st.in_mic_test_status.set_visible(false);
        }
        MicTestState::Recording => {
            let secs = (meters.mic_test_progress * 4.0).clamp(0.0, 4.0);
            st.in_mic_test_btn.set_label("Play now");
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

struct VolumePanel {
    summary: Summary,
    state: Label,
    db: Label,
    meter: LevelMeterWidget,
    mute: Button,
    icon: Image,
    scale: Scale,
    tick: Rc<Cell<Option<f64>>>,
    field: NumericValueField,
}

impl VolumePanel {
    fn new(input: bool, max: f64, tick: Option<f64>) -> Self {
        let (title, symbol, mute_name) = if input {
            (
                "Input volume",
                "microphone-sensitivity-high-symbolic",
                "Mute or unmute microphone",
            )
        } else {
            (
                "Output volume",
                "audio-volume-high-symbolic",
                "Mute or unmute output",
            )
        };
        let summary = Summary::new(title, "Connecting…", symbol);
        let meter = LevelMeterWidget::new(6, input);
        let state = ui::label("", "kanso-caption ku-muted");
        let db = ui::label("—", "kanso-caption ku-muted");
        let readings = ui::row();
        readings.pack_start(&state, true, true, 0);
        readings.add(&db);
        let levels = ui::column(6);
        levels.set_hexpand(false);
        levels.set_width_request(142);
        levels.set_valign(Align::Center);
        levels.add(&readings);
        levels.add(&meter.area);
        summary.header.add(&levels);

        let line = ui::row();
        let mute = ui::icon_button(symbol, mute_name);
        let icon = mute.image().and_downcast::<Image>().unwrap();
        let scale = ui::range(0., max, 1., title);
        scale.set_digits(0);
        scale.set_round_digits(0);
        disable_scroll_wheel(&scale);
        let tick = Rc::new(Cell::new(tick));
        attach_scale_tick(&scale, tick.clone());
        let field = NumericValueField::new(Some("%"), 64);
        field.entry.set_text("0");
        if let Some(a) = field.entry.accessible() {
            a.set_name(&format!("{title} percentage"));
        }
        line.add(&mute);
        line.pack_start(&scale, true, true, 0);
        line.add(&field.root);
        bind_setting_label_highlight(&summary.title, &line);
        summary.panel.add(&line);
        summary.panel.set_sensitive(false);
        Self {
            summary,
            state,
            db,
            meter,
            mute,
            icon,
            scale,
            tick,
            field,
        }
    }
}

// A server volume change can arrive while a percentage has focus. Merely
// tabbing through the field should never overwrite that change on blur.
fn connect_volume_entry(entry: &gtk::Entry, scale: &Scale, commit: impl Fn(&gtk::Entry) + 'static) {
    let original = Rc::new(RefCell::new(entry.text()));
    let initial = original.clone();
    entry.connect_focus_in_event(move |e, _| {
        initial.replace(e.text());
        glib::Propagation::Proceed
    });
    let scale = scale.clone();
    let finish = Rc::new(move |e: &gtk::Entry| {
        if *original.borrow() != e.text() {
            commit(e);
        } else {
            e.set_text(&format!("{:.0}", scale.value()));
        }
        original.replace(e.text());
    });
    let activate = finish.clone();
    entry.connect_activate(move |e| activate(e));
    entry.connect_focus_out_event(move |e, _| {
        finish(e);
        glib::Propagation::Proceed
    });
}

fn section_menu() -> gtk::MenuButton {
    let jump = ui::styled(gtk::MenuButton::new(), "ku-button ku-quiet ku-compact");
    let caption = ui::row();
    caption.add(&ui::body("Jump to"));
    caption.add(&ui::icon("pan-down-symbolic"));
    jump.add(&caption);
    if let Some(a) = jump.accessible() {
        a.set_name("Jump to a sound section");
    }
    let menu = ui::styled(gtk::Menu::new(), "ku-actions");
    menu.set_reserve_toggle_size(false);
    for (name, target) in [
        ("Output", "sound#output"),
        ("Input", "sound#input"),
        ("Volume mixer", "sound#apps"),
        ("Virtual devices and routing", "sound#routing"),
        ("Hardware and profiles", "sound#hardware"),
        ("Advanced", "sound#advanced"),
    ] {
        let item = gtk::MenuItem::with_label(name);
        item.connect_activate(move |_| {
            glib::idle_add_local_once(move || navigate_to_page(target));
        });
        menu.append(&item);
    }
    menu.show_all();
    jump.set_popup(Some(&menu));
    jump
}

pub fn build_sound_page(paths: KansoPaths) -> BuiltPage {
    let (container, scrolled, body, footer) =
        make_page_scaffold_with_undo("", "", "Connecting to the audio server…");
    body.style_context().add_class("ku-settings");
    body.set_spacing(ui::settings::SECTION_GAP);
    body.set_margin_top(22);
    let heading = ui::row();
    heading.pack_start(&ui::label("Sound", "kanso-page-title"), true, true, 0);
    heading.add(&section_menu());
    body.add(&heading);

    let initial_prefs = load_sound_preferences(&paths);
    let initial_routing = load_audio_routing_config(&paths);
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
    ui::set_action(&reconnect_btn, Action::Secondary);

    disconnected_box.pack_start(&disc_icon, false, false, 0);
    disconnected_box.pack_start(&disc_lbl, true, true, 0);
    disconnected_box.pack_end(&reconnect_btn, false, false, 0);
    disconnected_box.foreach(|w| w.show_all());
    body.pack_start(&disconnected_box, false, false, 0);

    // ── Card 1: Output (`#output`) ──────────────────────────────────────────
    let output_card = ui::column(ui::GAP);
    let VolumePanel {
        summary: out_summary,
        state: out_state_badge,
        db: out_db_lbl,
        meter: out_meter,
        mute: out_mute_btn,
        icon: out_mute_icon,
        scale: out_scale,
        tick: out_scale_tick,
        field: out_vol_field,
    } = VolumePanel::new(false, max_vol, init_tick);
    output_card.add(&out_summary.panel);
    let out_header = ui::row();
    out_header.set_margin_top(8);
    out_header.pack_start(&ui::label("Output device", "kanso-subtitle"), true, true, 0);

    let out_raw_toggle = ToggleButton::new();
    out_raw_toggle.set_focus_on_click(false);
    out_raw_toggle.set_valign(Align::Center);
    out_raw_toggle.set_tooltip_text(Some(
        "Show raw hardware parent sinks alongside stereo splits",
    ));
    ui::set_action(&out_raw_toggle, Action::Secondary);
    let out_raw_box = GtkBox::new(Orientation::Horizontal, 5);
    let out_raw_icon = Image::from_icon_name(Some("view-reveal-symbolic"), IconSize::Menu);
    out_raw_icon.set_pixel_size(14);
    let out_raw_lbl = Label::new(Some("Show raw hardware"));
    out_raw_lbl.style_context().add_class("kanso-caption");
    out_raw_box.pack_start(&out_raw_icon, false, false, 0);
    out_raw_box.pack_start(&out_raw_lbl, false, false, 0);
    out_raw_toggle.add(&out_raw_box);
    out_raw_toggle.set_no_show_all(true);
    out_raw_toggle.foreach(|w| w.show_all());
    out_raw_toggle.set_visible(false);

    out_header.add(&out_raw_toggle);
    output_card.add(&out_header);

    // Contextual Multichannel Interface Detection Banner
    let out_mc_banner = GtkBox::new(Orientation::Horizontal, 10);
    out_mc_banner.style_context().add_class("kanso-info-banner");
    out_mc_banner
        .style_context()
        .add_class("kanso-info-banner-accent");
    out_mc_banner.set_no_show_all(true);
    out_mc_banner.set_visible(false);

    let out_mc_icon = Image::from_icon_name(Some("audio-speakers-symbolic"), IconSize::Menu);
    out_mc_icon.set_pixel_size(18);
    out_mc_icon.set_valign(Align::Center);

    let out_mc_text = GtkBox::new(Orientation::Vertical, 2);
    out_mc_text.set_hexpand(true);
    let out_mc_title_lbl = Label::new(Some("Multi-channel interface detected"));
    out_mc_title_lbl.set_halign(Align::Start);
    out_mc_title_lbl.set_xalign(0.0);
    out_mc_title_lbl.set_line_wrap(true);
    out_mc_title_lbl
        .style_context()
        .add_class("kanso-body-strong");
    let out_mc_sub_lbl = Label::new(Some(
        "Split into independent stereo outputs (e.g., Monitors & Headphones) so you can switch between them natively.",
    ));
    out_mc_sub_lbl.set_halign(Align::Start);
    out_mc_sub_lbl.set_xalign(0.0);
    out_mc_sub_lbl.set_line_wrap(true);
    out_mc_sub_lbl.style_context().add_class("kanso-caption");
    out_mc_sub_lbl.style_context().add_class("kanso-muted");
    out_mc_text.pack_start(&out_mc_title_lbl, false, false, 0);
    out_mc_text.pack_start(&out_mc_sub_lbl, false, false, 0);

    let out_mc_action_btn = Button::with_label("Split into Stereo Pairs…");
    out_mc_action_btn.set_valign(Align::Center);
    out_mc_action_btn.set_focus_on_click(false);
    ui::set_action(&out_mc_action_btn, Action::Primary);

    out_mc_banner.pack_start(&out_mc_icon, false, false, 0);
    out_mc_banner.pack_start(&out_mc_text, true, true, 0);
    out_mc_banner.pack_end(&out_mc_action_btn, false, false, 0);
    out_mc_banner.foreach(|w| w.show_all());
    output_card.pack_start(&out_mc_banner, false, false, 0);

    // Inline Stereo Pair Split Builder drawer
    let out_split_builder_box = GtkBox::new(Orientation::Vertical, 10);
    out_split_builder_box
        .style_context()
        .add_class("kanso-sound-builder-box");
    out_split_builder_box.set_no_show_all(true);
    out_split_builder_box.set_visible(false);
    output_card.pack_start(&out_split_builder_box, false, false, 0);

    let out_devices_overlay = Overlay::new();
    let out_devices_box = ui::column(2);
    out_devices_overlay.add(&out_devices_box);

    let out_loading_overlay = EventBox::new();
    out_loading_overlay.set_visible_window(false);
    out_loading_overlay.set_above_child(true);
    out_loading_overlay.set_no_show_all(true);
    out_loading_overlay.set_visible(false);
    out_loading_overlay.set_hexpand(true);
    out_loading_overlay.set_vexpand(true);
    out_loading_overlay.set_halign(Align::Fill);
    out_loading_overlay.set_valign(Align::Fill);
    out_loading_overlay.connect_button_press_event(|_, _| glib::Propagation::Stop);
    out_loading_overlay.connect_button_release_event(|_, _| glib::Propagation::Stop);

    let out_loading_scrim = GtkBox::new(Orientation::Vertical, 0);
    out_loading_scrim.set_hexpand(true);
    out_loading_scrim.set_vexpand(true);
    out_loading_scrim.set_halign(Align::Fill);
    out_loading_scrim.set_valign(Align::Fill);
    out_loading_scrim
        .style_context()
        .add_class("kanso-sound-loading-overlay");

    let out_loading_spinner = RotatingSpinner::new(34);
    out_loading_scrim.pack_start(&out_loading_spinner.area, true, false, 0);
    out_loading_scrim.show_all();
    out_loading_overlay.add(&out_loading_scrim);
    out_devices_overlay.add_overlay(&out_loading_overlay);
    output_card.pack_start(&out_devices_overlay, false, false, 0);

    let out_controls_box = ui::column(ui::GAP);
    // Output Port dropdown (shown dynamically when >= 2 ports)
    let (out_port_row, out_port_ctrl) = make_setting_row(
        "Output port",
        "Physical connector or jack on the active output device",
    );
    let out_port_dd = Dropdown::new(&["Default"], "Default");
    out_port_dd.set_width(180);
    out_port_ctrl.pack_start(&out_port_dd.button, false, false, 0);
    out_port_row.set_no_show_all(true);
    out_port_row.foreach(|w| w.show_all());
    out_port_row.set_visible(false);
    out_controls_box.pack_start(&out_port_row, false, false, 0);

    // Output Balance slider
    let (out_bal_row, out_bal_ctrl) =
        make_setting_row("Balance", "Right-click the slider to center it.");
    let out_bal_scale = ui::range(-1., 1., 0.01, "Output balance");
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
        "Individual channels",
        "Unlock fine-grained per-channel output volumes",
    );
    let out_channels_toggle = ToggleButton::with_label("Show channels");
    out_channels_toggle.set_focus_on_click(false);
    ui::set_action(&out_channels_toggle, Action::Secondary);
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
        "Test speakers",
        "Play an isolated identification chime on any channel",
    );
    let out_test_sweep_btn = Button::with_label("Test all");
    out_test_sweep_btn.set_focus_on_click(false);
    ui::set_action(&out_test_sweep_btn, Action::Secondary);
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

    let out_options = disclosure("Output options", &out_controls_box);
    out_options.show_all();
    out_options.set_no_show_all(true);
    out_options.hide();
    output_card.add(&out_options);
    body.add(&output_card);
    let sound_events = ui::column(ui::GAP);
    body.add(&sound_events);

    // ── Card 2: Input / Microphone (`#input`) ───────────────────────────────
    let input_card = ui::column(ui::GAP);
    let VolumePanel {
        summary: in_summary,
        state: in_state_badge,
        db: in_db_lbl,
        meter: in_meter,
        mute: in_mute_btn,
        icon: in_mute_icon,
        scale: in_scale,
        tick: in_scale_tick,
        field: in_vol_field,
    } = VolumePanel::new(true, max_vol, init_tick);
    input_card.add(&in_summary.panel);
    let in_header = ui::row();
    in_header.set_margin_top(8);
    in_header.pack_start(&ui::label("Input device", "kanso-subtitle"), true, true, 0);

    let in_mic_test_btn = Button::with_label("Test mic");
    in_mic_test_btn.set_focus_on_click(false);
    in_mic_test_btn.set_tooltip_text(Some(
        "Record a short 4-second microphone sample and play it back cleanly without feedback",
    ));
    ui::set_action(&in_mic_test_btn, Action::Secondary);
    in_mic_test_btn.set_sensitive(false);

    in_header.add(&in_mic_test_btn);
    input_card.add(&in_header);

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

    let in_devices_box = ui::column(2);
    input_card.pack_start(&in_devices_box, false, false, 0);

    let in_controls_box = ui::column(ui::GAP);
    // Input Port dropdown
    let (in_port_row, in_port_ctrl) =
        make_setting_row("Input port", "Physical microphone jack or line-in source");
    let in_port_dd = Dropdown::new(&["Default"], "Default");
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
    let in_bal_scale = ui::range(-1., 1., 0.01, "Input balance");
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
    let in_channels_toggle = ToggleButton::with_label("Show channels");
    in_channels_toggle.set_focus_on_click(false);
    ui::set_action(&in_channels_toggle, Action::Secondary);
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

    let in_options = disclosure("Input options", &in_controls_box);
    in_options.show_all();
    in_options.set_no_show_all(true);
    in_options.hide();
    input_card.add(&in_options);

    // 1-Click Mono XLR Mic Extraction Row
    let (in_mono_mic_row, in_mono_mic_ctrl) = make_setting_row(
        "Mono mic extraction",
        "Fix single XLR microphones that only record in the left ear (no -6 dB downmix loss)",
    );
    let mono_opts: Vec<&str> = MonoMicMode::ALL.iter().map(|m| m.label()).collect();
    let in_mono_mic_dd = Dropdown::new(&mono_opts, MonoMicMode::Off.label());
    in_mono_mic_dd.set_width(196);
    in_mono_mic_ctrl.pack_start(&in_mono_mic_dd.button, false, false, 0);
    in_mono_mic_row.set_no_show_all(true);
    in_mono_mic_row.foreach(|w| w.show_all());
    in_mono_mic_row.set_visible(false);
    input_card.pack_start(&in_mono_mic_row, false, false, 0);

    let voice = ui::column(ui::GAP);
    input_card.add(&disclosure("Voice cleanup and protection", &voice));

    let rnnoise_present = rnnoise_ladspa_available();
    let rnnoise_sub = if rnnoise_present {
        "Real-time neural filter for keyboard clicks, fans, and room noise"
    } else {
        "Requires noise-suppression-for-voice package (/usr/lib/ladspa/librnnoise_ladspa.so)"
    };
    let (in_rnnoise_row, in_rnnoise_ctrl) =
        make_setting_row("Microphone Noise Suppression (RNNoise)", rnnoise_sub);
    let in_rnnoise_switch = toggle(false);
    let init_rnnoise_on = initial_routing.voice_processing.enabled
        && initial_routing.voice_processing.noise_suppression;
    in_rnnoise_switch.set_active(init_rnnoise_on);
    in_rnnoise_ctrl.pack_start(&in_rnnoise_switch, false, false, 0);
    voice.pack_start(&in_rnnoise_row, false, false, 0);

    let in_vad_row = GtkBox::new(Orientation::Vertical, 4);
    in_vad_row.style_context().add_class("ku-settings");
    in_vad_row.set_no_show_all(true);
    let in_vad_slider = EditableSlider::add_row(
        &in_vad_row,
        "Voice activity threshold",
        "Higher values gate more background noise between spoken words",
        0.0,
        95.0,
        5.0,
        initial_routing.voice_processing.vad_threshold as f64,
        1.0,
        0,
        Some("%"),
    )
    .with_default(50.0);
    in_vad_row.foreach(|w| w.show_all());
    in_vad_row.set_visible(init_rnnoise_on);
    voice.pack_start(&in_vad_row, false, false, 0);

    let (in_aec_row, in_aec_ctrl) = make_setting_row(
        "Speaker Echo Cancellation (WebRTC AEC)",
        "Cancel desktop speaker spill before noise suppression",
    );
    let in_aec_switch = toggle(false);
    let init_aec_on =
        initial_routing.voice_processing.enabled && initial_routing.voice_processing.echo_cancel;
    in_aec_switch.set_active(init_aec_on);
    in_aec_ctrl.pack_start(&in_aec_switch, false, false, 0);
    voice.pack_start(&in_aec_row, false, false, 0);

    let in_bt_aec_warn = GtkBox::new(Orientation::Horizontal, 8);
    in_bt_aec_warn
        .style_context()
        .add_class("kanso-info-banner");
    in_bt_aec_warn
        .style_context()
        .add_class("kanso-info-banner-warn");
    in_bt_aec_warn.set_no_show_all(true);
    let bt_warn_icon = Image::from_icon_name(Some("dialog-warning-symbolic"), IconSize::Menu);
    bt_warn_icon.set_pixel_size(15);
    let bt_warn_lbl = Label::new(Some(
        "Active output is Bluetooth A2DP — wireless latency can reduce speaker echo cancellation accuracy.",
    ));
    bt_warn_lbl.set_halign(Align::Start);
    bt_warn_lbl.set_xalign(0.0);
    bt_warn_lbl.set_line_wrap(true);
    bt_warn_lbl.style_context().add_class("kanso-caption");
    in_bt_aec_warn.pack_start(&bt_warn_icon, false, false, 0);
    in_bt_aec_warn.pack_start(&bt_warn_lbl, true, true, 0);
    in_bt_aec_warn.foreach(|w| w.show_all());
    in_bt_aec_warn.set_visible(false);
    voice.pack_start(&in_bt_aec_warn, false, false, 0);

    let (in_agc_row, in_agc_ctrl) = make_setting_row(
        "Block App Mic Auto-Gain (WebRTC AGC)",
        "Prevent Chrome, Discord, and Electron apps from hijacking your microphone volume",
    );
    let in_agc_block_switch = toggle(initial_routing.policy.block_webrtc_agc);
    in_agc_ctrl.pack_start(&in_agc_block_switch, false, false, 0);
    voice.pack_start(&in_agc_row, false, false, 0);

    body.pack_start(&input_card, false, false, 0);

    // ── Card 3: Volume Mixer — Applications (`#apps`) ───────────────────────
    let apps_card = ui::column(ui::GAP);
    apps_card.add(&ui::label("Volume mixer", "kanso-subtitle"));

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
    let rec_hdr = Label::new(Some("Recording applications"));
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

    // ── Card 4: Virtual Devices & Routing (`#routing`) ──────────────────────
    let routing_card = ui::column(ui::GAP);
    let routing_hdr = ui::row();
    let routing_title_col = ui::column(3);
    routing_title_col.set_hexpand(true);
    let heading = ui::label("Virtual devices and routing", "kanso-subtitle");
    heading.set_line_wrap(true);
    routing_title_col.add(&heading);
    routing_title_col.add(&ui::supporting(
        "Split channels, create a mono input or play through multiple outputs.",
    ));

    let routing_add_toggle = ToggleButton::new();
    routing_add_toggle.set_focus_on_click(false);
    routing_add_toggle.set_valign(Align::Center);
    ui::set_action(&routing_add_toggle, Action::Secondary);
    let add_btn_box = GtkBox::new(Orientation::Horizontal, 6);
    let add_btn_icon = Image::from_icon_name(Some("list-add-symbolic"), IconSize::Menu);
    add_btn_icon.set_pixel_size(14);
    let add_btn_lbl = Label::new(Some("Add Virtual Device…"));
    add_btn_box.pack_start(&add_btn_icon, false, false, 0);
    add_btn_box.pack_start(&add_btn_lbl, false, false, 0);
    routing_add_toggle.add(&add_btn_box);

    routing_hdr.pack_start(&routing_title_col, true, true, 0);
    routing_hdr.pack_end(&routing_add_toggle, false, false, 0);
    routing_card.pack_start(&routing_hdr, false, false, 0);

    let routing_add_panel = GtkBox::new(Orientation::Vertical, 8);
    routing_add_panel
        .style_context()
        .add_class("kanso-sound-builder-box");
    routing_add_panel.set_no_show_all(true);
    routing_add_panel.set_visible(false);
    routing_card.pack_start(&routing_add_panel, false, false, 0);

    let routing_empty_lbl = Label::new(Some(
        "No virtual audio devices configured. Click Add Virtual Device… to split outputs, extract mono mics, mirror devices, or add mixer channels.",
    ));
    routing_empty_lbl.set_halign(Align::Start);
    routing_empty_lbl.set_xalign(0.0);
    routing_empty_lbl.set_line_wrap(true);
    routing_empty_lbl.style_context().add_class("kanso-caption");
    routing_empty_lbl.style_context().add_class("kanso-muted");
    routing_card.pack_start(&routing_empty_lbl, false, false, 0);

    let routing_list_box = GtkBox::new(Orientation::Vertical, 8);
    routing_card.pack_start(&routing_list_box, false, false, 0);

    if let Some(patchbay_bin) = detect_patchbay_tool() {
        let pb_footer = GtkBox::new(Orientation::Horizontal, 8);
        let pb_btn = Button::new();
        pb_btn.set_focus_on_click(false);
        ui::set_action(&pb_btn, Action::Secondary);
        let pb_box = GtkBox::new(Orientation::Horizontal, 6);
        let pb_icon = Image::from_icon_name(Some("applications-system-symbolic"), IconSize::Menu);
        pb_icon.set_pixel_size(14);
        let pb_lbl = Label::new(Some("Open Patchbay"));
        pb_box.pack_start(&pb_icon, false, false, 0);
        pb_box.pack_start(&pb_lbl, false, false, 0);
        pb_btn.add(&pb_box);
        pb_btn.set_tooltip_text(Some(&format!("Launch {patchbay_bin} audio graph patchbay")));
        pb_btn.connect_clicked(move |_| {
            let _ = Command::new(patchbay_bin)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        });
        pb_footer.pack_end(&pb_btn, false, false, 0);
        routing_card.pack_start(&pb_footer, false, false, 0);
    }

    body.pack_start(&routing_card, false, false, 0);

    // ── Card 5: Hardware & Profiles (`#hardware`) ───────────────────────────
    let hardware_card = ui::column(ui::GAP);
    hardware_card.add(&ui::label("Hardware and profiles", "kanso-subtitle"));

    let cards_empty_lbl = Label::new(Some("No audio hardware cards reported by PipeWire."));
    cards_empty_lbl.set_halign(Align::Start);
    cards_empty_lbl.style_context().add_class("kanso-caption");
    cards_empty_lbl.style_context().add_class("kanso-muted");
    hardware_card.pack_start(&cards_empty_lbl, false, false, 0);

    let cards_box = GtkBox::new(Orientation::Vertical, 10);
    hardware_card.pack_start(&cards_box, false, false, 0);

    let (latency_toggle_row, latency_toggle_ctrl) = make_setting_row(
        "Port Latency Offset",
        "Fine-tune output and input lip-sync delay (-500 ms to +500 ms)",
    );
    let latency_toggle = ToggleButton::with_label("Configure");
    latency_toggle.set_focus_on_click(false);
    ui::set_action(&latency_toggle, Action::Secondary);
    latency_toggle_ctrl.pack_start(&latency_toggle, false, false, 0);
    latency_toggle_row.set_no_show_all(true);
    latency_toggle_row.foreach(|w| w.show_all());
    latency_toggle_row.set_visible(false);
    hardware_card.pack_start(&latency_toggle_row, false, false, 0);

    let latency_box = GtkBox::new(Orientation::Vertical, 10);
    latency_box.style_context().add_class("ku-settings");
    latency_box.style_context().add_class("kanso-preview-box");
    latency_box.set_no_show_all(true);
    latency_box.set_visible(false);
    hardware_card.pack_start(&latency_box, false, false, 0);

    // Bluetooth Audio Policy subsection inside #hardware
    let bt_policy_sep = Separator::new(Orientation::Horizontal);
    bt_policy_sep.style_context().add_class("kanso-card-sep");
    hardware_card.pack_start(&bt_policy_sep, false, false, 0);

    let (bt_policy_toggle_row, bt_policy_toggle_ctrl) = make_setting_row(
        "Bluetooth Audio Policy",
        "Configure call profile switching, LDAC quality, and LE Audio compatibility",
    );
    let bt_policy_toggle = ToggleButton::with_label("Configure");
    bt_policy_toggle.set_focus_on_click(false);
    ui::set_action(&bt_policy_toggle, Action::Secondary);
    bt_policy_toggle_ctrl.pack_start(&bt_policy_toggle, false, false, 0);
    bt_policy_toggle_row.set_no_show_all(true);
    bt_policy_toggle_row.foreach(|w| w.show_all());
    hardware_card.pack_start(&bt_policy_toggle_row, false, false, 0);

    let bt_policy_box = GtkBox::new(Orientation::Vertical, 10);
    bt_policy_box.set_no_show_all(true);

    let bt_hdr = Label::new(Some("BLUETOOTH AUDIO"));
    bt_hdr.set_halign(Align::Start);
    bt_hdr.style_context().add_class("kanso-overline");
    bt_hdr.style_context().add_class("kanso-muted");
    bt_policy_box.pack_start(&bt_hdr, false, false, 0);

    let (bt_hfp_row, bt_hfp_ctrl) = make_setting_row(
        "Auto-switch Bluetooth to Call Mode (HFP)",
        "Switch headphones to Hands-Free profile when an app opens the microphone",
    );
    let bt_hfp_switch = toggle(initial_routing.policy.bluetooth_autoswitch_hfp);
    bt_hfp_ctrl.pack_start(&bt_hfp_switch, false, false, 0);
    bt_policy_box.pack_start(&bt_hfp_row, false, false, 0);

    let (bt_ldac_row, bt_ldac_ctrl) = make_setting_row(
        "LDAC Quality",
        "Bitrate target for Bluetooth headphones supporting Sony LDAC",
    );
    let ldac_opts: Vec<&str> = LdacQuality::ALL.iter().map(|q| q.label()).collect();
    let bt_ldac_dd = Dropdown::new(
        &ldac_opts,
        LdacQuality::parse(&initial_routing.policy.bluetooth_ldac_quality).label(),
    );
    bt_ldac_dd.set_width(196);
    bt_ldac_ctrl.pack_start(&bt_ldac_dd.button, false, false, 0);
    bt_policy_box.pack_start(&bt_ldac_row, false, false, 0);

    let (bt_le_row, bt_le_ctrl) = make_setting_row(
        "Disable LE Audio (BAP/LC3)",
        "Compatibility workaround for dual-mode headsets with A2DP codec issues",
    );
    let bt_le_disable_switch = toggle(initial_routing.policy.bluetooth_disable_le_audio);
    bt_le_ctrl.pack_start(&bt_le_disable_switch, false, false, 0);
    bt_policy_box.pack_start(&bt_le_row, false, false, 0);

    bt_policy_box.foreach(|w| w.show_all());
    bt_policy_box.set_visible(false);
    hardware_card.pack_start(&bt_policy_box, false, false, 0);

    body.pack_start(&hardware_card, false, false, 0);

    // ── Card 5: Sound Preferences & System Audio (`#advanced`) ──────────────
    let advanced_card = ui::column(ui::GAP);
    let (boost_row, boost_ctrl) = make_setting_row(
        "Allow volume above 100%",
        "Raise the maximum volume to 150% for quiet media.",
    );
    let boost_switch = toggle(initial_prefs.over_amplification);
    boost_ctrl.pack_start(&boost_switch, false, false, 0);
    advanced_card.pack_start(&boost_row, false, false, 0);

    let (monitors_row, monitors_ctrl) = make_setting_row(
        "Show monitor inputs",
        "Include loopback sources in microphone and recording menus.",
    );
    let monitors_switch = toggle(initial_prefs.show_monitor_sources);
    monitors_ctrl.pack_start(&monitors_switch, false, false, 0);
    advanced_card.pack_start(&monitors_row, false, false, 0);

    add_card_separator(&advanced_card);

    let (event_row, event_ctrl) = make_setting_row(
        "System sounds",
        "Play alerts for notifications and dialogs.",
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
    alert_preview_btn.set_valign(Align::Center);
    ui::set_action(&alert_preview_btn, Action::Secondary);

    let event_sounds_switch = toggle(initial_prefs.event_sounds_enabled);
    event_sounds_switch.set_valign(Align::Center);
    event_ctrl.pack_start(&alert_preview_btn, false, false, 0);
    event_ctrl.pack_start(&event_sounds_switch, false, false, 0);
    sound_events.add(&event_row);

    let (feedback_row, feedback_ctrl) = make_setting_row(
        "Interaction sounds",
        "Play sounds for clicks and keyboard focus in supported apps.",
    );
    let feedback_sounds_switch = toggle(initial_prefs.input_feedback_sounds);
    feedback_ctrl.pack_start(&feedback_sounds_switch, false, false, 0);
    sound_events.add(&feedback_row);

    // Latency & Buffer Profile (Quantum)
    let (lat_preset_row, lat_preset_ctrl) = make_setting_row(
        "Latency and buffer profile",
        "Adjust PipeWire scheduling quantum live without restarting audio",
    );
    let preset_opts: Vec<&str> = LatencyPreset::ALL.iter().map(|p| p.label()).collect();
    let latency_preset_dd = Dropdown::new(
        &preset_opts,
        LatencyPreset::parse(&initial_routing.policy.latency_preset).label(),
    );
    latency_preset_dd.set_width(188);
    lat_preset_ctrl.pack_start(&latency_preset_dd.button, false, false, 0);
    advanced_card.pack_start(&lat_preset_row, false, false, 0);

    // Audio Diagnostics expandable panel
    let (diag_row, diag_ctrl) = make_setting_row(
        "Audio Diagnostics",
        "Inspect PipeWire, WirePlumber, audio router, realtime scheduling, and plugins",
    );
    let diag_run_btn = Button::new();
    diag_run_btn.set_focus_on_click(false);
    ui::set_action(&diag_run_btn, Action::Secondary);
    let diag_btn_box = GtkBox::new(Orientation::Horizontal, 6);
    let diag_icon = Image::from_icon_name(Some("view-refresh-symbolic"), IconSize::Menu);
    diag_icon.set_pixel_size(14);
    diag_btn_box.pack_start(&diag_icon, false, false, 0);
    diag_btn_box.pack_start(&Label::new(Some("Run Diagnostics")), false, false, 0);
    diag_run_btn.add(&diag_btn_box);
    diag_ctrl.pack_start(&diag_run_btn, false, false, 0);
    advanced_card.pack_start(&diag_row, false, false, 0);

    let diag_box = GtkBox::new(Orientation::Vertical, 6);
    diag_box.style_context().add_class("kanso-preview-box");
    diag_box.set_no_show_all(true);
    diag_box.set_visible(false);
    advanced_card.pack_start(&diag_box, false, false, 0);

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
    let bt_btn = Button::with_label("Bluetooth devices");
    bt_btn.set_focus_on_click(false);
    ui::set_action(&bt_btn, Action::Secondary);
    bt_btn.connect_clicked(|_| navigate_to_page("bluetooth"));

    let taskbar_btn = Button::with_label("Taskbar audio widget");
    taskbar_btn.set_focus_on_click(false);
    ui::set_action(&taskbar_btn, Action::Secondary);
    taskbar_btn.connect_clicked(|_| navigate_to_page("taskbar#modules"));

    let reset_audio_state_btn = Button::new();
    reset_audio_state_btn.set_focus_on_click(false);
    reset_audio_state_btn.set_tooltip_text(Some(
        "Clear stuck WirePlumber saved audio state and reload wireplumber.service",
    ));
    ui::set_action(&reset_audio_state_btn, Action::Destructive);
    let reset_wp_box = GtkBox::new(Orientation::Horizontal, 6);
    let reset_wp_icon = Image::from_icon_name(Some("system-reboot-symbolic"), IconSize::Menu);
    reset_wp_icon.set_pixel_size(14);
    reset_wp_box.pack_start(&reset_wp_icon, false, false, 0);
    reset_wp_box.pack_start(
        &Label::new(Some("Reset saved audio state")),
        false,
        false,
        0,
    );
    reset_audio_state_btn.add(&reset_wp_box);

    let reset_prefs_btn = Button::with_label("Reset defaults");
    reset_prefs_btn.set_focus_on_click(false);
    ui::set_action(&reset_prefs_btn, Action::Secondary);

    actions_row.pack_start(&bt_btn, false, false, 0);
    actions_row.pack_start(&taskbar_btn, false, false, 0);
    actions_row.pack_end(&reset_prefs_btn, false, false, 0);
    advanced_card.pack_start(&actions_row, false, false, 0);

    let recovery_row = GtkBox::new(Orientation::Horizontal, 8);
    recovery_row.pack_start(&reset_audio_state_btn, false, false, 0);
    advanced_card.pack_start(&recovery_row, false, false, 0);

    let advanced = disclosure("Advanced", &advanced_card);
    body.add(&advanced);

    // ── Shared State Initialization ─────────────────────────────────────────
    let slot_id = NEXT_SOUND_SLOT_ID.fetch_add(1, Ordering::Relaxed);
    let initial_undo =
        SoundUndoState::from_live(&initial_prefs, &initial_routing, &SoundSnapshot::default());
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
    let out_mc_target_sink: Rc<Cell<Option<u32>>> = Rc::new(Cell::new(None));
    let in_mono_mic_target: Rc<RefCell<Option<(String, String)>>> = Rc::new(RefCell::new(None));
    let split_draft: Rc<RefCell<Option<SplitBuilderDraft>>> = Rc::new(RefCell::new(None));

    let state = Rc::new(RefCell::new(SoundPageState {
        slot_id,
        scrolled: scrolled.clone(),
        paths: paths.clone(),
        prefs: initial_prefs,
        routing: initial_routing,
        router_status: RouterStatus::default(),
        snapshot: SoundSnapshot::default(),
        client: None,
        footer: footer.clone(),
        history: UndoStack::new(initial_undo),
        history_initialized: false,
        suppress_ui: Rc::clone(&suppress_ui),
        visible: false,
        show_raw_hardware: false,
        split_draft: Rc::clone(&split_draft),
        pending_split_volumes: Vec::new(),
        split_transition: None,
        split_transition_timer: None,
        split_transition_completion_msg: None,
        pending_glint_sinks: HashSet::new(),
        pending_pro_audio_open: None,
        virtual_add_view: VirtualAddView::Hidden,
        expanded_quirk_cards: HashSet::new(),
        hardware_card_widgets: Vec::new(),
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
        out_raw_toggle: out_raw_toggle.clone(),
        out_summary,
        out_state_badge,
        out_db_lbl,
        out_meter,
        out_mc_banner,
        out_mc_title_lbl,
        out_mc_target_sink: Rc::clone(&out_mc_target_sink),
        out_split_builder_box,
        out_devices_box,
        out_loading_overlay,
        out_loading_spinner,
        out_devices_sig: String::new(),
        out_options,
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
        in_summary,
        in_state_badge,
        in_db_lbl,
        in_mic_test_btn: in_mic_test_btn.clone(),
        in_mic_test_status,
        in_meter,
        in_devices_box,
        in_devices_sig: String::new(),
        in_options,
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
        in_mono_mic_row,
        in_mono_mic_dd: in_mono_mic_dd.clone(),
        in_mono_mic_target: Rc::clone(&in_mono_mic_target),
        in_rnnoise_switch: in_rnnoise_switch.clone(),
        in_vad_row: in_vad_row.clone(),
        in_vad_slider: in_vad_slider.clone(),
        in_aec_switch: in_aec_switch.clone(),
        in_bt_aec_warn,
        in_agc_block_switch: in_agc_block_switch.clone(),
        playback_empty_lbl,
        playback_list_box,
        playback_rows: HashMap::new(),
        recording_section_box,
        recording_list_box,
        recording_rows: HashMap::new(),
        routing_add_toggle: routing_add_toggle.clone(),
        routing_add_panel,
        routing_empty_lbl,
        routing_list_box,
        routing_sig: String::new(),
        cards_box,
        cards_empty_lbl,
        cards_sig: String::new(),
        latency_toggle_row,
        latency_toggle: latency_toggle.clone(),
        latency_box: latency_box.clone(),
        latency_sig: String::new(),
        bt_policy_sep,
        bt_policy_toggle_row,
        bt_policy_toggle: bt_policy_toggle.clone(),
        bt_policy_box: bt_policy_box.clone(),
        bt_hfp_switch: bt_hfp_switch.clone(),
        bt_ldac_dd: bt_ldac_dd.clone(),
        bt_le_disable_switch: bt_le_disable_switch.clone(),
        boost_switch: boost_switch.clone(),
        monitors_switch: monitors_switch.clone(),
        event_sounds_switch: event_sounds_switch.clone(),
        feedback_sounds_switch: feedback_sounds_switch.clone(),
        latency_preset_dd: latency_preset_dd.clone(),
        diag_run_btn: diag_run_btn.clone(),
        diag_box: diag_box.clone(),
        reset_audio_state_btn: reset_audio_state_btn.clone(),
        server_val_lbl,
        format_val_lbl,
    }));

    // ── Connect Live PipeWire / PulseAudio Threaded Bridge (Zero Polling) ───
    let pending_snap: Arc<Mutex<Option<SoundSnapshot>>> = Arc::new(Mutex::new(None));
    let dispatch_scheduled = Arc::new(AtomicBool::new(false));
    let alive = Arc::new(AtomicBool::new(true));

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
                // refresh() can fail synchronously while the GTK handler still
                // borrows the page. Always deliver snapshots on the next turn.
                glib::idle_add_once(move || {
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
            drop(st);
            spawn_router_status_refresh(&st_ref);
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

    // ── Wire Reconnect, Output Split, Voice Cleanup, Routing, Bluetooth & Diagnostics ──
    {
        let st_ref = Rc::clone(&state);
        reconnect_btn.connect_clicked(move |_| {
            if let Some(c) = st_ref.borrow().client.clone() {
                c.refresh();
            }
            spawn_router_status_refresh(&st_ref);
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let icon = out_raw_icon.clone();
        let lbl = out_raw_lbl.clone();
        let suppress = suppress_ui.clone();
        out_raw_toggle.connect_toggled(move |btn| {
            let show_raw = btn.is_active();
            icon.set_from_icon_name(
                Some(if show_raw {
                    "view-conceal-symbolic"
                } else {
                    "view-reveal-symbolic"
                }),
                IconSize::Menu,
            );
            lbl.set_text(if show_raw {
                "Hide raw hardware"
            } else {
                "Show raw hardware"
            });
            if suppress.get() {
                return;
            }
            let snap = {
                let mut s = st_ref.borrow_mut();
                s.show_raw_hardware = show_raw;
                s.out_devices_sig.clear();
                s.snapshot.clone()
            };
            sync_snapshot_to_ui(&st_ref, snap);
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let mc_target = Rc::clone(&out_mc_target_sink);
        out_mc_action_btn.connect_clicked(move |_| {
            if let Some(sink_idx) = mc_target.get() {
                open_split_builder_for_sink(&st_ref, sink_idx);
            }
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        let mono_tgt = Rc::clone(&in_mono_mic_target);
        in_mono_mic_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            let Some((dev_match, dev_label)) = mono_tgt.borrow().clone() else {
                return;
            };
            let mode = MonoMicMode::ALL
                .get(idx)
                .copied()
                .unwrap_or(MonoMicMode::Off);
            {
                let mut s = st_ref.borrow_mut();
                set_mono_mic_mode(&mut s.routing, &dev_match, &dev_label, mode);
            }
            persist_and_apply_routing(
                &st_ref,
                false,
                &format!("Mono Mic Extraction: {}", mode.label()),
            );
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        in_rnnoise_switch.connect_state_set(move |_, active| {
            if suppress.get() {
                return glib::Propagation::Proceed;
            }
            {
                let mut s = st_ref.borrow_mut();
                s.routing.voice_processing.noise_suppression = active;
                s.routing.voice_processing.enabled =
                    active || s.routing.voice_processing.echo_cancel;
            }
            persist_and_apply_routing(
                &st_ref,
                false,
                if active {
                    "Microphone Noise Suppression (RNNoise) enabled"
                } else {
                    "Microphone Noise Suppression disabled"
                },
            );
            glib::Propagation::Proceed
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        in_vad_slider.connect_committed(move |val| {
            if suppress.get() {
                return;
            }
            let pct = val.round().clamp(0.0, 95.0) as u32;
            {
                let mut s = st_ref.borrow_mut();
                s.routing.voice_processing.vad_threshold = pct;
            }
            persist_and_apply_routing(
                &st_ref,
                false,
                &format!("Voice activity threshold set to {pct}%"),
            );
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        in_aec_switch.connect_state_set(move |_, active| {
            if suppress.get() {
                return glib::Propagation::Proceed;
            }
            {
                let mut s = st_ref.borrow_mut();
                s.routing.voice_processing.echo_cancel = active;
                s.routing.voice_processing.enabled =
                    active || s.routing.voice_processing.noise_suppression;
            }
            persist_and_apply_routing(
                &st_ref,
                false,
                if active {
                    "Speaker Echo Cancellation (WebRTC AEC) enabled"
                } else {
                    "Speaker Echo Cancellation disabled"
                },
            );
            glib::Propagation::Proceed
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        in_agc_block_switch.connect_state_set(move |_, active| {
            if suppress.get() {
                return glib::Propagation::Proceed;
            }
            st_ref.borrow_mut().routing.policy.block_webrtc_agc = active;
            persist_and_apply_routing(
                &st_ref,
                true,
                if active {
                    "Blocking app microphone auto-gain (WebRTC AGC)"
                } else {
                    "Allowed apps to adjust microphone gain automatically"
                },
            );
            glib::Propagation::Proceed
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        routing_add_toggle.connect_toggled(move |btn| {
            if suppress.get() {
                return;
            }
            let next = if btn.is_active() {
                VirtualAddView::Templates
            } else {
                VirtualAddView::Hidden
            };
            st_ref.borrow_mut().virtual_add_view = next;
            refresh_virtual_add_ui(&st_ref);
        });
    }
    {
        let bt_box = bt_policy_box.clone();
        bt_policy_toggle.connect_toggled(move |btn| {
            let active = btn.is_active();
            bt_box.set_visible(active);
            btn.set_label(if active { "Hide" } else { "Configure" });
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        bt_hfp_switch.connect_state_set(move |_, active| {
            if suppress.get() {
                return glib::Propagation::Proceed;
            }
            st_ref.borrow_mut().routing.policy.bluetooth_autoswitch_hfp = active;
            persist_and_apply_routing(
                &st_ref,
                true,
                if active {
                    "Bluetooth auto-switch to Call Mode (HFP) enabled"
                } else {
                    "Bluetooth auto-switch to Call Mode (HFP) disabled"
                },
            );
            glib::Propagation::Proceed
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        bt_ldac_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            let quality = LdacQuality::ALL
                .get(idx)
                .copied()
                .unwrap_or(LdacQuality::Auto);
            st_ref.borrow_mut().routing.policy.bluetooth_ldac_quality =
                quality.as_str().to_string();
            persist_and_apply_routing(
                &st_ref,
                true,
                &format!("Bluetooth LDAC quality set to {}", quality.label()),
            );
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        bt_le_disable_switch.connect_state_set(move |_, active| {
            if suppress.get() {
                return glib::Propagation::Proceed;
            }
            st_ref
                .borrow_mut()
                .routing
                .policy
                .bluetooth_disable_le_audio = active;
            persist_and_apply_routing(
                &st_ref,
                true,
                if active {
                    "Bluetooth LE Audio (BAP/LC3) disabled for compatibility"
                } else {
                    "Bluetooth LE Audio (BAP/LC3) re-enabled"
                },
            );
            glib::Propagation::Proceed
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        latency_preset_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            let preset = LatencyPreset::ALL
                .get(idx)
                .copied()
                .unwrap_or(LatencyPreset::Dynamic);
            st_ref.borrow_mut().routing.policy.latency_preset = preset.as_str().to_string();
            persist_and_apply_routing(
                &st_ref,
                true,
                &format!("Latency & Buffer Profile set to {}", preset.label()),
            );
        });
    }
    {
        let st_ref = Rc::clone(&state);
        diag_run_btn.connect_clicked(move |_| {
            spawn_run_diagnostics(&st_ref);
        });
    }
    {
        let st_ref = Rc::clone(&state);
        reset_audio_state_btn.connect_clicked(move |opener| {
            let card = ui::dialog::card(true);
            let heading = "Reset saved audio state?";
            card.add(&ui::label(heading,"kanso-heading"));
            let message = ui::supporting(
                "WirePlumber will forget saved device settings and restart. Audio may briefly stop.",
            );
            message.set_max_width_chars(44);
            card.add(&message);
            let actions=ui::row();
            actions.set_halign(Align::End);
            let cancel=ui::button("Cancel",Action::Secondary);
            let reset=ui::button("Reset",Action::Destructive);
            let state=st_ref.clone();
            reset.connect_clicked(move |_| spawn_reset_audio_state(&state));
            actions.add(&cancel);
            actions.add(&reset);
            card.add(&actions);
            ui::dialog::present(opener,heading,&card,&cancel,&reset,true,cancel.upcast_ref());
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
        out_scale.connect_button_release_event(move |sc, _| {
            d.set(false);
            lw.set(Some(Instant::now()));
            record_level(
                &st_ref,
                PortDirection::Output,
                LevelEdit::Volume(sc.value().round() as u32),
            );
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
                mark_sink_user_adjusted(
                    &mut st_ref.borrow_mut().pending_split_volumes,
                    sink.index,
                    &sink.name,
                );
                m_icon
                    .set_from_icon_name(Some(output_volume_icon(pct, sink.muted)), IconSize::Menu);
                if let Some(c) = client {
                    c.set_sink_volume(sink.index, pct);
                    if !st_ref.borrow().out_dragging.get() {
                        record_level(&st_ref, PortDirection::Output, LevelEdit::Volume(pct));
                    }
                }
            }
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        let sc = out_scale.clone();
        let lw = Rc::clone(&out_last_write);
        connect_volume_entry(
            &out_vol_field.entry,
            &out_scale,
            move |entry: &gtk::Entry| {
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
                        mark_sink_user_adjusted(
                            &mut st_ref.borrow_mut().pending_split_volumes,
                            sink.index,
                            &sink.name,
                        );
                        if let Some(c) = client {
                            c.set_sink_volume(sink.index, pct);
                        }
                        record_level(&st_ref, PortDirection::Output, LevelEdit::Volume(pct));
                    }
                } else if let Some(sink) = sink_opt {
                    entry.set_text(&sink.volume_percent.min(max_v).to_string());
                }
            },
        );
    }
    {
        let st_ref = Rc::clone(&state);
        let lw = Rc::clone(&out_last_write);
        out_mute_btn.connect_clicked(move |_| {
            lw.set(Some(Instant::now()));
            let (sink_opt, client) = {
                let s = st_ref.borrow();
                (s.snapshot.default_sink().cloned(), s.client.clone())
            };
            if let Some(sink) = sink_opt {
                mark_sink_user_adjusted(
                    &mut st_ref.borrow_mut().pending_split_volumes,
                    sink.index,
                    &sink.name,
                );
                let next = !sink.muted;
                if let Some(c) = client {
                    record_level(
                        &st_ref,
                        PortDirection::Output,
                        LevelEdit::Muted(!sink.muted),
                    );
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
        out_bal_scale.connect_button_press_event(move |sc, ev| {
            if ev.button() == 3 {
                lw.set(Some(Instant::now()));
                sc.set_value(0.0);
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
        out_bal_scale.connect_button_release_event(move |sc, _| {
            d.set(false);
            lw.set(Some(Instant::now()));
            record_level(
                &st_ref,
                PortDirection::Output,
                LevelEdit::Balance(sc.value()),
            );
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
                mark_sink_user_adjusted(
                    &mut st_ref.borrow_mut().pending_split_volumes,
                    sink.index,
                    &sink.name,
                );
                c.set_sink_balance(sink.index, val);
                if !st_ref.borrow().out_bal_dragging.get() {
                    record_level(&st_ref, PortDirection::Output, LevelEdit::Balance(val));
                }
            }
        });
    }
    {
        let ch_box = out_channels_box.clone();
        out_channels_toggle.connect_toggled(move |btn| {
            let active = btn.is_active();
            ch_box.set_visible(active);
            btn.set_label(if active {
                "Hide channels"
            } else {
                "Show channels"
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
        in_scale.connect_button_release_event(move |sc, _| {
            d.set(false);
            lw.set(Some(Instant::now()));
            record_level(
                &st_ref,
                PortDirection::Input,
                LevelEdit::Volume(sc.value().round() as u32),
            );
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
                if !st_ref.borrow().in_dragging.get() {
                    record_level(&st_ref, PortDirection::Input, LevelEdit::Volume(pct));
                }
            }
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let suppress = Rc::clone(&suppress_ui);
        let sc = in_scale.clone();
        let lw = Rc::clone(&in_last_write);
        connect_volume_entry(&in_vol_field.entry, &in_scale, move |entry: &gtk::Entry| {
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
                    record_level(&st_ref, PortDirection::Input, LevelEdit::Volume(pct));
                }
            } else if let Some(src) = src_opt {
                entry.set_text(&src.volume_percent.min(max_v).to_string());
            }
        });
    }
    {
        let st_ref = Rc::clone(&state);
        let lw = Rc::clone(&in_last_write);
        in_mute_btn.connect_clicked(move |_| {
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
                record_level(&st_ref, PortDirection::Input, LevelEdit::Muted(!src.muted));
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
        in_bal_scale.connect_button_press_event(move |sc, ev| {
            if ev.button() == 3 {
                lw.set(Some(Instant::now()));
                sc.set_value(0.0);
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
        in_bal_scale.connect_button_release_event(move |sc, _| {
            d.set(false);
            lw.set(Some(Instant::now()));
            record_level(
                &st_ref,
                PortDirection::Input,
                LevelEdit::Balance(sc.value()),
            );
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
                if !st_ref.borrow().in_bal_dragging.get() {
                    record_level(&st_ref, PortDirection::Input, LevelEdit::Balance(val));
                }
            }
        });
    }
    {
        let ch_box = in_channels_box.clone();
        in_channels_toggle.connect_toggled(move |btn| {
            let active = btn.is_active();
            ch_box.set_visible(active);
            btn.set_label(if active {
                "Hide channels"
            } else {
                "Show channels"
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
            let previous = st_ref.borrow().history.current().clone();
            let next = st_ref.borrow_mut().history.undo();
            if let Some(target) = next {
                apply_undo_target(&st_ref, &previous, target, "Undid sound change");
                true
            } else {
                false
            }
        })
    };
    let do_redo: Rc<dyn Fn() -> bool> = {
        let st_ref = Rc::clone(&state);
        Rc::new(move || {
            let previous = st_ref.borrow().history.current().clone();
            let next = st_ref.borrow_mut().history.redo();
            if let Some(target) = next {
                apply_undo_target(&st_ref, &previous, target, "Redid sound change");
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
            let base = SoundUndoState::from_live(&s.prefs, &s.routing, &s.snapshot);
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
            let (fresh_prefs, fresh_routing) = {
                let p = &st_ref.borrow().paths;
                (load_sound_preferences(p), load_audio_routing_config(p))
            };
            {
                let mut s = st_ref.borrow_mut();
                suppress.set(true);
                s.prefs = fresh_prefs;
                s.routing = fresh_routing;
                s.boost_switch.set_active(s.prefs.over_amplification);
                s.monitors_switch.set_active(s.prefs.show_monitor_sources);
                s.event_sounds_switch
                    .set_active(s.prefs.event_sounds_enabled);
                s.feedback_sounds_switch
                    .set_active(s.prefs.input_feedback_sounds);
                update_slider_upper_bounds(&s);
                sync_routing_policy_widgets(&s);
                s.out_devices_sig.clear();
                s.routing_sig.clear();
                s.cards_sig.clear();
                suppress.set(false);
            }
            if let Some(c) = st_ref.borrow().client.clone() {
                c.refresh();
            }
            spawn_router_status_refresh(&st_ref);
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
    .with_anchor("routing", &routing_card)
    .with_anchor("hardware", &hardware_card)
    .with_anchor("advanced", &advanced)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_includes_the_edit_before_the_server_echo() {
        let mut history = UndoStack::new((31, false, 0));
        let mut levels = *history.current();
        LevelEdit::Volume(50).apply(&mut levels);
        history.record(levels);
        LevelEdit::Muted(true).apply(&mut levels);
        history.record(levels);
        assert_eq!(history.undo(), Some((50, false, 0)));
        assert_eq!(history.undo(), Some((31, false, 0)));
        assert_eq!(history.redo(), Some((50, false, 0)));
        assert_eq!(history.redo(), Some((50, true, 0)));
        LevelEdit::Balance(-0.65).apply(&mut levels);
        assert_eq!(levels, (50, true, -65));
        LevelEdit::Balance(0.03).apply(&mut levels);
        assert_eq!(levels, (50, true, 0));
    }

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
