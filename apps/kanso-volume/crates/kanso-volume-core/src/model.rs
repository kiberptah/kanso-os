use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// Standard ceiling for master and per-app volumes when over-amplification is disabled.
pub const MAX_VOLUME_PERCENT: u32 = 100;

/// Boosted ceiling for master volume when `[sound] over_amplification = true` in `sound.ini`.
pub const BOOST_MAX_VOLUME_PERCENT: u32 = 150;

/// Step size for taskbar and master slider scroll wheel volume adjustment.
pub const SCROLL_STEP_PERCENT: i32 = 5;

/// Nominal Wayland GTK3 smooth-scroll delta for a single 15° mouse wheel detent (`15.0 / 10.0`).
const DETENT_SMOOTH_DELTA: f64 = 1.5;

/// Accumulates discrete and smooth pointer scroll events into signed volume step
/// counts (`+N` = louder, `-N` = quieter) for the master slider.
#[derive(Debug, Default, Clone)]
pub struct VolumeScrollAccumulator {
    accum: f64,
}

impl VolumeScrollAccumulator {
    pub fn reset(&mut self) {
        self.accum = 0.0;
    }

    /// Handles a discrete scroll event (`sign > 0` = louder, `sign < 0` = quieter).
    ///
    /// Ignores events marked `is_emulated` because GTK3's Wayland backend emits an
    /// emulated discrete event alongside the real `Smooth` event from the same
    /// pointer frame on widgets with `SMOOTH_SCROLL_MASK`.
    pub fn push_discrete(&mut self, sign: i32, is_emulated: bool) -> i32 {
        if is_emulated || sign == 0 {
            return 0;
        }
        self.accum = 0.0;
        sign.signum()
    }

