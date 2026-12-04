use crate::config::WorkspaceFilter;
use crate::model::{WindowEntry, WindowGeometry};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct OutputInfo {
    pub id: i64,
    pub name: String,
    pub width: f64,
    pub height: f64,
    pub wset_index: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseWindowOutcome {
    /// Wayfire accepted the close request and dispatched close to the window.
    Closed,
    /// Wayfire reported that the view no longer exists (already closed).
    AlreadyGone,
}

pub struct WayfireIpc {
    stream: UnixStream,
}

impl WayfireIpc {
    pub fn connect(socket_path: &Path) -> Result<Self, String> {
        let stream = UnixStream::connect(socket_path).map_err(|e| {
            format!(
                "failed to connect to Wayfire IPC {}: {e}",
                socket_path.display()
            )
        })?;
        let _ = stream.set_read_timeout(Some(Duration::from_millis(1200)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(1200)));
        Ok(Self { stream })
    }

    pub fn call(&mut self, method: &str, data: Value) -> Result<Value, String> {
        let payload = serde_json::to_vec(&json!({
            "method": method,
            "data": data,
        }))
        .map_err(|e| format!("failed to encode Wayfire IPC call {method}: {e}"))?;

        let len_bytes = (payload.len() as u32).to_le_bytes();
        self.stream
            .write_all(&len_bytes)
            .and_then(|()| self.stream.write_all(&payload))
            .map_err(|e| format!("failed to write Wayfire IPC call {method}: {e}"))?;

        let mut header = [0u8; 4];
        self.stream
            .read_exact(&mut header)
            .map_err(|e| format!("failed to read Wayfire IPC response header for {method}: {e}"))?;
        let resp_len = u32::from_le_bytes(header) as usize;
        if resp_len > 16 * 1024 * 1024 {
            return Err(format!("Wayfire IPC response too large ({resp_len} bytes)"));
        }

        let mut buf = vec![0u8; resp_len];
        self.stream
            .read_exact(&mut buf)
            .map_err(|e| format!("failed to read Wayfire IPC response body for {method}: {e}"))?;

        serde_json::from_slice::<Value>(&buf)
            .map_err(|e| format!("failed to decode Wayfire IPC response JSON for {method}: {e}"))
    }

    pub fn query_windows(
        &mut self,
        filter: WorkspaceFilter,
        include_minimized: bool,
    ) -> Result<(Option<OutputInfo>, Vec<WindowEntry>), String> {
        let focused_val = self.call("window-rules/get-focused-output", json!({})).ok();
        let outputs_val = self.call("window-rules/list-outputs", json!({})).ok();
        let views_val = self.call("window-rules/list-views", json!({}))?;

        let focused = focused_val.as_ref().and_then(parse_focused_output);
        let outputs = outputs_val.as_ref().map(parse_outputs).unwrap_or_default();

        let windows = filter_and_sort_views(
            &views_val,
            focused.as_ref(),
            &outputs,
            filter,
            include_minimized,
        );
        Ok((focused, windows))
    }

    pub fn activate_window(&mut self, view_id: i64, was_minimized: bool) -> Result<(), String> {
        if was_minimized {
            let _ = self.call(
                "wm-actions/set-minimized",
                json!({ "id": view_id, "state": false }),
            );
        }
        let resp = self.call("window-rules/focus-view", json!({ "id": view_id }))?;
        if let Some(err) = resp.get("error").and_then(Value::as_str) {
            return Err(format!("window-rules/focus-view({view_id}) failed: {err}"));
        }
        Ok(())
    }

    pub fn close_window(&mut self, view_id: i64) -> Result<CloseWindowOutcome, String> {
        let resp = self.call("window-rules/close-view", json!({ "id": view_id }))?;
        parse_close_view_response(view_id, &resp)
    }
}

pub fn parse_close_view_response(view_id: i64, resp: &Value) -> Result<CloseWindowOutcome, String> {
    if let Some(err) = resp.get("error").and_then(Value::as_str) {
        if err.contains("No view with id") {
            return Ok(CloseWindowOutcome::AlreadyGone);
        }
        return Err(format!("window-rules/close-view({view_id}) failed: {err}"));
    }
    Ok(CloseWindowOutcome::Closed)
}

pub fn parse_focused_output(val: &Value) -> Option<OutputInfo> {
    let info = val.get("info").unwrap_or(val);
    parse_single_output(info)
}

pub fn parse_outputs(val: &Value) -> Vec<OutputInfo> {
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    arr.iter().filter_map(parse_single_output).collect()
}

fn parse_single_output(info: &Value) -> Option<OutputInfo> {
    let id = info.get("id")?.as_i64()?;
    let name = info
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let geo = info.get("geometry")?;
    let width = geo.get("width")?.as_f64()?;
    let height = geo.get("height")?.as_f64()?;
    let wset_index = info.get("wset-index").and_then(Value::as_i64).unwrap_or(-1);
    Some(OutputInfo {
        id,
        name,
        width,
        height,
        wset_index,
    })
}

/// Pure function that filters raw `window-rules/list-views` JSON to switchable toplevel
/// windows and orders them strictly Most-Recently-Used first.
pub fn filter_and_sort_views(
    views_val: &Value,
    focused_output: Option<&OutputInfo>,
    outputs: &[OutputInfo],
    filter: WorkspaceFilter,
    include_minimized: bool,
) -> Vec<WindowEntry> {
    let Some(arr) = views_val.as_array() else {
        return Vec::new();
    };

    let mut output_by_id: HashMap<i64, &OutputInfo> = HashMap::new();
    for out in outputs {
        output_by_id.insert(out.id, out);
    }
    if let Some(f) = focused_output {
        output_by_id.entry(f.id).or_insert(f);
    }

    let mut entries = Vec::new();
    for v in arr {
        let view_type = v.get("type").and_then(Value::as_str).unwrap_or("");
        let role = v.get("role").and_then(Value::as_str).unwrap_or("");
        let mapped = v.get("mapped").and_then(Value::as_bool).unwrap_or(false);
        let focusable = v.get("focusable").and_then(Value::as_bool).unwrap_or(true);
        if view_type != "toplevel" || role != "toplevel" || !mapped || !focusable {
            continue;
        }

        let app_id = v
            .get("app-id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let title = v
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        // Exclude transient switcher/launcher layer surfaces or nil placeholders.
        if app_id == "kanso-switcher" || app_id == "kanso-switcher-backdrop" {
            continue;
        }
        let has_identity =
            (!app_id.is_empty() && app_id != "nil") || (!title.is_empty() && title != "nil");
        if !has_identity {
            continue;
        }

        let minimized = v.get("minimized").and_then(Value::as_bool).unwrap_or(false);
        if minimized && !include_minimized {
            continue;
        }

        let id = match v.get("id").and_then(Value::as_i64) {
            Some(i) => i,
            None => continue,
        };
        let output_id = v.get("output-id").and_then(Value::as_i64).unwrap_or(-1);
        let output_name = v
            .get("output-name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let sticky = v.get("sticky").and_then(Value::as_bool).unwrap_or(false);
        let fullscreen = v
            .get("fullscreen")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let activated = v.get("activated").and_then(Value::as_bool).unwrap_or(false);
        let wset_index = v.get("wset-index").and_then(Value::as_i64).unwrap_or(-1);
        let last_focus_timestamp = v
            .get("last-focus-timestamp")
            .and_then(Value::as_u64)
            .unwrap_or(0);

        let geometry = parse_geometry(v.get("geometry"))
            .or_else(|| parse_geometry(v.get("base-geometry")))
            .unwrap_or_default();

        // Filter to active workspace when WorkspaceFilter::Current is selected.
        if filter == WorkspaceFilter::Current && !sticky {
            if let Some(out) = output_by_id.get(&output_id) {
                if out.wset_index >= 0 && wset_index >= 0 && out.wset_index != wset_index {
                    continue;
                }
                if out.width > 1.0
                    && out.height > 1.0
                    && geometry.width > 0.0
                    && geometry.height > 0.0
                {
                    let (cx, cy) = geometry.center();
                    let ws_dx = (cx / out.width).floor() as i64;
                    let ws_dy = (cy / out.height).floor() as i64;
                    if ws_dx != 0 || ws_dy != 0 {
                        continue;
                    }
                }
            }
        }

        entries.push(WindowEntry {
            id,
            app_id,
            title,
            output_id,
            output_name,
            geometry,
            last_focus_timestamp,
            activated,
            minimized,
            sticky,
            fullscreen,
            wset_index,
            icon_name: None,
        });
    }

    // MRU ordering: currently active window first, then highest last-focus-timestamp, then id desc.
    entries.sort_by(|a, b| {
        b.activated
            .cmp(&a.activated)
            .then_with(|| b.last_focus_timestamp.cmp(&a.last_focus_timestamp))
            .then_with(|| b.id.cmp(&a.id))
    });

    entries
}

fn parse_geometry(val: Option<&Value>) -> Option<WindowGeometry> {
    let obj = val?;
    Some(WindowGeometry {
        x: obj.get("x")?.as_f64()?,
        y: obj.get("y")?.as_f64()?,
        width: obj.get("width")?.as_f64()?,
        height: obj.get("height")?.as_f64()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_outputs() -> Vec<OutputInfo> {
        vec![OutputInfo {
            id: 1,
            name: "HDMI-A-2".to_string(),
            width: 1920.0,
            height: 1080.0,
            wset_index: 1,
        }]
    }

    #[test]
    fn filters_non_toplevels_other_workspaces_and_sorts_mru() {
        let views = json!([
            {
                "id": 6, "app-id": "awww-daemon", "title": "layer-shell",
                "type": "background", "role": "desktop-environment",
                "mapped": true, "focusable": false, "minimized": false,
                "activated": false, "sticky": false, "output-id": 1, "output-name": "HDMI-A-2",
                "wset-index": 1, "last-focus-timestamp": 0,
                "geometry": {"x": 0.0, "y": 0.0, "width": 1920.0, "height": 1080.0}
            },
            {
                "id": 10, "app-id": "firefox", "title": "Docs",
                "type": "toplevel", "role": "toplevel",
                "mapped": true, "focusable": true, "minimized": false,
                "activated": false, "sticky": false, "output-id": 1, "output-name": "HDMI-A-2",
                "wset-index": 1, "last-focus-timestamp": 200,
                "geometry": {"x": 0.0, "y": 0.0, "width": 1920.0, "height": 1026.0}
            },
            {
                "id": 20, "app-id": "foot", "title": "Terminal",
                "type": "toplevel", "role": "toplevel",
                "mapped": true, "focusable": true, "minimized": false,
                "activated": true, "sticky": false, "output-id": 1, "output-name": "HDMI-A-2",
                "wset-index": 1, "last-focus-timestamp": 300,
                "geometry": {"x": 100.0, "y": 100.0, "width": 800.0, "height": 600.0}
            },
            {
                "id": 30, "app-id": "v2rayN", "title": "Minimized",
                "type": "toplevel", "role": "toplevel",
                "mapped": true, "focusable": true, "minimized": true,
                "activated": false, "sticky": false, "output-id": 1, "output-name": "HDMI-A-2",
                "wset-index": 1, "last-focus-timestamp": 250,
                "geometry": {"x": 200.0, "y": 200.0, "width": 1000.0, "height": 700.0}
            },
            {
                "id": 40, "app-id": "thunar", "title": "Other Workspace",
                "type": "toplevel", "role": "toplevel",
                "mapped": true, "focusable": true, "minimized": false,
                "activated": false, "sticky": false, "output-id": 1, "output-name": "HDMI-A-2",
                "wset-index": 1, "last-focus-timestamp": 280,
                "geometry": {"x": 2020.0, "y": 100.0, "width": 1000.0, "height": 700.0}
            }
        ]);

        let outs = sample_outputs();
        let cur = filter_and_sort_views(
            &views,
            Some(&outs[0]),
            &outs,
            WorkspaceFilter::Current,
            true,
        );
        let ids: Vec<i64> = cur.iter().map(|w| w.id).collect();
        assert_eq!(ids, vec![20, 30, 10]);

        let no_min = filter_and_sort_views(
            &views,
            Some(&outs[0]),
            &outs,
            WorkspaceFilter::Current,
            false,
        );
        let ids_no_min: Vec<i64> = no_min.iter().map(|w| w.id).collect();
        assert_eq!(ids_no_min, vec![20, 10]);

        let all = filter_and_sort_views(&views, Some(&outs[0]), &outs, WorkspaceFilter::All, true);
        let ids_all: Vec<i64> = all.iter().map(|w| w.id).collect();
        assert_eq!(ids_all, vec![20, 40, 30, 10]);
    }

    #[test]
    fn parse_close_view_response_distinguishes_closed_already_gone_and_error() {
        assert_eq!(
            parse_close_view_response(42, &json!({ "result": "ok" })).unwrap(),
            CloseWindowOutcome::Closed
        );
        assert_eq!(
            parse_close_view_response(
                42,
                &json!({
                    "error": "Error during execution of the handler for method \"window-rules/close-view\": No view with id=42"
                })
            )
            .unwrap(),
            CloseWindowOutcome::AlreadyGone
        );
        let err = parse_close_view_response(42, &json!({ "error": "permission denied" }))
            .expect_err("unexpected IPC error should fail");
        assert!(err.contains("window-rules/close-view(42)"));
    }

    #[test]
    fn close_window_sends_close_view_ipc_request() {
        use std::os::unix::net::UnixListener;
        use std::thread;
        use std::time::{SystemTime, UNIX_EPOCH};

        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sock_path = std::env::temp_dir().join(format!("kanso-switcher-wf-close-{uniq}.sock"));
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut hdr = [0u8; 4];
            stream.read_exact(&mut hdr).unwrap();
            let len = u32::from_le_bytes(hdr) as usize;
            let mut body = vec![0u8; len];
            stream.read_exact(&mut body).unwrap();
            let req: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(req["method"], "window-rules/close-view");
            assert_eq!(req["data"]["id"], 320);

            let resp = serde_json::to_vec(&json!({ "result": "ok" })).unwrap();
            stream
                .write_all(&(resp.len() as u32).to_le_bytes())
                .unwrap();
            stream.write_all(&resp).unwrap();
        });

        let mut ipc = WayfireIpc::connect(&sock_path).unwrap();
        assert_eq!(ipc.close_window(320).unwrap(), CloseWindowOutcome::Closed);
        server.join().unwrap();
        let _ = std::fs::remove_file(&sock_path);
    }
}
