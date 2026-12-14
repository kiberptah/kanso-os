use crate::fs_util::write_atomic;
use crate::ini::{get_key, update_sections};
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::{c_void, CStr, CString};
use std::fs;
use std::os::raw::c_char;
use std::process::{Command, Stdio};

pub const STANDARD_MAX_VOLUME_PERCENT: u32 = 100;
pub const BOOST_MAX_VOLUME_PERCENT: u32 = 150;
pub const DEFAULT_SYNC_TIMEOUT_MS: u32 = 2000;
pub const MIN_LATENCY_OFFSET_MS: i32 = -500;
pub const MAX_LATENCY_OFFSET_MS: i32 = 500;

/* ── Domain Model ─────────────────────────────────────────────────────────── */

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PortAvailability {
    #[default]
    Unknown,
    No,
    Yes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PortDirection {
    #[default]
    Output,
    Input,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DeviceState {
    Running,
    Idle,
    #[default]
    Suspended,
}

impl DeviceState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Active",
            Self::Idle => "Idle",
            Self::Suspended => "Standby",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum MicTestState {
    #[default]
    Idle,
    Recording,
    Playing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioPort {
    pub name: String,
    pub description: String,
    pub priority: u32,
    pub available: PortAvailability,
    pub direction: PortDirection,
    pub latency_offset_usec: i64,
}

impl AudioPort {
    pub fn display_label(&self) -> String {
        let base = if self.description.trim().is_empty() {
            self.name.trim()
        } else {
            self.description.trim()
        };
        match self.available {
            PortAvailability::No => format!("{base} (Unplugged)"),
            PortAvailability::Yes | PortAvailability::Unknown => base.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioChannel {
    pub position: i32,
    pub label: String,
    pub volume_percent: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioSink {
    pub index: u32,
    pub card_index: Option<u32>,
    pub name: String,
    pub description: String,
    pub active_port: Option<String>,
    pub monitor_source_name: Option<String>,
    pub bus: String,
    pub form_factor: String,
    pub icon_name: String,
    pub sample_spec: String,
    #[serde(default)]
    pub kanso_managed: bool,
    #[serde(default)]
    pub kanso_route_id: String,
    #[serde(default)]
    pub kanso_parent_node: String,
    #[serde(default)]
    pub kanso_parent_channels: String,
    #[serde(default)]
    pub device_bus_id: String,
    #[serde(default)]
    pub device_serial: String,
    #[serde(default)]
    pub profile_name: String,
    pub volume_percent: u32,
    pub volume_db: f64,
    pub balance: f64,
    pub supports_balance: bool,
    pub muted: bool,
    pub state: DeviceState,
    pub channels: Vec<AudioChannel>,
    pub ports: Vec<AudioPort>,
}

impl AudioSink {
    pub fn active_port_description(&self) -> Option<&str> {
        let active = self.active_port.as_deref()?;
        self.ports
            .iter()
            .find(|p| p.name == active)
            .map(|p| p.description.as_str())
            .filter(|d| !d.is_empty())
    }

    pub fn is_bluetooth(&self) -> bool {
        self.bus.eq_ignore_ascii_case("bluetooth") || self.name.starts_with("bluez_")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioSource {
    pub index: u32,
    pub card_index: Option<u32>,
    pub name: String,
    pub description: String,
    pub active_port: Option<String>,
    pub bus: String,
    pub form_factor: String,
    pub icon_name: String,
    pub sample_spec: String,
    pub is_monitor: bool,
    #[serde(default)]
    pub kanso_managed: bool,
    #[serde(default)]
    pub kanso_route_id: String,
    #[serde(default)]
    pub kanso_parent_node: String,
    #[serde(default)]
    pub kanso_parent_channels: String,
    #[serde(default)]
    pub device_bus_id: String,
    #[serde(default)]
    pub device_serial: String,
    #[serde(default)]
    pub profile_name: String,
    pub volume_percent: u32,
    pub volume_db: f64,
    pub balance: f64,
    pub supports_balance: bool,
    pub muted: bool,
    pub state: DeviceState,
    pub channels: Vec<AudioChannel>,
    pub ports: Vec<AudioPort>,
}

impl AudioSource {
    pub fn active_port_description(&self) -> Option<&str> {
        let active = self.active_port.as_deref()?;
        self.ports
            .iter()
            .find(|p| p.name == active)
            .map(|p| p.description.as_str())
            .filter(|d| !d.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioCardProfile {
    pub name: String,
    pub description: String,
    pub n_sinks: u32,
    pub n_sources: u32,
    pub priority: u32,
    pub available: bool,
}

impl AudioCardProfile {
    pub fn display_label(&self) -> String {
        let base = if self.description.trim().is_empty() {
            self.name.trim()
        } else {
            self.description.trim()
        };
        if self.available || self.name == "off" {
            base.to_string()
        } else {
            format!("{base} (Unavailable)")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioCard {
    pub index: u32,
    pub name: String,
    pub description: String,
    pub driver: String,
    pub bus: String,
    pub icon_name: String,
    pub active_profile: Option<String>,
    #[serde(default)]
    pub device_bus_id: String,
    #[serde(default)]
    pub device_serial: String,
    #[serde(default)]
    pub alsa_components: String,
    #[serde(default)]
    pub is_bluetooth: bool,
    #[serde(default)]
    pub has_pro_audio: bool,
    pub profiles: Vec<AudioCardProfile>,
    pub ports: Vec<AudioPort>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStream {
    pub index: u32,
    pub device_index: u32,
    pub name: String,
    pub media_name: Option<String>,
    pub icon_name: String,
    pub binary: Option<String>,
    pub media_role: Option<String>,
    pub sample_spec: String,
    pub volume_percent: u32,
    pub muted: bool,
    pub corked: bool,
    pub has_volume: bool,
    pub volume_writable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AudioServerInfo {
    pub server_name: String,
    pub server_version: String,
    pub default_sink_name: String,
    pub default_source_name: String,
    pub default_sample_spec: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SoundSnapshot {
    pub connected: bool,
    pub server: AudioServerInfo,
    pub sinks: Vec<AudioSink>,
    pub sources: Vec<AudioSource>,
    pub cards: Vec<AudioCard>,
    pub playback_streams: Vec<AudioStream>,
    pub recording_streams: Vec<AudioStream>,
}

impl SoundSnapshot {
    pub fn default_sink(&self) -> Option<&AudioSink> {
        self.sinks
            .iter()
            .find(|s| s.name == self.server.default_sink_name)
            .or_else(|| self.sinks.first())
    }

    pub fn default_source(&self, show_monitors: bool) -> Option<&AudioSource> {
        let exact = self.sources.iter().find(|s| {
            s.name == self.server.default_source_name && (show_monitors || !s.is_monitor)
        });
        exact.or_else(|| self.sources.iter().find(|s| show_monitors || !s.is_monitor))
    }

    pub fn visible_sources(&self, show_monitors: bool) -> Vec<&AudioSource> {
        self.sources
            .iter()
            .filter(|s| show_monitors || !s.is_monitor)
            .collect()
    }
}

#[derive(Debug, Clone, Default)]
pub struct SoundMeters {
    pub output_peak: f32,
    pub input_peak: f32,
    pub mic_test_state: MicTestState,
    pub mic_test_progress: f32,
    pub speaker_test_active: bool,
    pub speaker_test_channel: Option<i32>,
    pub stream_peaks: BTreeMap<u32, f32>,
}

/* ── Persistent Sound Preferences (~/.config/kanso/sound.ini) ─────────────── */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundPreferences {
    pub over_amplification: bool,
    pub show_monitor_sources: bool,
    pub event_sounds_enabled: bool,
    pub input_feedback_sounds: bool,
}

impl Default for SoundPreferences {
    fn default() -> Self {
        Self {
            over_amplification: false,
            show_monitor_sources: false,
            event_sounds_enabled: true,
            input_feedback_sounds: false,
        }
    }
}

impl SoundPreferences {
    pub fn max_volume_percent(&self) -> u32 {
        max_volume_for(self.over_amplification)
    }
}

pub fn max_volume_for(over_amplification: bool) -> u32 {
    if over_amplification {
        BOOST_MAX_VOLUME_PERCENT
    } else {
        STANDARD_MAX_VOLUME_PERCENT
    }
}

fn parse_ini_bool(raw: Option<&str>, default: bool) -> bool {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("1" | "true" | "yes" | "on") => true,
        Some("0" | "false" | "no" | "off") => false,
        _ => default,
    }
}

pub fn load_sound_preferences(paths: &KansoPaths) -> SoundPreferences {
    let mut prefs = SoundPreferences::default();

    if let Ok(raw) = fs::read_to_string(paths.gtk3_settings_ini()) {
        prefs.event_sounds_enabled = parse_ini_bool(
            get_key(&raw, "Settings", "gtk-enable-event-sounds").as_deref(),
            true,
        );
        prefs.input_feedback_sounds = parse_ini_bool(
            get_key(&raw, "Settings", "gtk-enable-input-feedback-sounds").as_deref(),
            false,
        );
    }

    if let Ok(raw) = fs::read_to_string(paths.sound_ini()) {
        prefs.over_amplification = parse_ini_bool(
            get_key(&raw, "sound", "over_amplification").as_deref(),
            false,
        );
        prefs.show_monitor_sources = parse_ini_bool(
            get_key(&raw, "sound", "show_monitor_sources").as_deref(),
            false,
        );
        if let Some(ev) = get_key(&raw, "sound", "event_sounds_enabled") {
            prefs.event_sounds_enabled = parse_ini_bool(Some(&ev), prefs.event_sounds_enabled);
        }
        if let Some(fb) = get_key(&raw, "sound", "input_feedback_sounds") {
            prefs.input_feedback_sounds = parse_ini_bool(Some(&fb), prefs.input_feedback_sounds);
        }
    }

    prefs
}

pub fn render_sound_ini(prefs: &SoundPreferences) -> String {
    format!(
        "# Kanso OS — Sound Settings Preferences (managed atomically by kanso-settings)\n\
         [sound]\n\
         over_amplification = {}\n\
         show_monitor_sources = {}\n\
         event_sounds_enabled = {}\n\
         input_feedback_sounds = {}\n",
        prefs.over_amplification,
        prefs.show_monitor_sources,
        prefs.event_sounds_enabled,
        prefs.input_feedback_sounds
    )
}

pub fn apply_sound_preferences(
    paths: &KansoPaths,
    prefs: &SoundPreferences,
    dry_run: bool,
) -> Result<Vec<String>, String> {
    let mut actions = Vec::new();

    let sound_ini_path = paths.sound_ini();
    actions.push(format!("Write {}", sound_ini_path.display()));
    if !dry_run {
        write_atomic(&sound_ini_path, &render_sound_ini(prefs))
            .map_err(|e| format!("write {}: {e}", sound_ini_path.display()))?;
    }

    for gtk_ini in [paths.gtk3_settings_ini(), paths.gtk4_settings_ini()] {
        actions.push(format!("Sync GTK event sounds in {}", gtk_ini.display()));
        if !dry_run {
            let existing = fs::read_to_string(&gtk_ini).unwrap_or_default();
            let mut section = BTreeMap::new();
            section.insert(
                "gtk-enable-event-sounds".to_string(),
                if prefs.event_sounds_enabled {
                    "1".to_string()
                } else {
                    "0".to_string()
                },
            );
            section.insert(
                "gtk-enable-input-feedback-sounds".to_string(),
                if prefs.input_feedback_sounds {
                    "1".to_string()
                } else {
                    "0".to_string()
                },
            );
            let mut updates = BTreeMap::new();
            updates.insert("Settings".to_string(), section);
            let updated = update_sections(&existing, &updates, false);
            write_atomic(&gtk_ini, &updated)
                .map_err(|e| format!("write {}: {e}", gtk_ini.display()))?;
        }
    }

    if paths.is_live_home() {
        actions.push(format!(
            "Sync gsettings org.gnome.desktop.sound (event-sounds={}, input-feedback-sounds={})",
            prefs.event_sounds_enabled, prefs.input_feedback_sounds
        ));
        if !dry_run {
            let _ = Command::new("gsettings")
                .args([
                    "set",
                    "org.gnome.desktop.sound",
                    "event-sounds",
                    if prefs.event_sounds_enabled {
                        "true"
                    } else {
                        "false"
                    },
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = Command::new("gsettings")
                .args([
                    "set",
                    "org.gnome.desktop.sound",
                    "input-feedback-sounds",
                    if prefs.input_feedback_sounds {
                        "true"
                    } else {
                        "false"
                    },
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    Ok(actions)
}

/* ── Pure UI / Formatting / Classification Helpers ────────────────────────── */

pub fn clamp_volume_percent(raw: i32, over_amplification: bool) -> u32 {
    raw.clamp(0, max_volume_for(over_amplification) as i32) as u32
}

pub fn output_volume_icon(volume_percent: u32, muted: bool) -> &'static str {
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

pub fn input_volume_icon(muted: bool) -> &'static str {
    if muted {
        "microphone-sensitivity-muted-symbolic"
    } else {
        "microphone-sensitivity-high-symbolic"
    }
}

/// Maps an output sink to a verified Fluent symbolic icon from `fluent-manifest.tsv`.
pub fn sink_device_icon(sink: &AudioSink) -> &'static str {
    let combined = format!(
        "{} {} {} {} {} {}",
        sink.form_factor,
        sink.icon_name,
        sink.bus,
        sink.name,
        sink.description,
        sink.active_port.as_deref().unwrap_or("")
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

/// Maps an input source to a verified Fluent symbolic icon from `fluent-manifest.tsv`.
pub fn source_device_icon(source: &AudioSource) -> &'static str {
    let combined = format!(
        "{} {} {} {} {}",
        source.form_factor, source.icon_name, source.bus, source.name, source.description
    )
    .to_ascii_lowercase();

    if source.is_monitor {
        return "audio-speakers-symbolic";
    }
    if combined.contains("bluetooth") || combined.contains("bluez") {
        return "bluetooth-active-symbolic";
    }
    if combined.contains("headset") || combined.contains("hands-free") {
        return "phone-symbolic";
    }
    "audio-input-microphone-symbolic"
}

/// Maps a hardware audio card to a verified Fluent symbolic icon from `fluent-manifest.tsv`.
pub fn card_device_icon(card: &AudioCard) -> &'static str {
    let combined = format!(
        "{} {} {} {}",
        card.bus, card.icon_name, card.name, card.description
    )
    .to_ascii_lowercase();

    if combined.contains("bluetooth") || combined.contains("bluez") {
        return "bluetooth-active-symbolic";
    }
    if combined.contains("hdmi")
        || combined.contains("nvidia")
        || combined.contains("amd")
        || combined.contains("radeon")
        || combined.contains("display")
    {
        return "video-display-symbolic";
    }
    if combined.contains("usb") {
        return "drive-removable-media-symbolic";
    }
    "audio-speakers-symbolic"
}

pub fn format_bus_badge(bus: &str, name: &str, active_port: Option<&str>) -> Option<&'static str> {
    let b = bus.to_ascii_lowercase();
    let n = name.to_ascii_lowercase();
    let p = active_port.unwrap_or("").to_ascii_lowercase();

    if b.contains("bluetooth") || n.contains("bluez") {
        Some("Bluetooth")
    } else if n.contains("hdmi") || p.contains("hdmi") || p.contains("displayport") {
        Some("HDMI / DP")
    } else if b == "usb" || n.contains(".usb-") {
        Some("USB")
    } else if b == "pci" || n.contains(".pci-") {
        Some("PCI")
    } else if n.contains("null") || n.contains("virtual") || n.contains("dummy") {
        Some("Virtual")
    } else {
        None
    }
}

pub fn format_db(volume_db: f64, muted: bool) -> String {
    if muted {
        return "Muted".to_string();
    }
    if !volume_db.is_finite() || volume_db <= -120.0 {
        return "-∞ dB".to_string();
    }
    if volume_db.abs() < 0.05 {
        return "0.0 dB".to_string();
    }
    if volume_db > 0.0 {
        format!("+{volume_db:.1} dB")
    } else {
        format!("{volume_db:.1} dB")
    }
}

pub fn format_balance(balance: f64) -> String {
    let b = balance.clamp(-1.0, 1.0);
    if b.abs() < 0.025 {
        "Center".to_string()
    } else if b <= -0.985 {
        "Full Left".to_string()
    } else if b >= 0.985 {
        "Full Right".to_string()
    } else if b < 0.0 {
        format!("Left {}%", ((-b) * 100.0).round() as u32)
    } else {
        format!("Right {}%", (b * 100.0).round() as u32)
    }
}

pub fn format_latency_ms(offset_usec: i64) -> String {
    let ms = (offset_usec as f64 / 1000.0).round() as i64;
    if ms == 0 {
        "0 ms".to_string()
    } else if ms > 0 {
        format!("+{ms} ms")
    } else {
        format!("{ms} ms")
    }
}

/// Turns raw PulseAudio sample spec `"s32le 4ch 48000Hz"` into `"4ch • 48 kHz • 32-bit"`.
pub fn format_sample_spec_pretty(raw: &str) -> String {
    let parts: Vec<&str> = raw.split_whitespace().collect();
    if parts.len() < 3 {
        return raw.trim().to_string();
    }
    let fmt = parts[0].to_ascii_lowercase();
    let ch = parts[1];
    let rate_str = parts[2];

    let rate_pretty = if let Some(hz_str) = rate_str.strip_suffix("Hz") {
        if let Ok(hz) = hz_str.parse::<u32>() {
            if hz % 1000 == 0 {
                format!("{} kHz", hz / 1000)
            } else {
                format!("{:.1} kHz", hz as f64 / 1000.0)
            }
        } else {
            rate_str.to_string()
        }
    } else {
        rate_str.to_string()
    };

    let depth = if fmt.contains("float32") {
        Some("32-bit float")
    } else if fmt.contains("32") {
        Some("32-bit")
    } else if fmt.contains("24") {
        Some("24-bit")
    } else if fmt.contains("16") {
        Some("16-bit")
    } else {
        None
    };

    match depth {
        Some(d) => format!("{ch} • {rate_pretty} • {d}"),
        None => format!("{ch} • {rate_pretty}"),
    }
}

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

pub fn normalize_media_subtitle(display_name: &str, media_name: Option<&str>) -> Option<String> {
    let raw = media_name?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.eq_ignore_ascii_case(display_name)
        || raw.eq_ignore_ascii_case("AudioStream")
        || raw.eq_ignore_ascii_case("Playback")
        || raw.eq_ignore_ascii_case("RecordStream")
        || raw.eq_ignore_ascii_case("audio-stream")
    {
        return None;
    }
    Some(raw.to_string())
}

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

pub fn sort_streams(streams: &mut [AudioStream]) {
    streams.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.index.cmp(&b.index))
    });
}

pub fn resolve_sink_by_query<'a>(snap: &'a SoundSnapshot, query: &str) -> Option<&'a AudioSink> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    if let Ok(idx) = q.parse::<u32>() {
        if let Some(found) = snap.sinks.iter().find(|s| s.index == idx) {
            return Some(found);
        }
    }
    if let Some(found) = snap.sinks.iter().find(|s| s.name == q) {
        return Some(found);
    }
    let lower = q.to_ascii_lowercase();
    snap.sinks.iter().find(|s| {
        s.description.to_ascii_lowercase().contains(&lower)
            || s.name.to_ascii_lowercase().contains(&lower)
    })
}

pub fn resolve_source_by_query<'a>(
    snap: &'a SoundSnapshot,
    query: &str,
) -> Option<&'a AudioSource> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    if let Ok(idx) = q.parse::<u32>() {
        if let Some(found) = snap.sources.iter().find(|s| s.index == idx) {
            return Some(found);
        }
    }
    if let Some(found) = snap.sources.iter().find(|s| s.name == q) {
        return Some(found);
    }
    let lower = q.to_ascii_lowercase();
    snap.sources.iter().find(|s| {
        s.description.to_ascii_lowercase().contains(&lower)
            || s.name.to_ascii_lowercase().contains(&lower)
    })
}

/* ── C FFI Bridge Bindings (`src/pulse_bridge.c`) ─────────────────────────── */

#[repr(C)]
struct KansoSoundBridge {
    _private: [u8; 0],
}

#[repr(C)]
struct KansoPaPortInfo {
    name: *const c_char,
    description: *const c_char,
    priority: u32,
    available: i32,
    direction: i32,
    latency_offset: i64,
}

#[repr(C)]
struct KansoPaChannelInfo {
    position: i32,
    label: *const c_char,
    volume_percent: u32,
}

#[repr(C)]
struct KansoPaSinkInfo {
    index: u32,
    card_index: u32,
    name: *const c_char,
    description: *const c_char,
    active_port: *const c_char,
    monitor_source_name: *const c_char,
    bus: *const c_char,
    form_factor: *const c_char,
    icon_name: *const c_char,
    sample_spec: *const c_char,
    kanso_managed: i32,
    kanso_route_id: *const c_char,
    kanso_parent_node: *const c_char,
    kanso_parent_channels: *const c_char,
    device_bus_id: *const c_char,
    device_serial: *const c_char,
    profile_name: *const c_char,
    volume_percent: u32,
    volume_db: f64,
    balance: f64,
    supports_balance: i32,
    muted: i32,
    state: i32,
    channels: *const KansoPaChannelInfo,
    channel_count: u32,
    ports: *const KansoPaPortInfo,
    port_count: u32,
}

#[repr(C)]
struct KansoPaSourceInfo {
    index: u32,
    card_index: u32,
    name: *const c_char,
    description: *const c_char,
    active_port: *const c_char,
    bus: *const c_char,
    form_factor: *const c_char,
    icon_name: *const c_char,
    sample_spec: *const c_char,
    is_monitor: i32,
    kanso_managed: i32,
    kanso_route_id: *const c_char,
    kanso_parent_node: *const c_char,
    kanso_parent_channels: *const c_char,
    device_bus_id: *const c_char,
    device_serial: *const c_char,
    profile_name: *const c_char,
    volume_percent: u32,
    volume_db: f64,
    balance: f64,
    supports_balance: i32,
    muted: i32,
    state: i32,
    channels: *const KansoPaChannelInfo,
    channel_count: u32,
    ports: *const KansoPaPortInfo,
    port_count: u32,
}

#[repr(C)]
struct KansoPaCardProfileInfo {
    name: *const c_char,
    description: *const c_char,
    n_sinks: u32,
    n_sources: u32,
    priority: u32,
    available: i32,
}

#[repr(C)]
struct KansoPaCardInfo {
    index: u32,
    name: *const c_char,
    description: *const c_char,
    driver: *const c_char,
    bus: *const c_char,
    icon_name: *const c_char,
    active_profile: *const c_char,
    device_bus_id: *const c_char,
    device_serial: *const c_char,
    alsa_components: *const c_char,
    is_bluetooth: i32,
    has_pro_audio: i32,
    profiles: *const KansoPaCardProfileInfo,
    profile_count: u32,
    ports: *const KansoPaPortInfo,
    port_count: u32,
}

#[repr(C)]
struct KansoPaStreamInfo {
    index: u32,
    device_index: u32,
    volume_percent: u32,
    muted: i32,
    corked: i32,
    has_volume: i32,
    volume_writable: i32,
    app_name: *const c_char,
    media_name: *const c_char,
    icon_name: *const c_char,
    binary: *const c_char,
    media_role: *const c_char,
    sample_spec: *const c_char,
}

#[repr(C)]
struct KansoSoundSnapshotC {
    connected: i32,
    server_name: *const c_char,
    server_version: *const c_char,
    default_sink_name: *const c_char,
    default_source_name: *const c_char,
    default_sample_spec: *const c_char,
    sinks: *const KansoPaSinkInfo,
    sink_count: u32,
    sources: *const KansoPaSourceInfo,
    source_count: u32,
    cards: *const KansoPaCardInfo,
    card_count: u32,
    sink_inputs: *const KansoPaStreamInfo,
    sink_input_count: u32,
    source_outputs: *const KansoPaStreamInfo,
    source_output_count: u32,
}

#[repr(C)]
struct KansoPaStreamPeakC {
    index: u32,
    peak: f32,
}

#[repr(C)]
struct KansoSoundMetersC {
    output_peak: f32,
    input_peak: f32,
    mic_test_state: i32,
    mic_test_progress: f32,
    speaker_test_active: i32,
    speaker_test_channel: i32,
    stream_peaks: *const KansoPaStreamPeakC,
    stream_peak_count: u32,
}

type SnapshotCbC = extern "C" fn(*const KansoSoundSnapshotC, *mut c_void);
type MetersCbC = extern "C" fn(*const KansoSoundMetersC, *mut c_void);

extern "C" {
    fn kanso_sound_new(cb: SnapshotCbC, user_data: *mut c_void) -> *mut KansoSoundBridge;
    fn kanso_sound_free(bridge: *mut KansoSoundBridge);
    fn kanso_sound_refresh(bridge: *mut KansoSoundBridge);
    fn kanso_sound_set_meters_active(bridge: *mut KansoSoundBridge, active: i32);
    fn kanso_sound_read_meters(
        bridge: *mut KansoSoundBridge,
        cb: MetersCbC,
        user_data: *mut c_void,
    );

    fn kanso_sound_set_default_sink(bridge: *mut KansoSoundBridge, sink_name: *const c_char);
    fn kanso_sound_set_sink_volume(bridge: *mut KansoSoundBridge, index: u32, percent: u32);
    fn kanso_sound_set_sink_balance(bridge: *mut KansoSoundBridge, index: u32, balance: f64);
    fn kanso_sound_set_sink_channel_volume(
        bridge: *mut KansoSoundBridge,
        index: u32,
        channel_idx: u32,
        percent: u32,
    );
    fn kanso_sound_set_sink_mute(bridge: *mut KansoSoundBridge, index: u32, muted: i32);
    fn kanso_sound_set_sink_port(
        bridge: *mut KansoSoundBridge,
        index: u32,
        port_name: *const c_char,
    );

    fn kanso_sound_set_default_source(bridge: *mut KansoSoundBridge, source_name: *const c_char);
    fn kanso_sound_set_source_volume(bridge: *mut KansoSoundBridge, index: u32, percent: u32);
    fn kanso_sound_set_source_balance(bridge: *mut KansoSoundBridge, index: u32, balance: f64);
    fn kanso_sound_set_source_channel_volume(
        bridge: *mut KansoSoundBridge,
        index: u32,
        channel_idx: u32,
        percent: u32,
    );
    fn kanso_sound_set_source_mute(bridge: *mut KansoSoundBridge, index: u32, muted: i32);
    fn kanso_sound_set_source_port(
        bridge: *mut KansoSoundBridge,
        index: u32,
        port_name: *const c_char,
    );

    fn kanso_sound_set_sink_input_volume(bridge: *mut KansoSoundBridge, index: u32, percent: u32);
    fn kanso_sound_set_sink_input_mute(bridge: *mut KansoSoundBridge, index: u32, muted: i32);
    fn kanso_sound_move_sink_input(bridge: *mut KansoSoundBridge, index: u32, sink_index: u32);

    fn kanso_sound_set_source_output_volume(
        bridge: *mut KansoSoundBridge,
        index: u32,
        percent: u32,
    );
    fn kanso_sound_set_source_output_mute(bridge: *mut KansoSoundBridge, index: u32, muted: i32);
    fn kanso_sound_move_source_output(bridge: *mut KansoSoundBridge, index: u32, source_index: u32);

    fn kanso_sound_set_card_profile(
        bridge: *mut KansoSoundBridge,
        card_index: u32,
        profile_name: *const c_char,
    );
    fn kanso_sound_set_card_port_latency(
        bridge: *mut KansoSoundBridge,
        card_index: u32,
        port_name: *const c_char,
        offset_usec: i64,
    );

    fn kanso_sound_test_channel(
        bridge: *mut KansoSoundBridge,
        sink_name: *const c_char,
        channel_position: i32,
    );
    fn kanso_sound_test_alert(bridge: *mut KansoSoundBridge, sink_name: *const c_char);
    fn kanso_sound_stop_speaker_test(bridge: *mut KansoSoundBridge);

    fn kanso_sound_start_mic_test(
        bridge: *mut KansoSoundBridge,
        source_name: *const c_char,
        sink_name: *const c_char,
    );
    fn kanso_sound_finish_mic_recording(bridge: *mut KansoSoundBridge);
    fn kanso_sound_stop_mic_test(bridge: *mut KansoSoundBridge);

    fn kanso_sound_query_sync(cb: SnapshotCbC, user_data: *mut c_void, timeout_ms: u32) -> i32;
    fn kanso_sound_sync_set_default_sink(sink_name: *const c_char, timeout_ms: u32) -> i32;
    fn kanso_sound_sync_set_default_source(source_name: *const c_char, timeout_ms: u32) -> i32;
    fn kanso_sound_sync_set_sink_volume(index: u32, percent: u32, timeout_ms: u32) -> i32;
    fn kanso_sound_sync_set_sink_mute(index: u32, muted: i32, timeout_ms: u32) -> i32;
    fn kanso_sound_sync_set_sink_balance(index: u32, balance: f64, timeout_ms: u32) -> i32;
    fn kanso_sound_sync_set_source_volume(index: u32, percent: u32, timeout_ms: u32) -> i32;
    fn kanso_sound_sync_set_source_mute(index: u32, muted: i32, timeout_ms: u32) -> i32;
    fn kanso_sound_sync_set_card_profile(
        card_index: u32,
        profile_name: *const c_char,
        timeout_ms: u32,
    ) -> i32;
    fn kanso_sound_sync_set_sink_port(index: u32, port_name: *const c_char, timeout_ms: u32)
        -> i32;
    fn kanso_sound_sync_set_source_port(
        index: u32,
        port_name: *const c_char,
        timeout_ms: u32,
    ) -> i32;
    fn kanso_sound_sync_move_sink_input(index: u32, sink_index: u32, timeout_ms: u32) -> i32;
    fn kanso_sound_sync_set_card_port_latency(
        card_index: u32,
        port_name: *const c_char,
        offset_usec: i64,
        timeout_ms: u32,
    ) -> i32;
}

fn c_str_owned(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

fn c_str_opt(ptr: *const c_char) -> Option<String> {
    let s = c_str_owned(ptr);
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn map_avail_c(v: i32) -> PortAvailability {
    match v {
        1 => PortAvailability::No,
        2 => PortAvailability::Yes,
        _ => PortAvailability::Unknown,
    }
}

fn map_dir_c(v: i32) -> PortDirection {
    if v == 2 {
        PortDirection::Input
    } else {
        PortDirection::Output
    }
}

fn map_state_c(v: i32) -> DeviceState {
    match v {
        0 => DeviceState::Running,
        1 => DeviceState::Idle,
        _ => DeviceState::Suspended,
    }
}

unsafe fn convert_ports(ptr: *const KansoPaPortInfo, count: u32) -> Vec<AudioPort> {
    if ptr.is_null() || count == 0 {
        return Vec::new();
    }
    let slice = std::slice::from_raw_parts(ptr, count as usize);
    let mut ports: Vec<AudioPort> = slice
        .iter()
        .map(|p| AudioPort {
            name: c_str_owned(p.name),
            description: c_str_owned(p.description),
            priority: p.priority,
            available: map_avail_c(p.available),
            direction: map_dir_c(p.direction),
            latency_offset_usec: p.latency_offset,
        })
        .collect();
    ports.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.name.cmp(&b.name))
    });
    ports
}

unsafe fn convert_channels(ptr: *const KansoPaChannelInfo, count: u32) -> Vec<AudioChannel> {
    if ptr.is_null() || count == 0 {
        return Vec::new();
    }
    let slice = std::slice::from_raw_parts(ptr, count as usize);
    slice
        .iter()
        .map(|c| AudioChannel {
            position: c.position,
            label: c_str_owned(c.label),
            volume_percent: c.volume_percent.min(BOOST_MAX_VOLUME_PERCENT),
        })
        .collect()
}

unsafe fn convert_streams(ptr: *const KansoPaStreamInfo, count: u32) -> Vec<AudioStream> {
    if ptr.is_null() || count == 0 {
        return Vec::new();
    }
    let slice = std::slice::from_raw_parts(ptr, count as usize);
    let mut out: Vec<AudioStream> = slice
        .iter()
        .map(|item| {
            let raw_app = c_str_opt(item.app_name);
            let raw_media = c_str_opt(item.media_name);
            let raw_icon = c_str_opt(item.icon_name);
            let raw_bin = c_str_opt(item.binary);
            let display_name = normalize_app_display_name(
                raw_app.as_deref(),
                raw_bin.as_deref(),
                raw_media.as_deref(),
            );
            let subtitle = normalize_media_subtitle(&display_name, raw_media.as_deref());
            let icon =
                resolve_app_icon_name(raw_icon.as_deref(), raw_bin.as_deref(), raw_app.as_deref());
            AudioStream {
                index: item.index,
                device_index: item.device_index,
                name: display_name,
                media_name: subtitle,
                icon_name: icon,
                binary: raw_bin,
                media_role: c_str_opt(item.media_role),
                sample_spec: c_str_owned(item.sample_spec),
                volume_percent: item.volume_percent.min(BOOST_MAX_VOLUME_PERCENT),
                muted: item.muted != 0,
                corked: item.corked != 0,
                has_volume: item.has_volume != 0,
                volume_writable: item.volume_writable != 0,
            }
        })
        .collect();
    sort_streams(&mut out);
    out
}

fn extract_device_bus_id_from_node_name(node_name: &str) -> String {
    let rest = node_name
        .strip_prefix("alsa_output.")
        .or_else(|| node_name.strip_prefix("alsa_input."))
        .or_else(|| node_name.strip_prefix("alsa_card."));
    let Some(rest) = rest else {
        return String::new();
    };
    if rest.starts_with("usb-") {
        rest.split('.').next().unwrap_or("").to_string()
    } else if rest.starts_with("pci-") {
        // e.g. pci-0000_01_00.1.hdmi-stereo -> pci-0000_01_00.1
        let mut parts = rest.split('.');
        match (parts.next(), parts.next()) {
            (Some(a), Some(b)) if b.len() <= 2 && b.chars().all(|c| c.is_ascii_hexdigit()) => {
                format!("{a}.{b}")
            }
            (Some(a), _) => a.to_string(),
            _ => String::new(),
        }
    } else {
        rest.split('.').next().unwrap_or("").to_string()
    }
}

unsafe fn convert_snapshot(raw: &KansoSoundSnapshotC) -> SoundSnapshot {
    let mut cards = Vec::new();
    if !raw.cards.is_null() && raw.card_count > 0 {
        let slice = std::slice::from_raw_parts(raw.cards, raw.card_count as usize);
        for c in slice {
            let mut profiles = Vec::new();
            if !c.profiles.is_null() && c.profile_count > 0 {
                let pslice = std::slice::from_raw_parts(c.profiles, c.profile_count as usize);
                for p in pslice {
                    profiles.push(AudioCardProfile {
                        name: c_str_owned(p.name),
                        description: c_str_owned(p.description),
                        n_sinks: p.n_sinks,
                        n_sources: p.n_sources,
                        priority: p.priority,
                        available: p.available != 0,
                    });
                }
                profiles.sort_by(|a, b| {
                    let a_off = a.name == "off";
                    let b_off = b.name == "off";
                    a_off
                        .cmp(&b_off)
                        .then_with(|| b.available.cmp(&a.available))
                        .then_with(|| b.priority.cmp(&a.priority))
                        .then_with(|| a.name.cmp(&b.name))
                });
            }
            let card_name = c_str_owned(c.name);
            let mut device_bus_id = c_str_owned(c.device_bus_id);
            if device_bus_id.is_empty() {
                device_bus_id = card_name.clone();
            }
            cards.push(AudioCard {
                index: c.index,
                name: card_name,
                description: c_str_owned(c.description),
                driver: c_str_owned(c.driver),
                bus: c_str_owned(c.bus),
                icon_name: c_str_owned(c.icon_name),
                active_profile: c_str_opt(c.active_profile),
                device_bus_id,
                device_serial: c_str_owned(c.device_serial),
                alsa_components: c_str_owned(c.alsa_components),
                is_bluetooth: c.is_bluetooth != 0,
                has_pro_audio: c.has_pro_audio != 0,
                profiles,
                ports: convert_ports(c.ports, c.port_count),
            });
        }
        cards.sort_by_key(|a| a.index);
    }

    let mut sinks = Vec::new();
    if !raw.sinks.is_null() && raw.sink_count > 0 {
        let slice = std::slice::from_raw_parts(raw.sinks, raw.sink_count as usize);
        for s in slice {
            let card_index = if s.card_index == u32::MAX {
                None
            } else {
                Some(s.card_index)
            };
            let name = c_str_owned(s.name);
            let parent_card = card_index.and_then(|cid| cards.iter().find(|c| c.index == cid));
            let mut device_bus_id = c_str_owned(s.device_bus_id);
            if device_bus_id.is_empty() {
                if let Some(card) = parent_card {
                    device_bus_id = card.device_bus_id.clone();
                }
            }
            if device_bus_id.is_empty() {
                device_bus_id = extract_device_bus_id_from_node_name(&name);
            }
            let mut device_serial = c_str_owned(s.device_serial);
            if device_serial.is_empty() {
                if let Some(card) = parent_card {
                    device_serial = card.device_serial.clone();
                }
            }
            sinks.push(AudioSink {
                index: s.index,
                card_index,
                name,
                description: c_str_owned(s.description),
                active_port: c_str_opt(s.active_port),
                monitor_source_name: c_str_opt(s.monitor_source_name),
                bus: c_str_owned(s.bus),
                form_factor: c_str_owned(s.form_factor),
                icon_name: c_str_owned(s.icon_name),
                sample_spec: c_str_owned(s.sample_spec),
                kanso_managed: s.kanso_managed != 0,
                kanso_route_id: c_str_owned(s.kanso_route_id),
                kanso_parent_node: c_str_owned(s.kanso_parent_node),
                kanso_parent_channels: c_str_owned(s.kanso_parent_channels),
                device_bus_id,
                device_serial,
                profile_name: c_str_owned(s.profile_name),
                volume_percent: s.volume_percent.min(BOOST_MAX_VOLUME_PERCENT),
                volume_db: s.volume_db,
                balance: s.balance.clamp(-1.0, 1.0),
                supports_balance: s.supports_balance != 0,
                muted: s.muted != 0,
                state: map_state_c(s.state),
                channels: convert_channels(s.channels, s.channel_count),
                ports: convert_ports(s.ports, s.port_count),
            });
        }
        sinks.sort_by_key(|a| a.index);
    }

    let mut sources = Vec::new();
    if !raw.sources.is_null() && raw.source_count > 0 {
        let slice = std::slice::from_raw_parts(raw.sources, raw.source_count as usize);
        for s in slice {
            let card_index = if s.card_index == u32::MAX {
                None
            } else {
                Some(s.card_index)
            };
            let name = c_str_owned(s.name);
            let parent_card = card_index.and_then(|cid| cards.iter().find(|c| c.index == cid));
            let mut device_bus_id = c_str_owned(s.device_bus_id);
            if device_bus_id.is_empty() {
                if let Some(card) = parent_card {
                    device_bus_id = card.device_bus_id.clone();
                }
            }
            if device_bus_id.is_empty() {
                device_bus_id = extract_device_bus_id_from_node_name(&name);
            }
            let mut device_serial = c_str_owned(s.device_serial);
            if device_serial.is_empty() {
                if let Some(card) = parent_card {
                    device_serial = card.device_serial.clone();
                }
            }
            sources.push(AudioSource {
                index: s.index,
                card_index,
                name,
                description: c_str_owned(s.description),
                active_port: c_str_opt(s.active_port),
                bus: c_str_owned(s.bus),
                form_factor: c_str_owned(s.form_factor),
                icon_name: c_str_owned(s.icon_name),
                sample_spec: c_str_owned(s.sample_spec),
                is_monitor: s.is_monitor != 0,
                kanso_managed: s.kanso_managed != 0,
                kanso_route_id: c_str_owned(s.kanso_route_id),
                kanso_parent_node: c_str_owned(s.kanso_parent_node),
                kanso_parent_channels: c_str_owned(s.kanso_parent_channels),
                device_bus_id,
                device_serial,
                profile_name: c_str_owned(s.profile_name),
                volume_percent: s.volume_percent.min(BOOST_MAX_VOLUME_PERCENT),
                volume_db: s.volume_db,
                balance: s.balance.clamp(-1.0, 1.0),
                supports_balance: s.supports_balance != 0,
                muted: s.muted != 0,
                state: map_state_c(s.state),
                channels: convert_channels(s.channels, s.channel_count),
                ports: convert_ports(s.ports, s.port_count),
            });
        }
        sources.sort_by(|a, b| {
            a.is_monitor
                .cmp(&b.is_monitor)
                .then_with(|| a.index.cmp(&b.index))
        });
    }

    let playback_streams = convert_streams(raw.sink_inputs, raw.sink_input_count);
    let recording_streams = convert_streams(raw.source_outputs, raw.source_output_count);

    SoundSnapshot {
        connected: raw.connected != 0,
        server: AudioServerInfo {
            server_name: c_str_owned(raw.server_name),
            server_version: c_str_owned(raw.server_version),
            default_sink_name: c_str_owned(raw.default_sink_name),
            default_source_name: c_str_owned(raw.default_source_name),
            default_sample_spec: c_str_owned(raw.default_sample_spec),
        },
        sinks,
        sources,
        cards,
        playback_streams,
        recording_streams,
    }
}

struct LiveCallbackBox {
    cb: Box<dyn Fn(SoundSnapshot) + Send + 'static>,
}

extern "C" fn live_snapshot_trampoline(raw: *const KansoSoundSnapshotC, user_data: *mut c_void) {
    if raw.is_null() || user_data.is_null() {
        return;
    }
    let holder = unsafe { &*(user_data as *const LiveCallbackBox) };
    let snap = unsafe { convert_snapshot(&*raw) };
    (holder.cb)(snap);
}

extern "C" fn meters_trampoline(raw: *const KansoSoundMetersC, user_data: *mut c_void) {
    if raw.is_null() || user_data.is_null() {
        return;
    }
    let out = unsafe { &mut *(user_data as *mut SoundMeters) };
    let m = unsafe { &*raw };
    out.output_peak = m.output_peak.clamp(0.0, 1.0);
    out.input_peak = m.input_peak.clamp(0.0, 1.0);
    out.mic_test_state = match m.mic_test_state {
        1 => MicTestState::Recording,
        2 => MicTestState::Playing,
        _ => MicTestState::Idle,
    };
    out.mic_test_progress = m.mic_test_progress.clamp(0.0, 1.0);
    out.speaker_test_active = m.speaker_test_active != 0;
    out.speaker_test_channel = if m.speaker_test_active != 0 && m.speaker_test_channel >= 0 {
        Some(m.speaker_test_channel)
    } else {
        None
    };
    out.stream_peaks.clear();
    if !m.stream_peaks.is_null() && m.stream_peak_count > 0 {
        let slice =
            unsafe { std::slice::from_raw_parts(m.stream_peaks, m.stream_peak_count as usize) };
        for p in slice {
            out.stream_peaks.insert(p.index, p.peak.clamp(0.0, 1.0));
        }
    }
}

/// Safe live `libpulse` (`pipewire-pulse`) client running on a dedicated PulseAudio
/// threaded mainloop with lazy peak level meters, speaker test synthesis, and mic test.
pub struct LiveSoundClient {
    ptr: *mut KansoSoundBridge,
    cb_box: *mut LiveCallbackBox,
}

impl LiveSoundClient {
    pub fn new<F>(on_snapshot: F) -> Self
    where
        F: Fn(SoundSnapshot) + Send + 'static,
    {
        let cb_box = Box::into_raw(Box::new(LiveCallbackBox {
            cb: Box::new(on_snapshot),
        }));
        let ptr = unsafe { kanso_sound_new(live_snapshot_trampoline, cb_box as *mut c_void) };
        Self { ptr, cb_box }
    }

    pub fn refresh(&self) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_refresh(self.ptr) };
        }
    }

    pub fn set_meters_active(&self, active: bool) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_set_meters_active(self.ptr, i32::from(active)) };
        }
    }

    pub fn read_meters(&self) -> SoundMeters {
        let mut meters = SoundMeters::default();
        if !self.ptr.is_null() {
            unsafe {
                kanso_sound_read_meters(
                    self.ptr,
                    meters_trampoline,
                    (&mut meters as *mut SoundMeters) as *mut c_void,
                );
            }
        }
        meters
    }

    pub fn set_default_sink(&self, sink_name: &str) {
        if let Ok(c) = CString::new(sink_name) {
            if !self.ptr.is_null() {
                unsafe { kanso_sound_set_default_sink(self.ptr, c.as_ptr()) };
            }
        }
    }

    pub fn set_sink_volume(&self, index: u32, percent: u32) {
        if !self.ptr.is_null() {
            unsafe {
                kanso_sound_set_sink_volume(self.ptr, index, percent.min(BOOST_MAX_VOLUME_PERCENT))
            };
        }
    }

    pub fn set_sink_balance(&self, index: u32, balance: f64) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_set_sink_balance(self.ptr, index, balance.clamp(-1.0, 1.0)) };
        }
    }

    pub fn set_sink_channel_volume(&self, index: u32, channel_idx: u32, percent: u32) {
        if !self.ptr.is_null() {
            unsafe {
                kanso_sound_set_sink_channel_volume(
                    self.ptr,
                    index,
                    channel_idx,
                    percent.min(BOOST_MAX_VOLUME_PERCENT),
                );
            }
        }
    }

    pub fn set_sink_mute(&self, index: u32, muted: bool) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_set_sink_mute(self.ptr, index, i32::from(muted)) };
        }
    }

    pub fn set_sink_port(&self, index: u32, port_name: &str) {
        if let Ok(c) = CString::new(port_name) {
            if !self.ptr.is_null() {
                unsafe { kanso_sound_set_sink_port(self.ptr, index, c.as_ptr()) };
            }
        }
    }

    pub fn set_default_source(&self, source_name: &str) {
        if let Ok(c) = CString::new(source_name) {
            if !self.ptr.is_null() {
                unsafe { kanso_sound_set_default_source(self.ptr, c.as_ptr()) };
            }
        }
    }

    pub fn set_source_volume(&self, index: u32, percent: u32) {
        if !self.ptr.is_null() {
            unsafe {
                kanso_sound_set_source_volume(
                    self.ptr,
                    index,
                    percent.min(BOOST_MAX_VOLUME_PERCENT),
                );
            }
        }
    }

    pub fn set_source_balance(&self, index: u32, balance: f64) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_set_source_balance(self.ptr, index, balance.clamp(-1.0, 1.0)) };
        }
    }

    pub fn set_source_channel_volume(&self, index: u32, channel_idx: u32, percent: u32) {
        if !self.ptr.is_null() {
            unsafe {
                kanso_sound_set_source_channel_volume(
                    self.ptr,
                    index,
                    channel_idx,
                    percent.min(BOOST_MAX_VOLUME_PERCENT),
                );
            }
        }
    }

    pub fn set_source_mute(&self, index: u32, muted: bool) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_set_source_mute(self.ptr, index, i32::from(muted)) };
        }
    }

    pub fn set_source_port(&self, index: u32, port_name: &str) {
        if let Ok(c) = CString::new(port_name) {
            if !self.ptr.is_null() {
                unsafe { kanso_sound_set_source_port(self.ptr, index, c.as_ptr()) };
            }
        }
    }

    pub fn set_sink_input_volume(&self, index: u32, percent: u32) {
        if !self.ptr.is_null() {
            unsafe {
                kanso_sound_set_sink_input_volume(
                    self.ptr,
                    index,
                    percent.min(BOOST_MAX_VOLUME_PERCENT),
                );
            }
        }
    }

    pub fn set_sink_input_mute(&self, index: u32, muted: bool) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_set_sink_input_mute(self.ptr, index, i32::from(muted)) };
        }
    }

    pub fn move_sink_input(&self, index: u32, sink_index: u32) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_move_sink_input(self.ptr, index, sink_index) };
        }
    }

    pub fn set_source_output_volume(&self, index: u32, percent: u32) {
        if !self.ptr.is_null() {
            unsafe {
                kanso_sound_set_source_output_volume(
                    self.ptr,
                    index,
                    percent.min(BOOST_MAX_VOLUME_PERCENT),
                );
            }
        }
    }

    pub fn set_source_output_mute(&self, index: u32, muted: bool) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_set_source_output_mute(self.ptr, index, i32::from(muted)) };
        }
    }

    pub fn move_source_output(&self, index: u32, source_index: u32) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_move_source_output(self.ptr, index, source_index) };
        }
    }

    pub fn set_card_profile(&self, card_index: u32, profile_name: &str) {
        if let Ok(c) = CString::new(profile_name) {
            if !self.ptr.is_null() {
                unsafe { kanso_sound_set_card_profile(self.ptr, card_index, c.as_ptr()) };
            }
        }
    }

    pub fn set_card_port_latency(&self, card_index: u32, port_name: &str, offset_usec: i64) {
        if let Ok(c) = CString::new(port_name) {
            if !self.ptr.is_null() {
                unsafe {
                    kanso_sound_set_card_port_latency(
                        self.ptr,
                        card_index,
                        c.as_ptr(),
                        offset_usec,
                    );
                }
            }
        }
    }

    pub fn test_channel(&self, sink_name: Option<&str>, channel_position: i32) {
        if self.ptr.is_null() {
            return;
        }
        let c = sink_name.and_then(|s| CString::new(s).ok());
        let ptr = c.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        unsafe { kanso_sound_test_channel(self.ptr, ptr, channel_position) };
    }

    pub fn test_alert(&self, sink_name: Option<&str>) {
        if self.ptr.is_null() {
            return;
        }
        let c = sink_name.and_then(|s| CString::new(s).ok());
        let ptr = c.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        unsafe { kanso_sound_test_alert(self.ptr, ptr) };
    }

    pub fn stop_speaker_test(&self) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_stop_speaker_test(self.ptr) };
        }
    }

    pub fn start_mic_test(&self, source_name: Option<&str>, sink_name: Option<&str>) {
        if self.ptr.is_null() {
            return;
        }
        let c_src = source_name.and_then(|s| CString::new(s).ok());
        let c_snk = sink_name.and_then(|s| CString::new(s).ok());
        unsafe {
            kanso_sound_start_mic_test(
                self.ptr,
                c_src.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                c_snk.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
            );
        }
    }

    pub fn finish_mic_recording(&self) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_finish_mic_recording(self.ptr) };
        }
    }

    pub fn stop_mic_test(&self) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_stop_mic_test(self.ptr) };
        }
    }
}

