use crate::fs_util::write_atomic;
use crate::paths::KansoPaths;
use crate::sound::{AudioCard, AudioSink, AudioSource, SoundSnapshot};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub const AUDIO_ROUTING_SCHEMA_VERSION: u32 = 1;
pub const RNNOISE_LADSPA_PATH: &str = "/usr/lib/ladspa/librnnoise_ladspa.so";
pub const DEFAULT_ROUTER_CMD_TIMEOUT_MS: u64 = 4000;
pub const TEST_CHIME_CMD_TIMEOUT_MS: u64 = 5500;

/* ── Locked Shared Contract Schema (~/.config/kanso/audio-routing.json) ──── */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioRoutingConfig {
    pub version: u32,
    pub policy: AudioPolicyConfig,
    pub device_quirks: Vec<DeviceQuirk>,
    pub output_splits: Vec<OutputSplit>,
    pub input_splits: Vec<InputSplit>,
    pub mirrors: Vec<OutputMirror>,
    pub voice_processing: VoiceProcessingConfig,
    pub virtual_channels: Vec<VirtualChannel>,
}

impl Default for AudioRoutingConfig {
    fn default() -> Self {
        Self {
            version: AUDIO_ROUTING_SCHEMA_VERSION,
            policy: AudioPolicyConfig::default(),
            device_quirks: Vec::new(),
            output_splits: Vec::new(),
            input_splits: Vec::new(),
            mirrors: Vec::new(),
            voice_processing: VoiceProcessingConfig::default(),
            virtual_channels: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioPolicyConfig {
    pub block_webrtc_agc: bool,
    pub bluetooth_autoswitch_hfp: bool,
    pub bluetooth_ldac_quality: String,
    pub bluetooth_disable_le_audio: bool,
    pub latency_preset: String,
    pub hide_split_parent_nodes: bool,
}

impl Default for AudioPolicyConfig {
    fn default() -> Self {
        Self {
            block_webrtc_agc: true,
            bluetooth_autoswitch_hfp: false,
            bluetooth_ldac_quality: "auto".to_string(),
            bluetooth_disable_le_audio: false,
            latency_preset: "dynamic".to_string(),
            hide_split_parent_nodes: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DeviceQuirk {
    pub match_id: String,
    pub description: String,
    pub force_profile: String,
    pub soft_mixer: bool,
    pub ignore_db: bool,
    pub headroom: u32,
    pub disable_batch: bool,
    pub hidden: bool,
    pub priority_session: i32,
}

impl DeviceQuirk {
    pub fn is_default_noop(&self) -> bool {
        self.force_profile.trim().is_empty()
            && !self.soft_mixer
            && !self.ignore_db
            && self.headroom == 0
            && !self.disable_batch
            && !self.hidden
            && self.priority_session == 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputSplit {
    pub id: String,
    pub enabled: bool,
    pub device_match: String,
    pub device_label: String,
    pub profile_mode: String,
    pub hide_parent: bool,
    pub pairs: Vec<OutputSplitPair>,
}

impl Default for OutputSplit {
    fn default() -> Self {
        Self {
            id: String::new(),
            enabled: true,
            device_match: String::new(),
            device_label: String::new(),
            profile_mode: "pro-audio".to_string(),
            hide_parent: true,
            pairs: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputSplitPair {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub channels: Vec<u32>,
}

impl Default for OutputSplitPair {
    fn default() -> Self {
        Self {
            id: "main".to_string(),
            name: "Stereo Output".to_string(),
            icon: "audio-speakers-symbolic".to_string(),
            channels: vec![0, 1],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputSplit {
    pub id: String,
    pub enabled: bool,
    pub device_match: String,
    pub device_label: String,
    pub name: String,
    pub mode: String,
    pub channels: Vec<u32>,
}

impl Default for InputSplit {
    fn default() -> Self {
        Self {
            id: String::new(),
            enabled: true,
            device_match: String::new(),
            device_label: String::new(),
            name: "Mono Microphone".to_string(),
            mode: "mono".to_string(),
            channels: vec![0],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputMirror {
    pub id: String,
    pub enabled: bool,
    pub name: String,
    pub targets: Vec<String>,
    pub latency_compensate: bool,
}

impl Default for OutputMirror {
    fn default() -> Self {
        Self {
            id: String::new(),
            enabled: true,
            name: "Simultaneous Output".to_string(),
            targets: Vec::new(),
            latency_compensate: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceProcessingConfig {
    pub enabled: bool,
    pub target_source: String,
    pub echo_cancel: bool,
    pub noise_suppression: bool,
    pub vad_threshold: u32,
}

impl Default for VoiceProcessingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            target_source: String::new(),
            echo_cancel: false,
            noise_suppression: true,
            vad_threshold: 50,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VirtualChannel {
    pub id: String,
    pub enabled: bool,
    pub name: String,
    pub role: String,
    pub target_sink: String,
}

impl Default for VirtualChannel {
    fn default() -> Self {
        Self {
            id: String::new(),
            enabled: true,
            name: "Virtual Channel".to_string(),
            role: "custom".to_string(),
            target_sink: String::new(),
        }
    }
}

/* ── Router Status & Diagnostics Models ──────────────────────────────────── */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RouterHardwareNode {
    pub id: Option<u32>,
    #[serde(alias = "node_name")]
    pub name: String,
    pub description: String,
    pub media_class: String,
    pub channels: u32,
    #[serde(alias = "device_bus_id")]
    pub device_match: String,
    pub positions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RouterRouteStatus {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub node_name: String,
    pub target_node: String,
    pub state: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RouterStatus {
    pub daemon_running: bool,
    pub config_path: String,
    pub hardware_nodes: Vec<RouterHardwareNode>,
    pub routes: Vec<RouterRouteStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DiagnosticCheck {
    pub name: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AudioDiagnostics {
    pub source: String,
    pub pipewire_active: bool,
    pub wireplumber_active: bool,
    pub router_binary_found: bool,
    pub router_daemon_running: bool,
    pub rtkit_active: bool,
    pub realtime_group: bool,
    pub rnnoise_ladspa_available: bool,
    pub latency_preset: String,
    pub active_quantum: String,
    pub unsplit_interfaces: Vec<String>,
    pub checks: Vec<DiagnosticCheck>,
    pub warnings: Vec<String>,
}

/* ── Strongly-Typed Policy & Mode Helpers ────────────────────────────────── */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonoMicMode {
    Off,
    Ch1,
    Ch2,
    Both,
}

impl MonoMicMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off (Default)",
            Self::Ch1 => "Channel 1 → Mono",
            Self::Ch2 => "Channel 2 → Mono",
            Self::Both => "Split Both (Ch 1 & Ch 2)",
        }
    }

    pub const ALL: [Self; 4] = [Self::Off, Self::Ch1, Self::Ch2, Self::Both];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LdacQuality {
    Auto,
    Hq,
    Sq,
    Mq,
}

impl LdacQuality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Hq => "hq",
            Self::Sq => "sq",
            Self::Mq => "mq",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (Adaptive)",
            Self::Hq => "High Quality (990 kbps)",
            Self::Sq => "Standard (660 kbps)",
            Self::Mq => "Mobile (330 kbps)",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "hq" | "high" | "990" => Self::Hq,
            "sq" | "standard" | "660" => Self::Sq,
            "mq" | "mobile" | "330" => Self::Mq,
            _ => Self::Auto,
        }
    }

    pub const ALL: [Self; 4] = [Self::Auto, Self::Hq, Self::Sq, Self::Mq];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LatencyPreset {
    Dynamic,
    Balanced,
    LowLatency,
    ProAudio,
}

impl LatencyPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dynamic => "dynamic",
            Self::Balanced => "balanced",
            Self::LowLatency => "low",
            Self::ProAudio => "pro",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Dynamic => "Dynamic (Default)",
            Self::Balanced => "Balanced (512)",
            Self::LowLatency => "Low-Latency (256)",
            Self::ProAudio => "Pro Audio (128)",
        }
    }

    pub fn quantum_hint(self) -> u32 {
        match self {
            Self::Dynamic => 0,
            Self::Balanced => 512,
            Self::LowLatency => 256,
            Self::ProAudio => 128,
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "balanced" | "512" => Self::Balanced,
            "low-latency" | "low_latency" | "low" | "256" => Self::LowLatency,
            "pro-audio" | "pro_audio" | "pro" | "128" => Self::ProAudio,
            _ => Self::Dynamic,
        }
    }

    pub const ALL: [Self; 4] = [
        Self::Dynamic,
        Self::Balanced,
        Self::LowLatency,
        Self::ProAudio,
    ];
}

/* ── Deterministic ID & Node Name Helpers ────────────────────────────────── */

/// Produces a lowercase kebab-case route identifier safe for JSON config keys.
pub fn sanitize_id(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !out.is_empty() && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "route".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Produces a lowercase underscore token safe for PipeWire `node.name` identifiers.
pub fn sanitize_node_token(raw: &str) -> String {
    let mut out = String::new();
    let mut last_us = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_us = false;
        } else if !out.is_empty() && !last_us {
            out.push('_');
            last_us = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "default".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn split_pair_node_name(split_id: &str, pair_id: &str) -> String {
    format!(
        "kanso_split_{}_{}",
        sanitize_node_token(split_id),
        sanitize_node_token(pair_id)
    )
}

pub fn input_split_node_name(split_id: &str) -> String {
    format!("kanso_mic_{}", sanitize_node_token(split_id))
}

pub fn mirror_node_name(mirror_id: &str) -> String {
    format!("kanso_mirror_{}", sanitize_node_token(mirror_id))
}

pub fn virtual_channel_node_name(channel_id: &str) -> String {
    format!("kanso_vchan_{}", sanitize_node_token(channel_id))
}

pub fn unique_id(base: &str, existing: &[String]) -> String {
    let root = sanitize_id(base);
    if !existing.iter().any(|e| e == &root) {
        return root;
    }
    for n in 2..=999 {
        let candidate = format!("{root}-{n}");
        if !existing.iter().any(|e| e == &candidate) {
            return candidate;
        }
    }
    format!("{root}-extra")
}

/// Strips verbose PipeWire/ALSA profile suffixes from a device description for cleaner split names.
pub fn clean_device_label(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    let suffixes = [
        " Analog Surround 7.1",
        " Analog Surround 5.1",
        " Analog Surround 4.1",
        " Analog Surround 4.0",
        " Analog Stereo",
        " Digital Stereo (IEC958)",
        " Digital Stereo (HDMI)",
        " Pro Audio",
        " Pro",
        " Multichannel",
        " Output",
        " Input",
    ];
    for suf in suffixes {
        if s.len() > suf.len() && s.ends_with(suf) {
            s.truncate(s.len() - suf.len());
            s = s.trim_end().to_string();
        }
    }
    if s.is_empty() {
        raw.trim().to_string()
    } else {
        s
    }
}

/// Matches a config `device_match` / `match_id` token against live hardware identifiers.
pub fn device_id_matches(
    pattern: &str,
    device_bus_id: &str,
    node_or_card_name: &str,
    device_serial: &str,
) -> bool {
    let pat = pattern.trim();
    if pat.is_empty() {
        return false;
    }
    if !device_bus_id.is_empty() && (device_bus_id == pat || device_bus_id.contains(pat)) {
        return true;
    }
    if !node_or_card_name.is_empty()
        && (node_or_card_name == pat || node_or_card_name.contains(pat))
    {
        return true;
    }
    if !device_serial.is_empty() && device_serial == pat {
        return true;
    }
    false
}

/// Best stable `device_match` string for a sink.
pub fn stable_sink_device_match(sink: &AudioSink) -> String {
    if !sink.device_bus_id.trim().is_empty() {
        sink.device_bus_id.trim().to_string()
    } else if !sink.device_serial.trim().is_empty() {
        sink.device_serial.trim().to_string()
    } else {
        sink.name.trim().to_string()
    }
}

/// Best stable `device_match` string for a source.
pub fn stable_source_device_match(source: &AudioSource) -> String {
    if !source.device_bus_id.trim().is_empty() {
        source.device_bus_id.trim().to_string()
    } else if !source.device_serial.trim().is_empty() {
        source.device_serial.trim().to_string()
    } else {
        source.name.trim().to_string()
    }
}

/// Best stable `match_id` string for an audio card.
pub fn stable_card_match_id(card: &AudioCard) -> String {
    if !card.device_bus_id.trim().is_empty() {
        card.device_bus_id.trim().to_string()
    } else {
        card.name.trim().to_string()
    }
}

/* ── Atomic Persistence (~/.config/kanso/audio-routing.json) ─────────────── */

pub fn load_audio_routing_config(paths: &KansoPaths) -> AudioRoutingConfig {
    let path = paths.audio_routing_json();
    let Ok(raw) = fs::read_to_string(&path) else {
        return AudioRoutingConfig::default();
    };
    let mut cfg: AudioRoutingConfig = serde_json::from_str(&raw).unwrap_or_default();
    if cfg.version == 0 {
        cfg.version = AUDIO_ROUTING_SCHEMA_VERSION;
    }
    cfg.voice_processing.vad_threshold = cfg.voice_processing.vad_threshold.min(95);
    cfg
}

pub fn save_audio_routing_config(
    paths: &KansoPaths,
    cfg: &AudioRoutingConfig,
) -> Result<PathBuf, String> {
    let mut normalized = cfg.clone();
    if normalized.version == 0 {
        normalized.version = AUDIO_ROUTING_SCHEMA_VERSION;
    }
    normalized.voice_processing.vad_threshold = normalized.voice_processing.vad_threshold.min(95);
    normalized.policy.latency_preset = LatencyPreset::parse(&normalized.policy.latency_preset)
        .as_str()
        .to_string();
    normalized.policy.bluetooth_ldac_quality =
        LdacQuality::parse(&normalized.policy.bluetooth_ldac_quality)
            .as_str()
            .to_string();
    for sp in &mut normalized.output_splits {
        if sp.profile_mode != "pro-audio" && sp.profile_mode != "current" {
            sp.profile_mode = if sp.profile_mode == "keep" {
                "current".to_string()
            } else {
                "pro-audio".to_string()
            };
        }
    }
    for vch in &mut normalized.virtual_channels {
        vch.role = match vch.role.trim().to_ascii_lowercase().as_str() {
            "game" => "game",
            "chat" | "voice" => "chat",
            "media" => "media",
            "stream" => "stream",
            _ => "custom",
        }
        .to_string();
    }
    normalized.device_quirks.retain(|q| !q.is_default_noop());

    let path = paths.audio_routing_json();
    let mut body = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("serialize audio-routing.json: {e}"))?;
    body.push('\n');
    write_atomic(&path, &body).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(path)
}

/* ── Smart Builders & Detection Helpers ──────────────────────────────────── */

/// Auto-generates intuitive stereo output pairs for a multi-channel audio interface.
pub fn build_default_stereo_pairs(
    device_match: &str,
    device_label: &str,
    channel_count: usize,
) -> OutputSplit {
    let clean = clean_device_label(device_label);
    let label = if clean.is_empty() {
        "Audio Interface".to_string()
    } else {
        clean
    };
    let pair_count = (channel_count / 2).clamp(1, 16);
    let mut pairs = Vec::with_capacity(pair_count);

    for p in 0..pair_count {
        let left = (p * 2) as u32;
        let right = left + 1;
        let (id, name, icon) = match p {
            0 => (
                "main".to_string(),
                format!("{label} Main Out (1-2)"),
                "audio-speakers-symbolic".to_string(),
            ),
            1 => (
                "line".to_string(),
                format!("{label} Line Out (3-4)"),
                "audio-speakers-symbolic".to_string(),
            ),
            _ => (
                format!("out-{}-{}", left + 1, right + 1),
                format!("{label} Line Out ({}-{})", left + 1, right + 1),
                "audio-speakers-symbolic".to_string(),
            ),
        };
        pairs.push(OutputSplitPair {
            id,
            name,
            icon,
            channels: vec![left, right],
        });
    }

    OutputSplit {
        id: format!("{}-out", sanitize_id(&label)),
        enabled: true,
        device_match: device_match.trim().to_string(),
        device_label: label,
        profile_mode: "pro-audio".to_string(),
        hide_parent: true,
        pairs,
    }
}

/// Inspects the current mono mic extraction mode for a given hardware input device.
pub fn get_mono_mic_mode(config: &AudioRoutingConfig, device_match: &str) -> MonoMicMode {
    let mut has_ch1 = false;
    let mut has_ch2 = false;
    for sp in &config.input_splits {
        if !sp.enabled || sp.mode != "mono" {
            continue;
        }
        if sp.device_match == device_match
            || device_id_matches(&sp.device_match, device_match, "", "")
        {
            if sp.channels.first().copied() == Some(0) {
                has_ch1 = true;
            } else if sp.channels.first().copied() == Some(1) {
                has_ch2 = true;
            }
        }
    }
    match (has_ch1, has_ch2) {
        (true, true) => MonoMicMode::Both,
        (true, false) => MonoMicMode::Ch1,
        (false, true) => MonoMicMode::Ch2,
        (false, false) => MonoMicMode::Off,
    }
}

/// Cleanly sets `Off | Ch1 | Ch2 | Both` mono mic extraction splits for a hardware device.
pub fn set_mono_mic_mode(
    config: &mut AudioRoutingConfig,
    device_match: &str,
    device_label: &str,
    mode: MonoMicMode,
) {
    let clean = clean_device_label(device_label);
    let label = if clean.is_empty() {
        "Microphone".to_string()
    } else {
        clean
    };
    let slug = sanitize_id(&label);

    config.input_splits.retain(|sp| {
        !(sp.mode == "mono"
            && (sp.device_match == device_match
                || device_id_matches(&sp.device_match, device_match, "", "")))
    });

    match mode {
        MonoMicMode::Off => {}
        MonoMicMode::Ch1 => {
            config.input_splits.push(InputSplit {
                id: format!("{slug}-mic1"),
                enabled: true,
                device_match: device_match.trim().to_string(),
                device_label: label.clone(),
                name: format!("{label} Mic 1 (Mono)"),
                mode: "mono".to_string(),
                channels: vec![0],
            });
        }
        MonoMicMode::Ch2 => {
            config.input_splits.push(InputSplit {
                id: format!("{slug}-mic2"),
                enabled: true,
                device_match: device_match.trim().to_string(),
                device_label: label.clone(),
                name: format!("{label} Mic 2 (Mono)"),
                mode: "mono".to_string(),
                channels: vec![1],
            });
        }
        MonoMicMode::Both => {
            config.input_splits.push(InputSplit {
                id: format!("{slug}-mic1"),
                enabled: true,
                device_match: device_match.trim().to_string(),
                device_label: label.clone(),
                name: format!("{label} Mic 1 (Mono)"),
                mode: "mono".to_string(),
                channels: vec![0],
            });
            config.input_splits.push(InputSplit {
                id: format!("{slug}-mic2"),
                enabled: true,
                device_match: device_match.trim().to_string(),
                device_label: label.clone(),
                name: format!("{label} Mic 2 (Mono)"),
                mode: "mono".to_string(),
                channels: vec![1],
            });
        }
    }
}

/// Detects hardware sinks with `>= 4` channels that are not yet split into stereo pairs.
pub fn detect_unsplit_multichannel_sinks<'a>(
    snapshot: &'a SoundSnapshot,
    config: &AudioRoutingConfig,
) -> Vec<&'a AudioSink> {
    snapshot
        .sinks
        .iter()
        .filter(|sink| {
            if sink.channels.len() < 4 || sink.kanso_managed {
                return false;
            }
            if sink.name.contains("HiFi__") {
                return false;
            }
            let covered = config.output_splits.iter().any(|sp| {
                sp.enabled
                    && device_id_matches(
                        &sp.device_match,
                        &sink.device_bus_id,
                        &sink.name,
                        &sink.device_serial,
                    )
            });
            !covered
        })
        .collect()
}

/// Returns true if `sink` is a raw hardware parent node covered by an active split with `hide_parent`.
pub fn is_collapsed_split_parent(sink: &AudioSink, config: &AudioRoutingConfig) -> bool {
    if sink.kanso_managed || !config.policy.hide_split_parent_nodes {
        return false;
    }
    config.output_splits.iter().any(|sp| {
        sp.enabled
            && sp.hide_parent
            && device_id_matches(
                &sp.device_match,
                &sink.device_bus_id,
                &sink.name,
                &sink.device_serial,
            )
    })
}

/// Finds the `OutputSplit` & `OutputSplitPair` owning a managed sink, if any.
pub fn find_split_for_sink<'a>(
    sink: &AudioSink,
    config: &'a AudioRoutingConfig,
) -> Option<(&'a OutputSplit, &'a OutputSplitPair)> {
    for sp in &config.output_splits {
        for pair in &sp.pairs {
            let expected = split_pair_node_name(&sp.id, &pair.id);
            if sink.name == expected
                || (!sink.kanso_route_id.is_empty()
                    && (sink.kanso_route_id == format!("{}:{}", sp.id, pair.id)
                        || sink.kanso_route_id == expected
                        || sink.kanso_route_id == sp.id))
            {
                return Some((sp, pair));
            }
        }
    }
    None
}

/// Formats a compact badge label such as `"Ch 1–2"` for a managed split sink.
pub fn split_channel_badge(sink: &AudioSink, config: &AudioRoutingConfig) -> Option<String> {
    if !sink.kanso_managed {
        return None;
    }
    if let Some((_, pair)) = find_split_for_sink(sink, config) {
        if pair.channels.len() == 2 {
            return Some(format!(
                "Ch {}–{}",
                pair.channels[0] + 1,
                pair.channels[1] + 1
            ));
        } else if !pair.channels.is_empty() {
            let list: Vec<String> = pair.channels.iter().map(|c| (c + 1).to_string()).collect();
            return Some(format!("Ch {}", list.join(",")));
        }
    }
    if !sink.kanso_parent_channels.trim().is_empty() {
        let raw = sink.kanso_parent_channels.trim();
        if raw.starts_with("Ch ") {
            return Some(raw.to_string());
        }
        return Some(format!("Ch {raw}"));
    }
    if sink.name.starts_with("kanso_mirror_") {
        return Some("Mirror".to_string());
    }
    if sink.name.starts_with("kanso_vchan_") {
        return Some("Mixer".to_string());
    }
    None
}

/// Gets or creates a mutable quirk entry for a hardware device match ID.
pub fn upsert_device_quirk<'a>(
    config: &'a mut AudioRoutingConfig,
    match_id: &str,
    description: &str,
) -> &'a mut DeviceQuirk {
    if let Some(pos) = config
        .device_quirks
        .iter()
        .position(|q| q.match_id == match_id)
    {
        return &mut config.device_quirks[pos];
    }
    config.device_quirks.push(DeviceQuirk {
        match_id: match_id.to_string(),
        description: description.to_string(),
        ..DeviceQuirk::default()
    });
    config.device_quirks.last_mut().expect("just pushed quirk")
}

pub fn find_device_quirk<'a>(
    config: &'a AudioRoutingConfig,
    match_id: &str,
) -> Option<&'a DeviceQuirk> {
    config.device_quirks.iter().find(|q| q.match_id == match_id)
}

/* ── External Binary & Router Command Runners (Non-Fatal, Timed) ─────────── */

fn command_in_path(binary: &str) -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join(binary);
        candidate.is_file()
    })
}

pub fn router_binary_available() -> bool {
    command_in_path("kanso-audio-router")
}

pub fn detect_patchbay_tool() -> Option<&'static str> {
    if command_in_path("helvum") {
        Some("helvum")
    } else if command_in_path("qpwgraph") {
        Some("qpwgraph")
    } else {
        None
    }
}

pub fn rnnoise_ladspa_available() -> bool {
    Path::new(RNNOISE_LADSPA_PATH).is_file()
}

struct CmdResult {
    success: bool,
    stdout: String,
    stderr: String,
}

fn run_command_with_timeout(
    program: &str,
    args: &[&str],
    timeout_ms: u64,
) -> Result<CmdResult, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let out = child
                    .wait_with_output()
                    .map_err(|e| format!("{program} output: {e}"))?;
                return Ok(CmdResult {
                    success: out.status.success(),
                    stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                    stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
                });
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{program} timed out after {timeout_ms} ms"));
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program} wait failed: {e}"));
            }
        }
    }
}

pub fn query_router_status() -> RouterStatus {
    match run_command_with_timeout(
        "kanso-audio-router",
        &["status", "--json"],
        DEFAULT_ROUTER_CMD_TIMEOUT_MS,
    ) {
        Ok(res) if res.success => match serde_json::from_str::<RouterStatus>(&res.stdout) {
            Ok(st) => st,
            Err(e) => RouterStatus {
                daemon_running: false,
                error: Some(format!("Invalid router status JSON: {e}")),
                ..RouterStatus::default()
            },
        },
        Ok(res) => RouterStatus {
            daemon_running: false,
            error: Some(if res.stderr.trim().is_empty() {
                "kanso-audio-router returned non-zero status".to_string()
            } else {
                res.stderr.trim().to_string()
            }),
            ..RouterStatus::default()
        },
        Err(err) => RouterStatus {
            daemon_running: false,
            error: Some(err),
            ..RouterStatus::default()
        },
    }
}

pub fn reload_router() -> Result<String, String> {
    let res = run_command_with_timeout(
        "kanso-audio-router",
        &["reload"],
        DEFAULT_ROUTER_CMD_TIMEOUT_MS,
    )?;
    if res.success {
        let msg = res.stdout.trim();
        Ok(if msg.is_empty() {
            "Audio routing reloaded".to_string()
        } else {
            msg.to_string()
        })
    } else {
        Err(if res.stderr.trim().is_empty() {
            "kanso-audio-router reload failed".to_string()
        } else {
            res.stderr.trim().to_string()
        })
    }
}

pub fn apply_router_policy() -> Result<String, String> {
    let res = run_command_with_timeout(
        "kanso-audio-router",
        &["apply-policy"],
        DEFAULT_ROUTER_CMD_TIMEOUT_MS,
    )?;
    if res.success {
        let msg = res.stdout.trim();
        Ok(if msg.is_empty() {
            "Audio policy applied".to_string()
        } else {
            msg.to_string()
        })
    } else {
        Err(if res.stderr.trim().is_empty() {
            "kanso-audio-router apply-policy failed".to_string()
        } else {
            res.stderr.trim().to_string()
        })
    }
}

pub fn test_hardware_channels(node: &str, channels: &[u32], side: &str) -> Result<String, String> {
    let ch_arg: String = channels
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let side_norm = match side.trim().to_ascii_lowercase().as_str() {
        "left" => "left",
        "right" => "right",
        _ => "both",
    };
    let res = run_command_with_timeout(
        "kanso-audio-router",
        &[
            "test-channels",
            "--node",
            node,
            "--channels",
            &ch_arg,
            "--side",
            side_norm,
        ],
        TEST_CHIME_CMD_TIMEOUT_MS,
    )?;
    if res.success {
        Ok(format!(
            "Played {side_norm} channel chime on {node} (ch {ch_arg})"
        ))
    } else {
        Err(if res.stderr.trim().is_empty() {
            "Hardware channel test failed".to_string()
        } else {
            res.stderr.trim().to_string()
        })
    }
}

pub fn reset_wireplumber_state() -> Result<String, String> {
    if router_binary_available() {
        let res = run_command_with_timeout(
            "kanso-audio-router",
            &["reset-wp-state"],
            DEFAULT_ROUTER_CMD_TIMEOUT_MS,
        )?;
        if res.success {
            return Ok("Cleared WirePlumber saved state and reloaded wireplumber".to_string());
        }
        return Err(if res.stderr.trim().is_empty() {
            "kanso-audio-router reset-wp-state failed".to_string()
        } else {
            res.stderr.trim().to_string()
        });
    }

    // Native safe fallback if router binary isn't installed yet
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_string())?;
    let wp_state = home.join(".local").join("state").join("wireplumber");
    if wp_state.is_dir() {
        fs::remove_dir_all(&wp_state).map_err(|e| format!("remove {}: {e}", wp_state.display()))?;
    }
    let restart = run_command_with_timeout(
        "systemctl",
        &["--user", "restart", "--no-block", "wireplumber.service"],
        DEFAULT_ROUTER_CMD_TIMEOUT_MS,
    )?;
    if restart.success {
        Ok("Cleared WirePlumber saved state and restarted wireplumber.service".to_string())
    } else {
        Err(format!(
            "Removed state directory, but failed to restart wireplumber: {}",
            restart.stderr.trim()
        ))
    }
}

fn systemctl_is_active(user: bool, unit: &str) -> bool {
    let args: Vec<&str> = if user {
        vec!["--user", "is-active", "--quiet", unit]
    } else {
        vec!["is-active", "--quiet", unit]
    };
    run_command_with_timeout("systemctl", &args, 1500)
        .map(|r| r.success)
        .unwrap_or(false)
}

fn user_in_realtime_group() -> bool {
    run_command_with_timeout("id", &["-Gn"], 1500)
        .map(|r| {
            r.success
                && r.stdout
                    .split_whitespace()
                    .any(|g| g == "realtime" || g == "audio")
        })
        .unwrap_or(false)
}

fn query_live_quantum() -> String {
    if let Ok(res) = run_command_with_timeout(
        "pw-metadata",
        &["-n", "settings", "0", "clock.force-quantum"],
        1500,
    ) {
        if res.success {
            for line in res.stdout.lines() {
                if let Some(idx) = line.find("value:'") {
                    let rest = &line[idx + 7..];
                    if let Some(end) = rest.find('\'') {
                        let val = rest[..end].trim();
                        if !val.is_empty() && val != "0" {
                            return format!("{val} samples (forced)");
                        }
                    }
                }
            }
        }
    }
    "Dynamic (auto)".to_string()
}

/// Runs full audio stack diagnostics via `kanso-audio-router diagnose --json` with a
/// comprehensive native fallback when the router binary is unavailable.
pub fn run_audio_diagnostics(
    paths: &KansoPaths,
    snapshot: Option<&SoundSnapshot>,
) -> AudioDiagnostics {
    let cfg = load_audio_routing_config(paths);
    let binary_found = router_binary_available();

    if binary_found {
        if let Ok(res) = run_command_with_timeout(
            "kanso-audio-router",
            &["diagnose", "--json"],
            DEFAULT_ROUTER_CMD_TIMEOUT_MS,
        ) {
            if res.success {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&res.stdout) {
                    if let Some(parsed) = parse_router_diagnostics_json(&val, &cfg, snapshot) {
                        return parsed;
                    }
                }
            }
        }
    }

