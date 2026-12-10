use crate::model::DiagnosticCheck;
use serde::{Deserialize, Serialize};

/// Scheduling details for a single PipeWire / PipeWire-Pulse OS thread inspected via `/proc`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioThreadScheduling {
    pub process: String,
    pub pid: u32,
    pub tid: u32,
    pub thread_name: String,
    pub policy: String,
    pub rt_priority: u32,
    pub nice: i32,
    pub is_realtime: bool,
}

/// Outcome of inspecting actual realtime scheduling on PipeWire audio processing threads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RealtimeCheckOutcome {
    Ok,
    Warn,
    Unknown,
}

impl RealtimeCheckOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Unknown => "unknown",
        }
    }
}

/// Requested latency details for a follower stream attached to an active PipeWire graph driver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamTimingInfo {
    pub node_id: u32,
    pub name: String,
    pub state: String,
    pub requested_quantum: u32,
    pub requested_rate: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_us: Option<u32>,
}

/// Active PipeWire graph driver cycle timing and attached stream latency requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphTimingInfo {
    pub driver_id: u32,
    pub driver_name: String,
    pub state: String,
    pub quantum: u32,
    pub rate: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycle_us: Option<u32>,
    pub errors: u64,
    #[serde(default)]
    pub streams: Vec<StreamTimingInfo>,
}

/// Returns whether a PipeWire thread `comm` name represents an audio processing data-loop thread.
pub fn is_audio_processing_thread(thread_name: &str) -> bool {
    thread_name.starts_with("data-loop")
}

/// Converts a sample count and sample rate into rounded integer microseconds.
pub fn samples_to_us(samples: u32, rate: u32) -> Option<u32> {
    if samples == 0 || rate == 0 {
        return None;
    }
    let us = (u64::from(samples) * 1_000_000 + u64::from(rate) / 2) / u64::from(rate);
    u32::try_from(us).ok()
}

/// Formats a sample count and sample rate as milliseconds with 1 decimal place (e.g. `"42.7 ms"`).
pub fn format_cycle_ms(samples: u32, rate: u32) -> Option<String> {
    let us = samples_to_us(samples, rate)?;
    let tenths_ms = (u64::from(us) + 50) / 100;
    Some(format!("{}.{} ms", tenths_ms / 10, tenths_ms % 10))
}

/// Maps a Linux `SCHED_*` numeric policy ID from `/proc/<pid>/task/<tid>/stat` to a readable name
/// and whether it represents a realtime scheduling policy.
pub fn classify_linux_sched_policy(policy_num: u32, rt_priority: u32) -> (String, bool) {
    match policy_num {
        0 => ("SCHED_OTHER".to_string(), false),
        1 => ("SCHED_FIFO".to_string(), rt_priority > 0),
        2 => ("SCHED_RR".to_string(), rt_priority > 0),
        3 => ("SCHED_BATCH".to_string(), false),
        5 => ("SCHED_IDLE".to_string(), false),
        6 => ("SCHED_DEADLINE".to_string(), true),
        other => (format!("SCHED({other})"), false),
    }
}

/// Parses a single `/proc/<pid>/task/<tid>/stat` line into [`AudioThreadScheduling`].
///
/// Handles thread names containing spaces or parentheses by splitting on the first `'('` and
/// last `')'` per `proc_pid_stat(5)`.
pub fn parse_proc_task_stat(
    process: &str,
    pid: u32,
    tid: u32,
    stat_contents: &str,
) -> Option<AudioThreadScheduling> {
    let trimmed = stat_contents.trim();
    let open_paren = trimmed.find('(')?;
    let close_paren = trimmed.rfind(')')?;
    if close_paren <= open_paren {
        return None;
    }
    let thread_name = trimmed[open_paren + 1..close_paren].to_string();
    let after = trimmed.get(close_paren + 1..)?.trim_start();
    let fields: Vec<&str> = after.split_whitespace().collect();

    // After `(<comm>) `, fields start at proc_pid_stat field #3 (`state`, index 0):
    // - field #19 (`nice`)        => index 16
    // - field #40 (`rt_priority`) => index 37
    // - field #41 (`policy`)      => index 38
    let nice = fields.get(16)?.parse::<i32>().ok()?;
    let rt_priority = fields.get(37)?.parse::<u32>().ok()?;
    let policy_num = fields.get(38)?.parse::<u32>().ok()?;
    let (policy, is_realtime) = classify_linux_sched_policy(policy_num, rt_priority);

    Some(AudioThreadScheduling {
        process: process.to_string(),
        pid,
        tid,
        thread_name,
        policy,
        rt_priority,
        nice,
        is_realtime,
    })
}

