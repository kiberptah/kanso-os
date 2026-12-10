use crate::daemon::send_ipc_request;
use crate::pw_ffi::query_live_nodes;
use kanso_audio_router_core::config::{config_path, load_config, RNNOISE_LADSPA_PATH};
use kanso_audio_router_core::diagnostics::{
    evaluate_graph_timing, evaluate_pipewire_realtime, is_audio_processing_thread,
    parse_proc_task_stat, parse_pw_top_snapshot, AudioThreadScheduling, GraphTimingInfo,
};
use kanso_audio_router_core::ipc::IpcRequest;
use kanso_audio_router_core::model::{
    find_unsplit_multichannel_devices, mark_split_parents, DiagnosticCheck, DiagnosticReport,
    HardwareNode, RouteStatus,
};
use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const PW_TOP_TIMEOUT_MS: u64 = 2000;

fn run_cmd_stdout(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn run_cmd_stdout_timeout(
    bin: &str,
    args: &[&str],
    envs: &[(&str, &str)],
    timeout_ms: u64,
) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::null());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut buf = String::new();
        let _ = stdout.read_to_string(&mut buf);
        buf
    });

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    let output = reader.join().ok()?;
    if status.is_some_and(|s| s.success()) {
        Some(output)
    } else {
        None
    }
}

/// Inspects the actual Linux scheduling policy/priority of the current user's PipeWire
/// (`pipewire` and `pipewire-pulse`) audio processing (`data-loop.*`) threads via `/proc`.
fn inspect_pipewire_audio_threads() -> (Vec<AudioThreadScheduling>, bool) {
    let Some(my_uid) = fs::metadata("/proc/self").ok().map(|m| m.uid()) else {
        return (Vec::new(), false);
    };
    let Ok(entries) = fs::read_dir("/proc") else {
        return (Vec::new(), false);
    };

    let mut inspected_pipewire = false;
    let mut threads = Vec::new();

    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let path = entry.path();
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.uid() != my_uid {
            continue;
        }
        let Ok(comm_raw) = fs::read_to_string(path.join("comm")) else {
            continue;
        };
        let proc_name = comm_raw.trim();
        if proc_name != "pipewire" && proc_name != "pipewire-pulse" {
            continue;
        }
        if proc_name == "pipewire" {
            inspected_pipewire = true;
        }
        let Ok(task_entries) = fs::read_dir(path.join("task")) else {
            continue;
        };
        for task in task_entries.flatten() {
            let Ok(tid) = task.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            let Ok(stat) = fs::read_to_string(task.path().join("stat")) else {
                continue;
            };
            if let Some(parsed) = parse_proc_task_stat(proc_name, pid, tid, &stat) {
                if is_audio_processing_thread(&parsed.thread_name) {
                    threads.push(parsed);
                }
            }
        }
    }

    threads.sort_by(|a, b| {
        let a_ord = if a.process == "pipewire" { 0u8 } else { 1u8 };
        let b_ord = if b.process == "pipewire" { 0u8 } else { 1u8 };
        a_ord
            .cmp(&b_ord)
            .then_with(|| a.pid.cmp(&b.pid))
            .then_with(|| a.tid.cmp(&b.tid))
    });

    (threads, inspected_pipewire)
}

fn detect_active_graph_timing() -> Option<Vec<GraphTimingInfo>> {
    let raw = run_cmd_stdout_timeout(
        "pw-top",
        &["-b", "-n", "2"],
        &[("LC_ALL", "C")],
        PW_TOP_TIMEOUT_MS,
    )?;
    parse_pw_top_snapshot(&raw)
}

fn detect_pipewire_version() -> String {
    run_cmd_stdout("pipewire", &["--version"])
        .and_then(|s| s.lines().last().map(|l| l.trim().to_string()))
        .unwrap_or_else(|| "unavailable".to_string())
}

fn detect_wireplumber_version() -> String {
    run_cmd_stdout("wireplumber", &["--version"])
        .and_then(|s| s.lines().last().map(|l| l.trim().to_string()))
        .unwrap_or_else(|| "unavailable".to_string())
}