    build_fallback_diagnostics(&cfg, snapshot, binary_found)
}

fn parse_router_diagnostics_json(
    val: &serde_json::Value,
    cfg: &AudioRoutingConfig,
    snapshot: Option<&SoundSnapshot>,
) -> Option<AudioDiagnostics> {
    let obj = val.as_object()?;
    let mut diag = build_fallback_diagnostics(cfg, snapshot, true);
    diag.source = "kanso-audio-router".to_string();

    if let Some(v) = obj.get("pipewire_version").and_then(|v| v.as_str()) {
        diag.pipewire_active = v != "unavailable" && !v.trim().is_empty();
    } else if let Some(b) = obj.get("pipewire_active").and_then(|v| v.as_bool()) {
        diag.pipewire_active = b;
    }
    if let Some(v) = obj.get("wireplumber_version").and_then(|v| v.as_str()) {
        diag.wireplumber_active = v != "unavailable" && !v.trim().is_empty();
    } else if let Some(b) = obj.get("wireplumber_active").and_then(|v| v.as_bool()) {
        diag.wireplumber_active = b;
    }
    if let Some(b) = obj
        .get("router_daemon_running")
        .or_else(|| obj.get("daemon_running"))
        .and_then(|v| v.as_bool())
    {
        diag.router_daemon_running = b;
    }
    if let Some(b) = obj
        .get("rtkit_available")
        .or_else(|| obj.get("rtkit_active"))
        .and_then(|v| v.as_bool())
    {
        diag.rtkit_active = b;
    }
    if let Some(b) = obj
        .get("realtime_group_member")
        .or_else(|| obj.get("realtime_group"))
        .and_then(|v| v.as_bool())
    {
        diag.realtime_group = b;
    }
    if let Some(b) = obj
        .get("rnnoise_ladspa_available")
        .or_else(|| obj.get("rnnoise_available"))
        .and_then(|v| v.as_bool())
    {
        diag.rnnoise_ladspa_available = b;
    }
    if let Some(q) = obj
        .get("clock_force_quantum")
        .or_else(|| obj.get("active_quantum"))
        .or_else(|| obj.get("quantum"))
        .and_then(|v| {
            v.as_str()
                .map(str::to_string)
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        })
    {
        diag.active_quantum = q;
    }
    if let Some(arr) = obj.get("checks").and_then(|v| v.as_array()) {
        let mut parsed_checks = Vec::new();
        for item in arr {
            if let Ok(chk) = serde_json::from_value::<DiagnosticCheck>(item.clone()) {
                if !chk.name.is_empty() {
                    parsed_checks.push(chk);
                }
            }
        }
        if !parsed_checks.is_empty() {
            diag.checks = parsed_checks;
        }
    }
    for warn_key in ["warnings", "recommendations"] {
        if let Some(arr) = obj.get(warn_key).and_then(|v| v.as_array()) {
            for w in arr {
                if let Some(s) = w.as_str() {
                    if !diag.warnings.iter().any(|x| x == s) {
                        diag.warnings.push(s.to_string());
                    }
                }
            }
        }
    }
    if let Some(arr) = obj
        .get("unsplit_multichannel_devices")
        .and_then(|v| v.as_array())
    {
        let list: Vec<String> = arr
            .iter()
            .filter_map(|v| {
                let desc = v.get("description")?.as_str()?;
                let ch = v.get("channels").and_then(|c| c.as_u64()).unwrap_or(0);
                Some(format!("{} ({ch}ch)", clean_device_label(desc)))
            })
            .collect();
        if !list.is_empty() {
            diag.unsplit_interfaces = list;
        }
    } else if let Some(arr) = obj.get("unsplit_interfaces").and_then(|v| v.as_array()) {
        let list: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        if !list.is_empty() {
            diag.unsplit_interfaces = list;
        }
    }
    Some(diag)
}

