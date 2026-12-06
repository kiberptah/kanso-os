//! True screen centering and center-pivot window morphing via Wayfire IPC (`WAYFIRE_SOCKET`).
//!
//! Keeps Kanso dialog windows dead-center on their monitor (`output.geometry`) when first mapped,
//! and whenever the window changes size (e.g., Inspecting -> Confirm, expanding Details, or
//! Confirm -> Progress), repositions it to pivot symmetrically around its current center:
//! - If the user never moved the window, it remains dead-center on screen regardless of size.
//! - If the user dragged the window elsewhere, its new center becomes the pivot so morphing
//!   never snaps it back to screen center.
//! - Gracefully degrades to a silent no-op when Wayfire IPC is unavailable.

use serde_json::{json, Value};
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl WindowRect {
    pub fn center(self) -> (f64, f64) {
        (
            self.x as f64 + self.width as f64 / 2.0,
            self.y as f64 + self.height as f64 / 2.0,
        )
    }

    pub fn approx_eq(self, other: Self, tol: i32) -> bool {
        (self.x - other.x).abs() <= tol
            && (self.y - other.y).abs() <= tol
            && (self.width - other.width).abs() <= tol
            && (self.height - other.height).abs() <= tol
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputMetrics {
    /// Output-local screen dimensions (`0, 0, width, height`) used for true physical screen center.
    pub screen_width: i32,
    pub screen_height: i32,
    /// Output-local workarea (excluding panels/taskbar) used solely to clamp edges safely on-screen.
    pub workarea: WindowRect,
}

impl OutputMetrics {
    pub fn true_screen_center(self) -> (f64, f64) {
        (
            self.screen_width as f64 / 2.0,
            self.screen_height as f64 / 2.0,
        )
    }
}

/// Pure, headless state machine tracking window center pivot across map, user drag, and content morph.
#[derive(Debug, Clone)]
pub struct CenterPivotTracker {
    pub view_id: Option<u64>,
    pub output_id: Option<u64>,
    pub output: Option<OutputMetrics>,
    pub last_geom: Option<WindowRect>,
    pub pivot_center: Option<(f64, f64)>,
    pub pending_configure: Option<WindowRect>,
}

impl Default for CenterPivotTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl CenterPivotTracker {
    pub fn new() -> Self {
        Self {
            view_id: None,
            output_id: None,
            output: None,
            last_geom: None,
            pivot_center: None,
            pending_configure: None,
        }
    }

    /// Computes a rect of `(width, height)` centered at `(cx, cy)` and clamped inside `workarea`.
    pub fn compute_centered_rect(
        cx: f64,
        cy: f64,
        width: i32,
        height: i32,
        clamp_workarea: Option<WindowRect>,
    ) -> WindowRect {
        let mut x = (cx - width as f64 / 2.0).round() as i32;
        let mut y = (cy - height as f64 / 2.0).round() as i32;

        if let Some(wa) = clamp_workarea {
            let max_x = (wa.x + wa.width - width).max(wa.x);
            let max_y = (wa.y + wa.height - height).max(wa.y);
            x = x.clamp(wa.x, max_x);
            y = y.clamp(wa.y, max_y);
        }

        WindowRect {
            x,
            y,
            width,
            height,
        }
    }

    /// Handles initial map (or first discovery) of our dialog view.
    /// Returns `Some(target_rect)` if `window-rules/configure-view` should move the view to true center.
    pub fn on_mapped(
        &mut self,
        view_id: u64,
        output_id: u64,
        geom: WindowRect,
        output: Option<OutputMetrics>,
    ) -> Option<WindowRect> {
        self.view_id = Some(view_id);
        self.output_id = Some(output_id);
        self.output = output;
        self.last_geom = Some(geom);
        self.pending_configure = None;

        let (cx, cy) = output
            .map(OutputMetrics::true_screen_center)
            .unwrap_or_else(|| geom.center());
        self.pivot_center = Some((cx, cy));

        let clamp = output.map(|o| o.workarea);
        let target = Self::compute_centered_rect(cx, cy, geom.width, geom.height, clamp);
        if target.x != geom.x || target.y != geom.y {
            self.pending_configure = Some(target);
            Some(target)
        } else {
            None
        }
    }

    /// Handles a `view-geometry-changed` event for our tracked view.
    ///
    /// - If this echoes our own `configure-view`, acknowledges it without changing `pivot_center`.
    /// - If position changed while `(width, height)` stayed identical, records a user drag by
    ///   updating `pivot_center` to the window's new center (never snaps back to screen center).
    /// - If `(width, height)` changed (content morph / expander toggle), returns `Some(target_rect)`
    ///   to keep the window symmetrically pivoted around `pivot_center`.
    pub fn on_geometry_changed(
        &mut self,
        geom: WindowRect,
        new_output_id: Option<u64>,
        new_output: Option<OutputMetrics>,
    ) -> Option<WindowRect> {
        if let Some(oid) = new_output_id {
            self.output_id = Some(oid);
        }
        if let Some(o) = new_output {
            self.output = Some(o);
        }

        // Ignore echo of our own configure-view (within 2px tolerance)
        if let Some(pending) = self.pending_configure {
            if geom.approx_eq(pending, 2) {
                self.pending_configure = None;
                self.last_geom = Some(geom);
                return None;
            }
        }

        let Some(prev) = self.last_geom else {
            self.last_geom = Some(geom);
            if self.pivot_center.is_none() {
                self.pivot_center = Some(geom.center());
            }
            return None;
        };

        let size_changed = geom.width != prev.width || geom.height != prev.height;
        let pos_changed = geom.x != prev.x || geom.y != prev.y;

        if !size_changed {
            if pos_changed {
                // User moved the window (or workspace offset shifted): adopt the new visual center.
                self.pending_configure = None;
                self.pivot_center = Some(geom.center());
            }
            self.last_geom = Some(geom);
            return None;
        }

        // Size changed (window morphed content): pivot smoothly around `pivot_center`!
        self.last_geom = Some(geom);
        let (cx, cy) = self.pivot_center.unwrap_or_else(|| prev.center());

        // Only clamp against output workarea when the window is on the active workspace
        // (i.e. inside `[0, screen_width)` and `[0, screen_height)`). If the user switched to
        // another workspace, keep pivoting cleanly on that workspace without pulling it back.
        let clamp = self.output.and_then(|o| {
            let on_active_ws = cx >= -o.screen_width as f64 * 0.25
                && cx <= o.screen_width as f64 * 1.25
                && cy >= -o.screen_height as f64 * 0.25
                && cy <= o.screen_height as f64 * 1.25;
            on_active_ws.then_some(o.workarea)
        });

        let target = Self::compute_centered_rect(cx, cy, geom.width, geom.height, clamp);
        if target.x != geom.x || target.y != geom.y {
            self.pending_configure = Some(target);
            Some(target)
        } else {
            self.pending_configure = None;
            None
        }
    }

    pub fn on_unmapped(&mut self) {
        self.view_id = None;
        self.last_geom = None;
        self.pending_configure = None;
    }
}

/// Active background handle managing Wayfire IPC true-center + center-pivot behavior for this process.
pub struct WayfireCenterPivot {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl WayfireCenterPivot {
    /// Starts the Wayfire IPC center-pivot watcher for the current PID (`app_id` filter optional).
    /// Waits briefly (up to 60ms) for `window-rules/events/watch` subscription so `view-mapped` is
    /// never missed. Returns `None` cleanly if Wayfire IPC is unavailable.
    pub fn start_for_current_process(app_id_hint: &str) -> Option<Self> {
        let sock_path = resolve_wayfire_socket()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let pid = std::process::id() as i64;
        let app_id = app_id_hint.to_string();
        let (ready_tx, ready_rx) = mpsc::channel::<bool>();

        let join = thread::spawn(move || {
            run_pivot_loop(&sock_path, pid, &app_id, &stop_bg, ready_tx);
        });

        // Wait briefly for the watch subscription handshake so we catch the initial `view-mapped` event.
        let _ = ready_rx.recv_timeout(Duration::from_millis(80));

        Some(Self {
            stop,
            join: Some(join),
        })
    }
}

impl Drop for WayfireCenterPivot {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Do not block GTK exit if the watcher is waiting on read timeout; detach cleanly.
        let _ = self.join.take();
    }
}

fn run_pivot_loop(
    sock_path: &Path,
    my_pid: i64,
    app_id_hint: &str,
    stop: &AtomicBool,
    ready_tx: mpsc::Sender<bool>,
) {
    let Ok(mut watch_stream) = UnixStream::connect(sock_path) else {
        let _ = ready_tx.send(false);
        return;
    };
    let _ = watch_stream.set_write_timeout(Some(Duration::from_secs(1)));
    let _ = watch_stream.set_read_timeout(Some(Duration::from_secs(1)));

    let subscribe = json!({
        "method": "window-rules/events/watch",
        "data": {
            "events": ["view-mapped", "view-geometry-changed", "view-unmapped"]
        }
    });
    if write_ipc_frame(&mut watch_stream, &subscribe).is_err() {
        let _ = ready_tx.send(false);
        return;
    }
    if read_ipc_frame(&mut watch_stream).is_err() {
        let _ = ready_tx.send(false);
        return;
    }
    // Use short read timeout so thread exits promptly when `stop` is set.
    let _ = watch_stream.set_read_timeout(Some(Duration::from_millis(120)));
    let _ = ready_tx.send(true);

    let mut tracker = CenterPivotTracker::new();

    // Check once if our view already mapped before subscription finished.
    if let Some((view_id, output_id, geom)) = find_my_view(sock_path, my_pid, app_id_hint) {
        let output = query_output_metrics(sock_path, output_id);
        if let Some(target) = tracker.on_mapped(view_id, output_id, geom, output) {
            let _ = configure_view_geometry(sock_path, view_id, output_id, target);
        }
    }

    while !stop.load(Ordering::SeqCst) {
        match read_ipc_frame(&mut watch_stream) {
            Ok(event) => {
                handle_ipc_event(sock_path, my_pid, app_id_hint, &mut tracker, &event);
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || err.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
}

fn handle_ipc_event(
    sock_path: &Path,
    my_pid: i64,
    app_id_hint: &str,
    tracker: &mut CenterPivotTracker,
    event: &Value,
) {
    let Some(ev_name) = event.get("event").and_then(Value::as_str) else {
        return;
    };
    let Some(view) = event.get("view") else {
        return;
    };
    let Some(view_id) = view.get("id").and_then(Value::as_u64) else {
        return;
    };

    // Match strictly by our PID (or already-tracked view_id)
    let matches_me =
        tracker.view_id == Some(view_id) || view_matches_process(view, my_pid, app_id_hint);
    if !matches_me {
        return;
    }

    match ev_name {
        "view-mapped" => {
            let Some(geom) = parse_rect(view.get("geometry")) else {
                return;
            };
            let output_id = view.get("output-id").and_then(Value::as_u64).unwrap_or(1);
            let output = query_output_metrics(sock_path, output_id);
            if let Some(target) = tracker.on_mapped(view_id, output_id, geom, output) {
                let _ = configure_view_geometry(sock_path, view_id, output_id, target);
            }
        }
        "view-geometry-changed" => {
            let Some(geom) = parse_rect(view.get("geometry")) else {
                return;
            };
            let output_id = view.get("output-id").and_then(Value::as_u64);
            if tracker.view_id.is_none() {
                let oid = output_id.unwrap_or(1);
                let output = query_output_metrics(sock_path, oid);
                if let Some(target) = tracker.on_mapped(view_id, oid, geom, output) {
                    let _ = configure_view_geometry(sock_path, view_id, oid, target);
                }
                return;
            }

            let new_output = if output_id.is_some() && output_id != tracker.output_id {
                output_id.and_then(|oid| query_output_metrics(sock_path, oid))
            } else {
                None
            };

            if let Some(target) = tracker.on_geometry_changed(geom, output_id, new_output) {
                let oid = tracker.output_id.unwrap_or(1);
                let _ = configure_view_geometry(sock_path, view_id, oid, target);
            }
        }
        "view-unmapped" if tracker.view_id == Some(view_id) => {
            tracker.on_unmapped();
        }
        _ => {}
    }
}

fn view_matches_process(view: &Value, my_pid: i64, app_id_hint: &str) -> bool {
    let is_toplevel = view
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t == "toplevel");
    if !is_toplevel {
        return false;
    }
    if view.get("pid").and_then(Value::as_i64) == Some(my_pid) {
        return true;
    }
    if !app_id_hint.is_empty()
        && view.get("pid").and_then(Value::as_i64).unwrap_or(-1) <= 0
        && view
            .get("app-id")
            .and_then(Value::as_str)
            .is_some_and(|id| id == app_id_hint)
    {
        return true;
    }
    false
}

fn find_my_view(
    sock_path: &Path,
    my_pid: i64,
    app_id_hint: &str,
) -> Option<(u64, u64, WindowRect)> {
    let resp = ipc_call(sock_path, "window-rules/list-views", json!({})).ok()?;
    let views = resp.as_array()?;
    for view in views {
        let mapped = view.get("mapped").and_then(Value::as_bool).unwrap_or(false);
        if !mapped || !view_matches_process(view, my_pid, app_id_hint) {
            continue;
        }
        let id = view.get("id").and_then(Value::as_u64)?;
        let output_id = view.get("output-id").and_then(Value::as_u64).unwrap_or(1);
        let geom = parse_rect(view.get("geometry"))?;
        return Some((id, output_id, geom));
    }
    None
}

fn query_output_metrics(sock_path: &Path, output_id: u64) -> Option<OutputMetrics> {
    let resp = ipc_call(
        sock_path,
        "window-rules/output-info",
        json!({ "id": output_id }),
    )
    .ok()
    .or_else(|| {
        let list = ipc_call(sock_path, "window-rules/list-outputs", json!({})).ok()?;
        list.as_array()?
            .iter()
            .find(|o| o.get("id").and_then(Value::as_u64) == Some(output_id))
            .cloned()
    })?;
    let geom = parse_rect(resp.get("geometry"))?;
    let workarea = parse_rect(resp.get("workarea")).unwrap_or(WindowRect {
        x: 0,
        y: 0,
        width: geom.width,
        height: geom.height,
    });
    Some(OutputMetrics {
        screen_width: geom.width,
        screen_height: geom.height,
        workarea,
    })
}

fn configure_view_geometry(
    sock_path: &Path,
    view_id: u64,
    output_id: u64,
    target: WindowRect,
) -> std::io::Result<()> {
    let _ = ipc_call(
        sock_path,
        "window-rules/configure-view",
        json!({
            "id": view_id,
            "output_id": output_id,
            "geometry": {
                "x": target.x,
                "y": target.y,
                "width": target.width,
                "height": target.height,
            }
        }),
    )?;
    Ok(())
}

fn parse_rect(val: Option<&Value>) -> Option<WindowRect> {
    let obj = val?.as_object()?;
    let x = obj.get("x")?.as_f64()?.round() as i32;
    let y = obj.get("y")?.as_f64()?.round() as i32;
    let width = obj.get("width")?.as_f64()?.round() as i32;
    let height = obj.get("height")?.as_f64()?.round() as i32;
    if width <= 0 || height <= 0 {
        return None;
    }
    Some(WindowRect {
        x,
        y,
        width,
        height,
    })
}

pub fn resolve_wayfire_socket() -> Option<PathBuf> {
    if let Some(raw) = env::var_os("WAYFIRE_SOCKET") {
        let p = PathBuf::from(raw);
        if p.exists() {
            return Some(p);
        }
    }
    let dirs: Vec<PathBuf> = [
        env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from),
        Some(PathBuf::from("/tmp")),
    ]
    .into_iter()
    .flatten()
    .collect();

    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut matches: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("wayfire-") && n.ends_with(".socket"))
            })
            .collect();
        matches.sort();
        if let Some(found) = matches.into_iter().next() {
            return Some(found);
        }
    }
    None
}

