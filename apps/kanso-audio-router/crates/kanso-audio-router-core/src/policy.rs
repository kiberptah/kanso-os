use crate::config::{
    remove_file_if_exists, write_file_atomic_if_changed, xdg_config_home, AudioRoutingConfig,
    ProfileMode,
};
use crate::planner::spa_quote;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

pub const WIREPLUMBER_POLICY_FILENAME: &str = "60-kanso-audio-policy.conf";
pub const PIPEWIRE_PULSE_POLICY_FILENAME: &str = "60-kanso-audio-policy.conf";

/// Session priority assigned to raw multichannel parent sinks covered by an output split.
///
/// Kept strictly below Kanso split sinks (2000, 1990, ...), mirrors (1850), and virtual
/// mixer channels (1700) so WirePlumber never selects the raw parent as the desktop default,
/// while staying above consumer/motherboard ALSA sinks (~800–1200) so PipeWire-JACK physical
/// auto-connect (`JackPortIsPhysical | JackPortIsInput`) routes directly to the Pro Audio
/// interface instead of falling back to unrelated onboard outputs.
pub const SPLIT_PARENT_PRIORITY_SESSION: u32 = 1500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyApplyResult {
    pub wireplumber_path: PathBuf,
    pub wireplumber_changed: bool,
    pub pipewire_pulse_path: PathBuf,
    pub pipewire_pulse_changed: bool,
    pub force_quantum: u32,
}

/// Returns `~/.config/wireplumber/wireplumber.conf.d/60-kanso-audio-policy.conf` under `config_home`.
pub fn wireplumber_policy_path(config_home: &Path) -> PathBuf {
    config_home
        .join("wireplumber")
        .join("wireplumber.conf.d")
        .join(WIREPLUMBER_POLICY_FILENAME)
}

/// Returns `~/.config/pipewire/pipewire-pulse.conf.d/60-kanso-audio-policy.conf` under `config_home`.
pub fn pipewire_pulse_policy_path(config_home: &Path) -> PathBuf {
    config_home
        .join("pipewire")
        .join("pipewire-pulse.conf.d")
        .join(PIPEWIRE_PULSE_POLICY_FILENAME)
}

fn escape_regex(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '.' | '+' | '*' | '?' | '^' | '$' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            c => out.push(c),
        }
    }
    out
}

fn device_match_clauses(match_id: &str) -> Vec<String> {
    let id = match_id.trim();
    if id.is_empty() {
        return Vec::new();
    }
    let mut clauses = Vec::new();
    if id.starts_with("alsa_card.") {
        clauses.push(format!("{{ device.name = {} }}", spa_quote(id)));
        if let Some(bus_id) = id.strip_prefix("alsa_card.") {
            clauses.push(format!("{{ device.bus-id = {} }}", spa_quote(bus_id)));
        }
    } else {
        clauses.push(format!("{{ device.bus-id = {} }}", spa_quote(id)));
        clauses.push(format!(
            "{{ device.name = {} }}",
            spa_quote(&format!("alsa_card.{id}"))
        ));
        clauses.push(format!("{{ device.name = {} }}", spa_quote(id)));
    }
    clauses
}

fn node_match_clauses(match_id: &str, media_class_filter: Option<&str>) -> Vec<String> {
    let id = match_id.trim();
    if id.is_empty() {
        return Vec::new();
    }
    let stripped = id.strip_prefix("alsa_card.").unwrap_or(id);
    let escaped = escape_regex(stripped);
    let mc_part = media_class_filter
        .map(|mc| format!(" media.class = {}", spa_quote(mc)))
        .unwrap_or_default();

    let mut clauses = Vec::new();
    if id.starts_with("alsa_output.") || id.starts_with("alsa_input.") {
        clauses.push(format!("{{ node.name = {}{} }}", spa_quote(id), mc_part));
    } else {
        clauses.push(format!(
            "{{ device.bus-id = {}{} }}",
            spa_quote(stripped),
            mc_part
        ));
        let node_regex = match media_class_filter {
            Some("Audio/Sink") => format!("~^alsa_output\\.{escaped}(\\..*)?$"),
            Some("Audio/Source") => format!("~^alsa_input\\.{escaped}(\\..*)?$"),
            _ => format!("~^alsa_(output|input)\\.{escaped}(\\..*)?$"),
        };
        clauses.push(format!(
            "{{ node.name = {}{} }}",
            spa_quote(&node_regex),
            mc_part
        ));
    }
    clauses
}

