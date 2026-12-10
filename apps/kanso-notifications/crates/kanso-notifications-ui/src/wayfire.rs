//! Event-driven Wayfire IPC monitor for live fullscreen auto-DND and focused output tracking.

use gtk::glib;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WayfireFocusState {
    pub fullscreen_active: bool,
    pub focused_output: Option<String>,
}

#[derive(Debug, Clone)]
struct TrackedView {
    mapped: bool,
    is_toplevel: bool,
    fullscreen: bool,
}

struct WayfireMonitorInner {
    stream: UnixStream,
    buf: Vec<u8>,
    views: HashMap<i64, TrackedView>,
    focused_output: Option<String>,
    last_emitted: Option<WayfireFocusState>,
    on_change: Box<dyn Fn(WayfireFocusState)>,
}

impl WayfireMonitorInner {
    fn compute_state(&self) -> WayfireFocusState {
        let fullscreen_active = self
            .views
            .values()
            .any(|v| v.mapped && v.is_toplevel && v.fullscreen);
        WayfireFocusState {
            fullscreen_active,
            focused_output: self.focused_output.clone(),
        }
    }

    fn emit_if_changed(&mut self) {
        let next = self.compute_state();
        if self.last_emitted.as_ref() != Some(&next) {
            self.last_emitted = Some(next.clone());
            (self.on_change)(next);
        }
    }

    fn apply_view_json(&mut self, view: &Value, unmapped: bool) {
        let Some(id) = view.get("id").and_then(Value::as_i64) else {
            return;
        };
        if unmapped {
            self.views.remove(&id);
            return;
        }
        let mapped = view.get("mapped").and_then(Value::as_bool).unwrap_or(true);
        let is_toplevel = view
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t == "toplevel");
        let fullscreen = view
            .get("fullscreen")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let output_name = view
            .get("output-name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && *s != "null")
            .map(str::to_owned);
        let activated = view
            .get("activated")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if activated && is_toplevel {
            if let Some(ref out) = output_name {
                self.focused_output = Some(out.clone());
            }
        }
        self.views.insert(
            id,
            TrackedView {
                mapped,
                is_toplevel,
                fullscreen,
            },
        );
    }

    fn handle_event_json(&mut self, val: &Value) {
        let Some(event) = val.get("event").and_then(Value::as_str) else {
            return;
        };
        let Some(view) = val.get("view") else {
            return;
        };
        match event {
            "view-unmapped" => self.apply_view_json(view, true),
            "view-focused" => {
                if let Some(out) = view
                    .get("output-name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && *s != "null")
                {
                    self.focused_output = Some(out.to_string());
                }
                self.apply_view_json(view, false);
            }
            "view-mapped" | "view-fullscreen" | "view-set-output" => {
                self.apply_view_json(view, false);
            }
            _ => return,
        }
        self.emit_if_changed();
    }

    fn drain_readable(&mut self) -> bool {
        let mut tmp = [0u8; 4096];
        loop {
            match self.stream.read(&mut tmp) {
                Ok(0) => return false,
                Ok(n) => self.buf.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => return false,
            }
        }

        loop {
            if self.buf.len() < 4 {
                break;
            }
            let msg_len =
                u32::from_le_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
            if msg_len > 8 * 1024 * 1024 {
                return false;
            }
            if self.buf.len() < 4 + msg_len {
                break;
            }
            let payload = self.buf[4..4 + msg_len].to_vec();
            self.buf.drain(..4 + msg_len);
            if let Ok(val) = serde_json::from_slice::<Value>(&payload) {
                self.handle_event_json(&val);
            }
        }
        true
    }
}

pub fn discover_wayfire_socket() -> Option<PathBuf> {
    if let Some(raw) = env::var_os("WAYFIRE_SOCKET").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(raw);
        if p.exists() {
            return Some(p);
        }
    }
    let runtime = env::var_os("XDG_RUNTIME_DIR")?;
    let entries = fs::read_dir(runtime).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if let Some(s) = name.to_str() {
            if s.starts_with("wayfire-") && s.ends_with(".socket") {
                return Some(entry.path());
            }
        }
    }
    None
}

fn send_wf_msg(stream: &mut UnixStream, payload: &Value) -> io::Result<()> {
    let bytes =
        serde_json::to_vec(payload).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let len = (bytes.len() as u32).to_le_bytes();
    stream.write_all(&len)?;
    stream.write_all(&bytes)?;
    stream.flush()
}

