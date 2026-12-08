use crate::config::{AudioRoutingConfig, InputSplitMode, RNNOISE_LADSPA_PATH};
use crate::model::{
    format_channel_label, match_hardware_node, resolve_channel_positions, sanitize_id,
    HardwareNode, RouteStatus,
};
use serde::{Deserialize, Serialize};

pub const MODULE_LOOPBACK: &str = "libpipewire-module-loopback";
pub const MODULE_COMBINE_STREAM: &str = "libpipewire-module-combine-stream";
pub const MODULE_ECHO_CANCEL: &str = "libpipewire-module-echo-cancel";
pub const MODULE_FILTER_CHAIN: &str = "libpipewire-module-filter-chain";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedModule {
    /// Stable key identifying this module instance during reconciliation.
    pub key: String,
    /// Route identifier exposed in status output and `kanso.route_id`.
    pub route_id: String,
    /// Route kind (`output_split`, `input_split`, `mirror`, `voice_processing`, `virtual_channel`).
    pub kind: String,
    /// Human-readable route display name.
    pub name: String,
    /// Deterministic PipeWire `node.name` created by this module.
    pub node_name: String,
    /// Live target PipeWire node name (or comma-separated targets / default).
    pub target_node: String,
    /// Human-readable routing summary (e.g., `Ch 1-2 -> AUX0, AUX1`).
    pub detail: String,
    /// PipeWire module library name (e.g., `libpipewire-module-loopback`).
    pub pw_module_name: String,
    /// PipeWire SPA-JSON arguments passed to `pw_context_load_module`.
    pub pw_args_spa_json: String,
    /// Whether this module is an internal intermediate stage (e.g., `kanso_voice_aec`)
    /// that should not appear as a separate top-level route if a downstream clean stage exists.
    pub internal_stage: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RoutePlan {
    pub modules: Vec<PlannedModule>,
    pub inactive_routes: Vec<RouteStatus>,
}

/// Deterministic node name for an output split pair: `kanso_split_<split_id>_<pair_id>`.
pub fn output_split_node_name(split_id: &str, pair_id: &str) -> String {
    format!(
        "kanso_split_{}_{}",
        sanitize_id(split_id),
        sanitize_id(pair_id)
    )
}

/// Deterministic node name for an input split: `kanso_mic_<split_id>`.
pub fn input_split_node_name(split_id: &str) -> String {
    format!("kanso_mic_{}", sanitize_id(split_id))
}

/// Deterministic node name for a simultaneous output mirror: `kanso_mirror_<mirror_id>`.
pub fn mirror_node_name(mirror_id: &str) -> String {
    format!("kanso_mirror_{}", sanitize_id(mirror_id))
}

/// Deterministic node name for a virtual mixer channel: `kanso_vchan_<vchan_id>`.
pub fn virtual_channel_node_name(vchan_id: &str) -> String {
    format!("kanso_vchan_{}", sanitize_id(vchan_id))
}

/// Deterministic node names for the voice processing chain.
pub const VOICE_AEC_NODE_NAME: &str = "kanso_voice_aec";
pub const VOICE_CLEAN_NODE_NAME: &str = "kanso_voice_clean";

/// Escapes a string as a double-quoted SPA-JSON string literal.
pub fn spa_quote(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn map_output_icon_name(icon: &str) -> &'static str {
    if icon.to_ascii_lowercase().contains("headphone") {
        "audio-headphones"
    } else {
        "audio-speakers"
    }
}

fn virtual_output_positions(channel_count: usize) -> Vec<String> {
    match channel_count {
        0 | 1 => vec!["MONO".to_string()],
        2 => vec!["FL".to_string(), "FR".to_string()],
        4 => vec![
            "FL".to_string(),
            "FR".to_string(),
            "RL".to_string(),
            "RR".to_string(),
        ],
        n => (0..n).map(|i| format!("AUX{i}")).collect(),
    }
}

fn format_spa_position_array(positions: &[String]) -> String {
    format!("[ {} ]", positions.join(" "))
}

/// Plans all PipeWire modules and inactive/waiting route statuses from the current config
/// and live hardware node snapshot.
///
/// `rnnoise_available` should reflect whether `/usr/lib/ladspa/librnnoise_ladspa.so` exists on disk.
pub fn plan_routes(
    cfg: &AudioRoutingConfig,
    nodes: &[HardwareNode],
    rnnoise_available: bool,
) -> RoutePlan {
    let mut plan = RoutePlan::default();

    // 1. Output Splits
    for split in &cfg.output_splits {
        if !split.enabled {
            continue;
        }
        let max_ch = split
            .pairs
            .iter()
            .flat_map(|p| p.channels.iter().copied())
            .max();
        let matched = match_hardware_node(
            &split.device_match,
            "Audio/Sink",
            Some(split.profile_mode),
            max_ch,
            nodes,
        );

        let Some(hw) = matched else {
            for pair in &split.pairs {
                let route_id = format!("{}:{}", split.id, pair.id);
                let node_name = output_split_node_name(&split.id, &pair.id);
                let ch_label = format_channel_label(&pair.channels);
                plan.inactive_routes.push(RouteStatus {
                    id: route_id,
                    kind: "output_split".to_string(),
                    name: if pair.name.is_empty() {
                        node_name.clone()
                    } else {
                        pair.name.clone()
                    },
                    node_name,
                    target_node: split.device_match.clone(),
                    state: "waiting_device".to_string(),
                    detail: format!("{ch_label} (device '{}' offline)", split.device_match),
                });
            }
            continue;
        };

        for (pair_idx, pair) in split.pairs.iter().enumerate() {
            if pair.channels.is_empty() {
                continue;
            }
            let route_id = format!("{}:{}", split.id, pair.id);
            let node_name = output_split_node_name(&split.id, &pair.id);
            let display_name = if pair.name.is_empty() {
                node_name.clone()
            } else {
                pair.name.clone()
            };
            let ch_count = pair.channels.len();
            let capture_positions = virtual_output_positions(ch_count);
            let hw_positions = resolve_channel_positions(&hw.positions, &pair.channels);
            let ch_label = format_channel_label(&pair.channels);
            let icon_name = map_output_icon_name(&pair.icon);
            let priority = 2000u32.saturating_sub((pair_idx as u32) * 10);

            let args = format!(
                "{{\n\
\x20\x20capture.props = {{\n\
\x20\x20\x20\x20node.name = {node_name_q}\n\
\x20\x20\x20\x20node.description = {desc_q}\n\
\x20\x20\x20\x20media.class = \"Audio/Sink\"\n\
\x20\x20\x20\x20audio.channels = {ch_count}\n\
\x20\x20\x20\x20audio.position = {cap_pos}\n\
\x20\x20\x20\x20device.icon-name = {icon_q}\n\
\x20\x20\x20\x20priority.session = {priority}\n\
\x20\x20\x20\x20node.virtual = false\n\
\x20\x20\x20\x20kanso.managed = \"true\"\n\
\x20\x20\x20\x20kanso.route_id = {route_id_q}\n\
\x20\x20\x20\x20kanso.route_kind = \"output_split\"\n\
\x20\x20\x20\x20kanso.parent_node = {parent_q}\n\
\x20\x20\x20\x20kanso.parent_channels = {ch_label_q}\n\
\x20\x20}}\n\
\x20\x20playback.props = {{\n\
\x20\x20\x20\x20node.name = {split_stream_q}\n\
\x20\x20\x20\x20media.class = \"Stream/Output/Audio/Internal\"\n\
\x20\x20\x20\x20audio.channels = {ch_count}\n\
\x20\x20\x20\x20audio.position = {play_pos}\n\
\x20\x20\x20\x20target.object = {parent_q}\n\
\x20\x20\x20\x20stream.dont-remix = true\n\
\x20\x20\x20\x20node.passive = true\n\
\x20\x20\x20\x20node.dont-fallback = true\n\
\x20\x20\x20\x20node.dont-move = true\n\
\x20\x20\x20\x20node.linger = true\n\
\x20\x20\x20\x20state.restore-props = false\n\
\x20\x20\x20\x20kanso.internal = \"1\"\n\
\x20\x20}}\n\
}}",
                node_name_q = spa_quote(&node_name),
                desc_q = spa_quote(&display_name),
                cap_pos = format_spa_position_array(&capture_positions),
                icon_q = spa_quote(icon_name),
                route_id_q = spa_quote(&route_id),
                parent_q = spa_quote(&hw.node_name),
                ch_label_q = spa_quote(&ch_label),
                split_stream_q = spa_quote(&format!("{node_name}.split")),
                play_pos = format_spa_position_array(&hw_positions),
            );

            plan.modules.push(PlannedModule {
                key: format!("output_split:{route_id}"),
                route_id,
                kind: "output_split".to_string(),
                name: display_name,
                node_name,
                target_node: hw.node_name.clone(),
                detail: format!("{ch_label} -> {}", hw_positions.join(", ")),
                pw_module_name: MODULE_LOOPBACK.to_string(),
                pw_args_spa_json: args,
                internal_stage: false,
            });
        }
    }

    // 2. Input Splits (Mono / Stereo Mic Extractor)
    for split in &cfg.input_splits {
        if !split.enabled {
            continue;
        }
        let max_ch = split.channels.iter().copied().max();
        let matched = match_hardware_node(&split.device_match, "Audio/Source", None, max_ch, nodes);
        let node_name = input_split_node_name(&split.id);
        let display_name = if split.name.is_empty() {
            node_name.clone()
        } else {
            split.name.clone()
        };
        let ch_label = format_channel_label(&split.channels);

        let Some(hw) = matched else {
            plan.inactive_routes.push(RouteStatus {
                id: split.id.clone(),
                kind: "input_split".to_string(),
                name: display_name,
                node_name,
                target_node: split.device_match.clone(),
                state: "waiting_device".to_string(),
                detail: format!("{ch_label} (device '{}' offline)", split.device_match),
            });
            continue;
        };

        if split.channels.is_empty() {
            continue;
        }

        let effective_channels: Vec<u32> = match split.mode {
            InputSplitMode::Mono => vec![split.channels[0]],
            InputSplitMode::Stereo => {
                if split.channels.len() >= 2 {
                    vec![split.channels[0], split.channels[1]]
                } else {
                    vec![split.channels[0], split.channels[0]]
                }
            }
        };
        let ch_count = effective_channels.len();
        let hw_positions = resolve_channel_positions(&hw.positions, &effective_channels);
        let play_positions = match split.mode {
            InputSplitMode::Mono => vec!["MONO".to_string()],
            InputSplitMode::Stereo => vec!["FL".to_string(), "FR".to_string()],
        };

        let args = format!(
            "{{\n\
\x20\x20capture.props = {{\n\
\x20\x20\x20\x20node.name = {split_stream_q}\n\
\x20\x20\x20\x20media.class = \"Stream/Input/Audio/Internal\"\n\
\x20\x20\x20\x20audio.channels = {ch_count}\n\
\x20\x20\x20\x20audio.position = {cap_pos}\n\
\x20\x20\x20\x20target.object = {parent_q}\n\
\x20\x20\x20\x20stream.dont-remix = true\n\
\x20\x20\x20\x20node.passive = true\n\
\x20\x20\x20\x20node.dont-fallback = true\n\
\x20\x20\x20\x20node.dont-move = true\n\
\x20\x20\x20\x20node.linger = true\n\
\x20\x20\x20\x20state.restore-props = false\n\
\x20\x20\x20\x20kanso.internal = \"1\"\n\
\x20\x20}}\n\
\x20\x20playback.props = {{\n\
\x20\x20\x20\x20node.name = {node_name_q}\n\
\x20\x20\x20\x20node.description = {desc_q}\n\
\x20\x20\x20\x20media.class = \"Audio/Source\"\n\
\x20\x20\x20\x20audio.channels = {ch_count}\n\
\x20\x20\x20\x20audio.position = {play_pos}\n\
\x20\x20\x20\x20device.icon-name = \"audio-input-microphone\"\n\
\x20\x20\x20\x20priority.session = 2000\n\
\x20\x20\x20\x20node.virtual = false\n\
\x20\x20\x20\x20kanso.managed = \"true\"\n\
\x20\x20\x20\x20kanso.route_id = {route_id_q}\n\
\x20\x20\x20\x20kanso.route_kind = \"input_split\"\n\
\x20\x20\x20\x20kanso.parent_node = {parent_q}\n\
\x20\x20\x20\x20kanso.parent_channels = {ch_label_q}\n\
\x20\x20}}\n\
}}",
            split_stream_q = spa_quote(&format!("{node_name}.split")),
            cap_pos = format_spa_position_array(&hw_positions),
            parent_q = spa_quote(&hw.node_name),
            node_name_q = spa_quote(&node_name),
            desc_q = spa_quote(&display_name),
            play_pos = format_spa_position_array(&play_positions),
            route_id_q = spa_quote(&split.id),
            ch_label_q = spa_quote(&ch_label),
        );

        plan.modules.push(PlannedModule {
            key: format!("input_split:{}", split.id),
            route_id: split.id.clone(),
            kind: "input_split".to_string(),
            name: display_name,
            node_name,
            target_node: hw.node_name.clone(),
            detail: format!(
                "{} ({}) <- {}",
                ch_label,
                split.mode.as_str(),
                hw_positions.join(", ")
            ),
            pw_module_name: MODULE_LOOPBACK.to_string(),
            pw_args_spa_json: args,
            internal_stage: false,
        });
    }

    // 3. Simultaneous Output Mirrors
    for mirror in &cfg.mirrors {
        if !mirror.enabled {
            continue;
        }
        let node_name = mirror_node_name(&mirror.id);
        let display_name = if mirror.name.is_empty() {
            node_name.clone()
        } else {
            mirror.name.clone()
        };
        let valid_targets: Vec<&str> = mirror
            .targets
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .collect();
        if valid_targets.is_empty() {
            plan.inactive_routes.push(RouteStatus {
                id: mirror.id.clone(),
                kind: "mirror".to_string(),
                name: display_name,
                node_name,
                target_node: String::new(),
                state: "waiting_target".to_string(),
                detail: "no mirror targets configured".to_string(),
            });
            continue;
        }

        let mut rules_buf = String::new();
        for target in &valid_targets {
            rules_buf.push_str(&format!(
                "    {{\n\
\x20\x20\x20\x20\x20\x20matches = [\n\
\x20\x20\x20\x20\x20\x20\x20\x20{{ media.class = \"Audio/Sink\" node.name = {target_q} }}\n\
\x20\x20\x20\x20\x20\x20]\n\
\x20\x20\x20\x20\x20\x20actions = {{ create-stream = {{}} }}\n\
\x20\x20\x20\x20}}\n",
                target_q = spa_quote(target),
            ));
        }

        let args = format!(
            "{{\n\
\x20\x20combine.mode = sink\n\
\x20\x20combine.latency-compensate = {lat_comp}\n\
\x20\x20node.name = {node_name_q}\n\
\x20\x20node.description = {desc_q}\n\
\x20\x20combine.props = {{\n\
\x20\x20\x20\x20media.class = \"Audio/Sink\"\n\
\x20\x20\x20\x20audio.position = [ FL FR ]\n\
\x20\x20\x20\x20device.icon-name = \"audio-speakers\"\n\
\x20\x20\x20\x20priority.session = 1850\n\
\x20\x20\x20\x20kanso.managed = \"true\"\n\
\x20\x20\x20\x20kanso.route_id = {route_id_q}\n\
\x20\x20\x20\x20kanso.route_kind = \"mirror\"\n\
\x20\x20}}\n\
\x20\x20stream.props = {{\n\
\x20\x20\x20\x20stream.dont-remix = true\n\
\x20\x20\x20\x20node.passive = true\n\
\x20\x20\x20\x20media.class = \"Stream/Output/Audio/Internal\"\n\
\x20\x20\x20\x20kanso.internal = \"1\"\n\
\x20\x20}}\n\
\x20\x20stream.rules = [\n\
{rules_buf}\
\x20\x20]\n\
}}",
            lat_comp = mirror.latency_compensate,
            node_name_q = spa_quote(&node_name),
            desc_q = spa_quote(&display_name),
            route_id_q = spa_quote(&mirror.id),
        );

        plan.modules.push(PlannedModule {
            key: format!("mirror:{}", mirror.id),
            route_id: mirror.id.clone(),
            kind: "mirror".to_string(),
            name: display_name,
            node_name,
            target_node: valid_targets.join(", "),
            detail: format!(
                "{} targets (latency_compensate={})",
                valid_targets.len(),
                mirror.latency_compensate
            ),
            pw_module_name: MODULE_COMBINE_STREAM.to_string(),
            pw_args_spa_json: args,
            internal_stage: false,
        });
    }

    // 4. Voice Processing (CRITICAL ORDERING: AEC FIRST, RNNoise SECOND)
    let vp = &cfg.voice_processing;
    if vp.enabled {
        let vad = vp.vad_threshold.min(100);
        let target_src = vp.target_source.trim();
        let target_line = if target_src.is_empty() {
            String::new()
        } else {
            format!("    target.object = {}\n", spa_quote(target_src))
        };

        match (vp.echo_cancel, vp.noise_suppression) {
            (true, true) => {
                if !rnnoise_available {
                    plan.inactive_routes.push(RouteStatus {
                        id: "voice_processing".to_string(),
                        kind: "voice_processing".to_string(),
                        name: "Voice Cleaned Microphone".to_string(),
                        node_name: VOICE_CLEAN_NODE_NAME.to_string(),
                        target_node: target_src.to_string(),
                        state: "error".to_string(),
                        detail: format!("RNNoise LADSPA plugin missing at {RNNOISE_LADSPA_PATH}"),
                    });
                } else {
                    // Stage 1: WebRTC AEC (exposes intermediate kanso_voice_aec)
                    let aec_args = format!(
                        "{{\n\
\x20\x20library.name = \"aec/libspa-aec-webrtc\"\n\
\x20\x20monitor.mode = true\n\
\x20\x20aec.args = {{\n\
\x20\x20\x20\x20webrtc.gain_control = false\n\
\x20\x20\x20\x20webrtc.noise_suppression = false\n\
\x20\x20}}\n\
\x20\x20capture.props = {{\n\
\x20\x20\x20\x20node.name = \"kanso_voice_aec.capture\"\n\
\x20\x20\x20\x20media.class = \"Stream/Input/Audio/Internal\"\n\
\x20\x20\x20\x20node.passive = true\n\
\x20\x20\x20\x20kanso.internal = \"1\"\n\
{target_line}\
\x20\x20}}\n\
\x20\x20source.props = {{\n\
\x20\x20\x20\x20node.name = {aec_node_q}\n\
\x20\x20\x20\x20node.description = \"Kanso Voice AEC (Internal)\"\n\
\x20\x20\x20\x20media.class = \"Audio/Source/Internal\"\n\
\x20\x20\x20\x20kanso.managed = \"true\"\n\
\x20\x20\x20\x20kanso.internal = \"1\"\n\
\x20\x20\x20\x20kanso.route_id = \"voice_processing:aec\"\n\
\x20\x20\x20\x20kanso.route_kind = \"voice_processing\"\n\
\x20\x20}}\n\
}}",
                        aec_node_q = spa_quote(VOICE_AEC_NODE_NAME),
                    );

                    plan.modules.push(PlannedModule {
                        key: "voice_processing:aec".to_string(),
                        route_id: "voice_processing:aec".to_string(),
                        kind: "voice_processing".to_string(),
                        name: "Voice AEC Stage".to_string(),
                        node_name: VOICE_AEC_NODE_NAME.to_string(),
                        target_node: target_src.to_string(),
                        detail: "WebRTC AEC stage -> kanso_voice_aec".to_string(),
                        pw_module_name: MODULE_ECHO_CANCEL.to_string(),
                        pw_args_spa_json: aec_args,
                        internal_stage: true,
                    });

                    // Stage 2: RNNoise LADSPA filter-chain targeting kanso_voice_aec
                    let rnnoise_args = format!(
                        "{{\n\
\x20\x20node.description = \"Voice Cleaned Microphone\"\n\
\x20\x20media.name = \"Voice Cleaned Microphone\"\n\
\x20\x20filter.graph = {{\n\
\x20\x20\x20\x20nodes = [\n\
\x20\x20\x20\x20\x20\x20{{\n\
\x20\x20\x20\x20\x20\x20\x20\x20type = ladspa\n\
\x20\x20\x20\x20\x20\x20\x20\x20name = rnnoise\n\
\x20\x20\x20\x20\x20\x20\x20\x20plugin = {plugin_q}\n\
\x20\x20\x20\x20\x20\x20\x20\x20label = \"noise_suppressor_mono\"\n\
\x20\x20\x20\x20\x20\x20\x20\x20control = {{\n\
\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\"VAD Threshold (%)\" = {vad}.0\n\
\x20\x20\x20\x20\x20\x20\x20\x20}}\n\
\x20\x20\x20\x20\x20\x20}}\n\
\x20\x20\x20\x20]\n\
\x20\x20}}\n\
\x20\x20audio.rate = 48000\n\
\x20\x20audio.position = [ MONO ]\n\
\x20\x20capture.props = {{\n\
\x20\x20\x20\x20node.name = \"kanso_voice_clean.capture\"\n\
\x20\x20\x20\x20media.class = \"Stream/Input/Audio/Internal\"\n\
\x20\x20\x20\x20target.object = {aec_node_q}\n\
\x20\x20\x20\x20node.passive = true\n\
\x20\x20\x20\x20audio.rate = 48000\n\
\x20\x20\x20\x20kanso.internal = \"1\"\n\
\x20\x20}}\n\
\x20\x20playback.props = {{\n\
\x20\x20\x20\x20node.name = {clean_node_q}\n\
\x20\x20\x20\x20node.description = \"Voice Cleaned Microphone\"\n\
\x20\x20\x20\x20media.class = \"Audio/Source\"\n\
\x20\x20\x20\x20audio.rate = 48000\n\
\x20\x20\x20\x20device.icon-name = \"audio-input-microphone\"\n\
\x20\x20\x20\x20priority.session = 2100\n\
\x20\x20\x20\x20node.virtual = false\n\
\x20\x20\x20\x20kanso.managed = \"true\"\n\
\x20\x20\x20\x20kanso.route_id = \"voice_processing\"\n\
\x20\x20\x20\x20kanso.route_kind = \"voice_processing\"\n\
\x20\x20}}\n\
}}",
                        plugin_q = spa_quote(RNNOISE_LADSPA_PATH),
                        aec_node_q = spa_quote(VOICE_AEC_NODE_NAME),
                        clean_node_q = spa_quote(VOICE_CLEAN_NODE_NAME),
                    );

                    plan.modules.push(PlannedModule {
                        key: "voice_processing:rnnoise".to_string(),
                        route_id: "voice_processing".to_string(),
                        kind: "voice_processing".to_string(),
                        name: "Voice Cleaned Microphone".to_string(),
                        node_name: VOICE_CLEAN_NODE_NAME.to_string(),
                        target_node: VOICE_AEC_NODE_NAME.to_string(),
                        detail: format!("AEC -> RNNoise (VAD {vad}%)"),
                        pw_module_name: MODULE_FILTER_CHAIN.to_string(),
                        pw_args_spa_json: rnnoise_args,
                        internal_stage: false,
                    });
                }
            }
            (false, true) => {
                if !rnnoise_available {
                    plan.inactive_routes.push(RouteStatus {
                        id: "voice_processing".to_string(),
                        kind: "voice_processing".to_string(),
                        name: "Voice Cleaned Microphone".to_string(),
                        node_name: VOICE_CLEAN_NODE_NAME.to_string(),
                        target_node: target_src.to_string(),
                        state: "error".to_string(),
                        detail: format!("RNNoise LADSPA plugin missing at {RNNOISE_LADSPA_PATH}"),
                    });
                } else {
                    let rnnoise_args = format!(
                        "{{\n\
\x20\x20node.description = \"Voice Cleaned Microphone\"\n\
\x20\x20media.name = \"Voice Cleaned Microphone\"\n\
\x20\x20filter.graph = {{\n\
\x20\x20\x20\x20nodes = [\n\
\x20\x20\x20\x20\x20\x20{{\n\
\x20\x20\x20\x20\x20\x20\x20\x20type = ladspa\n\
\x20\x20\x20\x20\x20\x20\x20\x20name = rnnoise\n\
\x20\x20\x20\x20\x20\x20\x20\x20plugin = {plugin_q}\n\
\x20\x20\x20\x20\x20\x20\x20\x20label = \"noise_suppressor_mono\"\n\
\x20\x20\x20\x20\x20\x20\x20\x20control = {{\n\
\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\"VAD Threshold (%)\" = {vad}.0\n\
\x20\x20\x20\x20\x20\x20\x20\x20}}\n\
\x20\x20\x20\x20\x20\x20}}\n\
\x20\x20\x20\x20]\n\
\x20\x20}}\n\
\x20\x20audio.rate = 48000\n\
\x20\x20audio.position = [ MONO ]\n\
\x20\x20capture.props = {{\n\
\x20\x20\x20\x20node.name = \"kanso_voice_clean.capture\"\n\
\x20\x20\x20\x20media.class = \"Stream/Input/Audio/Internal\"\n\
\x20\x20\x20\x20node.passive = true\n\
\x20\x20\x20\x20audio.rate = 48000\n\
\x20\x20\x20\x20kanso.internal = \"1\"\n\
{target_line}\
\x20\x20}}\n\
\x20\x20playback.props = {{\n\
\x20\x20\x20\x20node.name = {clean_node_q}\n\
\x20\x20\x20\x20node.description = \"Voice Cleaned Microphone\"\n\
\x20\x20\x20\x20media.class = \"Audio/Source\"\n\
\x20\x20\x20\x20audio.rate = 48000\n\
\x20\x20\x20\x20device.icon-name = \"audio-input-microphone\"\n\
\x20\x20\x20\x20priority.session = 2100\n\
\x20\x20\x20\x20node.virtual = false\n\
\x20\x20\x20\x20kanso.managed = \"true\"\n\
\x20\x20\x20\x20kanso.route_id = \"voice_processing\"\n\
\x20\x20\x20\x20kanso.route_kind = \"voice_processing\"\n\
\x20\x20}}\n\
}}",
                        plugin_q = spa_quote(RNNOISE_LADSPA_PATH),
                        clean_node_q = spa_quote(VOICE_CLEAN_NODE_NAME),
                    );

                    plan.modules.push(PlannedModule {
                        key: "voice_processing:rnnoise".to_string(),
                        route_id: "voice_processing".to_string(),
                        kind: "voice_processing".to_string(),
                        name: "Voice Cleaned Microphone".to_string(),
                        node_name: VOICE_CLEAN_NODE_NAME.to_string(),
                        target_node: target_src.to_string(),
                        detail: format!("RNNoise (VAD {vad}%)"),
                        pw_module_name: MODULE_FILTER_CHAIN.to_string(),
                        pw_args_spa_json: rnnoise_args,
                        internal_stage: false,
                    });
                }
            }
            (true, false) => {
                let aec_args = format!(
                    "{{\n\
\x20\x20library.name = \"aec/libspa-aec-webrtc\"\n\
\x20\x20monitor.mode = true\n\
\x20\x20aec.args = {{\n\
\x20\x20\x20\x20webrtc.gain_control = false\n\
\x20\x20}}\n\
\x20\x20capture.props = {{\n\
\x20\x20\x20\x20node.name = \"kanso_voice_clean.capture\"\n\
\x20\x20\x20\x20media.class = \"Stream/Input/Audio/Internal\"\n\
\x20\x20\x20\x20node.passive = true\n\
\x20\x20\x20\x20kanso.internal = \"1\"\n\
{target_line}\
\x20\x20}}\n\
\x20\x20source.props = {{\n\
\x20\x20\x20\x20node.name = {clean_node_q}\n\
\x20\x20\x20\x20node.description = \"Voice Cleaned Microphone\"\n\
\x20\x20\x20\x20media.class = \"Audio/Source\"\n\
\x20\x20\x20\x20device.icon-name = \"audio-input-microphone\"\n\
\x20\x20\x20\x20priority.session = 2100\n\
\x20\x20\x20\x20node.virtual = false\n\
\x20\x20\x20\x20kanso.managed = \"true\"\n\
\x20\x20\x20\x20kanso.route_id = \"voice_processing\"\n\
\x20\x20\x20\x20kanso.route_kind = \"voice_processing\"\n\
\x20\x20}}\n\
}}",
                    clean_node_q = spa_quote(VOICE_CLEAN_NODE_NAME),
                );

                plan.modules.push(PlannedModule {
                    key: "voice_processing:aec".to_string(),
                    route_id: "voice_processing".to_string(),
                    kind: "voice_processing".to_string(),
                    name: "Voice Cleaned Microphone".to_string(),
                    node_name: VOICE_CLEAN_NODE_NAME.to_string(),
                    target_node: target_src.to_string(),
                    detail: "WebRTC Echo Cancellation".to_string(),
                    pw_module_name: MODULE_ECHO_CANCEL.to_string(),
                    pw_args_spa_json: aec_args,
                    internal_stage: false,
                });
            }
            (false, false) => {
                plan.inactive_routes.push(RouteStatus {
                    id: "voice_processing".to_string(),
                    kind: "voice_processing".to_string(),
                    name: "Voice Cleaned Microphone".to_string(),
                    node_name: VOICE_CLEAN_NODE_NAME.to_string(),
                    target_node: target_src.to_string(),
                    state: "disabled".to_string(),
                    detail: "neither echo_cancel nor noise_suppression enabled".to_string(),
                });
            }
        }
    }

    // 5. Virtual Mixer Channels
    for vchan in &cfg.virtual_channels {
        if !vchan.enabled {
            continue;
        }
        let node_name = virtual_channel_node_name(&vchan.id);
        let display_name = if vchan.name.is_empty() {
            node_name.clone()
        } else {
            vchan.name.clone()
        };
        let target_sink = vchan.target_sink.trim();
        let target_block = if target_sink.is_empty() {
            String::new()
        } else {
            format!(
                "    target.object = {}\n    node.dont-fallback = false\n",
                spa_quote(target_sink)
            )
        };

        let args = format!(
            "{{\n\
\x20\x20capture.props = {{\n\
\x20\x20\x20\x20node.name = {node_name_q}\n\
\x20\x20\x20\x20node.description = {desc_q}\n\
\x20\x20\x20\x20media.class = \"Audio/Sink\"\n\
\x20\x20\x20\x20audio.position = [ FL FR ]\n\
\x20\x20\x20\x20priority.session = 1700\n\
\x20\x20\x20\x20kanso.managed = \"true\"\n\
\x20\x20\x20\x20kanso.route_id = {route_id_q}\n\
\x20\x20\x20\x20kanso.route_kind = \"virtual_channel\"\n\
\x20\x20\x20\x20kanso.vchan_role = {role_q}\n\
\x20\x20}}\n\
\x20\x20playback.props = {{\n\
\x20\x20\x20\x20node.name = {play_name_q}\n\
\x20\x20\x20\x20media.class = \"Stream/Output/Audio/Internal\"\n\
\x20\x20\x20\x20node.passive = true\n\
\x20\x20\x20\x20kanso.internal = \"1\"\n\
{target_block}\
\x20\x20}}\n\
}}",
            node_name_q = spa_quote(&node_name),
            desc_q = spa_quote(&display_name),
            route_id_q = spa_quote(&vchan.id),
            role_q = spa_quote(vchan.role.as_str()),
            play_name_q = spa_quote(&format!("{node_name}.out")),
        );

        let detail = if target_sink.is_empty() {
            format!("role={} -> default sink", vchan.role.as_str())
        } else {
            format!("role={} -> {target_sink}", vchan.role.as_str())
        };

        plan.modules.push(PlannedModule {
            key: format!("virtual_channel:{}", vchan.id),
            route_id: vchan.id.clone(),
            kind: "virtual_channel".to_string(),
            name: display_name,
            node_name,
            target_node: target_sink.to_string(),
            detail,
            pw_module_name: MODULE_LOOPBACK.to_string(),
            pw_args_spa_json: args,
            internal_stage: false,
        });
    }

    plan
}