/// Renders `~/.config/wireplumber/wireplumber.conf.d/60-kanso-audio-policy.conf` in valid
/// WirePlumber 0.5 SPA-JSON syntax.
pub fn render_wireplumber_policy(cfg: &AudioRoutingConfig) -> String {
    let mut out = String::new();
    out.push_str("# Managed by kanso-audio-router. Manual edits will be overwritten.\n\n");

    // 1. wireplumber.settings
    out.push_str("wireplumber.settings = {\n");
    out.push_str(&format!(
        "  \"bluetooth.autoswitch-to-headset-profile\" = {}\n",
        cfg.policy.bluetooth_autoswitch_hfp
    ));
    out.push_str("}\n\n");

    // 2. monitor.bluez.properties
    out.push_str("monitor.bluez.properties = {\n");
    out.push_str(&format!(
        "  \"bluez5.a2dp.ldac.quality\" = {}\n",
        spa_quote(cfg.policy.bluetooth_ldac_quality.as_str())
    ));
    if cfg.policy.bluetooth_disable_le_audio {
        out.push_str(
            "  \"bluez5.roles\" = [ \"a2dp_sink\" \"a2dp_source\" \"hsp_hs\" \"hsp_ag\" \"hfp_hf\" \"hfp_ag\" ]\n",
        );
    }
    out.push_str("}\n");

    // 3. monitor.alsa.rules
    let mut rules: Vec<String> = Vec::new();

    // Collect forced profiles (device_quirks override or merge with output_splits pro-audio)
    let mut forced_profiles: BTreeMap<String, String> = BTreeMap::new();
    for split in &cfg.output_splits {
        if split.enabled
            && split.profile_mode == ProfileMode::ProAudio
            && !split.device_match.trim().is_empty()
        {
            forced_profiles.insert(
                split.device_match.trim().to_string(),
                "pro-audio".to_string(),
            );
        }
    }
    for quirk in &cfg.device_quirks {
        let match_id = quirk.match_id.trim();
        let profile = quirk.force_profile.trim();
        if !match_id.is_empty() && !profile.is_empty() {
            forced_profiles.insert(match_id.to_string(), profile.to_string());
        }
    }

    for (match_id, profile) in &forced_profiles {
        let clauses = device_match_clauses(match_id);
        if clauses.is_empty() {
            continue;
        }
        let mut rule = String::new();
        rule.push_str("  {\n    matches = [\n");
        for clause in clauses {
            rule.push_str(&format!("      {clause}\n"));
        }
        rule.push_str("    ]\n    actions = {\n      update-props = {\n");
        rule.push_str(&format!(
            "        \"device.profile\" = {}\n",
            spa_quote(profile)
        ));
        rule.push_str("      }\n    }\n  }");
        rules.push(rule);
    }

    // Lower session priority on split parent output nodes below Kanso split sinks (1910–2000),
    // while keeping them above onboard/consumer sinks (~800–1200) for PipeWire-JACK auto-connect
    // (NEVER set node.disabled = true!).
    if cfg.policy.hide_split_parent_nodes {
        let mut seen_parents = std::collections::BTreeSet::new();
        for split in &cfg.output_splits {
            if split.enabled && split.hide_parent && !split.device_match.trim().is_empty() {
                seen_parents.insert(split.device_match.trim().to_string());
            }
        }
        for match_id in seen_parents {
            let clauses = node_match_clauses(&match_id, Some("Audio/Sink"));
            if clauses.is_empty() {
                continue;
            }
            let mut rule = String::new();
            rule.push_str("  {\n    matches = [\n");
            for clause in clauses {
                rule.push_str(&format!("      {clause}\n"));
            }
            rule.push_str("    ]\n    actions = {\n      update-props = {\n");
            rule.push_str(&format!(
                "        \"priority.session\" = {SPLIT_PARENT_PRIORITY_SESSION}\n"
            ));
            rule.push_str("      }\n    }\n  }");
            rules.push(rule);
        }
    }

    // Per-device quirks
    for quirk in &cfg.device_quirks {
        let match_id = quirk.match_id.trim();
        if match_id.is_empty() {
            continue;
        }
        if quirk.hidden {
            let clauses = device_match_clauses(match_id);
            if !clauses.is_empty() {
                let mut rule = String::new();
                rule.push_str("  {\n    matches = [\n");
                for clause in clauses {
                    rule.push_str(&format!("      {clause}\n"));
                }
                rule.push_str("    ]\n    actions = {\n      update-props = {\n");
                rule.push_str("        \"device.disabled\" = true\n");
                rule.push_str("      }\n    }\n  }");
                rules.push(rule);
            }
        }

        let mut props: Vec<String> = Vec::new();
        if quirk.soft_mixer {
            props.push("\"api.alsa.soft-mixer\" = true".to_string());
        }
        if quirk.ignore_db {
            props.push("\"api.alsa.ignore-dB\" = true".to_string());
        }
        if quirk.headroom > 0 {
            props.push(format!("\"api.alsa.headroom\" = {}", quirk.headroom));
        }
        if quirk.disable_batch {
            props.push("\"api.alsa.disable-batch\" = true".to_string());
        }
        if quirk.priority_session > 0 {
            props.push(format!("\"priority.session\" = {}", quirk.priority_session));
        }

        if !props.is_empty() {
            let clauses = node_match_clauses(match_id, None);
            if !clauses.is_empty() {
                let mut rule = String::new();
                rule.push_str("  {\n    matches = [\n");
                for clause in clauses {
                    rule.push_str(&format!("      {clause}\n"));
                }
                rule.push_str("    ]\n    actions = {\n      update-props = {\n");
                for p in props {
                    rule.push_str(&format!("        {p}\n"));
                }
                rule.push_str("      }\n    }\n  }");
                rules.push(rule);
            }
        }
    }

    if !rules.is_empty() {
        out.push_str("\nmonitor.alsa.rules = [\n");
        out.push_str(&rules.join("\n"));
        out.push_str("\n]\n");
    }

    out
}