fn build_fallback_diagnostics(
    cfg: &AudioRoutingConfig,
    snapshot: Option<&SoundSnapshot>,
    binary_found: bool,
) -> AudioDiagnostics {
    let pipewire_active =
        snapshot.is_some_and(|s| s.connected) || systemctl_is_active(true, "pipewire.service");
    let wireplumber_active = systemctl_is_active(true, "wireplumber.service");
    let router_status = if binary_found {
        query_router_status()
    } else {
        RouterStatus::default()
    };
    let router_daemon_running =
        router_status.daemon_running || systemctl_is_active(true, "kanso-audio-router.service");
    let rtkit_active = systemctl_is_active(false, "rtkit-daemon.service");
    let realtime_group = user_in_realtime_group();
    let rnnoise = rnnoise_ladspa_available();
    let active_quantum = query_live_quantum();
    let preset = LatencyPreset::parse(&cfg.policy.latency_preset);

    let unsplit_interfaces: Vec<String> = snapshot
        .map(|snap| {
            detect_unsplit_multichannel_sinks(snap, cfg)
                .into_iter()
                .map(|s| {
                    format!(
                        "{} ({}ch)",
                        clean_device_label(&s.description),
                        s.channels.len()
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    let mut checks = vec![
        DiagnosticCheck {
            name: "PipeWire".to_string(),
            status: if pipewire_active { "ok" } else { "error" }.to_string(),
            detail: if pipewire_active {
                "Active audio server".to_string()
            } else {
                "pipewire.service is not active".to_string()
            },
        },
        DiagnosticCheck {
            name: "WirePlumber".to_string(),
            status: if wireplumber_active { "ok" } else { "error" }.to_string(),
            detail: if wireplumber_active {
                "Session manager active".to_string()
            } else {
                "wireplumber.service is not active".to_string()
            },
        },
        DiagnosticCheck {
            name: "kanso-audio-router".to_string(),
            status: if router_daemon_running { "ok" } else { "warn" }.to_string(),
            detail: if router_daemon_running {
                format!("Daemon active ({} route(s))", router_status.routes.len())
            } else if binary_found {
                "Binary installed, daemon inactive".to_string()
            } else {
                "Not installed on PATH".to_string()
            },
        },
        DiagnosticCheck {
            name: "rtkit".to_string(),
            status: if rtkit_active { "ok" } else { "warn" }.to_string(),
            detail: if rtkit_active {
                "Realtime scheduling daemon active".to_string()
            } else {
                "rtkit-daemon.service inactive".to_string()
            },
        },
        DiagnosticCheck {
            name: "Realtime Group".to_string(),
            status: if realtime_group { "ok" } else { "warn" }.to_string(),
            detail: if realtime_group {
                "User belongs to realtime/audio group".to_string()
            } else {
                "User not in realtime/audio group (rtkit fallback)".to_string()
            },
        },
        DiagnosticCheck {
            name: "RNNoise LADSPA".to_string(),
            status: if rnnoise { "ok" } else { "warn" }.to_string(),
            detail: if rnnoise {
                RNNOISE_LADSPA_PATH.to_string()
            } else {
                "Package noise-suppression-for-voice not installed".to_string()
            },
        },
        DiagnosticCheck {
            name: "Latency / Quantum".to_string(),
            status: "ok".to_string(),
            detail: format!("{} ({})", preset.label(), active_quantum),
        },
    ];

    if !unsplit_interfaces.is_empty() {
        checks.push(DiagnosticCheck {
            name: "Unsplit Interfaces".to_string(),
            status: "info".to_string(),
            detail: unsplit_interfaces.join(", "),
        });
    }

    let mut warnings = Vec::new();
    if !pipewire_active {
        warnings.push("PipeWire audio server is not running.".to_string());
    }
    if !wireplumber_active {
        warnings.push("WirePlumber session manager is not running.".to_string());
    }
    let has_routes = cfg.output_splits.iter().any(|s| s.enabled)
        || cfg.input_splits.iter().any(|s| s.enabled)
        || cfg.mirrors.iter().any(|m| m.enabled)
        || cfg.virtual_channels.iter().any(|v| v.enabled)
        || cfg.voice_processing.enabled;
    if has_routes && !router_daemon_running {
        warnings.push(
            "Virtual audio routes are configured, but kanso-audio-router daemon is not running."
                .to_string(),
        );
    }
    if cfg.voice_processing.enabled && cfg.voice_processing.noise_suppression && !rnnoise {
        warnings.push(
            "Microphone Noise Suppression is enabled, but librnnoise_ladspa.so is not installed."
                .to_string(),
        );
    }
    if cfg.voice_processing.enabled
        && cfg.voice_processing.echo_cancel
        && snapshot
            .and_then(|s| s.default_sink())
            .is_some_and(AudioSink::is_bluetooth)
    {
        warnings.push(
            "Speaker Echo Cancellation may drift on Bluetooth A2DP outputs due to wireless latency."
                .to_string(),
        );
    }

    AudioDiagnostics {
        source: "kanso-settings-native".to_string(),
        pipewire_active,
        wireplumber_active,
        router_binary_found: binary_found,
        router_daemon_running,
        rtkit_active,
        realtime_group,
        rnnoise_ladspa_available: rnnoise,
        latency_preset: preset.as_str().to_string(),
        active_quantum,
        unsplit_interfaces,
        checks,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::{AudioChannel, DeviceState};
    use tempfile::TempDir;

    fn mk_sink(
        index: u32,
        name: &str,
        desc: &str,
        bus_id: &str,
        ch_count: usize,
        managed: bool,
    ) -> AudioSink {
        let channels = (0..ch_count)
            .map(|i| AudioChannel {
                position: (i + 1) as i32,
                label: format!("Channel {}", i + 1),
                volume_percent: 100,
            })
            .collect();
        AudioSink {
            index,
            card_index: Some(1),
            name: name.to_string(),
            description: desc.to_string(),
            active_port: None,
            monitor_source_name: Some(format!("{name}.monitor")),
            bus: "usb".to_string(),
            form_factor: String::new(),
            icon_name: String::new(),
            sample_spec: format!("s32le {ch_count}ch 48000Hz"),
            kanso_managed: managed,
            kanso_route_id: String::new(),
            kanso_parent_node: String::new(),
            kanso_parent_channels: String::new(),
            device_bus_id: bus_id.to_string(),
            device_serial: String::new(),
            profile_name: "analog-surround-40".to_string(),
            volume_percent: 80,
            volume_db: -6.0,
            balance: 0.0,
            supports_balance: true,
            muted: false,
            state: DeviceState::Idle,
            channels,
            ports: Vec::new(),
        }
    }

    #[test]
    fn round_trips_full_locked_json_contract_and_handles_partial_defaults() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());

        // Empty / missing config loads defaults cleanly.
        let def = load_audio_routing_config(&paths);
        assert_eq!(def.version, 1);
        assert!(def.policy.block_webrtc_agc);
        assert!(!def.policy.bluetooth_autoswitch_hfp);
        assert_eq!(def.policy.bluetooth_ldac_quality, "auto");
        assert!(!def.policy.bluetooth_disable_le_audio);
        assert_eq!(def.policy.latency_preset, "dynamic");
        assert!(def.policy.hide_split_parent_nodes);
        assert_eq!(def.voice_processing.vad_threshold, 50);
        assert!(def.voice_processing.noise_suppression);

        // Full contract JSON parses without losing any field.
        let contract_json = r#"{
          "version": 1,
          "policy": {
            "block_webrtc_agc": true,
            "bluetooth_autoswitch_hfp": false,
            "bluetooth_ldac_quality": "hq",
            "bluetooth_disable_le_audio": true,
            "latency_preset": "low",
            "hide_split_parent_nodes": true
          },
          "device_quirks": [
            {
              "match_id": "usb-Vendor_Model_Serial-00",
              "description": "Device Label",
              "force_profile": "",
              "soft_mixer": true,
              "ignore_db": true,
              "headroom": 512,
              "disable_batch": false,
              "hidden": false,
              "priority_session": 0
            }
          ],
          "output_splits": [
            {
              "id": "studio-26c-out",
              "enabled": true,
              "device_match": "usb-PreSonus_Studio_26c_0132BE51-00",
              "device_label": "Studio 26c",
              "profile_mode": "pro-audio",
              "hide_parent": true,
              "pairs": [
                {
                  "id": "main",
                  "name": "Studio 26c Monitors (1-2)",
                  "icon": "audio-speakers-symbolic",
                  "channels": [0, 1]
                },
                {
                  "id": "line",
                  "name": "Studio 26c Headphones (3-4)",
                  "icon": "audio-headphones-symbolic",
                  "channels": [2, 3]
                }
              ]
            }
          ],
          "input_splits": [
            {
              "id": "studio-26c-mic1",
              "enabled": true,
              "device_match": "usb-PreSonus_Studio_26c_0132BE51-00",
              "device_label": "Studio 26c",
              "name": "Studio 26c Mic 1 (Mono)",
              "mode": "mono",
              "channels": [0]
            }
          ],
          "mirrors": [
            {
              "id": "monitors-headphones",
              "enabled": true,
              "name": "Monitors + Headphones",
              "targets": ["kanso_split_studio_26c_out_main", "kanso_split_studio_26c_out_line"],
              "latency_compensate": true
            }
          ],
          "voice_processing": {
            "enabled": true,
            "target_source": "kanso_mic_studio_26c_mic1",
            "echo_cancel": false,
            "noise_suppression": true,
            "vad_threshold": 65
          },
          "virtual_channels": [
            {
              "id": "game",
              "enabled": true,
              "name": "Game Audio",
              "role": "game",
              "target_sink": ""
            }
          ]
        }"#;

        let parsed: AudioRoutingConfig = serde_json::from_str(contract_json).unwrap();
        let saved_path = save_audio_routing_config(&paths, &parsed).unwrap();
        assert_eq!(saved_path, paths.audio_routing_json());
        let reloaded = load_audio_routing_config(&paths);
        assert_eq!(reloaded, parsed);

        // Partial JSON fills contract defaults cleanly.
        let partial: AudioRoutingConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(partial.version, 1);
        assert!(partial.policy.block_webrtc_agc);
        assert_eq!(partial.policy.latency_preset, "dynamic");
    }

    #[test]
    fn builds_deterministic_node_names_and_default_stereo_pairs() {
        assert_eq!(
            split_pair_node_name("studio-26c-out", "main"),
            "kanso_split_studio_26c_out_main"
        );
        assert_eq!(
            split_pair_node_name("studio-26c-out", "line"),
            "kanso_split_studio_26c_out_line"
        );
        assert_eq!(
            input_split_node_name("studio-26c-mic1"),
            "kanso_mic_studio_26c_mic1"
        );
        assert_eq!(
            mirror_node_name("monitors-headphones"),
            "kanso_mirror_monitors_headphones"
        );
        assert_eq!(virtual_channel_node_name("game"), "kanso_vchan_game");

        let split4 = build_default_stereo_pairs(
            "usb-PreSonus_Studio_26c_0132BE51-00",
            "Studio 26c Analog Surround 4.0",
            4,
        );
        assert_eq!(split4.id, "studio-26c-out");
        assert_eq!(split4.device_label, "Studio 26c");
        assert_eq!(split4.pairs.len(), 2);
        assert_eq!(split4.pairs[0].id, "main");
        assert_eq!(split4.pairs[0].name, "Studio 26c Main Out (1-2)");
        assert_eq!(split4.pairs[0].icon, "audio-speakers-symbolic");
        assert_eq!(split4.pairs[0].channels, vec![0, 1]);
        assert_eq!(split4.pairs[1].id, "line");
        assert_eq!(split4.pairs[1].name, "Studio 26c Line Out (3-4)");
        assert_eq!(split4.pairs[1].icon, "audio-speakers-symbolic");
        assert_eq!(split4.pairs[1].channels, vec![2, 3]);

        let split8 = build_default_stereo_pairs("usb-Focusrite_18i8-00", "Scarlett 18i8", 8);
        assert_eq!(split8.pairs.len(), 4);
        assert_eq!(split8.pairs[2].channels, vec![4, 5]);
        assert_eq!(split8.pairs[3].channels, vec![6, 7]);
    }

    #[test]
    fn toggles_mono_mic_modes_cleanly() {
        let mut cfg = AudioRoutingConfig::default();
        let dev = "usb-PreSonus_Studio_26c_0132BE51-00";
        assert_eq!(get_mono_mic_mode(&cfg, dev), MonoMicMode::Off);

        set_mono_mic_mode(&mut cfg, dev, "Studio 26c Analog Stereo", MonoMicMode::Ch1);
        assert_eq!(get_mono_mic_mode(&cfg, dev), MonoMicMode::Ch1);
        assert_eq!(cfg.input_splits.len(), 1);
        assert_eq!(cfg.input_splits[0].channels, vec![0]);

        set_mono_mic_mode(&mut cfg, dev, "Studio 26c", MonoMicMode::Ch2);
        assert_eq!(get_mono_mic_mode(&cfg, dev), MonoMicMode::Ch2);
        assert_eq!(cfg.input_splits.len(), 1);
        assert_eq!(cfg.input_splits[0].channels, vec![1]);

        set_mono_mic_mode(&mut cfg, dev, "Studio 26c", MonoMicMode::Both);
        assert_eq!(get_mono_mic_mode(&cfg, dev), MonoMicMode::Both);
        assert_eq!(cfg.input_splits.len(), 2);

        set_mono_mic_mode(&mut cfg, dev, "Studio 26c", MonoMicMode::Off);
        assert_eq!(get_mono_mic_mode(&cfg, dev), MonoMicMode::Off);
        assert!(cfg.input_splits.is_empty());
    }

    #[test]
    fn detects_unsplit_multichannel_sinks_and_parent_collapsing() {
        let studio = mk_sink(
            1,
            "alsa_output.usb-PreSonus_Studio_26c_0132BE51-00.analog-surround-40",
            "Studio 26c Analog Surround 4.0",
            "usb-PreSonus_Studio_26c_0132BE51-00",
            4,
            false,
        );
        let ucm = mk_sink(
            2,
            "alsa_output.pci-0000_00_1f.3.HiFi__Speaker__sink",
            "Built-in Speaker",
            "pci-0000_00_1f.3",
            4,
            false,
        );
        let stereo = mk_sink(
            3,
            "alsa_output.usb-DAC.analog-stereo",
            "USB DAC",
            "usb-DAC",
            2,
            false,
        );
        let managed = mk_sink(
            4,
            "kanso_split_studio_26c_out_main",
            "Studio 26c Monitors (1-2)",
            "",
            4,
            true,
        );

        let snap = SoundSnapshot {
            connected: true,
            sinks: vec![studio.clone(), ucm, stereo, managed],
            ..SoundSnapshot::default()
        };

        let mut cfg = AudioRoutingConfig::default();
        let unsplit = detect_unsplit_multichannel_sinks(&snap, &cfg);
        assert_eq!(unsplit.len(), 1);
        assert_eq!(unsplit[0].index, 1);
        assert!(!is_collapsed_split_parent(&studio, &cfg));

        // Once split is configured and enabled, banner disappears & parent collapses.
        let split =
            build_default_stereo_pairs("usb-PreSonus_Studio_26c_0132BE51-00", "Studio 26c", 4);
        cfg.output_splits.push(split);
        assert!(detect_unsplit_multichannel_sinks(&snap, &cfg).is_empty());
        assert!(is_collapsed_split_parent(&studio, &cfg));

        // Turning off hide_split_parent_nodes reveals parent again.
        cfg.policy.hide_split_parent_nodes = false;
        assert!(!is_collapsed_split_parent(&studio, &cfg));
    }

    #[test]
    fn prunes_noop_device_quirks_on_save() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        let mut cfg = AudioRoutingConfig::default();
        let q = upsert_device_quirk(&mut cfg, "usb-Test-00", "Test DAC");
        q.headroom = 0; // still no-op
        save_audio_routing_config(&paths, &cfg).unwrap();
        assert!(load_audio_routing_config(&paths).device_quirks.is_empty());

        let q = upsert_device_quirk(&mut cfg, "usb-Test-00", "Test DAC");
        q.soft_mixer = true;
        q.ignore_db = true;
        q.headroom = 512;
        save_audio_routing_config(&paths, &cfg).unwrap();
        let reloaded = load_audio_routing_config(&paths);
        assert_eq!(reloaded.device_quirks.len(), 1);
        assert_eq!(reloaded.device_quirks[0].headroom, 512);
    }
}
