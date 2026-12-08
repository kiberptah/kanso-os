use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CONFIG_SCHEMA_VERSION: u32 = 1;
pub const RNNOISE_LADSPA_PATH: &str = "/usr/lib/ladspa/librnnoise_ladspa.so";

fn default_version() -> u32 {
    CONFIG_SCHEMA_VERSION
}

fn default_true() -> bool {
    true
}

fn default_vad_threshold() -> u32 {
    50
}

fn default_pair_icon() -> String {
    "audio-speakers-symbolic".to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LdacQuality {
    #[default]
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LatencyPreset {
    #[default]
    Dynamic,
    Balanced,
    Low,
    Pro,
}

impl LatencyPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dynamic => "dynamic",
            Self::Balanced => "balanced",
            Self::Low => "low",
            Self::Pro => "pro",
        }
    }

    /// Maps the preset to PipeWire's `clock.force-quantum` setting.
    pub fn force_quantum(self) -> u32 {
        match self {
            Self::Dynamic => 0,
            Self::Balanced => 512,
            Self::Low => 256,
            Self::Pro => 128,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProfileMode {
    #[default]
    ProAudio,
    Current,
}

impl ProfileMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProAudio => "pro-audio",
            Self::Current => "current",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputSplitMode {
    #[default]
    Mono,
    Stereo,
}

impl InputSplitMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mono => "mono",
            Self::Stereo => "stereo",
        }
    }

    pub fn expected_channels(self) -> usize {
        match self {
            Self::Mono => 1,
            Self::Stereo => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VirtualChannelRole {
    Game,
    Chat,
    Media,
    Stream,
    #[default]
    Custom,
}

impl VirtualChannelRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Game => "game",
            Self::Chat => "chat",
            Self::Media => "media",
            Self::Stream => "stream",
            Self::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioPolicy {
    #[serde(default = "default_true")]
    pub block_webrtc_agc: bool,
    pub bluetooth_autoswitch_hfp: bool,
    pub bluetooth_ldac_quality: LdacQuality,
    pub bluetooth_disable_le_audio: bool,
    pub latency_preset: LatencyPreset,
    #[serde(default = "default_true")]
    pub hide_split_parent_nodes: bool,
}

impl Default for AudioPolicy {
    fn default() -> Self {
        Self {
            block_webrtc_agc: true,
            bluetooth_autoswitch_hfp: false,
            bluetooth_ldac_quality: LdacQuality::Auto,
            bluetooth_disable_le_audio: false,
            latency_preset: LatencyPreset::Dynamic,
            hide_split_parent_nodes: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputSplitPair {
    pub id: String,
    pub name: String,
    #[serde(default = "default_pair_icon")]
    pub icon: String,
    pub channels: Vec<u32>,
}

impl Default for OutputSplitPair {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            icon: default_pair_icon(),
            channels: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputSplit {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub device_match: String,
    pub device_label: String,
    pub profile_mode: ProfileMode,
    #[serde(default = "default_true")]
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
            profile_mode: ProfileMode::ProAudio,
            hide_parent: true,
            pairs: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputSplit {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub device_match: String,
    pub device_label: String,
    pub name: String,
    pub mode: InputSplitMode,
    pub channels: Vec<u32>,
}

impl Default for InputSplit {
    fn default() -> Self {
        Self {
            id: String::new(),
            enabled: true,
            device_match: String::new(),
            device_label: String::new(),
            name: String::new(),
            mode: InputSplitMode::Mono,
            channels: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MirrorRoute {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub name: String,
    pub targets: Vec<String>,
    #[serde(default = "default_true")]
    pub latency_compensate: bool,
}

impl Default for MirrorRoute {
    fn default() -> Self {
        Self {
            id: String::new(),
            enabled: true,
            name: String::new(),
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
    #[serde(default = "default_true")]
    pub noise_suppression: bool,
    #[serde(default = "default_vad_threshold")]
    pub vad_threshold: u32,
}

impl Default for VoiceProcessingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            target_source: String::new(),
            echo_cancel: false,
            noise_suppression: true,
            vad_threshold: default_vad_threshold(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VirtualChannel {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub name: String,
    pub role: VirtualChannelRole,
    pub target_sink: String,
}

impl Default for VirtualChannel {
    fn default() -> Self {
        Self {
            id: String::new(),
            enabled: true,
            name: String::new(),
            role: VirtualChannelRole::Custom,
            target_sink: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioRoutingConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    pub policy: AudioPolicy,
    pub device_quirks: Vec<DeviceQuirk>,
    pub output_splits: Vec<OutputSplit>,
    pub input_splits: Vec<InputSplit>,
    pub mirrors: Vec<MirrorRoute>,
    pub voice_processing: VoiceProcessingConfig,
    pub virtual_channels: Vec<VirtualChannel>,
}

impl Default for AudioRoutingConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_SCHEMA_VERSION,
            policy: AudioPolicy::default(),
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
pub struct ValidationIssue {
    pub severity: String,
    pub field: String,
    pub message: String,
}

impl ValidationIssue {
    pub fn error(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: "error".to_string(),
            field: field.into(),
            message: message.into(),
        }
    }

    pub fn warning(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: "warning".to_string(),
            field: field.into(),
            message: message.into(),
        }
    }
}

/// Validates an [`AudioRoutingConfig`] without touching PipeWire or the filesystem.
pub fn validate_config(cfg: &AudioRoutingConfig) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();
    if cfg.version == 0 || cfg.version > CONFIG_SCHEMA_VERSION {
        issues.push(ValidationIssue::warning(
            "version",
            format!(
                "unsupported schema version {} (expected {})",
                cfg.version, CONFIG_SCHEMA_VERSION
            ),
        ));
    }

    if cfg.voice_processing.vad_threshold > 100 {
        issues.push(ValidationIssue::error(
            "voice_processing.vad_threshold",
            format!(
                "vad_threshold {} must be between 0 and 100",
                cfg.voice_processing.vad_threshold
            ),
        ));
    }
    if cfg.voice_processing.enabled
        && !cfg.voice_processing.echo_cancel
        && !cfg.voice_processing.noise_suppression
    {
        issues.push(ValidationIssue::warning(
            "voice_processing",
            "voice_processing is enabled but both echo_cancel and noise_suppression are false",
        ));
    }

    let mut seen_out_ids = std::collections::HashSet::new();
    for (idx, split) in cfg.output_splits.iter().enumerate() {
        let prefix = format!("output_splits[{idx}]");
        if split.id.trim().is_empty() {
            issues.push(ValidationIssue::error(
                format!("{prefix}.id"),
                "output split id cannot be empty",
            ));
        } else if !seen_out_ids.insert(split.id.clone()) {
            issues.push(ValidationIssue::error(
                format!("{prefix}.id"),
                format!("duplicate output split id '{}'", split.id),
            ));
        }
        if split.device_match.trim().is_empty() {
            issues.push(ValidationIssue::error(
                format!("{prefix}.device_match"),
                "device_match cannot be empty",
            ));
        }
        if split.pairs.is_empty() {
            issues.push(ValidationIssue::warning(
                format!("{prefix}.pairs"),
                "output split has no pairs configured",
            ));
        }
        let mut seen_pair_ids = std::collections::HashSet::new();
        for (pidx, pair) in split.pairs.iter().enumerate() {
            let pprefix = format!("{prefix}.pairs[{pidx}]");
            if pair.id.trim().is_empty() {
                issues.push(ValidationIssue::error(
                    format!("{pprefix}.id"),
                    "output split pair id cannot be empty",
                ));
            } else if !seen_pair_ids.insert(pair.id.clone()) {
                issues.push(ValidationIssue::error(
                    format!("{pprefix}.id"),
                    format!("duplicate pair id '{}' in split '{}'", pair.id, split.id),
                ));
            }
            if pair.channels.is_empty() {
                issues.push(ValidationIssue::error(
                    format!("{pprefix}.channels"),
                    "output split pair must specify at least one channel index",
                ));
            }
        }
    }

    let mut seen_in_ids = std::collections::HashSet::new();
    for (idx, split) in cfg.input_splits.iter().enumerate() {
        let prefix = format!("input_splits[{idx}]");
        if split.id.trim().is_empty() {
            issues.push(ValidationIssue::error(
                format!("{prefix}.id"),
                "input split id cannot be empty",
            ));
        } else if !seen_in_ids.insert(split.id.clone()) {
            issues.push(ValidationIssue::error(
                format!("{prefix}.id"),
                format!("duplicate input split id '{}'", split.id),
            ));
        }
        if split.device_match.trim().is_empty() {
            issues.push(ValidationIssue::error(
                format!("{prefix}.device_match"),
                "device_match cannot be empty",
            ));
        }
        if split.channels.is_empty() {
            issues.push(ValidationIssue::error(
                format!("{prefix}.channels"),
                "input split must specify at least one channel index",
            ));
        } else if split.channels.len() != split.mode.expected_channels() {
            issues.push(ValidationIssue::warning(
                format!("{prefix}.channels"),
                format!(
                    "input split '{}' mode '{}' expects {} channel(s), got {}",
                    split.id,
                    split.mode.as_str(),
                    split.mode.expected_channels(),
                    split.channels.len()
                ),
            ));
        }
    }

    let mut seen_mirror_ids = std::collections::HashSet::new();
    for (idx, mirror) in cfg.mirrors.iter().enumerate() {
        let prefix = format!("mirrors[{idx}]");
        if mirror.id.trim().is_empty() {
            issues.push(ValidationIssue::error(
                format!("{prefix}.id"),
                "mirror id cannot be empty",
            ));
        } else if !seen_mirror_ids.insert(mirror.id.clone()) {
            issues.push(ValidationIssue::error(
                format!("{prefix}.id"),
                format!("duplicate mirror id '{}'", mirror.id),
            ));
        }
        if mirror.targets.len() < 2 {
            issues.push(ValidationIssue::warning(
                format!("{prefix}.targets"),
                "mirror should specify at least two target sinks",
            ));
        }
    }

    let mut seen_vchan_ids = std::collections::HashSet::new();
    for (idx, vchan) in cfg.virtual_channels.iter().enumerate() {
        let prefix = format!("virtual_channels[{idx}]");
        if vchan.id.trim().is_empty() {
            issues.push(ValidationIssue::error(
                format!("{prefix}.id"),
                "virtual channel id cannot be empty",
            ));
        } else if !seen_vchan_ids.insert(vchan.id.clone()) {
            issues.push(ValidationIssue::error(
                format!("{prefix}.id"),
                format!("duplicate virtual channel id '{}'", vchan.id),
            ));
        }
    }

    for (idx, quirk) in cfg.device_quirks.iter().enumerate() {
        if quirk.match_id.trim().is_empty() {
            issues.push(ValidationIssue::error(
                format!("device_quirks[{idx}].match_id"),
                "device quirk match_id cannot be empty",
            ));
        }
    }

    issues
}

/// Resolves the user's XDG config home directory (`$XDG_CONFIG_HOME` or `$HOME/.config`).
pub fn xdg_config_home() -> PathBuf {
    if let Ok(dir) = env::var("XDG_CONFIG_HOME") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let home = env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".config")
}

/// Resolves the user's XDG state home directory (`$XDG_STATE_HOME` or `$HOME/.local/state`).
pub fn xdg_state_home() -> PathBuf {
    if let Ok(dir) = env::var("XDG_STATE_HOME") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let home = env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".local").join("state")
}

/// Canonical path to `~/.config/kanso/audio-routing.json`.
pub fn config_path() -> PathBuf {
    xdg_config_home().join("kanso").join("audio-routing.json")
}

/// Loads [`AudioRoutingConfig`] from the given path. Returns [`AudioRoutingConfig::default`]
/// if the file does not exist.
pub fn load_config_from_path(path: &Path) -> Result<AudioRoutingConfig, String> {
    match fs::read_to_string(path) {
        Ok(raw) => {
            if raw.trim().is_empty() {
                return Ok(AudioRoutingConfig::default());
            }
            serde_json::from_str::<AudioRoutingConfig>(&raw)
                .map_err(|e| format!("failed to parse {}: {e}", path.display()))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(AudioRoutingConfig::default()),
        Err(err) => Err(format!("failed to read {}: {err}", path.display())),
    }
}

/// Loads [`AudioRoutingConfig`] from [`config_path()`].
pub fn load_config() -> Result<AudioRoutingConfig, String> {
    load_config_from_path(&config_path())
}

/// Atomically writes `content` to `path` (creating parent directories as needed).
/// Returns `Ok(true)` if the file content changed on disk, `Ok(false)` if unchanged.
pub fn write_file_atomic_if_changed(path: &Path, content: &str) -> io::Result<bool> {
    if let Ok(existing) = fs::read_to_string(path) {
        if existing == content {
            return Ok(false);
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("tmpfile");
    let tmp_path = path.with_file_name(format!(".{file_name}.tmp.{}.{nanos}", std::process::id()));
    fs::write(&tmp_path, content)?;
    fs::rename(&tmp_path, path)?;
    Ok(true)
}

/// Removes `path` if it exists. Returns `Ok(true)` if a file was removed, `Ok(false)` otherwise.
pub fn remove_file_if_exists(path: &Path) -> io::Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

/// Atomically serializes and writes [`AudioRoutingConfig`] to `path`.
pub fn save_config_atomic(path: &Path, cfg: &AudioRoutingConfig) -> Result<bool, String> {
    let mut rendered = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("failed to serialize audio routing config: {e}"))?;
    rendered.push('\n');
    write_file_atomic_if_changed(path, &rendered)
        .map_err(|e| format!("failed to write {}: {e}", path.display()))
}