    /// Handles a smooth scroll delta `(dx, dy)` and optional `is_stop` flag.
    ///
    /// Vertical scroll maps wheel-up (`dy < 0`) to louder and wheel-down (`dy > 0`)
    /// to quieter. Horizontal scroll maps right (`dx > 0`) to louder in LTR and
    /// mirrors when `rtl` is true.
    ///
    /// - A full mouse wheel detent (`|axis| >= 0.999`, e.g. Wayland's `±1.5` or `±1.0`)
    ///   steps immediately and clears any fractional remainder so consecutive wheel
    ///   clicks never drift into double steps.
    /// - Smaller continuous deltas (touchpad / high-res wheel) accumulate until
    ///   crossing `1.0` per step, resetting on direction reversal or scroll stop.
    pub fn push_smooth(&mut self, dx: f64, dy: f64, rtl: bool, is_stop: bool) -> i32 {
        let axis = if dy.abs() >= dx.abs() {
            if dy.abs() > 0.001 {
                -dy
            } else {
                0.0
            }
        } else if dx.abs() > 0.001 {
            if rtl {
                -dx
            } else {
                dx
            }
        } else {
            0.0
        };

        if !axis.is_finite() || axis == 0.0 {
            if is_stop {
                self.accum = 0.0;
            }
            return 0;
        }

        if self.accum != 0.0 && self.accum.signum() != axis.signum() {
            self.accum = 0.0;
        }

        if axis.abs() >= 0.999 {
            self.accum = 0.0;
            let count = (axis.abs() / DETENT_SMOOTH_DELTA).round().clamp(1.0, 100.0) as i32;
            return if axis > 0.0 { count } else { -count };
        }

        self.accum += axis;
        let steps = (self.accum.abs().floor() as i32).min(100);
        if steps == 0 {
            if is_stop {
                self.accum = 0.0;
            }
            return 0;
        }

        let dir = if self.accum > 0.0 { 1 } else { -1 };
        self.accum -= f64::from(steps) * f64::from(dir);
        if is_stop {
            self.accum = 0.0;
        }
        steps * dir
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasterState {
    pub sink_index: Option<u32>,
    pub sink_name: String,
    pub description: String,
    pub volume_percent: u32,
    pub muted: bool,
}

impl Default for MasterState {
    fn default() -> Self {
        Self {
            sink_index: None,
            sink_name: String::new(),
            description: "Output Device".to_string(),
            volume_percent: 0,
            muted: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputDevice {
    pub index: u32,
    pub name: String,
    pub description: String,
    pub icon_name: String,
    pub is_default: bool,
    pub channels: u8,
    #[serde(default)]
    pub kanso_managed: bool,
    #[serde(default)]
    pub kanso_parent_node: String,
    #[serde(default)]
    pub kanso_parent_channels: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DefaultMicState {
    pub index: Option<u32>,
    pub name: String,
    pub description: String,
    pub muted: bool,
    pub available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppStream {
    pub index: u32,
    pub name: String,
    #[serde(default)]
    pub media_name: Option<String>,
    #[serde(default)]
    pub icon_name: Option<String>,
    #[serde(default)]
    pub binary: Option<String>,
    pub volume_percent: u32,
    pub muted: bool,
    #[serde(default)]
    pub corked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AudioSnapshot {
    pub connected: bool,
    pub master: MasterState,
    #[serde(default)]
    pub outputs: Vec<OutputDevice>,
    #[serde(default)]
    pub default_mic: DefaultMicState,
    pub apps: Vec<AppStream>,
}

/// Returns the effective maximum master volume percentage (`100` standard, `150` boosted).
pub fn max_volume_for(over_amplification: bool) -> u32 {
    if over_amplification {
        BOOST_MAX_VOLUME_PERCENT
    } else {
        MAX_VOLUME_PERCENT
    }
}

/// Clamps an arbitrary signed percentage into `[0, MAX_VOLUME_PERCENT]`.
pub fn clamp_volume_percent(raw: i32) -> u32 {
    raw.clamp(0, MAX_VOLUME_PERCENT as i32) as u32
}

/// Clamps an arbitrary signed percentage into `[0, 100]` or `[0, 150]` based on over-amplification.
pub fn clamp_volume_percent_with_boost(raw: i32, over_amplification: bool) -> u32 {
    raw.clamp(0, max_volume_for(over_amplification) as i32) as u32
}

/// Applies a signed step (`+5`, `-5`, etc.) to a current volume percentage with clamping.
pub fn step_volume_percent(current: u32, delta: i32) -> u32 {
    clamp_volume_percent(current as i32 + delta)
}

/// Applies a signed step honoring over-amplification cap (`100%` or `150%`).
pub fn step_volume_percent_with_boost(current: u32, delta: i32, over_amplification: bool) -> u32 {
    clamp_volume_percent_with_boost(current as i32 + delta, over_amplification)
}

/// Applies a signed count of scroll wheel steps (`SCROLL_STEP_PERCENT` each) while
/// honoring the active over-amplification cap (`100%` or `150%`).
pub fn apply_scroll_steps(current: u32, steps: i32, over_amplification: bool) -> u32 {
    let delta = steps.saturating_mul(SCROLL_STEP_PERCENT);
    step_volume_percent_with_boost(current, delta, over_amplification)
}

/// Maps a volume percentage and mute flag to Kanso's Fluent symbolic speaker icons.
pub fn volume_icon_name(volume_percent: u32, muted: bool) -> &'static str {
    if muted || volume_percent == 0 {
        "audio-volume-muted-symbolic"
    } else if volume_percent <= 33 {
        "audio-volume-low-symbolic"
    } else if volume_percent <= 66 {
        "audio-volume-medium-symbolic"
    } else {
        "audio-volume-high-symbolic"
    }
}

/// Maps default microphone mute state to Kanso's verified Fluent symbolic icons.
pub fn mic_icon_name(muted: bool) -> &'static str {
    if muted {
        "microphone-sensitivity-muted-symbolic"
    } else {
        "microphone-sensitivity-high-symbolic"
    }
}

/// Maps an output sink's metadata to a verified Fluent symbolic icon from `fluent-manifest.tsv`.
pub fn resolve_output_icon_name(
    form_factor: Option<&str>,
    icon_name: Option<&str>,
    name: &str,
    description: &str,
) -> &'static str {
    let combined = format!(
        "{} {} {} {}",
        form_factor.unwrap_or(""),
        icon_name.unwrap_or(""),
        name,
        description
    )
    .to_ascii_lowercase();

    if combined.contains("bluetooth") || combined.contains("bluez") {
        if combined.contains("headphone") || combined.contains("headset") {
            return "audio-headphones-symbolic";
        }
        return "bluetooth-active-symbolic";
    }
    if combined.contains("headphone")
        || combined.contains("headset")
        || combined.contains("earbud")
        || combined.contains("earphone")
    {
        return "audio-headphones-symbolic";
    }
    if combined.contains("hdmi") || combined.contains("displayport") || combined.contains("display")
    {
        return "video-display-symbolic";
    }
    "audio-speakers-symbolic"
}

/// Formats `kanso.parent_channels` metadata into a concise muted pill (e.g. `"1-2"` -> `"Ch 1-2"`).
pub fn format_kanso_channels_badge(channels: &str) -> Option<String> {
    let trimmed = channels.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        Some(format!("Ch {trimmed}"))
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_first_channel_number(raw: &str) -> u32 {
    raw.split(|c: char| !c.is_ascii_digit())
        .find(|tok| !tok.is_empty())
        .and_then(|tok| tok.parse::<u32>().ok())
        .unwrap_or(u32::MAX)
}

/// Only focus a unique application match. Browser tabs often share a binary.
pub fn player_stream(apps: &[AppStream], player: &str, track: Option<&str>) -> Option<u32> {
    let player = player.trim();
    if player.is_empty() {
        return None;
    }
    let mut candidates = apps.iter().filter(|app| {
        app.name.eq_ignore_ascii_case(player)
            || app
                .binary
                .as_deref()
                .is_some_and(|binary| binary.eq_ignore_ascii_case(player))
    });
    let first = candidates.next()?;
    let Some(second) = candidates.next() else {
        return Some(first.index);
    };
    let title = track.filter(|title| !title.trim().is_empty())?;
    let mut exact = [first, second]
        .into_iter()
        .chain(candidates)
        .filter(|app| app.media_name.as_deref() == Some(title));
    let index = exact.next()?.index;
    exact.next().is_none().then_some(index)
}

/// Deterministic ordering for output devices so switcher rows never jump when changing default,
/// keeping split pairs from the same hardware interface grouped in channel order (1-2, 3-4, ...).
pub fn sort_output_devices(outputs: &mut [OutputDevice]) {
    let mut parent_group_label: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    for out in outputs.iter() {
        if out.kanso_managed && !out.kanso_parent_node.trim().is_empty() {
            let desc_lc = out.description.to_ascii_lowercase();
            parent_group_label
                .entry(out.kanso_parent_node.clone())
                .and_modify(|cur| {
                    if desc_lc < *cur {
                        *cur = desc_lc.clone();
                    }
                })
                .or_insert(desc_lc);
        }
    }

    outputs.sort_by(|a, b| {
        let a_group = if a.kanso_managed && !a.kanso_parent_node.trim().is_empty() {
            parent_group_label
                .get(&a.kanso_parent_node)
                .cloned()
                .unwrap_or_else(|| a.description.to_ascii_lowercase())
        } else {
            a.description.to_ascii_lowercase()
        };
        let b_group = if b.kanso_managed && !b.kanso_parent_node.trim().is_empty() {
            parent_group_label
                .get(&b.kanso_parent_node)
                .cloned()
                .unwrap_or_else(|| b.description.to_ascii_lowercase())
        } else {
            b.description.to_ascii_lowercase()
        };

        let a_ch = if a.kanso_managed && !a.kanso_parent_channels.trim().is_empty() {
            parse_first_channel_number(&a.kanso_parent_channels)
        } else {
            0
        };
        let b_ch = if b.kanso_managed && !b.kanso_parent_channels.trim().is_empty() {
            parse_first_channel_number(&b.kanso_parent_channels)
        } else {
            0
        };

        a_group
            .cmp(&b_group)
            .then_with(|| a_ch.cmp(&b_ch))
            .then_with(|| {
                a.description
                    .to_ascii_lowercase()
                    .cmp(&b.description.to_ascii_lowercase())
            })
            .then_with(|| a.index.cmp(&b.index))
    });
}

/// Filters raw parent sinks that have Kanso-managed split child sinks, unless that parent is
/// currently the active default sink (or `hide_split_parent_nodes` is `false`).
pub fn visible_output_devices(
    outputs: &[OutputDevice],
    hide_split_parent_nodes: bool,
) -> Vec<OutputDevice> {
    if !hide_split_parent_nodes {
        return outputs.to_vec();
    }

    let managed_parents: HashSet<&str> = outputs
        .iter()
        .filter(|s| s.kanso_managed && !s.kanso_parent_node.trim().is_empty())
        .map(|s| s.kanso_parent_node.as_str())
        .collect();

    if managed_parents.is_empty() {
        return outputs.to_vec();
    }

    outputs
        .iter()
        .filter(|s| s.is_default || !managed_parents.contains(s.name.as_str()))
        .cloned()
        .collect()
}

/// Resolves a CLI target (`<name_or_index>`) against available outputs by exact name, numeric index,
/// or case-insensitive description.
pub fn resolve_output_target<'a>(
    outputs: &'a [OutputDevice],
    selector: &str,
) -> Option<&'a OutputDevice> {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(found) = outputs.iter().find(|o| o.name == trimmed) {
        return Some(found);
    }
    if let Ok(idx) = trimmed.parse::<u32>() {
        if let Some(found) = outputs.iter().find(|o| o.index == idx) {
            return Some(found);
        }
    }
    outputs
        .iter()
        .find(|o| o.description.eq_ignore_ascii_case(trimmed))
}

/// Resolves a readable display name for a PulseAudio/PipeWire sink input.
pub fn normalize_app_display_name(
    app_name: Option<&str>,
    binary: Option<&str>,
    media_name: Option<&str>,
) -> String {
    for candidate in [app_name, binary, media_name].into_iter().flatten() {
        let trimmed = candidate.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "Application".to_string()
}

/// Filters out redundant media subtitles that duplicate the app display name or generic placeholders.
pub fn normalize_media_subtitle(display_name: &str, media_name: Option<&str>) -> Option<String> {
    let raw = media_name?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.eq_ignore_ascii_case(display_name)
        || raw.eq_ignore_ascii_case("AudioStream")
        || raw.eq_ignore_ascii_case("Playback")
        || raw.eq_ignore_ascii_case("audio-stream")
    {
        return None;
    }
    Some(raw.to_string())
}

/// Resolves a GTK icon theme name for an audio playback application.
pub fn resolve_app_icon_name(
    icon_name: Option<&str>,
    binary: Option<&str>,
    app_name: Option<&str>,
) -> String {
    if let Some(icon) = icon_name.map(str::trim).filter(|s| !s.is_empty()) {
        return icon.to_string();
    }
    if let Some(bin) = binary.map(str::trim).filter(|s| !s.is_empty()) {
        let base = bin.rsplit('/').next().unwrap_or(bin).to_ascii_lowercase();
        if let Some(mapped) = known_binary_icon(&base) {
            return mapped.to_string();
        }
        return base;
    }
    if let Some(name) = app_name.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = name.to_ascii_lowercase();
        if let Some(mapped) = known_binary_icon(&lower) {
            return mapped.to_string();
        }
    }
    "applications-multimedia-symbolic".to_string()
}

fn known_binary_icon(token: &str) -> Option<&'static str> {
    match token {
        "firefox" | "firefox-bin" | "mozilla firefox" => Some("firefox"),
        "chromium" | "chrome" | "google-chrome" => Some("chromium"),
        "discord" | "vesktop" => Some("discord"),
        "telegram-desktop" | "telegram" => Some("telegram"),
        "spotify" => Some("spotify"),
        "mpv" => Some("mpv"),
        "vlc" => Some("vlc"),
        "obs" => Some("com.obsproject.Studio"),
        "steam" => Some("steam"),
        _ => None,
    }
}

/// Deterministic ordering for per-app streams so rows never jump during volume adjustments.
pub fn sort_app_streams(apps: &mut [AppStream]) {
    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.index.cmp(&b.index))
    });
}