fn format_thread_summary(t: &AudioThreadScheduling) -> String {
    if t.is_realtime {
        if t.rt_priority > 0 {
            format!(
                "{} (pid {}) {}: {} prio {}",
                t.process, t.pid, t.thread_name, t.policy, t.rt_priority
            )
        } else {
            format!(
                "{} (pid {}) {}: {}",
                t.process, t.pid, t.thread_name, t.policy
            )
        }
    } else {
        format!(
            "{} (pid {}) {}: {} nice {} (no realtime priority)",
            t.process, t.pid, t.thread_name, t.policy, t.nice
        )
    }
}

/// Evaluates whether PipeWire's audio processing threads (`data-loop.*`) actually acquired
/// realtime scheduling.
///
/// - Returns `Ok` when all inspected audio processing threads have realtime scheduling.
/// - Returns `Warn` (plus an actionable recommendation) when any inspected audio processing
///   thread is running without realtime scheduling.
/// - Returns `Unknown` (no false warning) when PipeWire's threads could not be inspected.
pub fn evaluate_pipewire_realtime(
    threads: &[AudioThreadScheduling],
    inspected_pipewire: bool,
    rtkit_available: bool,
    realtime_group_member: bool,
) -> (RealtimeCheckOutcome, DiagnosticCheck, Option<String>) {
    let audio_threads: Vec<&AudioThreadScheduling> = threads
        .iter()
        .filter(|t| is_audio_processing_thread(&t.thread_name))
        .collect();

    if !inspected_pipewire || audio_threads.is_empty() {
        return (
            RealtimeCheckOutcome::Unknown,
            DiagnosticCheck {
                name: "pipewire_realtime".to_string(),
                status: RealtimeCheckOutcome::Unknown.as_str().to_string(),
                detail: "unable to inspect PipeWire audio processing threads (pipewire process not found or /proc unavailable)"
                    .to_string(),
            },
            None,
        );
    }

    let summary = audio_threads
        .iter()
        .map(|t| format_thread_summary(t))
        .collect::<Vec<_>>()
        .join("; ");

    let all_realtime = audio_threads.iter().all(|t| t.is_realtime);
    if all_realtime {
        (
            RealtimeCheckOutcome::Ok,
            DiagnosticCheck {
                name: "pipewire_realtime".to_string(),
                status: RealtimeCheckOutcome::Ok.as_str().to_string(),
                detail: summary,
            },
            None,
        )
    } else {
        let rec = if rtkit_available || realtime_group_member {
            "PipeWire audio processing thread(s) are running without realtime priority even though RTKit/realtime privileges are available (for example, if PipeWire started before RTKit); restart PipeWire between calls (`systemctl --user restart pipewire pipewire-pulse wireplumber`)."
        } else {
            "PipeWire audio processing thread(s) are running without realtime priority; ensure `rtkit` is active or add your user to the `realtime` group, then restart PipeWire."
        };
        (
            RealtimeCheckOutcome::Warn,
            DiagnosticCheck {
                name: "pipewire_realtime".to_string(),
                status: RealtimeCheckOutcome::Warn.as_str().to_string(),
                detail: summary,
            },
            Some(rec.to_string()),
        )
    }
}

fn extract_pw_top_name(line: &str, name_col: usize) -> Option<(bool, String)> {
    // Normal case: fixed-width columns match the header's `NAME` column offset.
    if line.len() > name_col && line.is_char_boundary(name_col) {
        let boundary_ok = name_col == 0 || line.as_bytes()[name_col - 1].is_ascii_whitespace();
        let tail = if boundary_ok {
            &line[name_col..]
        } else {
            // Format column overflowed by a couple characters; advance to next whitespace.
            let rest = &line[name_col..];
            let ws = rest.find(char::is_whitespace)?;
            rest[ws..].trim_start()
        };
        if let Some(follower) = tail.strip_prefix(" + ") {
            let name = follower.trim();
            return (!name.is_empty()).then(|| (true, name.to_string()));
        }
        if let Some(follower) = tail.trim_start().strip_prefix("+ ") {
            let name = follower.trim();
            return (!name.is_empty()).then(|| (true, name.to_string()));
        }
        let name = tail.trim();
        return (!name.is_empty()).then(|| (false, name.to_string()));
    }

    // Fallback for unexpectedly narrow lines: skip first 9 whitespace columns.
    let mut rest = line;
    for _ in 0..9 {
        rest = rest.trim_start();
        let ws = rest.find(char::is_whitespace)?;
        rest = &rest[ws..];
    }
    let tail = rest.trim();
    if let Some(follower) = tail.strip_prefix("+ ") {
        let name = follower.trim();
        (!name.is_empty()).then(|| (true, name.to_string()))
    } else if !tail.is_empty() {
        Some((false, tail.to_string()))
    } else {
        None
    }
}