impl Drop for LiveSoundClient {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { kanso_sound_free(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
        if !self.cb_box.is_null() {
            unsafe {
                drop(Box::from_raw(self.cb_box));
            }
            self.cb_box = std::ptr::null_mut();
        }
    }
}

/* ── Synchronous Headless CLI Queries & Mutations ─────────────────────────── */

extern "C" fn sync_snapshot_trampoline(raw: *const KansoSoundSnapshotC, user_data: *mut c_void) {
    if raw.is_null() || user_data.is_null() {
        return;
    }
    let slot = unsafe { &mut *(user_data as *mut Option<SoundSnapshot>) };
    *slot = Some(unsafe { convert_snapshot(&*raw) });
}

/// Queries live PipeWire / PulseAudio audio state headlessly (no GTK/Wayland required).
pub fn query_live_sound(timeout_ms: u32) -> Result<SoundSnapshot, String> {
    let mut slot: Option<SoundSnapshot> = None;
    let ok = unsafe {
        kanso_sound_query_sync(
            sync_snapshot_trampoline,
            (&mut slot as *mut Option<SoundSnapshot>) as *mut c_void,
            timeout_ms,
        )
    };
    if ok != 0 {
        slot.ok_or_else(|| "PulseAudio returned an empty sound snapshot".to_string())
    } else {
        Err("Unable to connect to PipeWire / PulseAudio audio server".to_string())
    }
}

pub fn sync_set_default_sink(sink_name: &str) -> Result<(), String> {
    let c = CString::new(sink_name).map_err(|_| "Invalid sink name".to_string())?;
    let ok = unsafe { kanso_sound_sync_set_default_sink(c.as_ptr(), DEFAULT_SYNC_TIMEOUT_MS) };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!("Failed to set default output to '{sink_name}'"))
    }
}