fn read_wf_msg(stream: &mut UnixStream) -> io::Result<Value> {
    let mut hdr = [0u8; 4];
    stream.read_exact(&mut hdr)?;
    let len = u32::from_le_bytes(hdr) as usize;
    if len > 8 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "oversized Wayfire IPC payload",
        ));
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Starts an event-driven Wayfire IPC watcher on the GLib main loop.
/// Returns `Some(glib::SourceId)` when connected, or `None` if Wayfire IPC is unavailable.
pub fn start_wayfire_monitor<F>(on_change: F) -> Option<glib::SourceId>
where
    F: Fn(WayfireFocusState) + 'static,
{
    let sock_path = discover_wayfire_socket()?;
    let mut stream = UnixStream::connect(&sock_path).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));

    // 1. Fetch initial view list synchronously once on startup.
    send_wf_msg(
        &mut stream,
        &json!({ "method": "window-rules/list-views", "data": {} }),
    )
    .ok()?;
    let initial = read_wf_msg(&mut stream).ok()?;

    // 2. Subscribe to fullscreen, lifecycle, and focus events on the same connection.
    send_wf_msg(
        &mut stream,
        &json!({
            "method": "window-rules/events/watch",
            "data": {
                "events": [
                    "view-mapped",
                    "view-unmapped",
                    "view-fullscreen",
                    "view-focused",
                    "view-set-output"
                ]
            }
        }),
    )
    .ok()?;
    let _ = read_wf_msg(&mut stream);

    stream.set_nonblocking(true).ok()?;
    let raw_fd = stream.as_raw_fd();

    let mut inner = WayfireMonitorInner {
        stream,
        buf: Vec::with_capacity(4096),
        views: HashMap::new(),
        focused_output: None,
        last_emitted: None,
        on_change: Box::new(on_change),
    };

    if let Some(arr) = initial.as_array() {
        for v in arr {
            inner.apply_view_json(v, false);
        }
    }
    inner.emit_if_changed();

    let shared = Rc::new(RefCell::new(inner));
    let src_id = glib::unix_fd_add_local(
        raw_fd,
        glib::IOCondition::IN | glib::IOCondition::HUP | glib::IOCondition::ERR,
        move |_, cond| {
            if cond.contains(glib::IOCondition::ERR) {
                return glib::ControlFlow::Break;
            }
            let alive = shared.borrow_mut().drain_readable();
            if !alive || cond.contains(glib::IOCondition::HUP) {
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        },
    );
    Some(src_id)
}

