use crate::config::{AudioRoutingConfig, ProfileMode};
use crate::diagnostics::{AudioThreadScheduling, GraphTimingInfo};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HardwareNode {
    pub id: u32,
    pub serial: u64,
    pub node_name: String,
    pub description: String,
    pub media_class: String,
    pub device_id: u32,
    pub device_name: String,
    pub device_bus_id: String,
    pub device_serial: String,
    pub alsa_components: String,
    pub profile_name: String,
    pub channels: u32,
    pub positions: Vec<String>,
    pub is_split_parent: bool,
    pub is_ucm_split: bool,
    pub kanso_managed: bool,
    pub kanso_route_id: String,
    pub kanso_parent_node: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RouteStatus {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub node_name: String,
    pub target_node: String,
    pub state: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RouterStatus {
    pub daemon_running: bool,
    pub config_path: String,
    pub hardware_nodes: Vec<HardwareNode>,
    pub routes: Vec<RouteStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsplitMultichannelDevice {
    pub node_name: String,
    pub description: String,
    pub device_bus_id: String,
    pub channels: u32,
    pub positions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticCheck {
    pub name: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DiagnosticReport {
    pub daemon_running: bool,
    pub config_path: String,
    pub pipewire_version: String,
    pub wireplumber_version: String,
    pub rtkit_available: bool,
    pub realtime_group_member: bool,
    #[serde(default)]
    pub pipewire_realtime_status: String,
    #[serde(default)]
    pub pipewire_audio_threads: Vec<AudioThreadScheduling>,
    pub rnnoise_ladspa_available: bool,
    pub clock_force_quantum: String,
    #[serde(default)]
    pub active_graphs: Vec<GraphTimingInfo>,
    pub bluetooth_autoswitch_hfp: bool,
    pub muted_alsa_controls: Vec<String>,
    pub unsplit_multichannel_devices: Vec<UnsplitMultichannelDevice>,
    pub active_routes: Vec<RouteStatus>,
    pub checks: Vec<DiagnosticCheck>,
    pub recommendations: Vec<String>,
}

/// Sanitizes an arbitrary identifier into lowercase `[a-z0-9_]` for deterministic PipeWire node names.
pub fn sanitize_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_underscore = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "unnamed".to_string()
    } else {
        out
    }
}

/// Parses a PipeWire `audio.position` property value such as `"[ FL, FR, RL, RR ]"` or
/// `"[ AUX0 AUX1 AUX2 AUX3 ]"` or `"FL,FR"` into a clean vector of position tokens.
pub fn parse_audio_positions(raw: &str) -> Vec<String> {
    raw.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(|c: char| c.is_whitespace() || c == ',' || c == '"' || c == '\'')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_uppercase())
        .collect()
}

/// Dynamically resolves 0-based channel indices against a live hardware node's `audio.position` list.
/// Falls back to `AUX{idx}` if the position list is missing or shorter than `idx`.
pub fn resolve_channel_positions(hw_positions: &[String], indices: &[u32]) -> Vec<String> {
    indices
        .iter()
        .map(|&idx| {
            hw_positions
                .get(idx as usize)
                .filter(|p| !p.is_empty())
                .cloned()
                .unwrap_or_else(|| format!("AUX{idx}"))
        })
        .collect()
}

/// Formats 0-based channel indices into a 1-based human label (e.g., `[0, 1]` -> `"Ch 1-2"`,
/// `[0]` -> `"Ch 1"`, `[0, 2]` -> `"Ch 1,3"`).
pub fn format_channel_label(indices: &[u32]) -> String {
    if indices.is_empty() {
        return "Ch ?".to_string();
    }
    if indices.len() == 1 {
        return format!("Ch {}", indices[0] + 1);
    }
    let contiguous = indices.windows(2).all(|w| w[1] == w[0] + 1);
    if contiguous {
        format!("Ch {}-{}", indices[0] + 1, indices[indices.len() - 1] + 1)
    } else {
        let parts: Vec<String> = indices.iter().map(|i| (i + 1).to_string()).collect();
        format!("Ch {}", parts.join(","))
    }
}

/// Detects whether a hardware ALSA node was already split by ALSA UCM (`HiFi__...__sink`).
pub fn detect_ucm_split(
    node_name: &str,
    profile_name: &str,
    api_alsa_open_ucm: bool,
    api_alsa_use_ucm: bool,
) -> bool {
    api_alsa_open_ucm
        || api_alsa_use_ucm
        || node_name.contains(".HiFi__")
        || profile_name.starts_with("HiFi:")
}

/// Checks if a [`HardwareNode`] matches a generic `device_match` identifier.
pub fn node_matches_device(node: &HardwareNode, device_match: &str) -> bool {
    let needle = device_match.trim();
    if needle.is_empty() || node.kanso_managed {
        return false;
    }
    if node.device_bus_id == needle
        || node.device_name == needle
        || node.node_name == needle
        || node.device_serial == needle
        || node.alsa_components == needle
    {
        return true;
    }
    if !node.device_name.is_empty() {
        if let Some(rest) = node.device_name.strip_prefix("alsa_card.") {
            if rest == needle {
                return true;
            }
        }
    }
    !node.node_name.is_empty() && node.node_name.contains(needle)
}

/// Matches the best live hardware node for a split configuration.
///
/// Selection is 100% generic (zero vendor/model hardcoding):
/// 1. Filters to non-managed nodes matching `media_class` and `device_match`.
/// 2. Ranks candidates by:
///    - Whether the node has enough channels to cover `max_required_channel`.
///    - Profile affinity (`pro-audio` prefers `.pro-output-`/`.pro-input-` or `pro-audio` profile).
///    - Higher channel count (multichannel hardware sink over auxiliary stereo sub-nodes).
///    - Deterministic tie-breaking by `node_name`, then `id`.
pub fn match_hardware_node<'a>(
    device_match: &str,
    media_class: &str,
    profile_mode: Option<ProfileMode>,
    max_required_channel: Option<u32>,
    nodes: &'a [HardwareNode],
) -> Option<&'a HardwareNode> {
    let mut candidates: Vec<&'a HardwareNode> = nodes
        .iter()
        .filter(|n| !n.kanso_managed && n.media_class == media_class)
        .filter(|n| node_matches_device(n, device_match))
        .collect();

    if candidates.is_empty() {
        return None;
    }

    let req_channels = max_required_channel.map(|m| m + 1).unwrap_or(0);
    candidates.sort_by(|a, b| {
        let a_fits = a.channels >= req_channels;
        let b_fits = b.channels >= req_channels;
        let a_pro = a.profile_name == "pro-audio"
            || a.node_name.contains(".pro-output-")
            || a.node_name.contains(".pro-input-");
        let b_pro = b.profile_name == "pro-audio"
            || b.node_name.contains(".pro-output-")
            || b.node_name.contains(".pro-input-");

        b_fits
            .cmp(&a_fits)
            .then_with(|| match profile_mode {
                Some(ProfileMode::ProAudio) => b_pro.cmp(&a_pro),
                _ => std::cmp::Ordering::Equal,
            })
            .then_with(|| b.channels.cmp(&a.channels))
            .then_with(|| a.node_name.cmp(&b.node_name))
            .then_with(|| a.id.cmp(&b.id))
    });

    candidates.into_iter().next()
}

