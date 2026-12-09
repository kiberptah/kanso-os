use crate::fs_util::write_atomic;
use crate::paths::KansoPaths;
use crate::sound::{AudioCard, AudioSink, AudioSource, SoundSnapshot};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::Read;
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

    let mut stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| format!("{program}: missing stdout pipe"))?;
    let mut stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| format!("{program}: missing stderr pipe"))?;

    let stdout_thread = thread::spawn(move || -> std::io::Result<Vec<u8>> {
        let mut buf = Vec::new();
        stdout_pipe.read_to_end(&mut buf)?;
        Ok(buf)
    });
    let stderr_thread = thread::spawn(move || -> std::io::Result<Vec<u8>> {
        let mut buf = Vec::new();
        stderr_pipe.read_to_end(&mut buf)?;
        Ok(buf)
    });

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let wait_res = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(format!("{program} timed out after {timeout_ms} ms"));
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("{program} wait failed: {e}"));
            }
        }
    };

    let stdout_res = stdout_thread.join();
    let stderr_res = stderr_thread.join();

    let status = wait_res?;
    let stdout_bytes = stdout_res
        .map_err(|_| format!("{program} stdout reader thread panicked"))?
        .map_err(|e| format!("{program} stdout: {e}"))?;
    let stderr_bytes = stderr_res
        .map_err(|_| format!("{program} stderr reader thread panicked"))?
        .map_err(|e| format!("{program} stderr: {e}"))?;

    Ok(CmdResult {
        success: status.success(),
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
    })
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

/* ── Post-Split / Post-Unsplit Volume Inheritance ────────────────────────── */

const SPLIT_VOLUME_SYNC_TTL: Duration = Duration::from_secs(12);
const SPLIT_VOLUME_RETRY_COOLDOWN: Duration = Duration::from_millis(120);
const SPLIT_VOLUME_MAX_ATTEMPTS_PER_INDEX: u8 = 4;

/// Volume, mute, and balance snapshot captured from an original output device
/// immediately before applying or removing an output split.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InheritedSinkVolume {
    pub volume_percent: u32,
    pub muted: bool,
    pub balance: f64,
}

impl InheritedSinkVolume {
    pub fn from_sink(sink: &AudioSink) -> Self {
        Self {
            volume_percent: sink.volume_percent,
            muted: sink.muted,
            balance: if sink.supports_balance {
                sink.balance.clamp(-1.0, 1.0)
            } else {
                0.0
            },
        }
    }

    pub fn matches_sink(&self, sink: &AudioSink) -> bool {
        let vol_ok = (sink.volume_percent as i32 - self.volume_percent as i32).abs() <= 1;
        let mute_ok = sink.muted == self.muted;
        let bal_ok = !sink.supports_balance || (sink.balance - self.balance).abs() <= 0.03;
        vol_ok && mute_ok && bal_ok
    }
}

/// Live audio server actions emitted by [`reconcile_pending_split_volumes`].
#[derive(Debug, Clone, PartialEq)]
pub enum SplitVolumeAction {
    /// Apply the inherited volume, mute, and balance to a newly appeared sink.
    ApplySinkVolume {
        sink_index: u32,
        sink_name: String,
        volume_percent: u32,
        muted: bool,
        balance: f64,
    },
    /// Switch the default output sink away from a soon-to-be-normalized hidden parent.
    SetDefaultSink { sink_name: String },
    /// Normalize a hidden split parent hardware sink to 100% unity (unmuted, centered)
    /// so it does not double-attenuate or cap the virtual split outputs.
    NormalizeParentUnity { sink_index: u32, sink_name: String },
}

#[derive(Debug, Clone)]
enum PendingSplitVolumeKind {
    SplitCreated {
        /// Newly added split pair `node.name`s that should inherit the original volume.
        target_node_names: Vec<String>,
        /// Parent hardware `device_match` pattern.
        parent_device_match: String,
        /// True when the split switches the card to `pro-audio` (`*.pro-output-*`).
        expect_pro_audio: bool,
        /// True when the parent hardware sink is hidden and should sit at 100% unity
        /// once the split sinks are confirmed at the inherited volume.
        normalize_parent_unity: bool,
        /// True when the parent hardware sink was the default output before splitting.
        was_parent_default: bool,
        default_switched: bool,
        normalized_parent_indices: HashSet<u32>,
    },
    SplitRemoved {
        /// Split pair `node.name`s that must vanish before restoring parent volume.
        removed_pair_nodes: Vec<String>,
        /// Parent hardware `device_match` pattern.
        parent_device_match: String,
        /// True when the removed split forced `pro-audio`, so the card may transition
        /// from `pro-output-*` back to a standard profile after WirePlumber restarts.
        removed_was_pro_audio: bool,
    },
    ProfilePreview {
        /// Parent hardware `device_match` pattern whose card is previewing `pro-audio`.
        parent_device_match: String,
        /// True when the original sink on this card was the active default output.
        was_default: bool,
        default_switched: bool,
    },
}

/// Tracks asynchronous volume inheritance while WirePlumber and `kanso-audio-router`
/// create or tear down split sinks across profile transitions.
#[derive(Debug, Clone)]
pub struct PendingSplitVolumeSync {
    kind: PendingSplitVolumeKind,
    inherited: InheritedSinkVolume,
    attempts: HashMap<u32, (Instant, u8)>,
    confirmed_indices: HashSet<u32>,
    user_adjusted_nodes: HashSet<String>,
    user_adjusted_indices: HashSet<u32>,
    expires_at: Instant,
}

impl PendingSplitVolumeSync {
    /// Captures the original device volume before applying/enabling an output split.
    ///
    /// - For a brand-new split (`previous_split == None`), every pair in `new_split`
    ///   inherits the parent hardware sink's volume/mute/balance.
    /// - When editing an existing enabled split (`previous_split == Some(prev)`),
    ///   existing pairs keep their current user-adjusted volumes; only newly added
    ///   pairs inherit volume (from an active sibling split sink or parent hardware sink).
    pub fn for_split_applied(
        snapshot: &SoundSnapshot,
        new_split: &OutputSplit,
        previous_split: Option<&OutputSplit>,
        preferred_sink_name: Option<&str>,
        hide_split_parent_nodes: bool,
        now: Instant,
    ) -> Option<Self> {
        if !new_split.enabled || new_split.pairs.is_empty() {
            return None;
        }

        let prev_nodes: HashSet<String> = match previous_split {
            Some(prev) if prev.enabled => prev
                .pairs
                .iter()
                .map(|p| split_pair_node_name(&prev.id, &p.id))
                .collect(),
            _ => HashSet::new(),
        };

        let target_node_names: Vec<String> = new_split
            .pairs
            .iter()
            .map(|p| split_pair_node_name(&new_split.id, &p.id))
            .filter(|node_name| !prev_nodes.contains(node_name))
            .collect();

        if target_node_names.is_empty() {
            return None;
        }

        let parent_sink =
            find_matching_parent_sink(snapshot, &new_split.device_match, preferred_sink_name);

        let source_sink = if prev_nodes.is_empty() {
            parent_sink
        } else {
            find_representative_split_sink(snapshot, &prev_nodes).or(parent_sink)
        }?;

        let was_parent_default = parent_sink
            .map(|s| {
                !snapshot.server.default_sink_name.is_empty()
                    && snapshot.server.default_sink_name == s.name
            })
            .unwrap_or(false);

        let expect_pro_audio =
            new_split.profile_mode != "current" && new_split.profile_mode != "keep";

        Some(Self {
            kind: PendingSplitVolumeKind::SplitCreated {
                target_node_names,
                parent_device_match: new_split.device_match.clone(),
                expect_pro_audio,
                normalize_parent_unity: new_split.hide_parent && hide_split_parent_nodes,
                was_parent_default,
                default_switched: false,
                normalized_parent_indices: HashSet::new(),
            },
            inherited: InheritedSinkVolume::from_sink(source_sink),
            attempts: HashMap::new(),
            confirmed_indices: HashSet::new(),
            user_adjusted_nodes: HashSet::new(),
            user_adjusted_indices: HashSet::new(),
            expires_at: now + SPLIT_VOLUME_SYNC_TTL,
        })
    }