/// Headless backend trait enabling pure unit testing of mixer operations.
pub trait AudioBackend {
    fn snapshot(&self) -> AudioSnapshot;
    fn set_master_volume(&mut self, percent: u32);
    fn set_master_mute(&mut self, muted: bool);
    fn toggle_master_mute(&mut self) {
        let muted = self.snapshot().master.muted;
        self.set_master_mute(!muted);
    }
    fn set_app_volume(&mut self, index: u32, percent: u32);
    fn set_app_mute(&mut self, index: u32, muted: bool);
    fn toggle_app_mute(&mut self, index: u32) {
        if let Some(app) = self.snapshot().apps.into_iter().find(|a| a.index == index) {
            self.set_app_mute(index, !app.muted);
        }
    }
    fn set_default_sink(&mut self, sink_name: &str);
    fn set_mic_mute(&mut self, muted: bool);
}

/// Deterministic in-memory audio backend for headless testing.
#[derive(Debug, Clone)]
pub struct MockAudioBackend {
    connected: bool,
    master: MasterState,
    outputs: Vec<OutputDevice>,
    default_mic: DefaultMicState,
    apps: BTreeMap<u32, AppStream>,
    over_amplification: bool,
}

impl MockAudioBackend {
    pub fn new(master: MasterState, apps: Vec<AppStream>) -> Self {
        let mut map = BTreeMap::new();
        for mut app in apps {
            app.volume_percent = app.volume_percent.min(MAX_VOLUME_PERCENT);
            map.insert(app.index, app);
        }
        let mut master = master;
        master.volume_percent = master.volume_percent.min(MAX_VOLUME_PERCENT);
        let outputs = if let Some(idx) = master.sink_index {
            vec![OutputDevice {
                index: idx,
                name: master.sink_name.clone(),
                description: master.description.clone(),
                icon_name: resolve_output_icon_name(
                    None,
                    None,
                    &master.sink_name,
                    &master.description,
                )
                .to_string(),
                is_default: true,
                channels: 2,
                kanso_managed: false,
                kanso_parent_node: String::new(),
                kanso_parent_channels: String::new(),
            }]
        } else {
            Vec::new()
        };
        Self {
            connected: true,
            master,
            outputs,
            default_mic: DefaultMicState::default(),
            apps: map,
            over_amplification: false,
        }
    }

