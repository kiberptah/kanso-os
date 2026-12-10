mod daemon;
mod diagnose;
mod pw_ffi;

use clap::{Parser, Subcommand, ValueEnum};
use daemon::{apply_policy_runtime, run_daemon, send_ipc_request};
use diagnose::run_diagnostics;
use kanso_audio_router_core::config::{
    config_path, load_config, validate_config, xdg_config_home, xdg_state_home, RNNOISE_LADSPA_PATH,
};
use kanso_audio_router_core::ipc::IpcRequest;
use kanso_audio_router_core::model::{mark_split_parents, RouterStatus};
use kanso_audio_router_core::planner::plan_routes;
use kanso_audio_router_core::policy::{
    pipewire_pulse_policy_path, render_pipewire_pulse_policy, render_wireplumber_policy,
    wireplumber_policy_path,
};
use pw_ffi::{play_test_channels, query_live_nodes, TestSide};
use serde::Serialize;
use std::fs;
use std::path::Path;
use std::process::{Command, ExitCode};

#[derive(Parser, Debug)]
#[command(
    name = "kanso-audio-router",
    version,
    about = "Kanso OS systematic PipeWire audio routing daemon, policy manager, and diagnostics CLI"
)]
struct Cli {
    /// Headless dry-run mode: validate config and dump planned PipeWire modules & policies without touching PipeWire.
    #[arg(long = "dry-run")]
    dry_run: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run persistent PipeWire registry watcher, module manager, and Unix socket IPC server.
    Daemon,
    /// Query daemon status (live hardware nodes and route states), or structured offline status.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Trigger live reload on the running daemon without restarting PipeWire.
    Reload,
    /// Write WirePlumber/PipeWire-Pulse user policy files and set clock.force-quantum immediately.
    ApplyPolicy,
    /// Play a short pleasant chime directly to specific 0-based channel indices on a node.
    TestChannels {
        /// Target PipeWire node.name (e.g. alsa_output....pro-output-0 or kanso_split_...).
        #[arg(long)]
        node: String,
        /// Comma-separated 0-based channel indices (e.g. 0,1 or 2,3).
        #[arg(long)]
        channels: String,
        /// Which side to audition when testing stereo pairs.
        #[arg(long, value_enum, default_value_t = CliSide::Both)]
        side: CliSide,
    },
    /// Inspect PipeWire/WirePlumber health, realtime scheduling, LADSPA plugins, and unsplit multichannel devices.
    Diagnose {
        #[arg(long)]
        json: bool,
    },
    /// Clear ~/.local/state/wireplumber and restart wireplumber.service.
    ResetWpState,
    /// Headless config validation and planned module/policy dump (zero PipeWire or display required).
    Check {
        #[arg(long)]
        json: bool,
    },
    /// Cleanly stop the running daemon.
    Quit,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum CliSide {
    Left,
    Right,
    Both,
}

impl From<CliSide> for TestSide {
    fn from(s: CliSide) -> Self {
        match s {
            CliSide::Left => TestSide::Left,
            CliSide::Right => TestSide::Right,
            CliSide::Both => TestSide::Both,
        }
    }
}

#[derive(Serialize)]
struct CheckReport {
    ok: bool,
    config_path: String,
    config_exists: bool,
    issues: Vec<kanso_audio_router_core::config::ValidationIssue>,
    force_quantum: u32,
    wireplumber_policy_path: String,
    wireplumber_policy_preview: String,
    pipewire_pulse_policy_path: String,
    pipewire_pulse_policy_preview: Option<String>,
    planned_modules: Vec<kanso_audio_router_core::planner::PlannedModule>,
    inactive_routes: Vec<kanso_audio_router_core::model::RouteStatus>,
}

fn parse_channel_csv(raw: &str) -> Result<Vec<u32>, String> {
    let mut out = Vec::new();
    for tok in raw.split(',') {
        let trimmed = tok.trim();
        if trimmed.is_empty() {
            continue;
        }
        let idx = trimmed.parse::<u32>().map_err(|_| {
            format!("invalid channel index '{trimmed}' (expected non-negative integer)")
        })?;
        out.push(idx);
    }
    if out.is_empty() {
        return Err("at least one channel index is required (e.g. --channels 0,1)".to_string());
    }
    Ok(out)
}

fn run_check(json: bool) -> ExitCode {
    let cfg_path = config_path();
    let config_exists = cfg_path.is_file();
    let cfg = match load_config() {
        Ok(c) => c,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    let issues = validate_config(&cfg);
    let has_errors = issues.iter().any(|i| i.severity == "error");
    let cfg_home = xdg_config_home();
    let wp_path = wireplumber_policy_path(&cfg_home);
    let pulse_path = pipewire_pulse_policy_path(&cfg_home);
    let wp_preview = render_wireplumber_policy(&cfg);
    let pulse_preview = render_pipewire_pulse_policy(&cfg);
    let rnnoise_ok = Path::new(RNNOISE_LADSPA_PATH).is_file();
    let plan = plan_routes(&cfg, &[], rnnoise_ok);

    let report = CheckReport {
        ok: !has_errors,
        config_path: cfg_path.display().to_string(),
        config_exists,
        issues,
        force_quantum: cfg.policy.latency_preset.force_quantum(),
        wireplumber_policy_path: wp_path.display().to_string(),
        wireplumber_policy_preview: wp_preview,
        pipewire_pulse_policy_path: pulse_path.display().to_string(),
        pipewire_pulse_policy_preview: pulse_preview,
        planned_modules: plan.modules,
        inactive_routes: plan.inactive_routes,
    };

    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("error: failed to serialize check report: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        println!(
            "config: {} ({})",
            report.config_path,
            if report.config_exists {
                "loaded"
            } else {
                "not present; using defaults"
            }
        );
        println!(
            "validation: {} ({} issue(s))",
            if report.ok { "ok" } else { "errors" },
            report.issues.len()
        );
        for issue in &report.issues {
            println!("  [{}] {}: {}", issue.severity, issue.field, issue.message);
        }
        println!("latency force-quantum: {}", report.force_quantum);
        println!("wireplumber policy: {}", report.wireplumber_policy_path);
        println!(
            "pipewire-pulse override: {} ({})",
            report.pipewire_pulse_policy_path,
            if report.pipewire_pulse_policy_preview.is_some() {
                "active override (WebRTC AGC allowed)"
            } else {
                "none (distro block-agc default)"
            }
        );
        println!(
            "planned modules (headless): {} active, {} waiting/inactive",
            report.planned_modules.len(),
            report.inactive_routes.len()
        );
        for m in &report.planned_modules {
            println!(
                "  + [{}] {} -> {} ({})",
                m.kind, m.node_name, m.pw_module_name, m.detail
            );
        }
        for r in &report.inactive_routes {
            println!(
                "  ~ [{}] {} [{}] ({})",
                r.kind, r.node_name, r.state, r.detail
            );
        }
    }

    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run_status(json: bool) -> ExitCode {
    let status = match send_ipc_request(&IpcRequest::Status) {
        Ok(resp) if resp.ok => resp.status.unwrap_or_default(),
        _ => {
            let cfg_path = config_path();
            let cfg = load_config().unwrap_or_default();
            let mut nodes = query_live_nodes(600).unwrap_or_default();
            mark_split_parents(&mut nodes, &cfg);
            let rnnoise_ok = Path::new(RNNOISE_LADSPA_PATH).is_file();
            let plan = plan_routes(&cfg, &nodes, rnnoise_ok);
            let mut routes: Vec<kanso_audio_router_core::model::RouteStatus> = plan
                .modules
                .into_iter()
                .filter(|m| !m.internal_stage)
                .map(|m| kanso_audio_router_core::model::RouteStatus {
                    id: m.route_id,
                    kind: m.kind,
                    name: m.name,
                    node_name: m.node_name,
                    target_node: m.target_node,
                    state: "daemon_offline".to_string(),
                    detail: m.detail,
                })
                .collect();
            routes.extend(plan.inactive_routes);
            RouterStatus {
                daemon_running: false,
                config_path: cfg_path.display().to_string(),
                hardware_nodes: nodes,
                routes,
            }
        }
    };

    if json {
        match serde_json::to_string_pretty(&status) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("error: failed to serialize status: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        println!(
            "daemon: {}",
            if status.daemon_running {
                "running"
            } else {
                "offline"
            }
        );
        println!("config: {}", status.config_path);
        println!("hardware_nodes: {}", status.hardware_nodes.len());
        for n in &status.hardware_nodes {
            println!(
                "  [{}] {} ({}, {}ch [{}], bus={}{})",
                n.id,
                n.node_name,
                n.media_class,
                n.channels,
                n.positions.join(", "),
                if n.device_bus_id.is_empty() {
                    "-"
                } else {
                    &n.device_bus_id
                },
                if n.kanso_managed {
                    ", managed"
                } else if n.is_split_parent {
                    ", split-parent"
                } else if n.is_ucm_split {
                    ", ucm-split"
                } else {
                    ""
                }
            );
        }
        println!("routes: {}", status.routes.len());
        for r in &status.routes {
            println!(
                "  [{}] {} ({}) -> {} [{}] {}",
                r.kind, r.id, r.node_name, r.target_node, r.state, r.detail
            );
        }
    }
    ExitCode::SUCCESS
}

fn run_reset_wp_state() -> ExitCode {
    let wp_state_dir = xdg_state_home().join("wireplumber");
    if wp_state_dir.exists() {
        if let Err(err) = fs::remove_dir_all(&wp_state_dir) {
            eprintln!("error: failed to clear {}: {err}", wp_state_dir.display());
            return ExitCode::FAILURE;
        }
        println!("cleared {}", wp_state_dir.display());
    } else {
        println!("no state directory at {}", wp_state_dir.display());
    }

    match Command::new("systemctl")
        .args(["--user", "restart", "--no-block", "wireplumber.service"])
        .status()
    {
        Ok(st) if st.success() => {
            println!("restarted wireplumber.service");
            ExitCode::SUCCESS
        }
        Ok(st) => {
            eprintln!("error: systemctl restart wireplumber.service exited with {st}");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("error: failed to run systemctl: {err}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    if cli.dry_run {
        return run_check(false);
    }

    match cli.command {
        Some(Commands::Daemon) => match run_daemon() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        Some(Commands::Status { json }) => run_status(json),
        Some(Commands::Reload) => match send_ipc_request(&IpcRequest::Reload) {
            Ok(resp) if resp.ok => {
                if let Some(msg) = resp.message {
                    println!("{msg}");
                }
                ExitCode::SUCCESS
            }
            Ok(resp) => {
                eprintln!(
                    "error: {}",
                    resp.error.unwrap_or_else(|| "reload failed".to_string())
                );
                ExitCode::FAILURE
            }
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        Some(Commands::ApplyPolicy) => {
            match load_config().and_then(|cfg| apply_policy_runtime(&cfg)) {
                Ok(res) => {
                    println!(
                    "applied policy: wireplumber={} (changed={}), pipewire-pulse={} (changed={}), clock.force-quantum={}",
                    res.wireplumber_path.display(),
                    res.wireplumber_changed,
                    res.pipewire_pulse_path.display(),
                    res.pipewire_pulse_changed,
                    res.force_quantum
                );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Some(Commands::TestChannels {
            node,
            channels,
            side,
        }) => match parse_channel_csv(&channels)
            .and_then(|indices| play_test_channels(&node, &indices, side.into()))
        {
            Ok(()) => {
                println!("channel test completed on {node} (channels {channels})");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        Some(Commands::Diagnose { json }) => {
            let report = run_diagnostics();
            if json {
                match serde_json::to_string_pretty(&report) {
                    Ok(s) => println!("{s}"),
                    Err(e) => {
                        eprintln!("error: failed to serialize diagnostics: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                println!("daemon_running: {}", report.daemon_running);
                println!("pipewire: {}", report.pipewire_version);
                println!("wireplumber: {}", report.wireplumber_version);
                println!("rtkit_available: {}", report.rtkit_available);
                println!("realtime_group: {}", report.realtime_group_member);
                println!("pipewire_realtime: {}", report.pipewire_realtime_status);
                println!("rnnoise_ladspa: {}", report.rnnoise_ladspa_available);
                println!("clock.force-quantum: {}", report.clock_force_quantum);
                println!(
                    "bluetooth_autoswitch_hfp: {}",
                    report.bluetooth_autoswitch_hfp
                );
                for c in &report.checks {
                    println!("  [{}] {}: {}", c.status, c.name, c.detail);
                }
                if !report.recommendations.is_empty() {
                    println!("recommendations:");
                    for rec in &report.recommendations {
                        println!("  - {rec}");
                    }
                }
            }
            ExitCode::SUCCESS
        }
        Some(Commands::ResetWpState) => run_reset_wp_state(),
        Some(Commands::Check { json }) => run_check(json),
        Some(Commands::Quit) => match send_ipc_request(&IpcRequest::Quit) {
            Ok(resp) if resp.ok => {
                println!("{}", resp.message.unwrap_or_else(|| "stopped".to_string()));
                ExitCode::SUCCESS
            }
            Ok(resp) => {
                eprintln!(
                    "error: {}",
                    resp.error.unwrap_or_else(|| "quit failed".to_string())
                );
                ExitCode::FAILURE
            }
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        None => {
            eprintln!("No subcommand provided. Run `kanso-audio-router --help` for usage.");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_channel_csv;

    #[test]
    fn parses_channel_csv_cleanly() {
        assert_eq!(parse_channel_csv("0,1").unwrap(), vec![0, 1]);
        assert_eq!(parse_channel_csv(" 2 , 3 ").unwrap(), vec![2, 3]);
        assert!(parse_channel_csv("").is_err());
        assert!(parse_channel_csv("0,abc").is_err());
    }
}