/// Renders `~/.config/pipewire/pipewire-pulse.conf.d/60-kanso-audio-policy.conf`.
///
/// - When `policy.block_webrtc_agc == true`, returns `None` so any user override is removed and the
///   distro default `/etc/pipewire/pipewire-pulse.conf.d/50-kanso-block-agc.conf` applies cleanly.
/// - When `policy.block_webrtc_agc == false`, returns a high-priority `pulse.rules` drop-in clearing
///   `quirks = [ ]` for WebRTC browsers and Electron voice applications.
pub fn render_pipewire_pulse_policy(cfg: &AudioRoutingConfig) -> Option<String> {
    if cfg.policy.block_webrtc_agc {
        return None;
    }
    Some(
        "# Managed by kanso-audio-router. User enabled WebRTC AGC (overriding distro 50-kanso-block-agc.conf).\n\n\
pulse.rules = [\n\
  {\n\
    matches = [\n\
      { application.process.binary = \"~^(chromium|chrome|google-chrome.*|brave.*|vivaldi.*|firefox.*|librewolf.*|zen.*|discord.*|vesktop.*|slack.*|teams.*|zoom.*|electron.*|element.*|telegram.*)$\" }\n\
      { application.name = \"~.*(Chromium|Chrome|Firefox|WebRTC|Discord|Electron|Slack|Zoom|Teams).*\" }\n\
    ]\n\
    actions = {\n\
      quirks = [ ]\n\
    }\n\
  }\n\
]\n"
            .to_string(),
    )
}

/// Atomically writes or removes managed user policy files under `config_home`.
pub fn apply_policy_files_in(
    cfg: &AudioRoutingConfig,
    config_home: &Path,
) -> io::Result<PolicyApplyResult> {
    let wp_path = wireplumber_policy_path(config_home);
    let wp_content = render_wireplumber_policy(cfg);
    let wp_changed = write_file_atomic_if_changed(&wp_path, &wp_content)?;

    let pulse_path = pipewire_pulse_policy_path(config_home);
    let pulse_changed = match render_pipewire_pulse_policy(cfg) {
        Some(content) => write_file_atomic_if_changed(&pulse_path, &content)?,
        None => remove_file_if_exists(&pulse_path)?,
    };

    Ok(PolicyApplyResult {
        wireplumber_path: wp_path,
        wireplumber_changed: wp_changed,
        pipewire_pulse_path: pulse_path,
        pipewire_pulse_changed: pulse_changed,
        force_quantum: cfg.policy.latency_preset.force_quantum(),
    })
}

/// Atomically writes or removes managed user policy files under the current XDG config home.
pub fn apply_policy_files(cfg: &AudioRoutingConfig) -> io::Result<PolicyApplyResult> {
    apply_policy_files_in(cfg, &xdg_config_home())
}