    pub fn with_outputs(mut self, mut outputs: Vec<OutputDevice>) -> Self {
        sort_output_devices(&mut outputs);
        self.outputs = outputs;
        self
    }

    pub fn with_default_mic(mut self, mic: DefaultMicState) -> Self {
        self.default_mic = mic;
        self
    }

    pub fn set_over_amplification(&mut self, enabled: bool) {
        self.over_amplification = enabled;
    }
}

impl AudioBackend for MockAudioBackend {
    fn snapshot(&self) -> AudioSnapshot {
        let mut apps: Vec<AppStream> = self.apps.values().cloned().collect();
        sort_app_streams(&mut apps);
        AudioSnapshot {
            connected: self.connected,
            master: self.master.clone(),
            outputs: self.outputs.clone(),
            default_mic: self.default_mic.clone(),
            apps,
        }
    }

    fn set_master_volume(&mut self, percent: u32) {
        self.master.volume_percent = percent.min(max_volume_for(self.over_amplification));
    }

    fn set_master_mute(&mut self, muted: bool) {
        self.master.muted = muted;
    }

    fn set_app_volume(&mut self, index: u32, percent: u32) {
        if let Some(app) = self.apps.get_mut(&index) {
            app.volume_percent = percent.min(MAX_VOLUME_PERCENT);
        }
    }

