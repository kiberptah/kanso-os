//! Wayfire state used for fullscreen inhibition and multi-output toast placement.
use kanso_wayfire_ipc::{connect, discover_socket, read_frame, watch, write_frame, Watch};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io;
use std::time::Duration;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Focus {
    fullscreen: Option<i64>,
    pub(crate) output: Option<String>,
}

const EVENTS: &[&str] = &[
    "view-mapped",
    "view-unmapped",
    "view-fullscreen",
    "view-focused",
    "view-minimized",
    "view-set-output",
    "output-gain-focus",
    "output-removed",
];

pub fn watch_focus() -> Watch<Focus> {
    watch(EVENTS, |snapshot| {
        let views = snapshot.query("window-rules/list-views", json!({}))?;
        let output = snapshot.query("window-rules/get-focused-output", json!({}))?;
        Focus::from_snapshot(&views, &output)
    })
}

fn output_name(name: &Value) -> Option<&str> {
    name.as_str().filter(|s| !s.is_empty() && *s != "null")
}

impl Focus {
    pub(crate) fn from_snapshot(views: &Value, output: &Value) -> io::Result<Self> {
        let invalid =
            || io::Error::new(io::ErrorKind::InvalidData, "invalid Wayfire focus snapshot");
        let mut focus = Self::default();
        for view in views.as_array().ok_or_else(invalid)? {
            let id = view["id"].as_i64().ok_or_else(invalid)?;
            if !view["mapped"].is_boolean()
                || !view["type"].is_string()
                || !view["fullscreen"].is_boolean()
            {
                return Err(invalid());
            }
            focus.track_view(id, view, false);
        }
        focus.output = match output.get("info").ok_or_else(invalid)? {
            Value::Null => None,
            info => Some(output_name(&info["name"]).ok_or_else(invalid)?.to_owned()),
        };
        Ok(focus)
    }

    pub(crate) fn fullscreen_active(&self) -> bool {
        self.fullscreen.is_some()
    }

    fn track_view(&mut self, id: i64, view: &Value, focused: bool) {
        if !focused && view["activated"] != true && self.fullscreen != Some(id) {
            return;
        }
        if view["mapped"] == true
            && view["type"] == "toplevel"
            && view["fullscreen"] == true
            && view["minimized"] != true
            && (focused || view["activated"] == true)
        {
            self.fullscreen = Some(id);
        } else {
            self.fullscreen = None;
        }
    }

    pub(crate) fn apply_event(&mut self, message: &Value) {
        let Some(event) = message["event"].as_str() else {
            return;
        };
        match event {
            "output-gain-focus" => {
                self.output = output_name(&message["output"]["name"]).map(str::to_owned);
            }
            "output-removed" => {
                if self.output.as_deref() == output_name(&message["output"]["name"]) {
                    self.output = None;
                }
            }
            "view-unmapped" | "view-mapped" | "view-focused" | "view-fullscreen"
            | "view-set-output" | "view-minimized" => {
                if event == "view-focused" {
                    self.fullscreen = None;
                }
                let view = &message["view"];
                let Some(id) = view["id"].as_i64() else {
                    return;
                };
                if event == "view-unmapped" {
                    if self.fullscreen == Some(id) {
                        self.fullscreen = None;
                    }
                    return;
                }
                self.track_view(id, view, event == "view-focused");
                if event == "view-focused" || view["activated"] == true {
                    if let Some(name) = output_name(&view["output-name"]) {
                        self.output = Some(name.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
}

fn resolve_layer_surface_local_cursor(
    cursor_json: &Value,
    outputs_json: &Value,
    views_json: &Value,
    namespace: &str,
    expected_size: Option<(i32, i32)>,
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
        if let Some((ew, eh)) = expected_size {
            if ew > 1
                && eh > 1
                && ((vw - f64::from(ew)).abs() > 2.0 || (vh - f64::from(eh)).abs() > 2.0)
            {
                // Compositor geometry is mid-resize or still reflects a previous toast;
                // defer to GDK instead of clearing hover against stale bounds.
                return None;
            }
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
pub fn query_layer_surface_cursor_pos(
    namespace: &str,
    expected_size: Option<(i32, i32)>,
) -> Option<Option<(f64, f64)>> {
    let mut stream = connect(&discover_socket()?, Duration::from_millis(40)).ok()?;
    let mut query = |method: &str| {
        write_frame(&mut stream, &json!({ "method": method, "data": {} })).ok()?;
        read_frame(&mut stream).ok()
    };
    let cursor_json = query("window-rules/get_cursor_position")?;
    let outputs_json = query("window-rules/list-outputs")?;
    let views_json = query("window-rules/list-views")?;

    resolve_layer_surface_local_cursor(
        &cursor_json,
        &outputs_json,
        &views_json,
        namespace,
        expected_size,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_snapshots_and_accepts_no_focused_output() {
        let idle = json!({"info":null});
        assert_eq!(
            Focus::from_snapshot(&json!([]), &idle).unwrap(),
            Focus::default()
        );
        assert!(Focus::from_snapshot(&json!([{"id":123}]), &idle).is_err());
        assert!(Focus::from_snapshot(&json!([]), &json!({"error":"missing output"})).is_err());
    }

    #[test]
    fn fullscreen_and_output_events_follow_the_snapshot() {
        let view =
            json!({"id":1, "activated":true, "type":"toplevel", "mapped":true, "fullscreen":true});
        let mut focus = Focus::from_snapshot(
            &json!([view, {"id":2, "type":"overlay", "mapped":true, "fullscreen":true}]),
            &json!({"info":{"name":"DP-1"}}),
        )
        .unwrap();
        assert!(focus.fullscreen_active());
        focus.apply_event(&json!({"event":"view-focused","view":{"id":2,"fullscreen":false}}));
        assert!(!focus.fullscreen_active());
        let mut background = view.clone();
        background["activated"] = json!(false);
        focus.apply_event(&json!({"event":"view-fullscreen","view":background}));
        assert!(!focus.fullscreen_active());
        focus.apply_event(&json!({"event":"view-focused","view":view}));
        assert!(focus.fullscreen_active());
        focus.apply_event(&json!({"event":"view-unmapped","view":{"id":1}}));
        assert!(!focus.fullscreen_active());
        focus.apply_event(&json!({"event":"view-mapped","view":view}));
        assert!(focus.fullscreen_active());
        focus.apply_event(&json!({"event":"output-gain-focus","output":{"name":"DP-2"}}));
        focus.apply_event(&json!({"event":"output-removed","output":{"name":"DP-1"}}));
        assert_eq!(focus.output.as_deref(), Some("DP-2"));
        focus.apply_event(&json!({"event":"output-removed","output":{"name":"DP-2"}}));
        assert_eq!(focus.output, None);
    }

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
                "kanso-notifications-toasts",
                Some((360, 180)),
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
                "kanso-notifications-toasts",
                Some((360, 180)),
            ),
            Some(None)
        );

        // Stale/mid-resize compositor geometry (e.g. previous 180px toast while GTK allocated 280px)
        // -> None (inconclusive, defer to GDK rather than forcing a false hover clear)
        let upper_new_toast = json!({ "result": "ok", "pos": { "x": 4148.0, "y": 1150.0 } });
        assert_eq!(
            resolve_layer_surface_local_cursor(
                &upper_new_toast,
                &outputs,
                &views,
                "kanso-notifications-toasts",
                Some((360, 280)),
            ),
            None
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
                "kanso-notifications-toasts",
                None,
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
                "kanso-notifications-toasts",
                None,
            ),
            None
        );
    }
}