    /// Captures the active split pair's volume before disabling or removing a split
    /// so the restored unsplit hardware sink keeps the same loudness.
    pub fn for_split_removed(
        snapshot: &SoundSnapshot,
        removed_split: &OutputSplit,
        now: Instant,
    ) -> Option<Self> {
        if removed_split.pairs.is_empty() {
            return None;
        }

        let removed_pair_nodes: Vec<String> = removed_split
            .pairs
            .iter()
            .map(|p| split_pair_node_name(&removed_split.id, &p.id))
            .collect();
        let node_set: HashSet<String> = removed_pair_nodes.iter().cloned().collect();
        let source_sink = find_representative_split_sink(snapshot, &node_set)?;

        let removed_was_pro_audio =
            removed_split.profile_mode != "current" && removed_split.profile_mode != "keep";

        Some(Self {
            kind: PendingSplitVolumeKind::SplitRemoved {
                removed_pair_nodes,
                parent_device_match: removed_split.device_match.clone(),
                removed_was_pro_audio,
            },
            inherited: InheritedSinkVolume::from_sink(source_sink),
            attempts: HashMap::new(),
            confirmed_indices: HashSet::new(),
            user_adjusted_nodes: HashSet::new(),
            user_adjusted_indices: HashSet::new(),
            expires_at: now + SPLIT_VOLUME_SYNC_TTL,
        })
    }

    /// Captures a hardware sink's current volume/mute/default before switching its card
    /// into `pro-audio` preview inside the Split Builder or device picker, preventing a
    /// sudden jump to 100% when `pro-output-*` appears.
    pub fn for_pro_audio_preview(
        snapshot: &SoundSnapshot,
        device_match: &str,
        preferred_sink_name: Option<&str>,
        now: Instant,
    ) -> Option<Self> {
        let source_sink = find_matching_parent_sink(snapshot, device_match, preferred_sink_name)?;
        let was_default = !snapshot.server.default_sink_name.is_empty()
            && snapshot.server.default_sink_name == source_sink.name;

        Some(Self {
            kind: PendingSplitVolumeKind::ProfilePreview {
                parent_device_match: device_match.trim().to_string(),
                was_default,
                default_switched: false,
            },
            inherited: InheritedSinkVolume::from_sink(source_sink),
            attempts: HashMap::new(),
            confirmed_indices: HashSet::new(),
            user_adjusted_nodes: HashSet::new(),
            user_adjusted_indices: HashSet::new(),
            expires_at: now + SPLIT_VOLUME_SYNC_TTL,
        })
    }

    pub fn parent_device_match(&self) -> &str {
        match &self.kind {
            PendingSplitVolumeKind::SplitCreated {
                parent_device_match,
                ..
            }
            | PendingSplitVolumeKind::SplitRemoved {
                parent_device_match,
                ..
            }
            | PendingSplitVolumeKind::ProfilePreview {
                parent_device_match,
                ..
            } => parent_device_match,
        }
    }
}

fn card_supports_available_pro_audio(card: &AudioCard) -> bool {
    !card.is_bluetooth
        && (card.has_pro_audio
            || card
                .profiles
                .iter()
                .any(|p| p.name == "pro-audio" && p.available))
}

/// Returns the hardware [`AudioCard`] for a sink/split if that card supports an available
/// `pro-audio` profile and is NOT currently using `pro-audio`.
pub fn find_card_for_pro_audio_preview<'a>(
    snapshot: &'a SoundSnapshot,
    device_match: &str,
    card_index: Option<u32>,
) -> Option<&'a AudioCard> {
    let card = card_index
        .and_then(|idx| snapshot.cards.iter().find(|c| c.index == idx))
        .or_else(|| {
            snapshot.cards.iter().find(|c| {
                device_id_matches(device_match, &c.device_bus_id, &c.name, &c.device_serial)
            })
        })?;
    if !card_supports_available_pro_audio(card)
        || card.active_profile.as_deref() == Some("pro-audio")
    {
        return None;
    }
    Some(card)
}

/// Returns non-Bluetooth hardware cards that support `pro-audio`, are not currently in
/// `pro-audio`, and do not already expose a `>= 4`-channel sink (e.g. a multi-output
/// USB interface whose default ALSA profile fell back to 2ch stereo).
pub fn find_pro_audio_preview_candidates(snapshot: &SoundSnapshot) -> Vec<&AudioCard> {
    snapshot
        .cards
        .iter()
        .filter(|card| {
            if !card_supports_available_pro_audio(card)
                || card.active_profile.as_deref() == Some("pro-audio")
            {
                return false;
            }
            let has_mc_sink = snapshot.sinks.iter().any(|s| {
                !s.kanso_managed
                    && s.channels.len() >= 4
                    && (s.card_index == Some(card.index)
                        || device_id_matches(
                            &stable_card_match_id(card),
                            &s.device_bus_id,
                            &s.name,
                            &s.device_serial,
                        ))
            });
            !has_mc_sink
        })
        .collect()
}

fn find_matching_parent_sink<'a>(
    snapshot: &'a SoundSnapshot,
    device_match: &str,
    preferred_sink_name: Option<&str>,
) -> Option<&'a AudioSink> {
    if let Some(pref) = preferred_sink_name {
        if let Some(exact) = snapshot
            .sinks
            .iter()
            .find(|s| !s.kanso_managed && s.name == pref)
        {
            return Some(exact);
        }
    }
    snapshot.sinks.iter().find(|s| {
        !s.kanso_managed
            && device_id_matches(device_match, &s.device_bus_id, &s.name, &s.device_serial)
    })
}

fn find_representative_split_sink<'a>(
    snapshot: &'a SoundSnapshot,
    split_nodes: &HashSet<String>,
) -> Option<&'a AudioSink> {
    snapshot
        .sinks
        .iter()
        .find(|s| split_nodes.contains(&s.name) && s.name == snapshot.server.default_sink_name)
        .or_else(|| {
            snapshot
                .sinks
                .iter()
                .find(|s| split_nodes.contains(&s.name))
        })
}

fn is_pro_audio_node_name(name: &str) -> bool {
    name.contains(".pro-output-")
}

/// Inserts or replaces a pending split volume sync for the same hardware device.
pub fn enqueue_pending_split_volume_sync(
    pending: &mut Vec<PendingSplitVolumeSync>,
    sync: PendingSplitVolumeSync,
) {
    let dev = sync.parent_device_match().to_string();
    pending.retain(|item| item.parent_device_match() != dev);
    pending.push(sync);
}

/// Records that the user manually adjusted a sink's volume/mute/balance so any
/// in-flight post-split sync will never overwrite their manual change.
pub fn mark_sink_user_adjusted(
    pending: &mut [PendingSplitVolumeSync],
    sink_index: u32,
    sink_name: &str,
) {
    for item in pending.iter_mut() {
        item.user_adjusted_indices.insert(sink_index);
        if !sink_name.is_empty() {
            item.user_adjusted_nodes.insert(sink_name.to_string());
        }
    }
}