fn detect_rtkit() -> (bool, String) {
    if let Some(state) = run_cmd_stdout("systemctl", &["is-active", "rtkit-daemon.service"]) {
        if state == "active" {
            return (true, "rtkit-daemon.service is active".to_string());
        }
    }
    for bin in [
        "/usr/lib/rtkit-daemon",
        "/usr/libexec/rtkit-daemon",
        "/usr/bin/rtkitctl",
    ] {
        if Path::new(bin).exists() {
            return (true, format!("rtkit installed ({bin})"));
        }
    }
    (
        false,
        "rtkit-daemon not active or installed (low-latency scheduling may rely on realtime group)"
            .to_string(),
    )
}

fn detect_realtime_group() -> bool {
    run_cmd_stdout("id", &["-Gn"])
        .map(|s| s.split_whitespace().any(|g| g == "realtime"))
        .unwrap_or(false)
}

fn detect_clock_force_quantum() -> String {
    let Some(out) = run_cmd_stdout(
        "pw-metadata",
        &["-n", "settings", "0", "clock.force-quantum"],
    ) else {
        return "unset".to_string();
    };
    for line in out.lines() {
        if let Some(pos) = line.find("value:'") {
            let rest = &line[pos + 7..];
            if let Some(end) = rest.find('\'') {
                let val = rest[..end].trim();
                return if val.is_empty() {
                    "unset".to_string()
                } else {
                    val.to_string()
                };
            }
        }
    }
    "unset".to_string()
}

fn detect_muted_alsa_controls() -> Vec<String> {
    let mut muted = Vec::new();
    let Some(cards_out) = run_cmd_stdout("aplay", &["-l"]) else {
        return muted;
    };
    let mut card_indices = std::collections::BTreeSet::new();
    for line in cards_out.lines() {
        if let Some(rest) = line.strip_prefix("card ") {
            if let Some((num_str, _)) = rest.split_once(':') {
                if let Ok(idx) = num_str.trim().parse::<u32>() {
                    card_indices.insert(idx);
                }
            }
        }
    }
    for card in card_indices {
        let card_arg = card.to_string();
        let Some(out) = run_cmd_stdout("amixer", &["-c", &card_arg, "scontents"]) else {
            continue;
        };
        let mut current_ctrl = String::new();
        for line in out.lines() {
            if let Some(rest) = line.strip_prefix("Simple mixer control ") {
                current_ctrl = rest.trim().to_string();
            } else if line.contains("[off]") && !current_ctrl.is_empty() {
                let entry = format!("card {card}: {current_ctrl}");
                if !muted.contains(&entry) {
                    muted.push(entry);
                }
            }
        }
    }
    muted
}