pub fn sync_set_default_source(source_name: &str) -> Result<(), String> {
    let c = CString::new(source_name).map_err(|_| "Invalid source name".to_string())?;
    let ok = unsafe { kanso_sound_sync_set_default_source(c.as_ptr(), DEFAULT_SYNC_TIMEOUT_MS) };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!("Failed to set default input to '{source_name}'"))
    }
}

pub fn sync_set_sink_volume(index: u32, percent: u32) -> Result<(), String> {
    let pct = percent.min(BOOST_MAX_VOLUME_PERCENT);
    let ok = unsafe { kanso_sound_sync_set_sink_volume(index, pct, DEFAULT_SYNC_TIMEOUT_MS) };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!("Failed to set output #{index} volume to {pct}%"))
    }
}

pub fn sync_set_sink_mute(index: u32, muted: bool) -> Result<(), String> {
    let ok =
        unsafe { kanso_sound_sync_set_sink_mute(index, i32::from(muted), DEFAULT_SYNC_TIMEOUT_MS) };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!("Failed to update mute on output #{index}"))
    }
}

pub fn sync_set_sink_balance(index: u32, balance: f64) -> Result<(), String> {
    let b = balance.clamp(-1.0, 1.0);
    let ok = unsafe { kanso_sound_sync_set_sink_balance(index, b, DEFAULT_SYNC_TIMEOUT_MS) };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!("Failed to set balance on output #{index}"))
    }
}