/// Advances all pending post-split / post-unsplit volume inheritance operations
/// against a fresh live [`SoundSnapshot`], returning the PulseAudio actions to run.
pub fn reconcile_pending_split_volumes(
    pending: &mut Vec<PendingSplitVolumeSync>,
    snapshot: &SoundSnapshot,
    now: Instant,
) -> Vec<SplitVolumeAction> {
    if !snapshot.connected || pending.is_empty() {
        return Vec::new();
    }

    let mut actions = Vec::new();
    pending.retain_mut(|item| {
        if now >= item.expires_at {
            return false;
        }

        let inherited = item.inherited;
        match &mut item.kind {
            PendingSplitVolumeKind::SplitCreated {
                target_node_names,
                parent_device_match,
                expect_pro_audio,
                normalize_parent_unity,
                was_parent_default,
                default_switched,
                normalized_parent_indices,
            } => {
                let mut live_targets: Vec<&AudioSink> = Vec::new();
                for node_name in target_node_names.iter() {
                    if let Some(sink) = snapshot.sinks.iter().find(|s| s.name == *node_name) {
                        live_targets.push(sink);
                    }
                }

                if live_targets.is_empty() {
                    return true;
                }

                let mut all_live_confirmed = true;
                let mut all_targets_on_expected_parent =
                    live_targets.len() == target_node_names.len();

                for sink in &live_targets {
                    if *expect_pro_audio && !is_pro_audio_node_name(&sink.kanso_parent_node) {
                        all_targets_on_expected_parent = false;
                    }
                    if item.user_adjusted_indices.contains(&sink.index)
                        || item.user_adjusted_nodes.contains(&sink.name)
                    {
                        item.confirmed_indices.insert(sink.index);
                        continue;
                    }
                    if item.confirmed_indices.contains(&sink.index) {
                        continue;
                    }
                    if inherited.matches_sink(sink) {
                        item.confirmed_indices.insert(sink.index);
                        continue;
                    }

                    all_live_confirmed = false;
                    let should_send = match item.attempts.get(&sink.index) {
                        None => true,
                        Some((last_sent, count)) => {
                            *count < SPLIT_VOLUME_MAX_ATTEMPTS_PER_INDEX
                                && now.duration_since(*last_sent) >= SPLIT_VOLUME_RETRY_COOLDOWN
                        }
                    };
                    if should_send {
                        let next_count = item
                            .attempts
                            .get(&sink.index)
                            .map(|(_, c)| c.saturating_add(1))
                            .unwrap_or(1);
                        item.attempts.insert(sink.index, (now, next_count));
                        actions.push(SplitVolumeAction::ApplySinkVolume {
                            sink_index: sink.index,
                            sink_name: sink.name.clone(),
                            volume_percent: inherited.volume_percent,
                            muted: inherited.muted,
                            balance: inherited.balance,
                        });
                    }
                }

                let parent_sink = snapshot.sinks.iter().find(|s| {
                    !s.kanso_managed
                        && device_id_matches(
                            parent_device_match,
                            &s.device_bus_id,
                            &s.name,
                            &s.device_serial,
                        )
                });

                let parent_is_default = parent_sink.is_some_and(|p| {
                    !snapshot.server.default_sink_name.is_empty()
                        && snapshot.server.default_sink_name == p.name
                });

                // If the hidden parent is still the default sink (or was default before splitting),
                // switch default to the first split sink before ever raising parent to 100% unity.
                if (*was_parent_default || (*normalize_parent_unity && parent_is_default))
                    && !*default_switched
                {
                    if let Some(first_target) = live_targets.first() {
                        if snapshot.server.default_sink_name != first_target.name {
                            *default_switched = true;
                            actions.push(SplitVolumeAction::SetDefaultSink {
                                sink_name: first_target.name.clone(),
                            });
                        } else {
                            *default_switched = true;
                        }
                    }
                }

                // Safely normalize hidden parent sink to 100% unity ONLY once:
                // 1) All target split sinks exist and are confirmed at the inherited volume,
                // 2) The parent is NOT the active default sink,
                // 3) For Pro Audio splits, we only touch the `pro-output-*` parent (never
                //    overwriting the saved volume of the legacy surround profile before switch).
                let mut parent_unity_done = true;
                if *normalize_parent_unity {
                    if let Some(parent) = parent_sink {
                        let parent_matches_mode =
                            !*expect_pro_audio || is_pro_audio_node_name(&parent.name);
                        let parent_already_unity = (parent.volume_percent as i32 - 100).abs() <= 1
                            && !parent.muted
                            && (!parent.supports_balance || parent.balance.abs() <= 0.03);
                        if parent_matches_mode
                            && !parent_already_unity
                            && !normalized_parent_indices.contains(&parent.index)
                            && !item.user_adjusted_indices.contains(&parent.index)
                        {
                            parent_unity_done = false;
                            if all_live_confirmed
                                && live_targets.len() == target_node_names.len()
                                && !parent_is_default
                            {
                                normalized_parent_indices.insert(parent.index);
                                actions.push(SplitVolumeAction::NormalizeParentUnity {
                                    sink_index: parent.index,
                                    sink_name: parent.name.clone(),
                                });
                            }
                        }
                    }
                }

                // Done when all targets are live, confirmed on the expected parent, and parent unity is satisfied.
                let finished = all_live_confirmed
                    && all_targets_on_expected_parent
                    && live_targets.len() == target_node_names.len()
                    && parent_unity_done
                    && (!*was_parent_default || *default_switched);
                !finished
            }
            PendingSplitVolumeKind::SplitRemoved {
                removed_pair_nodes,
                parent_device_match,
                removed_was_pro_audio,
            } => {
                // Wait until all virtual sinks from the removed split are gone.
                let any_split_still_live = snapshot
                    .sinks
                    .iter()
                    .any(|s| removed_pair_nodes.iter().any(|n| n == &s.name));
                if any_split_still_live {
                    return true;
                }

                let Some(parent) = snapshot.sinks.iter().find(|s| {
                    !s.kanso_managed
                        && device_id_matches(
                            parent_device_match,
                            &s.device_bus_id,
                            &s.name,
                            &s.device_serial,
                        )
                }) else {
                    return true;
                };

                if item.user_adjusted_indices.contains(&parent.index)
                    || item.user_adjusted_nodes.contains(&parent.name)
                {
                    return false;
                }

                if inherited.matches_sink(parent) {
                    item.confirmed_indices.insert(parent.index);
                    // If removing a Pro Audio split and the sink is still `pro-output-*`,
                    // stay armed briefly in case WirePlumber switches back to the standard profile.
                    return *removed_was_pro_audio && is_pro_audio_node_name(&parent.name);
                }

                if !item.confirmed_indices.contains(&parent.index) {
                    let should_send = match item.attempts.get(&parent.index) {
                        None => true,
                        Some((last_sent, count)) => {
                            *count < SPLIT_VOLUME_MAX_ATTEMPTS_PER_INDEX
                                && now.duration_since(*last_sent) >= SPLIT_VOLUME_RETRY_COOLDOWN
                        }
                    };
                    if should_send {
                        let next_count = item
                            .attempts
                            .get(&parent.index)
                            .map(|(_, c)| c.saturating_add(1))
                            .unwrap_or(1);
                        item.attempts.insert(parent.index, (now, next_count));
                        actions.push(SplitVolumeAction::ApplySinkVolume {
                            sink_index: parent.index,
                            sink_name: parent.name.clone(),
                            volume_percent: inherited.volume_percent,
                            muted: inherited.muted,
                            balance: inherited.balance,
                        });
                    }
                }
                true
            }
            PendingSplitVolumeKind::ProfilePreview {
                parent_device_match,
                was_default,
                default_switched,
            } => {
                let Some(pro_sink) = snapshot.sinks.iter().find(|s| {
                    !s.kanso_managed
                        && is_pro_audio_node_name(&s.name)
                        && device_id_matches(
                            parent_device_match,
                            &s.device_bus_id,
                            &s.name,
                            &s.device_serial,
                        )
                }) else {
                    return true;
                };

                if item.user_adjusted_indices.contains(&pro_sink.index)
                    || item.user_adjusted_nodes.contains(&pro_sink.name)
                {
                    return false;
                }

                if *was_default && !*default_switched {
                    *default_switched = true;
                    if snapshot.server.default_sink_name != pro_sink.name {
                        actions.push(SplitVolumeAction::SetDefaultSink {
                            sink_name: pro_sink.name.clone(),
                        });
                    }
                }

                if inherited.matches_sink(pro_sink) {
                    item.confirmed_indices.insert(pro_sink.index);
                    return false;
                }

                let should_send = match item.attempts.get(&pro_sink.index) {
                    None => true,
                    Some((last_sent, count)) => {
                        *count < SPLIT_VOLUME_MAX_ATTEMPTS_PER_INDEX
                            && now.duration_since(*last_sent) >= SPLIT_VOLUME_RETRY_COOLDOWN
                    }
                };
                if should_send {
                    let next_count = item
                        .attempts
                        .get(&pro_sink.index)
                        .map(|(_, c)| c.saturating_add(1))
                        .unwrap_or(1);
                    item.attempts.insert(pro_sink.index, (now, next_count));
                    actions.push(SplitVolumeAction::ApplySinkVolume {
                        sink_index: pro_sink.index,
                        sink_name: pro_sink.name.clone(),
                        volume_percent: inherited.volume_percent,
                        muted: inherited.muted,
                        balance: inherited.balance,
                    });
                }
                true
            }
        }
    });

    actions
}