    fn set_app_mute(&mut self, index: u32, muted: bool) {
        if let Some(app) = self.apps.get_mut(&index) {
            app.muted = muted;
        }
    }

    fn set_default_sink(&mut self, sink_name: &str) {
        for dev in &mut self.outputs {
            let matched = dev.name == sink_name;
            dev.is_default = matched;
            if matched {
                self.master.sink_index = Some(dev.index);
                self.master.sink_name = dev.name.clone();
                self.master.description = dev.description.clone();
            }
        }
    }

    fn set_mic_mute(&mut self, muted: bool) {
        if self.default_mic.available {
            self.default_mic.muted = muted;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_and_steps_volumes_with_and_without_over_amplification() {
        assert_eq!(clamp_volume_percent(-10), 0);
        assert_eq!(clamp_volume_percent(42), 42);
        assert_eq!(clamp_volume_percent(150), 100);
        assert_eq!(step_volume_percent(97, SCROLL_STEP_PERCENT), 100);
        assert_eq!(step_volume_percent(3, -SCROLL_STEP_PERCENT), 0);
        assert_eq!(step_volume_percent(40, SCROLL_STEP_PERCENT), 45);

        assert_eq!(max_volume_for(false), 100);
        assert_eq!(max_volume_for(true), 150);
        assert_eq!(clamp_volume_percent_with_boost(135, false), 100);
        assert_eq!(clamp_volume_percent_with_boost(135, true), 135);
        assert_eq!(clamp_volume_percent_with_boost(200, true), 150);
        assert_eq!(step_volume_percent_with_boost(100, 5, false), 100);
        assert_eq!(step_volume_percent_with_boost(100, 5, true), 105);
        assert_eq!(step_volume_percent_with_boost(148, 5, true), 150);

        assert_eq!(apply_scroll_steps(50, 1, false), 55);
        assert_eq!(apply_scroll_steps(50, -1, false), 45);
        assert_eq!(apply_scroll_steps(98, 1, false), 100);
        assert_eq!(apply_scroll_steps(100, 1, true), 105);
        assert_eq!(apply_scroll_steps(148, 2, true), 150);
        assert_eq!(apply_scroll_steps(3, -1, false), 0);
        assert_eq!(apply_scroll_steps(50, 0, false), 50);
    }

    #[test]
    fn volume_scroll_accumulator_handles_wayland_detents_emulated_and_smooth_events() {
        let mut acc = VolumeScrollAccumulator::default();

        // Standard Wayland 15° mouse wheel notch produces dy = ±1.5 smooth + emulated discrete.
        // Consecutive clicks must never drift into double steps.
        for _ in 0..4 {
            assert_eq!(acc.push_smooth(0.0, -1.5, false, false), 1);
            assert_eq!(acc.push_discrete(1, true), 0);
        }
        for _ in 0..4 {
            assert_eq!(acc.push_smooth(0.0, 1.5, false, false), -1);
            assert_eq!(acc.push_discrete(-1, true), 0);
        }

        // Standard 1.0 unit smooth detent and coalesced multi-detent events.
        assert_eq!(acc.push_smooth(0.0, -1.0, false, false), 1);
        assert_eq!(acc.push_smooth(0.0, 1.0, false, false), -1);
        assert_eq!(acc.push_smooth(0.0, -3.0, false, false), 2);
        assert_eq!(acc.push_smooth(0.0, 3.0, false, false), -2);

        // Non-emulated discrete events step cleanly once.
        assert_eq!(acc.push_discrete(1, false), 1);
        assert_eq!(acc.push_discrete(-1, false), -1);
        assert_eq!(acc.push_discrete(0, false), 0);

        // Touchpad / hi-res fractional deltas accumulate to 1.0 and reset on stop or reversal.
        assert_eq!(acc.push_smooth(0.0, -0.4, false, false), 0);
        assert_eq!(acc.push_smooth(0.0, -0.4, false, false), 0);
        assert_eq!(acc.push_smooth(0.0, -0.4, false, false), 1);
        // Stop clears 0.2 residual.
        assert_eq!(acc.push_smooth(0.0, 0.0, false, true), 0);
        assert_eq!(acc.push_smooth(0.0, -0.85, false, false), 0);
        // Reversal discards positive accumulator before accumulating downward.
        assert_eq!(acc.push_smooth(0.0, 0.6, false, false), 0);
        assert_eq!(acc.push_smooth(0.0, 0.5, false, false), -1);

        // Horizontal scroll follows slider direction and mirrors in RTL.
        acc.reset();
        assert_eq!(acc.push_smooth(1.0, 0.0, false, false), 1);
        assert_eq!(acc.push_smooth(-1.0, 0.0, false, false), -1);
        assert_eq!(acc.push_smooth(1.0, 0.0, true, false), -1);
        assert_eq!(acc.push_smooth(-1.0, 0.0, true, false), 1);

        // Non-finite deltas are safely ignored.
        assert_eq!(acc.push_smooth(f64::NAN, 0.0, false, false), 0);
        assert_eq!(acc.push_smooth(0.0, f64::INFINITY, false, true), 0);
    }

    #[test]
    fn picks_expected_fluent_speaker_and_device_icons() {
        assert_eq!(volume_icon_name(80, true), "audio-volume-muted-symbolic");
        assert_eq!(volume_icon_name(0, false), "audio-volume-muted-symbolic");
        assert_eq!(volume_icon_name(1, false), "audio-volume-low-symbolic");
        assert_eq!(volume_icon_name(33, false), "audio-volume-low-symbolic");
        assert_eq!(volume_icon_name(34, false), "audio-volume-medium-symbolic");
        assert_eq!(volume_icon_name(66, false), "audio-volume-medium-symbolic");
        assert_eq!(volume_icon_name(67, false), "audio-volume-high-symbolic");
        assert_eq!(volume_icon_name(100, false), "audio-volume-high-symbolic");
        assert_eq!(volume_icon_name(150, false), "audio-volume-high-symbolic");

        assert_eq!(mic_icon_name(false), "microphone-sensitivity-high-symbolic");
        assert_eq!(mic_icon_name(true), "microphone-sensitivity-muted-symbolic");

        assert_eq!(
            resolve_output_icon_name(None, None, "alsa_output.studio", "Studio Monitors"),
            "audio-speakers-symbolic"
        );
        assert_eq!(
            resolve_output_icon_name(Some("headphone"), None, "alsa_output.hp", "Front Out"),
            "audio-headphones-symbolic"
        );
        assert_eq!(
            resolve_output_icon_name(None, Some("bluetooth"), "bluez_output.1", "Sony Speaker"),
            "bluetooth-active-symbolic"
        );
        assert_eq!(
            resolve_output_icon_name(None, None, "alsa_output.hdmi", "HDMI Display Audio"),
            "video-display-symbolic"
        );
    }

    #[test]
    fn collapses_split_parent_nodes_unless_default_or_policy_disabled() {
        let outputs = vec![
            OutputDevice {
                index: 1,
                name: "alsa_output.usb-Studio26c.pro-output-0".into(),
                description: "Studio 26c Pro".into(),
                icon_name: "audio-speakers-symbolic".into(),
                is_default: false,
                channels: 4,
                kanso_managed: false,
                kanso_parent_node: String::new(),
                kanso_parent_channels: String::new(),
            },
            OutputDevice {
                index: 2,
                name: "kanso_split.studio26c.monitors".into(),
                description: "Monitors".into(),
                icon_name: "audio-speakers-symbolic".into(),
                is_default: true,
                channels: 2,
                kanso_managed: true,
                kanso_parent_node: "alsa_output.usb-Studio26c.pro-output-0".into(),
                kanso_parent_channels: "1-2".into(),
            },
            OutputDevice {
                index: 3,
                name: "kanso_split.studio26c.headphones".into(),
                description: "Headphones".into(),
                icon_name: "audio-headphones-symbolic".into(),
                is_default: false,
                channels: 2,
                kanso_managed: true,
                kanso_parent_node: "alsa_output.usb-Studio26c.pro-output-0".into(),
                kanso_parent_channels: "3-4".into(),
            },
        ];

        // Policy enabled -> raw parent hidden when not default
        let hidden = visible_output_devices(&outputs, true);
        let names: Vec<&str> = hidden.iter().map(|o| o.description.as_str()).collect();
        assert_eq!(names, vec!["Monitors", "Headphones"]);

        // Policy disabled -> raw parent remains visible
        let all = visible_output_devices(&outputs, false);
        assert_eq!(all.len(), 3);

        // If raw parent IS currently default -> keep it visible so user sees active state
        let mut parent_default = outputs.clone();
        parent_default[0].is_default = true;
        parent_default[1].is_default = false;
        let visible_with_default = visible_output_devices(&parent_default, true);
        assert_eq!(visible_with_default.len(), 3);

        assert_eq!(format_kanso_channels_badge("1-2"), Some("Ch 1-2".into()));
        assert_eq!(format_kanso_channels_badge("Ch 3-4"), Some("Ch 3-4".into()));
        assert_eq!(format_kanso_channels_badge("  "), None);
    }

    #[test]
    fn resolves_output_targets_by_name_index_or_description() {
        let outputs = vec![
            OutputDevice {
                index: 42,
                name: "kanso_split.monitors".into(),
                description: "Monitors".into(),
                icon_name: "audio-speakers-symbolic".into(),
                is_default: true,
                channels: 2,
                kanso_managed: true,
                kanso_parent_node: "raw".into(),
                kanso_parent_channels: "1-2".into(),
            },
            OutputDevice {
                index: 43,
                name: "kanso_split.headphones".into(),
                description: "Headphones".into(),
                icon_name: "audio-headphones-symbolic".into(),
                is_default: false,
                channels: 2,
                kanso_managed: true,
                kanso_parent_node: "raw".into(),
                kanso_parent_channels: "3-4".into(),
            },
        ];

        assert_eq!(
            resolve_output_target(&outputs, "kanso_split.headphones").map(|o| o.index),
            Some(43)
        );
        assert_eq!(
            resolve_output_target(&outputs, "42").map(|o| o.name.as_str()),
            Some("kanso_split.monitors")
        );
        assert_eq!(
            resolve_output_target(&outputs, "headphones").map(|o| o.index),
            Some(43)
        );
        assert_eq!(resolve_output_target(&outputs, "missing"), None);
    }

    #[test]
    fn normalizes_names_subtitles_and_icons() {
        assert_eq!(
            normalize_app_display_name(Some("Firefox"), Some("firefox"), Some("AudioStream")),
            "Firefox"
        );
        assert_eq!(normalize_app_display_name(None, Some("mpv"), None), "mpv");
        assert_eq!(
            normalize_media_subtitle("Firefox", Some("AudioStream")),
            None
        );
        assert_eq!(normalize_media_subtitle("Firefox", Some("Firefox")), None);
        assert_eq!(
            normalize_media_subtitle("Firefox", Some("YouTube — Music")),
            Some("YouTube — Music".to_string())
        );
        assert_eq!(
            resolve_app_icon_name(None, Some("/usr/lib/firefox/firefox"), Some("Firefox")),
            "firefox"
        );
    }

    #[test]
    fn player_focus_requires_unique_match() {
        let app = |index, title: &str| AppStream {
            index,
            name: "Firefox".into(),
            binary: Some("firefox".into()),
            media_name: Some(title.into()),
            icon_name: None,
            volume_percent: 30,
            muted: false,
            corked: false,
        };
        let apps = [app(2, "Radio"), app(3, "Music"), app(4, "Radio")];
        assert_eq!(player_stream(&apps[..1], "firefox", None), Some(2));
        assert_eq!(player_stream(&apps, "firefox", None), None);
        assert_eq!(player_stream(&apps, "Firefox", Some("Music")), Some(3));
        assert_eq!(player_stream(&apps, "mpv", Some("Music")), None);
        assert_eq!(player_stream(&apps, "firefox", Some("Radio")), None);
    }

    #[test]
    fn mock_backend_sorts_apps_and_mutates_state() {
        let mut backend = MockAudioBackend::new(
            MasterState {
                sink_index: Some(1),
                sink_name: "default".into(),
                description: "Studio 26c".into(),
                volume_percent: 40,
                muted: false,
            },
            vec![
                AppStream {
                    index: 20,
                    name: "Spotify".into(),
                    media_name: None,
                    icon_name: Some("spotify".into()),
                    binary: Some("spotify".into()),
                    volume_percent: 80,
                    muted: false,
                    corked: false,
                },
                AppStream {
                    index: 10,
                    name: "Firefox".into(),
                    media_name: Some("Video".into()),
                    icon_name: Some("firefox".into()),
                    binary: Some("firefox".into()),
                    volume_percent: 65,
                    muted: false,
                    corked: false,
                },
            ],
        )
        .with_default_mic(DefaultMicState {
            index: Some(5),
            name: "alsa_input.mic".into(),
            description: "Mic".into(),
            muted: false,
            available: true,
        });

        let snap = backend.snapshot();
        assert_eq!(snap.apps[0].name, "Firefox");
        assert_eq!(snap.apps[1].name, "Spotify");

        backend.set_master_volume(140);
        backend.toggle_master_mute();
        backend.set_app_volume(10, 50);
        backend.toggle_app_mute(20);
        backend.set_mic_mute(true);

        let updated = backend.snapshot();
        assert_eq!(updated.master.volume_percent, 100);
        assert!(updated.master.muted);
        assert!(updated.default_mic.muted);
        assert_eq!(updated.apps[0].volume_percent, 50);
        assert!(!updated.apps[0].muted);
        assert!(updated.apps[1].muted);

        backend.set_over_amplification(true);
        backend.set_master_volume(135);
        assert_eq!(backend.snapshot().master.volume_percent, 135);
    }
}