pub fn sync_set_source_volume(index: u32, percent: u32) -> Result<(), String> {
    let pct = percent.min(BOOST_MAX_VOLUME_PERCENT);
    let ok = unsafe { kanso_sound_sync_set_source_volume(index, pct, DEFAULT_SYNC_TIMEOUT_MS) };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!("Failed to set input #{index} volume to {pct}%"))
    }
}

pub fn sync_set_source_mute(index: u32, muted: bool) -> Result<(), String> {
    let ok = unsafe {
        kanso_sound_sync_set_source_mute(index, i32::from(muted), DEFAULT_SYNC_TIMEOUT_MS)
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!("Failed to update mute on input #{index}"))
    }
}

pub fn sync_set_card_profile(card_index: u32, profile_name: &str) -> Result<(), String> {
    let c = CString::new(profile_name).map_err(|_| "Invalid profile name".to_string())?;
    let ok = unsafe {
        kanso_sound_sync_set_card_profile(card_index, c.as_ptr(), DEFAULT_SYNC_TIMEOUT_MS)
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!(
            "Failed to switch card #{card_index} to profile '{profile_name}'"
        ))
    }
}

pub fn sync_set_sink_port(index: u32, port_name: &str) -> Result<(), String> {
    let c = CString::new(port_name).map_err(|_| "Invalid sink port name".to_string())?;
    let ok = unsafe { kanso_sound_sync_set_sink_port(index, c.as_ptr(), DEFAULT_SYNC_TIMEOUT_MS) };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!(
            "Failed to switch output #{index} to port '{port_name}'"
        ))
    }
}