/* ── Smooth Split / Remove-Split UI Transition State Machine ─────────────── */

const SPLIT_TRANSITION_MIN_DURATION: Duration = Duration::from_millis(220);
const SPLIT_TRANSITION_SETTLE_DEBOUNCE: Duration = Duration::from_millis(160);
const SPLIT_TRANSITION_WP_FALLBACK: Duration = Duration::from_millis(2200);
const SPLIT_TRANSITION_PRO_FALLBACK: Duration = Duration::from_millis(2000);
const SPLIT_TRANSITION_OTHER_SINKS_FALLBACK: Duration = Duration::from_millis(1600);
const SPLIT_TRANSITION_VOLUME_FALLBACK: Duration = Duration::from_millis(1200);
const SPLIT_TRANSITION_HARD_TIMEOUT: Duration = Duration::from_secs(7);

fn is_dummy_sink(sink: &AudioSink) -> bool {
    sink.name == "auto_null" || sink.name.starts_with("auto_null.")
}

fn has_only_dummy_or_no_sinks(snapshot: &SoundSnapshot) -> bool {
    snapshot.sinks.is_empty() || snapshot.sinks.iter().all(is_dummy_sink)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitTransitionKind {
    Applying {
        parent_device_match: String,
        expected_split_nodes: Vec<String>,
        expected_descriptions: HashMap<String, String>,
        highlight_nodes: Vec<String>,
        expect_pro_audio: bool,
    },
    Removing {
        parent_device_match: String,
        removed_split_nodes: Vec<String>,
        removed_was_pro_audio: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitTransitionStep {
    Idle,
    Pending,
    Completed { highlight_nodes: Vec<String> },
}

/// Tracks a live split-apply or split-remove transition while WirePlumber restarts
/// and `kanso-audio-router` creates/tears down virtual nodes, so the UI can hold a
/// stable height with a loading spinner and reveal the settled device list in one swap.
#[derive(Debug, Clone)]
pub struct SplitTransition {
    pub kind: SplitTransitionKind,
    pub status_label: String,
    baseline_other_sinks: HashMap<String, u32>,
    baseline_parent_index: Option<u32>,
    wp_restarting: Option<bool>,
    policy_completed_at: Option<Instant>,
    saw_wp_cycle: bool,
    aborted: bool,
    target_fallback_since: Option<Instant>,
    other_sinks_wait_since: Option<Instant>,
    volume_wait_since: Option<Instant>,
    ready_since: Option<Instant>,
    min_until: Instant,
    expires_at: Instant,
}

impl SplitTransition {
    pub fn for_applying(
        snapshot: &SoundSnapshot,
        new_split: &OutputSplit,
        previous_split: Option<&OutputSplit>,
        now: Instant,
    ) -> Option<Self> {
        if !new_split.enabled || new_split.pairs.is_empty() {
            return None;
        }

        let expected_split_nodes: Vec<String> = new_split
            .pairs
            .iter()
            .map(|p| split_pair_node_name(&new_split.id, &p.id))
            .collect();
        let mut expected_descriptions = HashMap::new();
        for pair in &new_split.pairs {
            if !pair.name.trim().is_empty() {
                expected_descriptions.insert(
                    split_pair_node_name(&new_split.id, &pair.id),
                    pair.name.clone(),
                );
            }
        }

        let highlight_nodes = match previous_split {
            Some(prev) if prev.enabled && prev.profile_mode == new_split.profile_mode => {
                let changed: Vec<String> = new_split
                    .pairs
                    .iter()
                    .filter(|p| {
                        prev.pairs
                            .iter()
                            .find(|op| op.id == p.id)
                            .is_none_or(|op| op.name != p.name || op.channels != p.channels)
                    })
                    .map(|p| split_pair_node_name(&new_split.id, &p.id))
                    .collect();
                if changed.is_empty() {
                    expected_split_nodes.clone()
                } else {
                    changed
                }
            }
            _ => expected_split_nodes.clone(),
        };

        let (baseline_other_sinks, baseline_parent_index) =
            capture_baseline_hardware_sinks(snapshot, &new_split.device_match);
        let expect_pro_audio =
            new_split.profile_mode != "current" && new_split.profile_mode != "keep";
        let label = if new_split.device_label.trim().is_empty() {
            "Applying stereo split…".to_string()
        } else {
            format!("Applying stereo split for {}…", new_split.device_label)
        };

        Some(Self {
            kind: SplitTransitionKind::Applying {
                parent_device_match: new_split.device_match.clone(),
                expected_split_nodes,
                expected_descriptions,
                highlight_nodes,
                expect_pro_audio,
            },
            status_label: label,
            baseline_other_sinks,
            baseline_parent_index,
            wp_restarting: None,
            policy_completed_at: None,
            saw_wp_cycle: false,
            aborted: false,
            target_fallback_since: None,
            other_sinks_wait_since: None,
            volume_wait_since: None,
            ready_since: None,
            min_until: now + SPLIT_TRANSITION_MIN_DURATION,
            expires_at: now + SPLIT_TRANSITION_HARD_TIMEOUT,
        })
    }

    pub fn for_removing(
        snapshot: &SoundSnapshot,
        removed_split: &OutputSplit,
        now: Instant,
    ) -> Option<Self> {
        if removed_split.pairs.is_empty() {
            return None;
        }

        let removed_split_nodes: Vec<String> = removed_split
            .pairs
            .iter()
            .map(|p| split_pair_node_name(&removed_split.id, &p.id))
            .collect();
        let (baseline_other_sinks, baseline_parent_index) =
            capture_baseline_hardware_sinks(snapshot, &removed_split.device_match);
        let removed_was_pro_audio =
            removed_split.profile_mode != "current" && removed_split.profile_mode != "keep";
        let label = if removed_split.device_label.trim().is_empty() {
            "Removing stereo split…".to_string()
        } else {
            format!("Removing stereo split for {}…", removed_split.device_label)
        };

        Some(Self {
            kind: SplitTransitionKind::Removing {
                parent_device_match: removed_split.device_match.clone(),
                removed_split_nodes,
                removed_was_pro_audio,
            },
            status_label: label,
            baseline_other_sinks,
            baseline_parent_index,
            wp_restarting: None,
            policy_completed_at: None,
            saw_wp_cycle: false,
            aborted: false,
            target_fallback_since: None,
            other_sinks_wait_since: None,
            volume_wait_since: None,
            ready_since: None,
            min_until: now + SPLIT_TRANSITION_MIN_DURATION,
            expires_at: now + SPLIT_TRANSITION_HARD_TIMEOUT,
        })
    }

    /// Records the outcome of `kanso-audio-router apply-policy` and `reload`.
    ///
    /// Pass `wp_changed = true` when WirePlumber's drop-in changed and `wireplumber.service`
    /// is restarting; pass `reload_ok = false` if the router daemon is inactive so the
    /// transition aborts cleanly instead of waiting until timeout.
    pub fn notify_policy_result(&mut self, wp_changed: bool, reload_ok: bool, now: Instant) {
        if !reload_ok {
            self.aborted = true;
            return;
        }
        self.wp_restarting = Some(wp_changed);
        self.policy_completed_at = Some(now);
    }

    pub fn parent_device_match(&self) -> &str {
        match &self.kind {
            SplitTransitionKind::Applying {
                parent_device_match,
                ..
            }
            | SplitTransitionKind::Removing {
                parent_device_match,
                ..
            } => parent_device_match,
        }
    }
}

fn capture_baseline_hardware_sinks(
    snapshot: &SoundSnapshot,
    parent_device_match: &str,
) -> (HashMap<String, u32>, Option<u32>) {
    let mut others = HashMap::new();
    let mut parent_idx = None;
    for sink in &snapshot.sinks {
        if sink.kanso_managed || is_dummy_sink(sink) {
            continue;
        }
        if device_id_matches(
            parent_device_match,
            &sink.device_bus_id,
            &sink.name,
            &sink.device_serial,
        ) {
            if parent_idx.is_none() {
                parent_idx = Some(sink.index);
            }
        } else {
            others.insert(sink.name.clone(), sink.index);
        }
    }
    (others, parent_idx)
}

/// Sorts visible output sinks so Kanso split pairs from the same hardware interface
/// stay grouped together in their exact configured Split Builder order (`pairs[0]`,
/// `pairs[1]`, ...) regardless of asynchronous PipeWire node ID assignment.
pub fn sort_output_sinks_for_display(sinks: &mut [AudioSink], routing: &AudioRoutingConfig) {
    let mut split_positions: HashMap<String, (usize, usize)> = HashMap::new();
    for (split_idx, split) in routing.output_splits.iter().enumerate() {
        for (pair_idx, pair) in split.pairs.iter().enumerate() {
            split_positions.insert(
                split_pair_node_name(&split.id, &pair.id),
                (split_idx, pair_idx),
            );
        }
    }
    if split_positions.is_empty() {
        return;
    }

    // Anchor each split group at the lowest live PipeWire index among its visible pairs
    // so non-split devices stay in their natural order while split pairs stay adjacent.
    let mut group_anchor: HashMap<usize, u32> = HashMap::new();
    for sink in sinks.iter() {
        if let Some(&(split_idx, _)) = split_positions.get(&sink.name) {
            group_anchor
                .entry(split_idx)
                .and_modify(|min_idx| *min_idx = (*min_idx).min(sink.index))
                .or_insert(sink.index);
        }
    }

    sinks.sort_by_key(|sink| {
        if let Some(&(split_idx, pair_idx)) = split_positions.get(&sink.name) {
            let anchor = group_anchor.get(&split_idx).copied().unwrap_or(sink.index);
            (anchor, 0u8, split_idx, pair_idx, sink.index)
        } else {
            (sink.index, 1u8, usize::MAX, usize::MAX, sink.index)
        }
    });
}

/// Evaluates whether an active [`SplitTransition`] is ready to reveal the settled
/// output devices list and trigger the glare highlight on the changed device row(s).
pub fn evaluate_split_transition(
    slot: &mut Option<SplitTransition>,
    snapshot: &SoundSnapshot,
    pending_volumes: &[PendingSplitVolumeSync],
    now: Instant,
) -> SplitTransitionStep {
    let Some(tr) = slot.as_mut() else {
        return SplitTransitionStep::Idle;
    };

    if tr.aborted {
        *slot = None;
        return SplitTransitionStep::Completed {
            highlight_nodes: Vec::new(),
        };
    }

    if now >= tr.expires_at {
        let highlight_nodes = collect_transition_highlights(tr, snapshot);
        *slot = None;
        return SplitTransitionStep::Completed { highlight_nodes };
    }

    // Track whether WirePlumber teardown/recreate has occurred yet.
    if snapshot.connected && !tr.saw_wp_cycle {
        let parent_match = tr.parent_device_match().to_string();
        let dummy_or_empty = has_only_dummy_or_no_sinks(snapshot);
        let other_cycled = tr.baseline_other_sinks.iter().any(|(name, old_idx)| {
            snapshot
                .sinks
                .iter()
                .find(|s| s.name == *name)
                .is_none_or(|s| s.index != *old_idx)
        });
        let parent_cycled = tr.baseline_parent_index.is_some_and(|old_idx| {
            snapshot
                .sinks
                .iter()
                .find(|s| {
                    !s.kanso_managed
                        && !is_dummy_sink(s)
                        && device_id_matches(
                            &parent_match,
                            &s.device_bus_id,
                            &s.name,
                            &s.device_serial,
                        )
                })
                .is_none_or(|s| s.index != old_idx)
        });
        if dummy_or_empty || other_cycled || parent_cycled {
            tr.saw_wp_cycle = true;
        }
    }

    if !snapshot.connected || has_only_dummy_or_no_sinks(snapshot) {
        tr.ready_since = None;
        return SplitTransitionStep::Pending;
    }

    // Wait for `apply-policy` + `reload` to finish reporting whether WirePlumber restarted.
    let wp_ready = match tr.wp_restarting {
        None => false,
        Some(false) => true,
        Some(true) => {
            tr.saw_wp_cycle
                || tr
                    .policy_completed_at
                    .is_some_and(|t| now.duration_since(t) >= SPLIT_TRANSITION_WP_FALLBACK)
        }
    };
    if !wp_ready {
        tr.ready_since = None;
        return SplitTransitionStep::Pending;
    }

    // Check primary target nodes (new split sinks for Applying, restored hardware parent for Removing).
    let target_ready = match &tr.kind {
        SplitTransitionKind::Applying {
            expected_split_nodes,
            expected_descriptions,
            expect_pro_audio,
            ..
        } => {
            let mut all_present_and_named = true;
            let mut all_on_pro = true;
            for node_name in expected_split_nodes {
                if let Some(sink) = snapshot.sinks.iter().find(|s| s.name == *node_name) {
                    if let Some(exp_desc) = expected_descriptions.get(node_name) {
                        if sink.description != *exp_desc {
                            all_present_and_named = false;
                        }
                    }
                    if *expect_pro_audio && !is_pro_audio_node_name(&sink.kanso_parent_node) {
                        all_on_pro = false;
                    }
                } else {
                    all_present_and_named = false;
                    all_on_pro = false;
                }
            }
            if !all_present_and_named {
                tr.target_fallback_since = None;
                false
            } else if all_on_pro {
                true
            } else {
                let since = *tr.target_fallback_since.get_or_insert(now);
                now.duration_since(since) >= SPLIT_TRANSITION_PRO_FALLBACK
            }
        }
        SplitTransitionKind::Removing {
            parent_device_match,
            removed_split_nodes,
            removed_was_pro_audio,
        } => {
            let any_removed_still_live = snapshot
                .sinks
                .iter()
                .any(|s| removed_split_nodes.iter().any(|n| n == &s.name));
            let parent_sink = snapshot.sinks.iter().find(|s| {
                !s.kanso_managed
                    && !is_dummy_sink(s)
                    && device_id_matches(
                        parent_device_match,
                        &s.device_bus_id,
                        &s.name,
                        &s.device_serial,
                    )
            });
            if any_removed_still_live {
                tr.target_fallback_since = None;
                false
            } else if let Some(parent) = parent_sink {
                if !*removed_was_pro_audio || !is_pro_audio_node_name(&parent.name) {
                    true
                } else {
                    let since = *tr.target_fallback_since.get_or_insert(now);
                    now.duration_since(since) >= SPLIT_TRANSITION_PRO_FALLBACK
                }
            } else {
                tr.target_fallback_since = None;
                false
            }
        }
    };
    if !target_ready {
        tr.ready_since = None;
        return SplitTransitionStep::Pending;
    }

    // Ensure all other non-parent hardware sinks have also returned from WirePlumber restart.
    let all_others_present = tr
        .baseline_other_sinks
        .keys()
        .all(|name| snapshot.sinks.iter().any(|s| s.name == *name));
    if !all_others_present {
        let since = *tr.other_sinks_wait_since.get_or_insert(now);
        if now.duration_since(since) < SPLIT_TRANSITION_OTHER_SINKS_FALLBACK {
            tr.ready_since = None;
            return SplitTransitionStep::Pending;
        }
    }

    // Wait for inherited volume sync to finish confirming before revealing the rows.
    let parent_match = tr.parent_device_match();
    let volume_pending = pending_volumes
        .iter()
        .any(|p| p.parent_device_match() == parent_match);
    if volume_pending {
        let since = *tr.volume_wait_since.get_or_insert(now);
        if now.duration_since(since) < SPLIT_TRANSITION_VOLUME_FALLBACK {
            tr.ready_since = None;
            return SplitTransitionStep::Pending;
        }
    }

    // Brief settle debounce + minimum visual duration so the reveal is crisp and atomic.
    let ready_at = *tr.ready_since.get_or_insert(now);
    if now < tr.min_until || now.duration_since(ready_at) < SPLIT_TRANSITION_SETTLE_DEBOUNCE {
        return SplitTransitionStep::Pending;
    }

    let highlight_nodes = collect_transition_highlights(tr, snapshot);
    *slot = None;
    SplitTransitionStep::Completed { highlight_nodes }
}

fn collect_transition_highlights(tr: &SplitTransition, snapshot: &SoundSnapshot) -> Vec<String> {
    match &tr.kind {
        SplitTransitionKind::Applying {
            highlight_nodes, ..
        } => highlight_nodes
            .iter()
            .filter(|name| snapshot.sinks.iter().any(|s| s.name == **name))
            .cloned()
            .collect(),
        SplitTransitionKind::Removing {
            parent_device_match,
            ..
        } => snapshot
            .sinks
            .iter()
            .filter(|s| {
                !s.kanso_managed
                    && !is_dummy_sink(s)
                    && device_id_matches(
                        parent_device_match,
                        &s.device_bus_id,
                        &s.name,
                        &s.device_serial,
                    )
            })
            .map(|s| s.name.clone())
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::{AudioChannel, AudioServerInfo, DeviceState};
    use tempfile::TempDir;

    fn mk_snap(default_sink: &str, sinks: Vec<AudioSink>) -> SoundSnapshot {
        SoundSnapshot {
            connected: true,
            server: AudioServerInfo {
                default_sink_name: default_sink.to_string(),
                ..AudioServerInfo::default()
            },
            sinks,
            ..SoundSnapshot::default()
        }
    }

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

    #[test]
    fn split_inherits_original_volume_across_pro_audio_profile_switch() {
        let now = Instant::now();
        let bus = "usb-PreSonus_Studio_26c_0132BE51-00";

        // Original hardware sink at 35% volume, unmuted, active default
        let mut orig = mk_sink(
            10,
            "alsa_output.usb-PreSonus_Studio_26c_0132BE51-00.analog-surround-40",
            "Studio 26c Analog Surround 4.0",
            bus,
            4,
            false,
        );
        orig.volume_percent = 35;
        orig.muted = false;

        let snap_before = mk_snap(&orig.name, vec![orig.clone()]);

        let split = build_default_stereo_pairs(bus, "Studio 26c", 4);
        let sync = PendingSplitVolumeSync::for_split_applied(
            &snap_before,
            &split,
            None,
            Some(&orig.name),
            true,
            now,
        )
        .expect("should create pending split volume sync");

        let mut pending = Vec::new();
        enqueue_pending_split_volume_sync(&mut pending, sync);

        let main_node = split_pair_node_name(&split.id, &split.pairs[0].id);
        let line_node = split_pair_node_name(&split.id, &split.pairs[1].id);

        // Phase 1: Temporary split sinks appear on analog-surround-40 before WirePlumber switches to Pro Audio
        let mut tmp_main = mk_sink(20, &main_node, "Studio 26c Main Out (1-2)", "", 2, true);
        tmp_main.kanso_parent_node = orig.name.clone();
        let mut tmp_line = mk_sink(21, &line_node, "Studio 26c Line Out (3-4)", "", 2, true);
        tmp_line.kanso_parent_node = orig.name.clone();

        let snap_tmp = mk_snap(
            &orig.name,
            vec![orig.clone(), tmp_main.clone(), tmp_line.clone()],
        );
        let actions1 = reconcile_pending_split_volumes(&mut pending, &snap_tmp, now);
        assert!(actions1.contains(&SplitVolumeAction::ApplySinkVolume {
            sink_index: 20,
            sink_name: main_node.clone(),
            volume_percent: 35,
            muted: false,
            balance: 0.0,
        }));
        assert!(actions1.contains(&SplitVolumeAction::ApplySinkVolume {
            sink_index: 21,
            sink_name: line_node.clone(),
            volume_percent: 35,
            muted: false,
            balance: 0.0,
        }));
        // Must NOT normalize analog-surround-40 while waiting for pro-audio switch!
        assert!(!actions1
            .iter()
            .any(|a| matches!(a, SplitVolumeAction::NormalizeParentUnity { .. })));
        assert_eq!(pending.len(), 1);

        // Phase 2: WirePlumber switches to Pro Audio -> pro-output-0 appears at 100%,
        // and kanso-audio-router recreates the split sinks with new indices 30 & 31 at 100%!
        let mut pro_parent = mk_sink(
            29,
            "alsa_output.usb-PreSonus_Studio_26c_0132BE51-00.pro-output-0",
            "Studio 26c Pro",
            bus,
            4,
            false,
        );
        pro_parent.volume_percent = 100;
        let mut pro_main = mk_sink(30, &main_node, "Studio 26c Main Out (1-2)", "", 2, true);
        pro_main.kanso_parent_node = pro_parent.name.clone();
        let mut pro_line = mk_sink(31, &line_node, "Studio 26c Line Out (3-4)", "", 2, true);
        pro_line.kanso_parent_node = pro_parent.name.clone();

        let snap_pro = mk_snap(
            &main_node,
            vec![pro_parent.clone(), pro_main.clone(), pro_line.clone()],
        );
        let actions2 = reconcile_pending_split_volumes(
            &mut pending,
            &snap_pro,
            now + Duration::from_millis(600),
        );
        assert_eq!(actions2.len(), 2);
        assert!(actions2.contains(&SplitVolumeAction::ApplySinkVolume {
            sink_index: 30,
            sink_name: main_node.clone(),
            volume_percent: 35,
            muted: false,
            balance: 0.0,
        }));
        assert!(actions2.contains(&SplitVolumeAction::ApplySinkVolume {
            sink_index: 31,
            sink_name: line_node.clone(),
            volume_percent: 35,
            muted: false,
            balance: 0.0,
        }));
        assert_eq!(pending.len(), 1);

        // Phase 3: Confirmation snapshot arrives with both Pro Audio split sinks at 35% -> done!
        pro_main.volume_percent = 35;
        pro_line.volume_percent = 35;
        let snap_done = mk_snap(&main_node, vec![pro_parent, pro_main, pro_line]);
        let actions3 = reconcile_pending_split_volumes(
            &mut pending,
            &snap_done,
            now + Duration::from_millis(700),
        );
        assert!(actions3.is_empty());
        assert!(pending.is_empty());
    }

    #[test]
    fn keep_current_profile_normalizes_hidden_parent_only_after_splits_confirm() {
        let now = Instant::now();
        let bus = "usb-PreSonus_Studio_26c_0132BE51-00";

        let mut orig = mk_sink(
            10,
            "alsa_output.usb-PreSonus_Studio_26c_0132BE51-00.analog-surround-40",
            "Studio 26c Analog Surround 4.0",
            bus,
            4,
            false,
        );
        orig.volume_percent = 35;
        orig.muted = true;

        let snap_before = mk_snap(&orig.name, vec![orig.clone()]);

        let mut split = build_default_stereo_pairs(bus, "Studio 26c", 4);
        split.profile_mode = "current".to_string();

        let sync = PendingSplitVolumeSync::for_split_applied(
            &snap_before,
            &split,
            None,
            Some(&orig.name),
            true,
            now,
        )
        .unwrap();
        let mut pending = vec![sync];

        let main_node = split_pair_node_name(&split.id, &split.pairs[0].id);
        let line_node = split_pair_node_name(&split.id, &split.pairs[1].id);
        let mut s_main = mk_sink(20, &main_node, "Main Out (1-2)", "", 2, true);
        s_main.kanso_parent_node = orig.name.clone();
        let mut s_line = mk_sink(21, &line_node, "Line Out (3-4)", "", 2, true);
        s_line.kanso_parent_node = orig.name.clone();

        // Snapshot 1: split sinks appear at 100% while parent is still default -> set splits to 35%+muted and switch default, do NOT raise parent yet.
        let snap1 = mk_snap(
            &orig.name,
            vec![orig.clone(), s_main.clone(), s_line.clone()],
        );
        let a1 = reconcile_pending_split_volumes(&mut pending, &snap1, now);
        assert!(a1.contains(&SplitVolumeAction::ApplySinkVolume {
            sink_index: 20,
            sink_name: main_node.clone(),
            volume_percent: 35,
            muted: true,
            balance: 0.0,
        }));
        assert!(a1.contains(&SplitVolumeAction::SetDefaultSink {
            sink_name: main_node.clone(),
        }));
        assert!(!a1
            .iter()
            .any(|a| matches!(a, SplitVolumeAction::NormalizeParentUnity { .. })));

        // Snapshot 2: split sinks confirmed at 35%+muted and default moved away -> NOW normalize hidden parent to 100% unity!
        s_main.volume_percent = 35;
        s_main.muted = true;
        s_line.volume_percent = 35;
        s_line.muted = true;
        let snap2 = mk_snap(
            &main_node,
            vec![orig.clone(), s_main.clone(), s_line.clone()],
        );
        let a2 =
            reconcile_pending_split_volumes(&mut pending, &snap2, now + Duration::from_millis(200));
        assert_eq!(
            a2,
            vec![SplitVolumeAction::NormalizeParentUnity {
                sink_index: 10,
                sink_name: orig.name.clone(),
            }]
        );

        // Snapshot 3: parent confirmed at 100% unmuted -> complete!
        orig.volume_percent = 100;
        orig.muted = false;
        let snap3 = mk_snap(&main_node, vec![orig, s_main, s_line]);
        let a3 =
            reconcile_pending_split_volumes(&mut pending, &snap3, now + Duration::from_millis(300));
        assert!(a3.is_empty());
        assert!(pending.is_empty());
    }

    #[test]
    fn removing_split_restores_parent_volume_and_user_adjust_cancels_sync() {
        let now = Instant::now();
        let bus = "usb-PreSonus_Studio_26c_0132BE51-00";
        let mut split = build_default_stereo_pairs(bus, "Studio 26c", 4);
        split.profile_mode = "current".to_string();

        let main_node = split_pair_node_name(&split.id, &split.pairs[0].id);
        let mut parent = mk_sink(
            10,
            "alsa_output.usb-PreSonus_Studio_26c_0132BE51-00.analog-surround-40",
            "Studio 26c Analog Surround 4.0",
            bus,
            4,
            false,
        );
        parent.volume_percent = 100;

        let mut s_main = mk_sink(20, &main_node, "Main Out (1-2)", "", 2, true);
        s_main.volume_percent = 28;

        let snap_before_remove = mk_snap(&main_node, vec![parent.clone(), s_main.clone()]);
        let sync = PendingSplitVolumeSync::for_split_removed(&snap_before_remove, &split, now)
            .expect("should build remove sync");
        let mut pending = vec![sync];

        // While split sink still exists, do not touch parent yet.
        let a0 = reconcile_pending_split_volumes(&mut pending, &snap_before_remove, now);
        assert!(a0.is_empty());
        assert_eq!(pending.len(), 1);

        // Once split sinks disappear, restore parent from 100% back to 28%.
        let snap_after_remove = mk_snap(&parent.name, vec![parent.clone()]);
        let a1 = reconcile_pending_split_volumes(
            &mut pending,
            &snap_after_remove,
            now + Duration::from_millis(150),
        );
        assert_eq!(
            a1,
            vec![SplitVolumeAction::ApplySinkVolume {
                sink_index: 10,
                sink_name: parent.name.clone(),
                volume_percent: 28,
                muted: false,
                balance: 0.0,
            }]
        );

        // If user manually drags slider on parent, sync cancels and never overwrites it.
        mark_sink_user_adjusted(&mut pending, 10, &parent.name);
        parent.volume_percent = 60;
        let parent_name = parent.name.clone();
        let snap_user = mk_snap(&parent_name, vec![parent]);
        let a2 = reconcile_pending_split_volumes(
            &mut pending,
            &snap_user,
            now + Duration::from_millis(350),
        );
        assert!(a2.is_empty());
        assert!(pending.is_empty());
    }

    #[test]
    fn split_transition_hides_dummy_output_and_completes_with_glare_targets() {
        let now = Instant::now();
        let bus = "usb-PreSonus_Studio_26c_0132BE51-00";

        let studio = mk_sink(
            10,
            "alsa_output.usb-PreSonus_Studio_26c_0132BE51-00.analog-surround-40",
            "Studio 26c Analog Surround 4.0",
            bus,
            4,
            false,
        );
        let speakers = mk_sink(
            11,
            "alsa_output.usb-Generic_USB_Audio-00.HiFi__Speaker__sink",
            "USB Audio Speakers",
            "usb-Generic_USB_Audio-00",
            2,
            false,
        );
        let snap_before = mk_snap(&studio.name, vec![studio.clone(), speakers.clone()]);
        let split = build_default_stereo_pairs(bus, "Studio 26c", 4);
        let main_node = split_pair_node_name(&split.id, &split.pairs[0].id);
        let line_node = split_pair_node_name(&split.id, &split.pairs[1].id);

        let mut slot = SplitTransition::for_applying(&snap_before, &split, None, now);
        assert!(slot.is_some());

        // Policy says WirePlumber is restarting.
        slot.as_mut()
            .unwrap()
            .notify_policy_result(true, true, now + Duration::from_millis(20));

        // Phase 1: WirePlumber tears down all devices and only Dummy Output (auto_null) remains.
        let dummy = mk_sink(99, "auto_null", "Dummy Output", "", 2, false);
        let snap_dummy = mk_snap("auto_null", vec![dummy]);
        assert_eq!(
            evaluate_split_transition(
                &mut slot,
                &snap_dummy,
                &[],
                now + Duration::from_millis(300)
            ),
            SplitTransitionStep::Pending
        );

        // Phase 2: Pro Audio parent + both split sinks appear, but other USB sink hasn't returned yet.
        let mut pro_parent = mk_sink(
            29,
            "alsa_output.usb-PreSonus_Studio_26c_0132BE51-00.pro-output-0",
            "Studio 26c Pro",
            bus,
            4,
            false,
        );
        pro_parent.volume_percent = 100;
        let mut pro_main = mk_sink(30, &main_node, &split.pairs[0].name, "", 2, true);
        pro_main.kanso_parent_node = pro_parent.name.clone();
        let mut pro_line = mk_sink(31, &line_node, &split.pairs[1].name, "", 2, true);
        pro_line.kanso_parent_node = pro_parent.name.clone();

        let snap_partial = mk_snap(
            &main_node,
            vec![pro_parent.clone(), pro_main.clone(), pro_line.clone()],
        );
        assert_eq!(
            evaluate_split_transition(
                &mut slot,
                &snap_partial,
                &[],
                now + Duration::from_millis(900)
            ),
            SplitTransitionStep::Pending
        );

        // Phase 3: Other USB sink returns with a new index (32); first ready evaluation arms settle debounce.
        let speakers_new = mk_sink(
            32,
            "alsa_output.usb-Generic_USB_Audio-00.HiFi__Speaker__sink",
            "USB Audio Speakers",
            "usb-Generic_USB_Audio-00",
            2,
            false,
        );
        let snap_ready = mk_snap(
            &main_node,
            vec![pro_parent, pro_main, pro_line, speakers_new],
        );
        assert_eq!(
            evaluate_split_transition(
                &mut slot,
                &snap_ready,
                &[],
                now + Duration::from_millis(1000)
            ),
            SplitTransitionStep::Pending
        );

        // Phase 4: After 160ms settle debounce, transition completes with both new split rows highlighted!
        assert_eq!(
            evaluate_split_transition(
                &mut slot,
                &snap_ready,
                &[],
                now + Duration::from_millis(1200)
            ),
            SplitTransitionStep::Completed {
                highlight_nodes: vec![main_node, line_node],
            }
        );
        assert!(slot.is_none());
    }

    #[test]
    fn removing_split_transition_waits_for_restored_hardware_sink_and_highlights_it() {
        let now = Instant::now();
        let bus = "usb-PreSonus_Studio_26c_0132BE51-00";
        let split = build_default_stereo_pairs(bus, "Studio 26c", 4);
        let main_node = split_pair_node_name(&split.id, &split.pairs[0].id);
        let line_node = split_pair_node_name(&split.id, &split.pairs[1].id);

        let pro_parent = mk_sink(
            29,
            "alsa_output.usb-PreSonus_Studio_26c_0132BE51-00.pro-output-0",
            "Studio 26c Pro",
            bus,
            4,
            false,
        );
        let s_main = mk_sink(30, &main_node, &split.pairs[0].name, "", 2, true);
        let s_line = mk_sink(31, &line_node, &split.pairs[1].name, "", 2, true);
        let speakers = mk_sink(
            32,
            "alsa_output.usb-Generic_USB_Audio-00.HiFi__Speaker__sink",
            "USB Audio Speakers",
            "usb-Generic_USB_Audio-00",
            2,
            false,
        );

        let snap_split = mk_snap(
            &main_node,
            vec![pro_parent.clone(), s_main, s_line, speakers.clone()],
        );
        let mut slot = SplitTransition::for_removing(&snap_split, &split, now);
        slot.as_mut()
            .unwrap()
            .notify_policy_result(true, true, now + Duration::from_millis(20));

        // Even if split nodes unload before WirePlumber restarts, pro-output-0 stays pending!
        let pro_parent_name = pro_parent.name.clone();
        let snap_pre_wp = mk_snap(&pro_parent_name, vec![pro_parent, speakers]);
        assert_eq!(
            evaluate_split_transition(
                &mut slot,
                &snap_pre_wp,
                &[],
                now + Duration::from_millis(60)
            ),
            SplitTransitionStep::Pending
        );

        // WirePlumber restarts -> standard analog-surround-40 and speakers return with fresh indices.
        let restored = mk_sink(
            40,
            "alsa_output.usb-PreSonus_Studio_26c_0132BE51-00.analog-surround-40",
            "Studio 26c Analog Surround 4.0",
            bus,
            4,
            false,
        );
        let speakers_new = mk_sink(
            41,
            "alsa_output.usb-Generic_USB_Audio-00.HiFi__Speaker__sink",
            "USB Audio Speakers",
            "usb-Generic_USB_Audio-00",
            2,
            false,
        );
        let snap_restored = mk_snap(&restored.name, vec![restored.clone(), speakers_new]);

        // First evaluation marks ready_since
        assert_eq!(
            evaluate_split_transition(
                &mut slot,
                &snap_restored,
                &[],
                now + Duration::from_millis(900)
            ),
            SplitTransitionStep::Pending
        );
        // After settle debounce -> completes and highlights the restored hardware sink!
        assert_eq!(
            evaluate_split_transition(
                &mut slot,
                &snap_restored,
                &[],
                now + Duration::from_millis(1100)
            ),
            SplitTransitionStep::Completed {
                highlight_nodes: vec![restored.name],
            }
        );
        assert!(slot.is_none());
    }

    #[test]
    fn sort_output_sinks_preserves_split_builder_pair_order() {
        let bus = "usb-PreSonus_Studio_26c_0132BE51-00";
        let split = build_default_stereo_pairs(bus, "Studio 26c", 4);
        let main_node = split_pair_node_name(&split.id, &split.pairs[0].id);
        let line_node = split_pair_node_name(&split.id, &split.pairs[1].id);

        let mut cfg = AudioRoutingConfig::default();
        cfg.output_splits.push(split);

        let spdif = mk_sink(
            8051,
            "alsa_output.usb-Generic_USB_Audio-00.HiFi__SPDIF__sink",
            "USB Audio S/PDIF Output",
            "usb-Generic_USB_Audio-00",
            2,
            false,
        );
        // Simulate PipeWire assigning a lower index (8112) to Line Out (3-4) than Main Out (1-2) (8114).
        let line = mk_sink(8112, &line_node, "Studio 26c Line Out (3-4)", "", 2, true);
        let main = mk_sink(8114, &main_node, "Studio 26c Main Out (1-2)", "", 2, true);

        let mut visible = vec![spdif, line, main];
        sort_output_sinks_for_display(&mut visible, &cfg);
        let names: Vec<&str> = visible.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "alsa_output.usb-Generic_USB_Audio-00.HiFi__SPDIF__sink",
                main_node.as_str(),
                line_node.as_str(),
            ]
        );
    }

    #[test]
    fn pro_audio_preview_inherits_volume_and_filters_cards_cleanly() {
        use crate::sound::AudioCardProfile;

        let now = Instant::now();
        let bus = "usb-PreSonus_Studio_1824c-00";
        let mut orig = mk_sink(
            10,
            "alsa_output.usb-PreSonus_Studio_1824c-00.analog-surround-71",
            "Studio 1824c Analog Surround 7.1",
            bus,
            8,
            false,
        );
        orig.volume_percent = 35;
        orig.muted = false;

        let card_71 = AudioCard {
            index: 1,
            name: format!("alsa_card.{bus}"),
            description: "Studio 1824c".to_string(),
            driver: "alsa".to_string(),
            bus: "usb".to_string(),
            icon_name: "audio-card".to_string(),
            active_profile: Some("output:analog-surround-71".to_string()),
            device_bus_id: bus.to_string(),
            device_serial: String::new(),
            alsa_components: String::new(),
            is_bluetooth: false,
            has_pro_audio: true,
            profiles: vec![AudioCardProfile {
                name: "pro-audio".to_string(),
                description: "Pro Audio".to_string(),
                n_sinks: 1,
                n_sources: 1,
                priority: 1,
                available: true,
            }],
            ports: Vec::new(),
        };

        let mut snap_before = mk_snap(&orig.name, vec![orig.clone()]);
        snap_before.cards.push(card_71);

        assert!(find_card_for_pro_audio_preview(&snap_before, bus, Some(1)).is_some());
        // Already has an 8ch sink, so not listed in 2ch fallback picker candidates.
        assert!(find_pro_audio_preview_candidates(&snap_before).is_empty());

        let sync =
            PendingSplitVolumeSync::for_pro_audio_preview(&snap_before, bus, Some(&orig.name), now)
                .expect("should build preview volume sync");
        let mut pending = vec![sync];

        let mut pro_sink = mk_sink(
            20,
            "alsa_output.usb-PreSonus_Studio_1824c-00.pro-output-0",
            "Studio 1824c Pro",
            bus,
            18,
            false,
        );
        pro_sink.volume_percent = 100;
        let snap_after = mk_snap("other_sink", vec![pro_sink.clone()]);

        let actions = reconcile_pending_split_volumes(
            &mut pending,
            &snap_after,
            now + Duration::from_millis(80),
        );
        assert!(actions.contains(&SplitVolumeAction::SetDefaultSink {
            sink_name: pro_sink.name.clone(),
        }));
        assert!(actions.contains(&SplitVolumeAction::ApplySinkVolume {
            sink_index: 20,
            sink_name: pro_sink.name.clone(),
            volume_percent: 35,
            muted: false,
            balance: 0.0,
        }));
        assert_eq!(pending.len(), 1);

        pro_sink.volume_percent = 35;
        let pro_sink_name = pro_sink.name.clone();
        let snap_confirmed = mk_snap(&pro_sink_name, vec![pro_sink]);
        let actions2 = reconcile_pending_split_volumes(
            &mut pending,
            &snap_confirmed,
            now + Duration::from_millis(160),
        );
        assert!(actions2.is_empty());
        assert!(pending.is_empty());
    }

    #[test]
    fn run_command_with_timeout_drains_large_stdout_without_pipe_deadlock() {
        let res = run_command_with_timeout(
            "sh",
            &[
                "-c",
                "head -c 204800 /dev/zero | tr '\\0' 'A'; head -c 131072 /dev/zero | tr '\\0' 'B' >&2",
            ],
            2000,
        )
        .expect("large stdout/stderr command must not deadlock or time out");

        assert!(res.success);
        assert_eq!(res.stdout.len(), 204_800);
        assert!(res.stdout.bytes().all(|b| b == b'A'));
        assert_eq!(res.stderr.len(), 131_072);
        assert!(res.stderr.bytes().all(|b| b == b'B'));
    }
}
