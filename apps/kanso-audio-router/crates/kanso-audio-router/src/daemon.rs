use crate::pw_ffi::{
    daemon_load_module, daemon_snapshot_nodes, daemon_unload_module, kanso_pw_daemon_quit,
    kanso_pw_daemon_run, KansoPwDaemon,
};
use kanso_audio_router_core::config::{
    config_path, load_config, AudioRoutingConfig, RNNOISE_LADSPA_PATH,
};
use kanso_audio_router_core::ipc::{socket_path, IpcRequest, IpcResponse};
use kanso_audio_router_core::model::{mark_split_parents, RouteStatus, RouterStatus};
use kanso_audio_router_core::planner::plan_routes;
use kanso_audio_router_core::policy::{apply_policy_files, PolicyApplyResult};
use libc::{c_char, c_int, c_void};
use std::collections::{HashMap, HashSet};
use std::ffi::CStr;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Debug, Clone)]
struct LoadedEntry {
    pw_module_name: String,
    pw_args_spa_json: String,
}

struct DaemonState {
    config: AudioRoutingConfig,
    cfg_path: PathBuf,
    listener: Option<UnixListener>,
    loaded: HashMap<String, LoadedEntry>,
    loaded_order: Vec<String>,
    load_errors: HashMap<String, String>,
    routes: Vec<RouteStatus>,
}

impl DaemonState {
    fn new(cfg_path: PathBuf, config: AudioRoutingConfig, listener: UnixListener) -> Self {
        Self {
            config,
            cfg_path,
            listener: Some(listener),
            loaded: HashMap::new(),
            loaded_order: Vec::new(),
            load_errors: HashMap::new(),
            routes: Vec::new(),
        }
    }

    fn record_loaded(&mut self, key: String, entry: LoadedEntry) {
        self.loaded.insert(key.clone(), entry);
        self.loaded_order.retain(|k| k != &key);
        self.loaded_order.push(key);
    }

    fn remove_loaded(&mut self, key: &str) {
        self.loaded.remove(key);
        self.loaded_order.retain(|k| k != key);
    }

    fn unload_stale_with<F>(&mut self, desired_keys: &HashSet<&str>, mut unload_fn: F)
    where
        F: FnMut(&str),
    {
        // Unload modules no longer present in the plan in reverse insertion order for voice chain safety
        let stale_keys: Vec<String> = self
            .loaded_order
            .iter()
            .rev()
            .filter(|k| !desired_keys.contains(k.as_str()))
            .cloned()
            .collect();
        for key in stale_keys {
            unload_fn(&key);
            self.remove_loaded(&key);
            self.load_errors.remove(&key);
        }
    }

    fn reload_config_and_policy(&mut self) -> Result<PolicyApplyResult, String> {
        let cfg = load_config()?;
        let res = apply_policy_runtime(&cfg)?;
        self.config = cfg;
        Ok(res)
    }

    fn reconcile(&mut self, daemon: *mut KansoPwDaemon) {
        let mut nodes = daemon_snapshot_nodes(daemon);
        mark_split_parents(&mut nodes, &self.config);
        let rnnoise_ok = Path::new(RNNOISE_LADSPA_PATH).is_file();
        let plan = plan_routes(&self.config, &nodes, rnnoise_ok);

        let desired_keys: HashSet<&str> = plan.modules.iter().map(|m| m.key.as_str()).collect();

        // 1. Unload modules no longer present in the plan (reverse insertion order for voice chain safety)
        self.unload_stale_with(&desired_keys, |key| {
            daemon_unload_module(daemon, key);
        });

        // 2. Load new or modified modules in deterministic plan order (AEC before RNNoise!)
        let mut active_routes: Vec<RouteStatus> = Vec::new();
        for planned in &plan.modules {
            let needs_load = match self.loaded.get(&planned.key) {
                Some(existing) => {
                    existing.pw_module_name != planned.pw_module_name
                        || existing.pw_args_spa_json != planned.pw_args_spa_json
                }
                None => true,
            };

            if needs_load {
                match daemon_load_module(
                    daemon,
                    &planned.key,
                    &planned.pw_module_name,
                    &planned.pw_args_spa_json,
                ) {
                    Ok(()) => {
                        self.record_loaded(
                            planned.key.clone(),
                            LoadedEntry {
                                pw_module_name: planned.pw_module_name.clone(),
                                pw_args_spa_json: planned.pw_args_spa_json.clone(),
                            },
                        );
                        self.load_errors.remove(&planned.key);
                    }
                    Err(err) => {
                        eprintln!(
                            "kanso-audio-router: failed to load {} ({}): {}",
                            planned.key, planned.pw_module_name, err
                        );
                        self.remove_loaded(&planned.key);
                        self.load_errors.insert(planned.key.clone(), err);
                    }
                }
            }

            if !planned.internal_stage {
                let (state, detail) = if let Some(err) = self.load_errors.get(&planned.key) {
                    ("error".to_string(), err.clone())
                } else {
                    ("active".to_string(), planned.detail.clone())
                };
                active_routes.push(RouteStatus {
                    id: planned.route_id.clone(),
                    kind: planned.kind.clone(),
                    name: planned.name.clone(),
                    node_name: planned.node_name.clone(),
                    target_node: planned.target_node.clone(),
                    state,
                    detail,
                });
            }
        }

        // Append inactive/waiting/error routes from planner
        active_routes.extend(plan.inactive_routes);
        self.routes = active_routes;
    }