pub fn sync_set_source_port(index: u32, port_name: &str) -> Result<(), String> {
    let c = CString::new(port_name).map_err(|_| "Invalid source port name".to_string())?;
    let ok =
        unsafe { kanso_sound_sync_set_source_port(index, c.as_ptr(), DEFAULT_SYNC_TIMEOUT_MS) };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!(
            "Failed to switch input #{index} to port '{port_name}'"
        ))
    }
}

pub fn sync_move_sink_input(stream_index: u32, sink_index: u32) -> Result<(), String> {
    let ok = unsafe {
        kanso_sound_sync_move_sink_input(stream_index, sink_index, DEFAULT_SYNC_TIMEOUT_MS)
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!(
            "Failed to move stream #{stream_index} to output #{sink_index}"
        ))
    }
}

pub fn sync_set_card_port_latency(
    card_index: u32,
    port_name: &str,
    offset_usec: i64,
) -> Result<(), String> {
    let c = CString::new(port_name).map_err(|_| "Invalid card port name".to_string())?;
    let ok = unsafe {
        kanso_sound_sync_set_card_port_latency(
            card_index,
            c.as_ptr(),
            offset_usec,
            DEFAULT_SYNC_TIMEOUT_MS,
        )
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!(
            "Failed to set card #{card_index} port '{port_name}' latency offset to {offset_usec} usec"
        ))
    }
}