/// Collects structured audio routing & system diagnostics.
pub fn run_diagnostics() -> DiagnosticReport {
    let cfg_path = config_path();
    let cfg = load_config().unwrap_or_default();

    let (daemon_running, mut nodes, routes): (bool, Vec<HardwareNode>, Vec<RouteStatus>) =
        match send_ipc_request(&IpcRequest::Status) {
            Ok(resp) if resp.ok => {
                if let Some(st) = resp.status {
                    (true, st.hardware_nodes, st.routes)
                } else {
                    (true, Vec::new(), Vec::new())
                }
            }
            _ => {
                let live = query_live_nodes(600).unwrap_or_default();
                (false, live, Vec::new())
            }
        };

    mark_split_parents(&mut nodes, &cfg);
    let unsplit = find_unsplit_multichannel_devices(&nodes);

    let pipewire_version = detect_pipewire_version();
    let wireplumber_version = detect_wireplumber_version();
    let (rtkit_available, rtkit_detail) = detect_rtkit();
    let realtime_group_member = detect_realtime_group();
    let (pipewire_audio_threads, inspected_pipewire) = inspect_pipewire_audio_threads();
    let rnnoise_ladspa_available = Path::new(RNNOISE_LADSPA_PATH).is_file();
    let clock_force_quantum = detect_clock_force_quantum();
    let parsed_graph_timing = detect_active_graph_timing();
    let muted_alsa_controls = detect_muted_alsa_controls();

    let mut checks = Vec::new();
    let mut recommendations = Vec::new();

    checks.push(DiagnosticCheck {
        name: "daemon".to_string(),
        status: if daemon_running { "ok" } else { "warn" }.to_string(),
        detail: if daemon_running {
            "kanso-audio-router daemon is running".to_string()
        } else {
            "kanso-audio-router daemon is not running".to_string()
        },
    });
    if !daemon_running {
        recommendations.push(
            "Start the audio router daemon (`systemctl --user enable --now kanso-audio-router.service` or `kanso-audio-router daemon`)."
                .to_string(),
        );
    }

    checks.push(DiagnosticCheck {
        name: "pipewire".to_string(),
        status: if pipewire_version != "unavailable" {
            "ok"
        } else {
            "error"
        }
        .to_string(),
        detail: pipewire_version.clone(),
    });
    checks.push(DiagnosticCheck {
        name: "wireplumber".to_string(),
        status: if wireplumber_version != "unavailable" {
            "ok"
        } else {
            "error"
        }
        .to_string(),
        detail: wireplumber_version.clone(),
    });
    checks.push(DiagnosticCheck {
        name: "rtkit".to_string(),
        status: if rtkit_available || realtime_group_member {
            "ok"
        } else {
            "warn"
        }
        .to_string(),
        detail: rtkit_detail,
    });
    if !rtkit_available && !realtime_group_member {
        recommendations.push(
            "Install/enable `rtkit` or add your user to the `realtime` group for glitch-free low-latency audio."
                .to_string(),
        );
    }

    let (rt_outcome, rt_check, rt_rec) = evaluate_pipewire_realtime(
        &pipewire_audio_threads,
        inspected_pipewire,
        rtkit_available,
        realtime_group_member,
    );
    let pipewire_realtime_status = rt_outcome.as_str().to_string();
    checks.push(rt_check);
    if let Some(rec) = rt_rec {
        recommendations.push(rec);
    }

    checks.push(evaluate_graph_timing(parsed_graph_timing.as_deref()));
    let active_graphs = parsed_graph_timing.unwrap_or_default();

    checks.push(DiagnosticCheck {
        name: "rnnoise_ladspa".to_string(),
        status: if rnnoise_ladspa_available {
            "ok"
        } else if cfg.voice_processing.enabled && cfg.voice_processing.noise_suppression {
            "error"
        } else {
            "info"
        }
        .to_string(),
        detail: if rnnoise_ladspa_available {
            format!("found {RNNOISE_LADSPA_PATH}")
        } else {
            format!("missing {RNNOISE_LADSPA_PATH}")
        },
    });
    if !rnnoise_ladspa_available
        && cfg.voice_processing.enabled
        && cfg.voice_processing.noise_suppression
    {
        recommendations.push(
            "Install `noise-suppression-for-voice` to provide `/usr/lib/ladspa/librnnoise_ladspa.so`."
                .to_string(),
        );
    }

    if !unsplit.is_empty() {
        let names: Vec<String> = unsplit
            .iter()
            .map(|d| format!("{} ({}ch)", d.description, d.channels))
            .collect();
        checks.push(DiagnosticCheck {
            name: "multichannel_devices".to_string(),
            status: "info".to_string(),
            detail: format!("unsplit multichannel output(s): {}", names.join(", ")),
        });
        recommendations.push(format!(
            "Detected {} multichannel output device(s) ({}) without an active output split; configure output splits in Kanso Settings -> Sound or ~/.config/kanso/audio-routing.json.",
            unsplit.len(),
            names.join(", ")
        ));
    } else {
        checks.push(DiagnosticCheck {
            name: "multichannel_devices".to_string(),
            status: "ok".to_string(),
            detail: "no unsplit multichannel devices detected".to_string(),
        });
    }

    if !muted_alsa_controls.is_empty() {
        checks.push(DiagnosticCheck {
            name: "alsa_mixer".to_string(),
            status: "warn".to_string(),
            detail: format!("{} muted ALSA control(s)", muted_alsa_controls.len()),
        });
    }

    DiagnosticReport {
        daemon_running,
        config_path: cfg_path.display().to_string(),
        pipewire_version,
        wireplumber_version,
        rtkit_available,
        realtime_group_member,
        pipewire_realtime_status,
        pipewire_audio_threads,
        rnnoise_ladspa_available,
        clock_force_quantum,
        active_graphs,
        bluetooth_autoswitch_hfp: cfg.policy.bluetooth_autoswitch_hfp,
        muted_alsa_controls,
        unsplit_multichannel_devices: unsplit,
        active_routes: routes,
        checks,
        recommendations,
    }
}
