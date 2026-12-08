use kanso_audio_router_core::model::{parse_audio_positions, HardwareNode};
use libc::{c_char, c_int, c_void};
use std::ffi::{CStr, CString};

#[repr(C)]
pub struct KansoPwDaemon {
    _private: [u8; 0],
}

#[repr(C)]
pub struct KansoPwNodeInfo {
    pub id: u32,
    pub serial: u64,
    pub device_id: u32,
    pub channels: u32,
    pub is_ucm_split: c_int,
    pub kanso_managed: c_int,
    pub node_name: [c_char; 256],
    pub description: [c_char; 256],
    pub media_class: [c_char; 64],
    pub device_name: [c_char; 256],
    pub device_bus_id: [c_char; 256],
    pub device_serial: [c_char; 256],
    pub alsa_components: [c_char; 128],
    pub profile_name: [c_char; 128],
    pub audio_position: [c_char; 512],
    pub kanso_route_id: [c_char; 128],
    pub kanso_parent_node: [c_char; 256],
}

pub type ReconcileCb = extern "C" fn(user_data: *mut c_void, daemon: *mut KansoPwDaemon);
pub type IpcReadyCb =
    extern "C" fn(user_data: *mut c_void, daemon: *mut KansoPwDaemon, listen_fd: c_int);

extern "C" {
    pub fn kanso_pw_daemon_run(
        listen_fd: c_int,
        on_reconcile: Option<ReconcileCb>,
        on_ipc_ready: Option<IpcReadyCb>,
        user_data: *mut c_void,
        err_buf: *mut c_char,
        err_buf_len: usize,
    ) -> c_int;

    pub fn kanso_pw_daemon_get_nodes(
        daemon: *mut KansoPwDaemon,
        out_nodes: *mut *mut KansoPwNodeInfo,
        out_count: *mut usize,
    ) -> c_int;

    pub fn kanso_pw_daemon_load_module(
        daemon: *mut KansoPwDaemon,
        key: *const c_char,
        module_name: *const c_char,
        args_spa_json: *const c_char,
        err_buf: *mut c_char,
        err_buf_len: usize,
    ) -> c_int;

    pub fn kanso_pw_daemon_unload_module(daemon: *mut KansoPwDaemon, key: *const c_char) -> c_int;

    pub fn kanso_pw_daemon_quit(daemon: *mut KansoPwDaemon);

    pub fn kanso_pw_query_nodes(
        timeout_ms: u32,
        out_nodes: *mut *mut KansoPwNodeInfo,
        out_count: *mut usize,
        err_buf: *mut c_char,
        err_buf_len: usize,
    ) -> c_int;

    pub fn kanso_pw_free_nodes(nodes: *mut KansoPwNodeInfo);

    pub fn kanso_pw_test_channels(
        target_node_name: *const c_char,
        channel_indices: *const u32,
        channel_count: usize,
        side: c_int,
        err_buf: *mut c_char,
        err_buf_len: usize,
    ) -> c_int;
}

fn c_buf_to_string(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| b as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn convert_node(raw: &KansoPwNodeInfo) -> HardwareNode {
    let raw_pos = c_buf_to_string(&raw.audio_position);
    let positions = parse_audio_positions(&raw_pos);
    let channels = if raw.channels > 0 {
        raw.channels
    } else {
        positions.len() as u32
    };
    HardwareNode {
        id: raw.id,
        serial: raw.serial,
        node_name: c_buf_to_string(&raw.node_name),
        description: c_buf_to_string(&raw.description),
        media_class: c_buf_to_string(&raw.media_class),
        device_id: raw.device_id,
        device_name: c_buf_to_string(&raw.device_name),
        device_bus_id: c_buf_to_string(&raw.device_bus_id),
        device_serial: c_buf_to_string(&raw.device_serial),
        alsa_components: c_buf_to_string(&raw.alsa_components),
        profile_name: c_buf_to_string(&raw.profile_name),
        channels,
        positions,
        is_split_parent: false,
        is_ucm_split: raw.is_ucm_split != 0,
        kanso_managed: raw.kanso_managed != 0,
        kanso_route_id: c_buf_to_string(&raw.kanso_route_id),
        kanso_parent_node: c_buf_to_string(&raw.kanso_parent_node),
    }
}

/// Snapshots live PipeWire nodes from an active daemon handle.
pub fn daemon_snapshot_nodes(daemon: *mut KansoPwDaemon) -> Vec<HardwareNode> {
    let mut ptr: *mut KansoPwNodeInfo = std::ptr::null_mut();
    let mut count: usize = 0;
    let rc = unsafe { kanso_pw_daemon_get_nodes(daemon, &mut ptr, &mut count) };
    if rc != 0 || ptr.is_null() || count == 0 {
        return Vec::new();
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, count) };
    let mut nodes: Vec<HardwareNode> = slice.iter().map(convert_node).collect();
    unsafe { kanso_pw_free_nodes(ptr) };
    nodes.sort_by_key(|a| a.id);
    nodes
}