/* ── Headless Backend Trait & Mock Backend (Unit Testing) ─────────────────── */

pub trait SoundBackend {
    fn snapshot(&self) -> SoundSnapshot;
    fn set_default_sink(&mut self, sink_name: &str);
    fn set_default_source(&mut self, source_name: &str);
    fn set_sink_volume(&mut self, index: u32, percent: u32);
    fn set_sink_mute(&mut self, index: u32, muted: bool);
    fn set_sink_balance(&mut self, index: u32, balance: f64);
    fn set_source_volume(&mut self, index: u32, percent: u32);
    fn set_source_mute(&mut self, index: u32, muted: bool);
    fn move_sink_input(&mut self, stream_index: u32, sink_index: u32);
    fn set_card_profile(&mut self, card_index: u32, profile_name: &str);
    fn set_sink_port(&mut self, index: u32, port_name: &str);
    fn set_source_port(&mut self, index: u32, port_name: &str);
    fn set_card_port_latency(&mut self, card_index: u32, port_name: &str, offset_usec: i64);
}

#[derive(Debug, Clone)]
pub struct MockSoundBackend {
    snap: SoundSnapshot,
}

impl MockSoundBackend {
    pub fn new(snap: SoundSnapshot) -> Self {
        Self { snap }
    }
}