fn resolve_layer_surface_local_cursor(
    cursor_json: &Value,
    outputs_json: &Value,
    views_json: &Value,
    namespace: &str,
) -> Option<Option<(f64, f64)>> {
    let pos = cursor_json.get("pos")?;
    let cx = pos.get("x").and_then(Value::as_f64)?;
    let cy = pos.get("y").and_then(Value::as_f64)?;
    let views = views_json.as_array()?;

    let mut output_origins: HashMap<i64, (f64, f64)> = HashMap::new();
    if let Some(outputs) = outputs_json.as_array() {
        for out in outputs {
            if let Some(id) = out.get("id").and_then(Value::as_i64) {
                let ox = out
                    .get("geometry")
                    .and_then(|g| g.get("x"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let oy = out
                    .get("geometry")
                    .and_then(|g| g.get("y"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                output_origins.insert(id, (ox, oy));
            }
        }
    }

    let mut found_mapped_view = false;
    for view in views {
        let app_id = view.get("app-id").and_then(Value::as_str).unwrap_or("");
        if app_id != namespace {
            continue;
        }
        let mapped = view.get("mapped").and_then(Value::as_bool).unwrap_or(false);
        if !mapped {
            continue;
        }
        let Some(geom) = view.get("geometry") else {
            continue;
        };
        let vx = geom.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let vy = geom.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        let vw = geom.get("width").and_then(Value::as_f64).unwrap_or(0.0);
        let vh = geom.get("height").and_then(Value::as_f64).unwrap_or(0.0);
        if vw <= 1.0 || vh <= 1.0 {
            // Surface is still initializing; fall back to GDK rather than forcing a clear.
            return None;
        }
        found_mapped_view = true;
        let (ox, oy) = view
            .get("output-id")
            .and_then(Value::as_i64)
            .and_then(|id| output_origins.get(&id).copied())
            .unwrap_or((0.0, 0.0));
        let local_x = cx - (ox + vx);
        let local_y = cy - (oy + vy);
        if local_x >= 0.0 && local_y >= 0.0 && local_x < vw && local_y < vh {
            return Some(Some((local_x, local_y)));
        }
    }

    found_mapped_view.then_some(None)
}

/// Queries Wayfire's authoritative hardware cursor position against a mapped layer-shell
/// surface (identified by its `namespace` / `app-id`).
///
/// - `None`: Wayfire IPC unavailable or geometry inconclusive (caller falls back to GDK).
/// - `Some(None)`: Surface is unmapped or real hardware cursor is outside the surface.
/// - `Some(Some((lx, ly)))`: Real hardware cursor position in surface-local coordinates.
pub fn query_layer_surface_cursor_pos(namespace: &str) -> Option<Option<(f64, f64)>> {
    let sock_path = discover_wayfire_socket()?;
    let mut stream = UnixStream::connect(&sock_path).ok()?;
    let timeout = Some(Duration::from_millis(40));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    send_wf_msg(
        &mut stream,
        &json!({ "method": "window-rules/get_cursor_position", "data": {} }),
    )
    .ok()?;
    let cursor_json = read_wf_msg(&mut stream).ok()?;

    send_wf_msg(
        &mut stream,
        &json!({ "method": "window-rules/list-outputs", "data": {} }),
    )
    .ok()?;
    let outputs_json = read_wf_msg(&mut stream).ok()?;

    send_wf_msg(
        &mut stream,
        &json!({ "method": "window-rules/list-views", "data": {} }),
    )
    .ok()?;
    let views_json = read_wf_msg(&mut stream).ok()?;

    resolve_layer_surface_local_cursor(&cursor_json, &outputs_json, &views_json, namespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_surface_cursor_resolution_handles_inside_outside_and_multimonitor() {
        let outputs = json!([
            { "id": 1, "geometry": { "x": 0.0, "y": 0.0, "width": 1920.0, "height": 1080.0 } },
            { "id": 2, "geometry": { "x": 1920.0, "y": 0.0, "width": 2560.0, "height": 1440.0 } }
        ]);
        let views = json!([
            {
                "id": 99,
                "app-id": "kanso-notifications-toasts",
                "output-id": 2,
                "mapped": true,
                "geometry": { "x": 2188.0, "y": 1200.0, "width": 360.0, "height": 180.0 }
            }
        ]);

        // Inside second monitor toast (global x = 1920 + 2188 + 40 = 4148, y = 1200 + 50 = 1250)
        let inside = json!({ "result": "ok", "pos": { "x": 4148.0, "y": 1250.0 } });
        assert_eq!(
            resolve_layer_surface_local_cursor(
                &inside,
                &outputs,
                &views,
                "kanso-notifications-toasts"
            ),
            Some(Some((40.0, 50.0)))
        );

        // Outside the toast on first monitor -> authoritative Some(None)
        let outside = json!({ "result": "ok", "pos": { "x": 800.0, "y": 500.0 } });
        assert_eq!(
            resolve_layer_surface_local_cursor(
                &outside,
                &outputs,
                &views,
                "kanso-notifications-toasts"
            ),
            Some(None)
        );

        // Unmapped surface (or not yet registered by compositor) -> None (inconclusive, defer to GDK)
        let unmapped = json!([
            {
                "id": 99,
                "app-id": "kanso-notifications-toasts",
                "output-id": 2,
                "mapped": false,
                "geometry": { "x": 2188.0, "y": 1200.0, "width": 360.0, "height": 180.0 }
            }
        ]);
        assert_eq!(
            resolve_layer_surface_local_cursor(
                &inside,
                &outputs,
                &unmapped,
                "kanso-notifications-toasts"
            ),
            None
        );

        // Zero-sized initializing surface -> None (inconclusive, defer to GDK)
        let zero_size = json!([
            {
                "id": 99,
                "app-id": "kanso-notifications-toasts",
                "output-id": 2,
                "mapped": true,
                "geometry": { "x": 2188.0, "y": 1200.0, "width": 0.0, "height": 0.0 }
            }
        ]);
        assert_eq!(
            resolve_layer_surface_local_cursor(
                &inside,
                &outputs,
                &zero_size,
                "kanso-notifications-toasts"
            ),
            None
        );
    }
}