/// Parses the final snapshot from `LC_ALL=C pw-top -b -n 2` into active (`R`) graph drivers
/// and their attached follower streams.
///
/// Returns:
/// - `None` if `raw` does not contain a recognizable `pw-top` header snapshot.
/// - `Some(vec![])` if `pw-top` succeeded but no audio graph driver is currently running.
/// - `Some(graphs)` for all running (`R`) drivers with `quantum > 0 && rate > 0`.
pub fn parse_pw_top_snapshot(raw: &str) -> Option<Vec<GraphTimingInfo>> {
    let lines: Vec<&str> = raw.lines().collect();
    let header_idx = lines.iter().rposition(|l| {
        l.starts_with("S ")
            && l.contains("ID")
            && l.contains("QUANT")
            && l.contains("RATE")
            && l.contains("ERR")
            && l.contains("NAME")
    })?;
    let name_col = lines[header_idx].find("NAME")?;

    let mut all_drivers: Vec<GraphTimingInfo> = Vec::new();
    for line in &lines[header_idx + 1..] {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().take(9).collect();
        if cols.len() < 9 {
            continue;
        }
        let state = cols[0].to_string();
        let Ok(node_id) = cols[1].parse::<u32>() else {
            continue;
        };
        let Ok(quantum) = cols[2].parse::<u32>() else {
            continue;
        };
        let Ok(rate) = cols[3].parse::<u32>() else {
            continue;
        };
        let Ok(errors) = cols[8].parse::<u64>() else {
            continue;
        };
        let Some((is_follower, name)) = extract_pw_top_name(line, name_col) else {
            continue;
        };

        if is_follower {
            if let Some(driver) = all_drivers.last_mut() {
                if state == "R" || (quantum > 0 && rate > 0) {
                    driver.streams.push(StreamTimingInfo {
                        node_id,
                        name,
                        state,
                        requested_quantum: quantum,
                        requested_rate: rate,
                        requested_us: samples_to_us(quantum, rate),
                    });
                }
            }
        } else {
            all_drivers.push(GraphTimingInfo {
                driver_id: node_id,
                driver_name: name,
                state,
                quantum,
                rate,
                cycle_us: samples_to_us(quantum, rate),
                errors,
                streams: Vec::new(),
            });
        }
    }

    let active = all_drivers
        .into_iter()
        .filter(|g| g.state == "R" && g.quantum > 0 && g.rate > 0)
        .collect();
    Some(active)
}

/// Builds an informational `graph_timing` diagnostic check reporting the active graph cycle and
/// stream requested latencies as context (never warning solely on a cycle-vs-hint difference).
pub fn evaluate_graph_timing(parsed: Option<&[GraphTimingInfo]>) -> DiagnosticCheck {
    let Some(graphs) = parsed else {
        return DiagnosticCheck {
            name: "graph_timing".to_string(),
            status: "unknown".to_string(),
            detail: "unable to inspect active PipeWire graph timing (pw-top unavailable or failed)"
                .to_string(),
        };
    };

    if graphs.is_empty() {
        return DiagnosticCheck {
            name: "graph_timing".to_string(),
            status: "info".to_string(),
            detail: "no active running audio graph (all drivers idle or suspended)".to_string(),
        };
    }

    let mut parts = Vec::with_capacity(graphs.len());
    for g in graphs {
        let cycle_ms = format_cycle_ms(g.quantum, g.rate).unwrap_or_else(|| "?".to_string());
        let stream_reqs: Vec<String> = g
            .streams
            .iter()
            .filter(|s| s.requested_quantum > 0 && s.requested_rate > 0)
            .map(|s| {
                let req_ms = format_cycle_ms(s.requested_quantum, s.requested_rate)
                    .unwrap_or_else(|| "?".to_string());
                format!(
                    "{} req {}/{} ({})",
                    s.name, s.requested_quantum, s.requested_rate, req_ms
                )
            })
            .collect();

        if stream_reqs.is_empty() {
            parts.push(format!(
                "{}: {}/{} ({}, cumulative err={}); no explicit stream latency requests",
                g.driver_name, g.quantum, g.rate, cycle_ms, g.errors
            ));
        } else {
            parts.push(format!(
                "{}: {}/{} ({}, cumulative err={}); stream requests: {}",
                g.driver_name,
                g.quantum,
                g.rate,
                cycle_ms,
                g.errors,
                stream_reqs.join(", ")
            ));
        }
    }

    DiagnosticCheck {
        name: "graph_timing".to_string(),
        status: "info".to_string(),
        detail: parts.join(" | "),
    }
}