/// Loads (or replaces) a PipeWire module inside the daemon's `pw_context`.
pub fn daemon_load_module(
    daemon: *mut KansoPwDaemon,
    key: &str,
    module_name: &str,
    args_spa_json: &str,
) -> Result<(), String> {
    let c_key = CString::new(key).map_err(|_| "invalid NUL in module key".to_string())?;
    let c_mod = CString::new(module_name).map_err(|_| "invalid NUL in module name".to_string())?;
    let c_args =
        CString::new(args_spa_json).map_err(|_| "invalid NUL in module args".to_string())?;
    let mut err_buf = [0 as c_char; 256];
    let rc = unsafe {
        kanso_pw_daemon_load_module(
            daemon,
            c_key.as_ptr(),
            c_mod.as_ptr(),
            c_args.as_ptr(),
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        let msg = unsafe { CStr::from_ptr(err_buf.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        if msg.is_empty() {
            Err(format!(
                "failed to load PipeWire module {module_name} (rc={rc})"
            ))
        } else {
            Err(msg)
        }
    }
}

/// Unloads a tracked PipeWire module from the daemon's `pw_context`.
pub fn daemon_unload_module(daemon: *mut KansoPwDaemon, key: &str) {
    if let Ok(c_key) = CString::new(key) {
        unsafe {
            kanso_pw_daemon_unload_module(daemon, c_key.as_ptr());
        }
    }
}

/// One-shot query of all live PipeWire Audio/Sink and Audio/Source nodes.
pub fn query_live_nodes(timeout_ms: u32) -> Result<Vec<HardwareNode>, String> {
    let mut ptr: *mut KansoPwNodeInfo = std::ptr::null_mut();
    let mut count: usize = 0;
    let mut err_buf = [0 as c_char; 256];
    let rc = unsafe {
        kanso_pw_query_nodes(
            timeout_ms,
            &mut ptr,
            &mut count,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };
    if rc != 0 {
        let msg = unsafe { CStr::from_ptr(err_buf.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        return Err(if msg.is_empty() {
            format!("PipeWire query failed (rc={rc})")
        } else {
            msg
        });
    }
    if ptr.is_null() || count == 0 {
        return Ok(Vec::new());
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, count) };
    let mut nodes: Vec<HardwareNode> = slice.iter().map(convert_node).collect();
    unsafe { kanso_pw_free_nodes(ptr) };
    nodes.sort_by_key(|a| a.id);
    Ok(nodes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestSide {
    Left = 0,
    Right = 1,
    Both = 2,
}

/// Plays a bounded test chime directly to `channel_indices` on `target_node_name`.
pub fn play_test_channels(
    target_node_name: &str,
    channel_indices: &[u32],
    side: TestSide,
) -> Result<(), String> {
    let c_target = CString::new(target_node_name)
        .map_err(|_| "invalid NUL in target node name".to_string())?;
    let mut err_buf = [0 as c_char; 256];
    let rc = unsafe {
        kanso_pw_test_channels(
            c_target.as_ptr(),
            channel_indices.as_ptr(),
            channel_indices.len(),
            side as c_int,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        let msg = unsafe { CStr::from_ptr(err_buf.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        Err(if msg.is_empty() {
            format!("channel test failed (rc={rc})")
        } else {
            msg
        })
    }
}