impl SoundBackend for MockSoundBackend {
    fn snapshot(&self) -> SoundSnapshot {
        self.snap.clone()
    }

    fn set_default_sink(&mut self, sink_name: &str) {
        if self.snap.sinks.iter().any(|s| s.name == sink_name) {
            self.snap.server.default_sink_name = sink_name.to_string();
        }
    }

    fn set_default_source(&mut self, source_name: &str) {
        if self.snap.sources.iter().any(|s| s.name == source_name) {
            self.snap.server.default_source_name = source_name.to_string();
        }
    }

    fn set_sink_volume(&mut self, index: u32, percent: u32) {
        if let Some(s) = self.snap.sinks.iter_mut().find(|s| s.index == index) {
            s.volume_percent = percent.min(BOOST_MAX_VOLUME_PERCENT);
        }
    }

    fn set_sink_mute(&mut self, index: u32, muted: bool) {
        if let Some(s) = self.snap.sinks.iter_mut().find(|s| s.index == index) {
            s.muted = muted;
        }
    }

    fn set_sink_balance(&mut self, index: u32, balance: f64) {
        if let Some(s) = self.snap.sinks.iter_mut().find(|s| s.index == index) {
            s.balance = balance.clamp(-1.0, 1.0);
        }
    }

    fn set_source_volume(&mut self, index: u32, percent: u32) {
        if let Some(s) = self.snap.sources.iter_mut().find(|s| s.index == index) {
            s.volume_percent = percent.min(BOOST_MAX_VOLUME_PERCENT);
        }
    }

    fn set_source_mute(&mut self, index: u32, muted: bool) {
        if let Some(s) = self.snap.sources.iter_mut().find(|s| s.index == index) {
            s.muted = muted;
        }
    }

    fn move_sink_input(&mut self, stream_index: u32, sink_index: u32) {
        if self.snap.sinks.iter().any(|s| s.index == sink_index) {
            if let Some(st) = self
                .snap
                .playback_streams
                .iter_mut()
                .find(|st| st.index == stream_index)
            {
                st.device_index = sink_index;
            }
        }
    }

    fn set_card_profile(&mut self, card_index: u32, profile_name: &str) {
        if let Some(card) = self.snap.cards.iter_mut().find(|c| c.index == card_index) {
            if card.profiles.iter().any(|p| p.name == profile_name) {
                card.active_profile = Some(profile_name.to_string());
            }
        }
    }

    fn set_sink_port(&mut self, index: u32, port_name: &str) {
        if let Some(sink) = self.snap.sinks.iter_mut().find(|s| s.index == index) {
            if sink.ports.iter().any(|p| p.name == port_name) {
                sink.active_port = Some(port_name.to_string());
            }
        }
    }

    fn set_source_port(&mut self, index: u32, port_name: &str) {
        if let Some(src) = self.snap.sources.iter_mut().find(|s| s.index == index) {
            if src.ports.iter().any(|p| p.name == port_name) {
                src.active_port = Some(port_name.to_string());
            }
        }
    }

