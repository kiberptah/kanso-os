use crate::model::{detect_kanso_header, Rect, WindowMenuAction, WindowMenuTarget};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

pub const MENU_EVENTS: &[&str] = &["view-show-window-menu", "view-unmapped"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WayfireEvent {
    ShowWindowMenu(WindowMenuTarget),
    ViewUnmapped { view_id: u64 },
    Other,
}

fn parse_rect(v: &Value) -> Option<Rect> {
    Some(Rect {
        x: v.get("x")?.as_f64()?.round() as i32,
        y: v.get("y")?.as_f64()?.round() as i32,
        width: v.get("width")?.as_f64()?.round() as i32,
        height: v.get("height")?.as_f64()?.round() as i32,
    })
}

pub fn parse_wayfire_message(msg: &Value) -> WayfireEvent {
    let Some(event_name) = msg.get("event").and_then(Value::as_str) else {
        return WayfireEvent::Other;
    };

    match event_name {
        "view-show-window-menu" => {
            let Some(view) = msg.get("view") else {
                return WayfireEvent::Other;
            };
            let Some(view_id) = view.get("id").and_then(Value::as_u64) else {
                return WayfireEvent::Other;
            };

            let title = view
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let app_id = view
                .get("app-id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let tiled_edges = view.get("tiled-edges").and_then(Value::as_u64).unwrap_or(0) as u32;
            let fullscreen = view
                .get("fullscreen")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let minimized = view
                .get("minimized")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let can_resize = msg
                .get("can-resize")
                .and_then(Value::as_bool)
                .unwrap_or(true);

            let output = msg.get("output");
            let output_name = output
                .and_then(|o| o.get("name"))
                .and_then(Value::as_str)
                .or_else(|| view.get("output-name").and_then(Value::as_str))
                .filter(|s| !s.is_empty() && *s != "null")
                .map(str::to_owned);

            let output_geometry = output
                .and_then(|o| o.get("geometry"))
                .and_then(parse_rect)
                .unwrap_or_else(|| Rect::new(0, 0, 1920, 1080));
            let workarea = output
                .and_then(|o| o.get("workarea"))
                .and_then(parse_rect)
                .unwrap_or(output_geometry);

            let anchor_x = msg
                .get("position")
                .and_then(|p| p.get("x"))
                .and_then(Value::as_f64)
                .map(|v| v.round() as i32)
                .unwrap_or(0);
            let anchor_y = msg
                .get("position")
                .and_then(|p| p.get("y"))
                .and_then(Value::as_f64)
                .map(|v| v.round() as i32)
                .unwrap_or(0);

            let kanso_header = view
                .get("geometry")
                .and_then(parse_rect)
                .zip(view.get("base-geometry").and_then(parse_rect))
                .and_then(|(geom, base)| detect_kanso_header(geom, base, fullscreen, anchor_y));

            WayfireEvent::ShowWindowMenu(WindowMenuTarget {
                view_id,
                title,
                app_id,
                tiled_edges,
                fullscreen,
                minimized,
                can_resize,
                output_name,
                output_geometry,
                workarea,
                anchor_x,
                anchor_y,
                kanso_header,
            })
        }
        "view-unmapped" => {
            if let Some(view_id) = msg
                .get("view")
                .and_then(|v| v.get("id"))
                .and_then(Value::as_u64)
            {
                WayfireEvent::ViewUnmapped { view_id }
            } else {
                WayfireEvent::Other
            }
        }
        _ => WayfireEvent::Other,
    }
}

/// Build the Wayfire IPC payload(s) for executing a menu action on a target view.
pub fn action_requests(target: &WindowMenuTarget, action: WindowMenuAction) -> Vec<Value> {
    match action {
        WindowMenuAction::ToggleMaximize => vec![
            json!({
                "method": "wm-actions/set-maximized",
                "data": {
                    "view_id": target.view_id,
                    "state": !target.is_maximized()
                }
            }),
            json!({
                "method": "window-rules/focus-view",
                "data": {
                    "id": target.view_id
                }
            }),
        ],
        WindowMenuAction::ComfortSize => vec![
            json!({
                "method": "wm-actions/set-comfort-size",
                "data": {
                    "view_id": target.view_id
                }
            }),
            json!({
                "method": "window-rules/focus-view",
                "data": {
                    "id": target.view_id
                }
            }),
        ],
        WindowMenuAction::Minimize => vec![json!({
            "method": "wm-actions/set-minimized",
            "data": {
                "view_id": target.view_id,
                "state": true
            }
        })],
        WindowMenuAction::Close => vec![json!({
            "method": "window-rules/close-view",
            "data": {
                "id": target.view_id
            }
        })],
    }
}

/// Send a single request to Wayfire IPC and return its JSON response.
pub fn send_wayfire_request(sock_path: &Path, payload: &Value) -> Result<Value, String> {
    let method = payload["method"].as_str().ok_or("missing Wayfire method")?;
    let value = kanso_wayfire_ipc::call(
        sock_path,
        method,
        payload["data"].clone(),
        Duration::from_millis(500),
    )
    .map_err(|err| format!("{method}: {err}"))?;
    if let Some(err) = value.get("error").and_then(Value::as_str) {
        return Err(format!("Wayfire IPC error: {err}"));
    }
    Ok(value)
}

/// Execute a window menu action against Wayfire IPC.
pub fn execute_window_action(
    sock_path: &Path,
    target: &WindowMenuTarget,
    action: WindowMenuAction,
) -> Result<(), String> {
    for req in action_requests(target, action) {
        send_wayfire_request(sock_path, &req)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TILED_EDGES_ALL;

    #[test]
    fn frame_decoder_handles_partial_and_multi_frame_reads() {
        let m1 = json!({"result": "ok"});
        let m2 = json!({"event": "view-unmapped", "view": {"id": 99}});
        use kanso_wayfire_ipc::{read_frame, write_frame};
        use std::io::Write;
        use std::os::unix::net::UnixStream;
        let (mut client, mut server) = UnixStream::pair().unwrap();
        let body = serde_json::to_vec(&m1).unwrap();
        let header = (body.len() as u32).to_le_bytes();
        server.write_all(&header[..3]).unwrap();
        let reader = std::thread::spawn(move || {
            let ack = read_frame(&mut client).unwrap();
            assert_eq!(ack, m1);
            let event = read_frame(&mut client).unwrap();
            assert_eq!(
                parse_wayfire_message(&event),
                WayfireEvent::ViewUnmapped { view_id: 99 }
            );
            assert_eq!(
                read_frame(&mut client).unwrap_err().kind(),
                std::io::ErrorKind::UnexpectedEof
            );
        });
        server.write_all(&header[3..]).unwrap();
        server.write_all(&body).unwrap();
        write_frame(&mut server, &m2).unwrap();
        drop(server);
        reader.join().unwrap();
    }

    #[test]
    fn parses_show_window_menu_event_and_builds_ipc_requests() {
        let ev = json!({
            "event": "view-show-window-menu",
            "view": {
                "id": 77,
                "title": "Kanso Settings",
                "app-id": "kanso-settings",
                "tiled-edges": TILED_EDGES_ALL,
                "fullscreen": false,
                "minimized": false,
                "geometry": {"x": 0, "y": 0, "width": 1920, "height": 1027},
                "base-geometry": {"x": 0, "y": 38, "width": 1920, "height": 989},
                "output-name": "HDMI-A-1"
            },
            "output": {
                "name": "HDMI-A-1",
                "geometry": {"x": 0, "y": 0, "width": 1920, "height": 1080},
                "workarea": {"x": 0, "y": 0, "width": 1920, "height": 1027}
            },
            "position": {"x": 640, "y": 24},
            "can-resize": true
        });

        let WayfireEvent::ShowWindowMenu(target) = parse_wayfire_message(&ev) else {
            panic!("expected ShowWindowMenu event");
        };
        assert_eq!(target.view_id, 77);
        assert!(target.is_maximized());
        assert_eq!(target.output_name.as_deref(), Some("HDMI-A-1"));
        assert_eq!(target.anchor_x, 640);
        assert_eq!(target.anchor_y, 24);
        assert_eq!(
            target.kanso_header,
            Some(crate::model::HeaderSpan {
                left: 0,
                right: 1920,
                bottom: 38
            })
        );

        let unmax = action_requests(&target, WindowMenuAction::ToggleMaximize);
        assert_eq!(unmax[0]["method"], "wm-actions/set-maximized");
        assert_eq!(unmax[0]["data"]["view_id"], 77);
        assert_eq!(unmax[0]["data"]["state"], false);

        let comfort = action_requests(&target, WindowMenuAction::ComfortSize);
        assert_eq!(comfort[0]["method"], "wm-actions/set-comfort-size");
        assert_eq!(comfort[0]["data"]["view_id"], 77);

        let min = action_requests(&target, WindowMenuAction::Minimize);
        assert_eq!(min[0]["method"], "wm-actions/set-minimized");
        assert_eq!(min[0]["data"]["state"], true);

        let close = action_requests(&target, WindowMenuAction::Close);
        assert_eq!(close[0]["method"], "window-rules/close-view");
        assert_eq!(close[0]["data"]["id"], 77);
    }
}