    fn build_status(&self, daemon: *mut KansoPwDaemon) -> RouterStatus {
        let mut nodes = daemon_snapshot_nodes(daemon);
        mark_split_parents(&mut nodes, &self.config);
        RouterStatus {
            daemon_running: true,
            config_path: self.cfg_path.display().to_string(),
            hardware_nodes: nodes,
            routes: self.routes.clone(),
        }
    }

    fn handle_ipc_clients(&mut self, daemon: *mut KansoPwDaemon) {
        let mut pending_streams = Vec::new();
        if let Some(listener) = &self.listener {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => pending_streams.push(stream),
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(err) => {
                        eprintln!("kanso-audio-router: IPC accept error: {err}");
                        break;
                    }
                }
            }
        }

        for mut stream in pending_streams {
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));

            let mut line = String::new();
            let mut reader = BufReader::new(&stream);
            if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                continue;
            }

            let resp = match serde_json::from_str::<IpcRequest>(line.trim()) {
                Ok(IpcRequest::Ping) => IpcResponse::ok_message("pong"),
                Ok(IpcRequest::Status) => IpcResponse::ok_status(self.build_status(daemon)),
                Ok(IpcRequest::Reload) => match self.reload_config_and_policy() {
                    Ok(res) => {
                        self.reconcile(daemon);
                        IpcResponse::ok_message(format!(
                            "reloaded (wp_changed={}, pulse_changed={}, quantum={})",
                            res.wireplumber_changed, res.pipewire_pulse_changed, res.force_quantum
                        ))
                    }
                    Err(err) => IpcResponse::err(err),
                },
                Ok(IpcRequest::ApplyPolicy) => match self.reload_config_and_policy() {
                    Ok(res) => IpcResponse::ok_message(format!(
                        "policy applied (wp_changed={}, pulse_changed={}, quantum={})",
                        res.wireplumber_changed, res.pipewire_pulse_changed, res.force_quantum
                    )),
                    Err(err) => IpcResponse::err(err),
                },
                Ok(IpcRequest::Quit) => {
                    unsafe {
                        kanso_pw_daemon_quit(daemon);
                    }
                    IpcResponse::ok_message("stopping")
                }
                Err(err) => IpcResponse::err(format!("invalid IPC request: {err}")),
            };

            if let Ok(mut json) = serde_json::to_string(&resp) {
                json.push('\n');
                let _ = stream.write_all(json.as_bytes());
                let _ = stream.flush();
            }
        }
    }
}

extern "C" fn on_reconcile_trampoline(user_data: *mut c_void, daemon: *mut KansoPwDaemon) {
    if user_data.is_null() {
        return;
    }
    let state = unsafe { &mut *(user_data as *mut DaemonState) };
    state.reconcile(daemon);
}

extern "C" fn on_ipc_ready_trampoline(
    user_data: *mut c_void,
    daemon: *mut KansoPwDaemon,
    _listen_fd: c_int,
) {
    if user_data.is_null() {
        return;
    }
    let state = unsafe { &mut *(user_data as *mut DaemonState) };
    state.handle_ipc_clients(daemon);
}

/// Applies WirePlumber & PipeWire-Pulse user policy drop-ins and live `clock.force-quantum`.
///
/// Restarts `wireplumber.service` ONLY if the WirePlumber drop-in content actually changed on disk.
/// Never restarts `pipewire.service`.
pub fn apply_policy_runtime(cfg: &AudioRoutingConfig) -> Result<PolicyApplyResult, String> {
    let res = apply_policy_files(cfg).map_err(|e| format!("failed to write policy files: {e}"))?;

    // Apply live clock.force-quantum via pw-metadata if installed
    let quantum_str = res.force_quantum.to_string();
    let _ = Command::new("pw-metadata")
        .args(["-n", "settings", "0", "clock.force-quantum", &quantum_str])
        .output();

    if res.wireplumber_changed {
        let _ = Command::new("systemctl")
            .args(["--user", "restart", "--no-block", "wireplumber.service"])
            .status();
    }

    Ok(res)
}