    fn set_card_port_latency(&mut self, card_index: u32, port_name: &str, offset_usec: i64) {
        if let Some(card) = self.snap.cards.iter_mut().find(|c| c.index == card_index) {
            if let Some(port) = card.ports.iter_mut().find(|p| p.name == port_name) {
                port.latency_offset_usec = offset_usec;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn sample_sink(index: u32, name: &str, desc: &str, bus: &str, port: Option<&str>) -> AudioSink {
        AudioSink {
            index,
            card_index: Some(1),
            name: name.to_string(),
            description: desc.to_string(),
            active_port: port.map(str::to_string),
            monitor_source_name: Some(format!("{name}.monitor")),
            bus: bus.to_string(),
            form_factor: String::new(),
            icon_name: String::new(),
            sample_spec: "s32le 2ch 48000Hz".to_string(),
            kanso_managed: false,
            kanso_route_id: String::new(),
            kanso_parent_node: String::new(),
            kanso_parent_channels: String::new(),
            device_bus_id: extract_device_bus_id_from_node_name(name),
            device_serial: String::new(),
            profile_name: String::new(),
            volume_percent: 60,
            volume_db: -13.3,
            balance: 0.0,
            supports_balance: true,
            muted: false,
            state: DeviceState::Idle,
            channels: vec![
                AudioChannel {
                    position: 1,
                    label: "Front Left".into(),
                    volume_percent: 60,
                },
                AudioChannel {
                    position: 2,
                    label: "Front Right".into(),
                    volume_percent: 60,
                },
            ],
            ports: Vec::new(),
        }
    }

    #[test]
    fn unavailable_server_allows_live_client_retry() {
        // libpulse reads the process environment. Isolate the invalid socket
        // and a possible native assertion from all other tests.
        const PROBE: &str = "KANSO_TEST_DISCONNECTED_AUDIO";
        if std::env::var_os(PROBE).is_some() {
            let client = LiveSoundClient::new(|_| {});
            client.refresh();
            return;
        }
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sound::tests::unavailable_server_allows_live_client_retry",
            ])
            .env(PROBE, "1")
            .env("PULSE_SERVER", "unix:/dev/null/kanso-unavailable")
            .status()
            .unwrap();
        assert!(
            status.success(),
            "libpulse failed during connection cleanup"
        );
    }

    #[test]
    fn formats_db_balance_latency_and_sample_specs() {
        assert_eq!(format_db(-12.34, false), "-12.3 dB");
        assert_eq!(format_db(0.01, false), "0.0 dB");
        assert_eq!(format_db(5.26, false), "+5.3 dB");
        assert_eq!(format_db(f64::NEG_INFINITY, false), "-∞ dB");
        assert_eq!(format_db(-5.0, true), "Muted");

        assert_eq!(format_balance(0.0), "Center");
        assert_eq!(format_balance(-0.01), "Center");
        assert_eq!(format_balance(-0.5), "Left 50%");
        assert_eq!(format_balance(0.25), "Right 25%");
        assert_eq!(format_balance(-1.0), "Full Left");
        assert_eq!(format_balance(1.0), "Full Right");

        assert_eq!(format_latency_ms(0), "0 ms");
        assert_eq!(format_latency_ms(45_000), "+45 ms");
        assert_eq!(format_latency_ms(-120_000), "-120 ms");

        assert_eq!(
            format_sample_spec_pretty("s32le 4ch 48000Hz"),
            "4ch • 48 kHz • 32-bit"
        );
        assert_eq!(
            format_sample_spec_pretty("float32le 2ch 44100Hz"),
            "2ch • 44.1 kHz • 32-bit float"
        );
    }

    #[test]
    fn classifies_device_icons_and_bus_badges() {
        let hp = sample_sink(
            1,
            "alsa_output.usb-Generic.Headphones",
            "USB Headphones",
            "usb",
            Some("analog-output-headphones"),
        );
        assert_eq!(sink_device_icon(&hp), "audio-headphones-symbolic");
        assert_eq!(
            format_bus_badge(&hp.bus, &hp.name, hp.active_port.as_deref()),
            Some("USB")
        );

        let hdmi = sample_sink(
            2,
            "alsa_output.pci-0000_01_00.1.hdmi-stereo",
            "NVIDIA HDMI",
            "pci",
            Some("hdmi-output-0"),
        );
        assert_eq!(sink_device_icon(&hdmi), "video-display-symbolic");
        assert_eq!(
            format_bus_badge(&hdmi.bus, &hdmi.name, hdmi.active_port.as_deref()),
            Some("HDMI / DP")
        );

        let bt = sample_sink(
            3,
            "bluez_output.AA_BB_CC.a2dp-sink",
            "Sony WH-1000XM5",
            "bluetooth",
            None,
        );
        assert_eq!(sink_device_icon(&bt), "bluetooth-active-symbolic");
        assert_eq!(
            format_bus_badge(&bt.bus, &bt.name, bt.active_port.as_deref()),
            Some("Bluetooth")
        );

        assert_eq!(output_volume_icon(0, false), "audio-volume-muted-symbolic");
        assert_eq!(output_volume_icon(80, true), "audio-volume-muted-symbolic");
        assert_eq!(output_volume_icon(20, false), "audio-volume-low-symbolic");
        assert_eq!(
            output_volume_icon(55, false),
            "audio-volume-medium-symbolic"
        );
        assert_eq!(output_volume_icon(95, false), "audio-volume-high-symbolic");
        assert_eq!(
            input_volume_icon(false),
            "microphone-sensitivity-high-symbolic"
        );
        assert_eq!(
            input_volume_icon(true),
            "microphone-sensitivity-muted-symbolic"
        );
    }

    #[test]
    fn persists_sound_preferences_and_syncs_gtk_ini_preserving_existing_keys() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());

        write_atomic(
            &paths.gtk3_settings_ini(),
            "[Settings]\ngtk-theme-name=adw-gtk3-dark\ngtk-font-name=Google Sans 10\n",
        )
        .unwrap();

        let prefs = SoundPreferences {
            over_amplification: true,
            show_monitor_sources: true,
            event_sounds_enabled: false,
            input_feedback_sounds: true,
        };

        let dry = apply_sound_preferences(&paths, &prefs, true).unwrap();
        assert!(!dry.is_empty());
        assert!(!paths.sound_ini().exists());

        apply_sound_preferences(&paths, &prefs, false).unwrap();
        assert!(paths.sound_ini().exists());

        let reloaded = load_sound_preferences(&paths);
        assert_eq!(reloaded, prefs);
        assert_eq!(reloaded.max_volume_percent(), BOOST_MAX_VOLUME_PERCENT);

        let gtk3 = fs::read_to_string(paths.gtk3_settings_ini()).unwrap();
        assert!(gtk3.contains("gtk-theme-name=adw-gtk3-dark"));
        assert!(gtk3.contains("gtk-enable-event-sounds=0"));
        assert!(gtk3.contains("gtk-enable-input-feedback-sounds=1"));
    }

    #[test]
    fn mock_backend_routes_streams_switches_devices_and_resolves_queries() {
        let s1 = sample_sink(10, "alsa_output.studio", "Studio 26c", "usb", None);
        let s2 = sample_sink(20, "alsa_output.headphones", "Headphones", "usb", None);
        let snap = SoundSnapshot {
            connected: true,
            server: AudioServerInfo {
                server_name: "PulseAudio (on PipeWire)".into(),
                server_version: "15.0.0".into(),
                default_sink_name: "alsa_output.studio".into(),
                default_source_name: String::new(),
                default_sample_spec: "float32le 2ch 48000Hz".into(),
            },
            sinks: vec![s1, s2],
            sources: Vec::new(),
            cards: vec![AudioCard {
                index: 5,
                name: "alsa_card.studio".into(),
                description: "Studio 26c".into(),
                driver: "alsa".into(),
                bus: "usb".into(),
                icon_name: String::new(),
                active_profile: Some("analog-surround-40".into()),
                device_bus_id: "usb-PreSonus_Studio_26c_0132BE51-00".into(),
                device_serial: "PreSonus_Studio_26c_0132BE51".into(),
                alsa_components: "USB194f:010a".into(),
                is_bluetooth: false,
                has_pro_audio: true,
                profiles: vec![
                    AudioCardProfile {
                        name: "analog-surround-40".into(),
                        description: "Analog Surround 4.0".into(),
                        n_sinks: 1,
                        n_sources: 1,
                        priority: 100,
                        available: true,
                    },
                    AudioCardProfile {
                        name: "pro-audio".into(),
                        description: "Pro Audio".into(),
                        n_sinks: 4,
                        n_sources: 2,
                        priority: 1,
                        available: true,
                    },
                ],
                ports: Vec::new(),
            }],
            playback_streams: vec![AudioStream {
                index: 101,
                device_index: 10,
                name: "Firefox".into(),
                media_name: Some("Music".into()),
                icon_name: "firefox".into(),
                binary: Some("firefox".into()),
                media_role: None,
                sample_spec: "float32le 2ch 48000Hz".into(),
                volume_percent: 80,
                muted: false,
                corked: false,
                has_volume: true,
                volume_writable: true,
            }],
            recording_streams: Vec::new(),
        };

        assert_eq!(resolve_sink_by_query(&snap, "20").unwrap().index, 20);
        assert_eq!(
            resolve_sink_by_query(&snap, "headphones").unwrap().index,
            20
        );

        let mut backend = MockSoundBackend::new(snap);
        backend.set_default_sink("alsa_output.headphones");
        backend.set_sink_volume(20, 135);
        backend.set_sink_balance(20, -0.3);
        backend.move_sink_input(101, 20);
        backend.set_card_profile(5, "pro-audio");

        let updated = backend.snapshot();
        assert_eq!(updated.server.default_sink_name, "alsa_output.headphones");
        assert_eq!(updated.default_sink().unwrap().volume_percent, 135);
        assert!((updated.default_sink().unwrap().balance - (-0.3)).abs() < 1e-6);
        assert_eq!(updated.playback_streams[0].device_index, 20);
        assert_eq!(
            updated.cards[0].active_profile.as_deref(),
            Some("pro-audio")
        );
    }
}