fn ipc_call(sock_path: &Path, method: &str, data: Value) -> std::io::Result<Value> {
    let mut stream = UnixStream::connect(sock_path)?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    let req = json!({
        "method": method,
        "data": data,
    });
    write_ipc_frame(&mut stream, &req)?;
    read_ipc_frame(&mut stream)
}

fn write_ipc_frame(stream: &mut UnixStream, payload: &Value) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(payload)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let len = (bytes.len() as u32).to_le_bytes();
    stream.write_all(&len)?;
    stream.write_all(&bytes)?;
    stream.flush()
}

fn read_ipc_frame(stream: &mut UnixStream) -> std::io::Result<Value> {
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > 8 * 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid Wayfire IPC frame size",
        ));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    serde_json::from_slice(&buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_output_with_right_taskbar() -> OutputMetrics {
        OutputMetrics {
            screen_width: 1920,
            screen_height: 1080,
            workarea: WindowRect {
                x: 0,
                y: 0,
                width: 1866,
                height: 1080,
            },
        }
    }

    #[test]
    fn centers_on_true_screen_center_not_workarea_center() {
        let out = sample_output_with_right_taskbar();
        let mut tracker = CenterPivotTracker::new();
        // Wayfire [place] mode=center initially placed a 500x200 window centered in workarea (x=683, y=440)
        let initial = WindowRect {
            x: 683,
            y: 440,
            width: 500,
            height: 200,
        };
        let moved = tracker
            .on_mapped(42, 1, initial, Some(out))
            .expect("should nudge to true screen center");
        // True screen center is (960, 540) -> x = 960 - 250 = 710, y = 540 - 100 = 440
        assert_eq!(
            moved,
            WindowRect {
                x: 710,
                y: 440,
                width: 500,
                height: 200
            }
        );
        assert_eq!(tracker.pivot_center, Some((960.0, 540.0)));
    }

    #[test]
    fn morphing_from_inspect_to_install_stays_centered_at_true_screen_center() {
        let out = sample_output_with_right_taskbar();
        let mut tracker = CenterPivotTracker::new();
        let initial = WindowRect {
            x: 710,
            y: 440,
            width: 500,
            height: 200,
        };
        assert_eq!(tracker.on_mapped(42, 1, initial, Some(out)), None);

        // Morph to larger confirm prompt (540x380): Wayland keeps top-left (710, 440) pinned
        let morphed = WindowRect {
            x: 710,
            y: 440,
            width: 540,
            height: 380,
        };
        let recentered = tracker
            .on_geometry_changed(morphed, None, None)
            .expect("should pivot from true center");
        // Centered at (960, 540): x = 960 - 270 = 690, y = 540 - 190 = 350
        assert_eq!(
            recentered,
            WindowRect {
                x: 690,
                y: 350,
                width: 540,
                height: 380,
            }
        );

        // Echo of our own configure-view should NOT trigger another move or shift pivot_center
        assert_eq!(tracker.on_geometry_changed(recentered, None, None), None);
        assert_eq!(tracker.pivot_center, Some((960.0, 540.0)));
    }

    #[test]
    fn user_drag_updates_pivot_so_subsequent_morph_never_snaps_back_to_center() {
        let out = sample_output_with_right_taskbar();
        let mut tracker = CenterPivotTracker::new();
        let initial = WindowRect {
            x: 710,
            y: 440,
            width: 500,
            height: 200,
        };
        assert_eq!(tracker.on_mapped(42, 1, initial, Some(out)), None);

        // User drags window to (200, 150) while inspecting
        let dragged = WindowRect {
            x: 200,
            y: 150,
            width: 500,
            height: 200,
        };
        assert_eq!(tracker.on_geometry_changed(dragged, None, None), None);
        // New pivot center is (200 + 250, 150 + 100) = (450, 250)
        assert_eq!(tracker.pivot_center, Some((450.0, 250.0)));

        // Window morphs from 500x200 to 560x360: must pivot around (450, 250), NOT (960, 540)!
        let morphed = WindowRect {
            x: 200,
            y: 150,
            width: 560,
            height: 360,
        };
        let pivoted = tracker
            .on_geometry_changed(morphed, None, None)
            .expect("should pivot around user's center");
        // x = 450 - 280 = 170, y = 250 - 180 = 70
        assert_eq!(
            pivoted,
            WindowRect {
                x: 170,
                y: 70,
                width: 560,
                height: 360,
            }
        );
    }

    #[test]
    fn clamps_large_morphed_window_safely_within_workarea() {
        let out = sample_output_with_right_taskbar();
        let mut tracker = CenterPivotTracker::new();
        let initial = WindowRect {
            x: 1300,
            y: 10,
            width: 500,
            height: 200,
        };
        let _ = tracker.on_mapped(42, 1, initial, Some(out));
        // Simulate user dragging near top-right corner
        let near_edge = WindowRect {
            x: 1360,
            y: 20,
            width: 500,
            height: 200,
        };
        assert_eq!(tracker.on_geometry_changed(near_edge, None, None), None);

        // Expanding height/width near top-right clamps cleanly inside workarea (x <= 1326, y >= 0)
        let expanded = WindowRect {
            x: 1360,
            y: 20,
            width: 540,
            height: 400,
        };
        let clamped = tracker
            .on_geometry_changed(expanded, None, None)
            .expect("should clamp inside workarea");
        assert!(clamped.y >= 0);
        assert!(clamped.x + clamped.width <= out.workarea.width);
    }
}