/// Marks `is_split_parent` on any live hardware node currently targeted by an enabled output or input split.
pub fn mark_split_parents(nodes: &mut [HardwareNode], cfg: &AudioRoutingConfig) {
    let mut parent_names = std::collections::HashSet::new();
    for split in &cfg.output_splits {
        if !split.enabled {
            continue;
        }
        let max_ch = split
            .pairs
            .iter()
            .flat_map(|p| p.channels.iter().copied())
            .max();
        if let Some(hw) = match_hardware_node(
            &split.device_match,
            "Audio/Sink",
            Some(split.profile_mode),
            max_ch,
            nodes,
        ) {
            parent_names.insert(hw.node_name.clone());
        }
    }
    for split in &cfg.input_splits {
        if !split.enabled {
            continue;
        }
        let max_ch = split.channels.iter().copied().max();
        if let Some(hw) =
            match_hardware_node(&split.device_match, "Audio/Source", None, max_ch, nodes)
        {
            parent_names.insert(hw.node_name.clone());
        }
    }
    for node in nodes.iter_mut() {
        node.is_split_parent = parent_names.contains(&node.node_name);
    }
}

/// Finds multichannel hardware sinks (`channels >= 4`) that are neither UCM-split nor already
/// split by Kanso OS.
pub fn find_unsplit_multichannel_devices(nodes: &[HardwareNode]) -> Vec<UnsplitMultichannelDevice> {
    nodes
        .iter()
        .filter(|n| {
            !n.kanso_managed
                && n.media_class == "Audio/Sink"
                && n.channels >= 4
                && !n.is_ucm_split
                && !n.is_split_parent
        })
        .map(|n| UnsplitMultichannelDevice {
            node_name: n.node_name.clone(),
            description: n.description.clone(),
            device_bus_id: n.device_bus_id.clone(),
            channels: n.channels,
            positions: n.positions.clone(),
        })
        .collect()
}