/// Sends a single JSON request over `$XDG_RUNTIME_DIR/kanso-audio-router.sock`.
pub fn send_ipc_request(req: &IpcRequest) -> Result<IpcResponse, String> {
    let sock = socket_path();
    let mut stream = UnixStream::connect(&sock)
        .map_err(|e| format!("cannot connect to daemon at {}: {e}", sock.display()))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut payload =
        serde_json::to_string(req).map_err(|e| format!("failed to encode request: {e}"))?;
    payload.push('\n');
    stream
        .write_all(payload.as_bytes())
        .map_err(|e| format!("failed to write IPC request: {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("failed to flush IPC request: {e}"))?;

    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    reader
        .read_line(&mut line)
        .map_err(|e| format!("failed to read IPC response: {e}"))?;

    serde_json::from_str::<IpcResponse>(line.trim())
        .map_err(|e| format!("failed to decode IPC response: {e}"))
}

/// Starts the persistent `kanso-audio-router` daemon inside PipeWire's `pw_main_loop`.
pub fn run_daemon() -> Result<(), String> {
    let cfg_path = config_path();
    let cfg = load_config()?;

    // Ensure managed policy files & latency preset are synced at startup
    if let Err(err) = apply_policy_runtime(&cfg) {
        eprintln!("kanso-audio-router: warning: initial policy apply failed: {err}");
    }

    let sock = socket_path();
    if let Some(parent) = sock.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create runtime dir {}: {e}", parent.display()))?;
    }

    // Check if another daemon is already active on this socket
    if sock.exists() {
        if send_ipc_request(&IpcRequest::Ping).is_ok() {
            return Err(format!(
                "kanso-audio-router daemon is already running on {}",
                sock.display()
            ));
        }
        let _ = fs::remove_file(&sock);
    }

    let listener = UnixListener::bind(&sock)
        .map_err(|e| format!("failed to bind IPC socket {}: {e}", sock.display()))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("failed to set IPC socket non-blocking: {e}"))?;
    let listen_fd = listener.as_raw_fd();

    let mut state = DaemonState::new(cfg_path, cfg, listener);
    let mut err_buf = [0 as c_char; 256];

    let rc = unsafe {
        kanso_pw_daemon_run(
            listen_fd,
            Some(on_reconcile_trampoline),
            Some(on_ipc_ready_trampoline),
            (&mut state as *mut DaemonState).cast::<c_void>(),
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };

    // Clean up listener & socket file on exit
    state.listener = None;
    let _ = fs::remove_file(&sock);

    if rc != 0 {
        let msg = unsafe { CStr::from_ptr(err_buf.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        return Err(if msg.is_empty() {
            format!("PipeWire daemon loop exited with code {rc}")
        } else {
            msg
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_entry(name: &str) -> LoadedEntry {
        LoadedEntry {
            pw_module_name: name.to_string(),
            pw_args_spa_json: "{}".to_string(),
        }
    }

    #[test]
    fn unload_stale_runs_in_reverse_insertion_order() {
        let mut state = DaemonState {
            config: AudioRoutingConfig::default(),
            cfg_path: PathBuf::from("/tmp/audio-routing.json"),
            listener: None,
            loaded: HashMap::new(),
            loaded_order: Vec::new(),
            load_errors: HashMap::new(),
            routes: Vec::new(),
        };

        state.record_loaded(
            "split:out1".to_string(),
            mk_entry("libpipewire-module-loopback"),
        );
        state.record_loaded(
            "voice:aec".to_string(),
            mk_entry("libpipewire-module-echo-cancel"),
        );
        state.record_loaded(
            "voice:rnnoise".to_string(),
            mk_entry("libpipewire-module-filter-chain"),
        );
        state.record_loaded(
            "mirror:m1".to_string(),
            mk_entry("libpipewire-module-combine-stream"),
        );

        // Re-inserting an existing key moves it to the end without duplicating it
        state.record_loaded(
            "voice:aec".to_string(),
            mk_entry("libpipewire-module-echo-cancel"),
        );
        assert_eq!(
            state.loaded_order,
            vec!["split:out1", "voice:rnnoise", "mirror:m1", "voice:aec"]
        );

        let desired: HashSet<&str> = ["split:out1"].into_iter().collect();
        let mut unloaded = Vec::new();
        state.unload_stale_with(&desired, |key| unloaded.push(key.to_string()));

        assert_eq!(unloaded, vec!["voice:aec", "mirror:m1", "voice:rnnoise"]);
        assert_eq!(state.loaded_order, vec!["split:out1"]);
        assert_eq!(state.loaded.len(), 1);
        assert!(state.loaded.contains_key("split:out1"));
    }
}
