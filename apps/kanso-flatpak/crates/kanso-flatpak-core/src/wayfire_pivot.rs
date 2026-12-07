//! True screen centering, center-pivot window morphing, and live `[pixdecor]` chrome metrics
//! via Wayfire IPC (`WAYFIRE_SOCKET`) and `~/.config/wayfire.ini`.
//!
//! Keeps Kanso dialog windows dead-center on their monitor (`output.geometry`) when first mapped,
//! and whenever the window morphs in size (Inspecting -> Confirm, expanding Details, or
//! Confirm -> Progress), pivots smoothly around its current center at 60 FPS:
//! - If the user never moved the window, it stays dead-center on screen regardless of size.
//! - If the user dragged the window elsewhere, its new center becomes the pivot so morphing
//!   never snaps it back to screen center.
//! - Gracefully degrades to a silent no-op when Wayfire IPC is unavailable.

use crate::paths::KansoFlatpakPaths;
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const ANIMATION_ECHO_GRACE: Duration = Duration::from_millis(180);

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

/// RGBA color (`0.0..=1.0` channels) matching Wayfire/pixdecor INI color syntax.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RgbaColor {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

/// Visual chrome parameters read from `[pixdecor]` in `wayfire.ini` so Kanso CSD dialog headers
/// (top specular bevel, flush corner buttons, and CSD shadow pad) match native `pixdecor` SSD
/// windows down to the sub-pixel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PixdecorChromeMetrics {
    pub title_height: i32,
    pub button_width: i32,
    pub rounded_corner_radius: i32,
    pub shadow_radius: i32,
    pub outline_width: f64,
    pub top_bevel_width: f64,
    pub top_bevel_color: RgbaColor,
    pub inactive_top_bevel_color: RgbaColor,
}

impl Default for PixdecorChromeMetrics {
    fn default() -> Self {
        Self {
            title_height: 38,
            button_width: 46,
            rounded_corner_radius: 20,
            shadow_radius: 12,
            outline_width: 1.0,
            top_bevel_width: 2.0,
            top_bevel_color: RgbaColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.36,
            },
            inactive_top_bevel_color: RgbaColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.16,
            },
        }
    }
}

impl PixdecorChromeMetrics {
    /// Reads live `[pixdecor]` values from `~/.config/wayfire.ini` (falling back to `/etc/skel`
    /// and Kanso defaults).
    pub fn load(paths: &KansoFlatpakPaths) -> Self {
        let raw = fs::read_to_string(paths.config_home().join("wayfire.ini"))
            .or_else(|_| fs::read_to_string("/etc/skel/.config/wayfire.ini"))
            .unwrap_or_default();
        Self::parse_wayfire_ini(&raw)
    }

    pub fn parse_wayfire_ini(raw: &str) -> Self {
        let mut metrics = Self::default();
        let mut in_pixdecor = false;
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                in_pixdecor = trimmed == "[pixdecor]";
                continue;
            }
            if !in_pixdecor {
                continue;
            }
            let Some((k, v)) = trimmed.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "title_height" => {
                    if let Ok(n) = val.parse::<i32>() {
                        if n > 0 {
                            metrics.title_height = n.clamp(24, 64);
                        }
                    }
                }
                "button_width" => {
                    if let Ok(n) = val.parse::<i32>() {
                        if n > 0 {
                            metrics.button_width = n.clamp(24, 96);
                        }
                    }
                }
                "rounded_corner_radius" => {
                    if let Ok(n) = val.parse::<i32>() {
                        metrics.rounded_corner_radius = n.clamp(0, 40);
                    }
                }
                "shadow_radius" => {
                    if let Ok(n) = val.parse::<i32>() {
                        metrics.shadow_radius = n.clamp(0, 32);
                    }
                }
                "outline_width" => {
                    if let Ok(f) = val.parse::<f64>() {
                        metrics.outline_width = f.clamp(0.0, 8.0);
                    }
                }
                "top_bevel_width" => {
                    if let Ok(f) = val.parse::<f64>() {
                        metrics.top_bevel_width = f.clamp(0.0, 8.0);
                    }
                }
                "top_bevel_color" => {
                    if let Some(c) = parse_wf_rgba(val) {
                        metrics.top_bevel_color = c;
                    }
                }
                "inactive_top_bevel_color" => {
                    if let Some(c) = parse_wf_rgba(val) {
                        metrics.inactive_top_bevel_color = c;
                    }
                }
                _ => {}
            }
        }
        metrics
    }

    /// Exact `pixdecor` flush corner extra width (`clamp(round(crad * 0.30), 0, 12)`).
    pub fn corner_extra(self) -> i32 {
        if self.rounded_corner_radius > 0 {
            ((self.rounded_corner_radius as f64) * 0.30)
                .round()
                .clamp(0.0, 12.0) as i32
        } else {
            0
        }
    }

    /// Exact `pixdecor` base button width (`button_width` if set, else `max(46, round(header_h * 1.21))`).
    pub fn effective_button_width(self) -> i32 {
        if self.button_width > 0 {
            self.button_width.clamp(24, 96)
        } else {
            ((self.title_height as f64) * 1.21).round().max(46.0) as i32
        }
    }

    /// Top inset below outer outline + top light bevel where flush button hover areas begin.
    pub fn button_top_inset(self) -> i32 {
        (self.outline_width + self.top_bevel_width).round().max(0.0) as i32
    }

    /// Right-side inset inside the outer outline.
    pub fn side_inset(self) -> i32 {
        self.outline_width.round().max(0.0) as i32
    }

    /// Inner corner radius inside the 1px outer outline (`max(0, corner_r - outline_w)`).
    pub fn inner_corner_radius(self) -> f64 {
        if self.rounded_corner_radius > 0 {
            ((self.rounded_corner_radius as f64) + 0.5 - self.outline_width).max(0.0)
        } else {
            0.0
        }
    }

    /// Transparent CSD margin (`shadow_radius * 2`) required for `pixdecor` to render its
    /// native asymmetric elevation drop shadow around floating CSD windows.
    pub fn csd_shadow_pad(self) -> i32 {
        (self.shadow_radius * 2).clamp(0, 48)
    }
}

fn parse_wf_rgba(raw: &str) -> Option<RgbaColor> {
    let parts: Vec<f64> = raw
        .split_whitespace()
        .filter_map(|t| t.parse::<f64>().ok())
        .collect();
    if parts.len() == 4 {
        Some(RgbaColor {
            r: parts[0].clamp(0.0, 1.0),
            g: parts[1].clamp(0.0, 1.0),
            b: parts[2].clamp(0.0, 1.0),
            a: parts[3].clamp(0.0, 1.0),
        })
    } else {
        None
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
    pub animating_until: Option<Instant>,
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
            animating_until: None,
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

    fn active_clamp_workarea(&self, cx: f64, cy: f64) -> Option<WindowRect> {
        self.output.and_then(|o| {
            let on_active_ws = cx >= -o.screen_width as f64 * 0.25
                && cx <= o.screen_width as f64 * 1.25
                && cy >= -o.screen_height as f64 * 0.25
                && cy <= o.screen_height as f64 * 1.25;
            on_active_ws.then_some(o.workarea)
        })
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
        self.animating_until = None;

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

    /// Computes a synchronized animation step `(view_id, output_id, target_rect)` pivoting
    /// `(width, height)` cleanly around the current `pivot_center`.
    pub fn compute_animated_step(
        &mut self,
        width: i32,
        height: i32,
    ) -> Option<(u64, u64, WindowRect)> {
        self.compute_animated_step_at(width, height, Instant::now())
    }

    /// Deterministic version of `compute_animated_step` for unit tests.
    pub fn compute_animated_step_at(
        &mut self,
        width: i32,
        height: i32,
        now: Instant,
    ) -> Option<(u64, u64, WindowRect)> {
        let view_id = self.view_id?;
        let output_id = self.output_id.unwrap_or(1);
        let (cx, cy) = self
            .pivot_center
            .or_else(|| self.last_geom.map(WindowRect::center))?;
        let clamp = self.active_clamp_workarea(cx, cy);
        let target = Self::compute_centered_rect(cx, cy, width, height, clamp);
        self.pending_configure = Some(target);
        self.last_geom = Some(target);
        self.animating_until = Some(now + ANIMATION_ECHO_GRACE);
        Some((view_id, output_id, target))
    }

    /// Handles a `view-geometry-changed` event for our tracked view.
    ///
    /// - If this echoes our own `configure-view`, acknowledges it without changing `pivot_center`.
    /// - If position changed while `(width, height)` stayed identical, records a user drag by
    ///   updating `pivot_center` to the window's new center (never snaps back to screen center).
    /// - If `(width, height)` changed while our 60 FPS morph animation is actively running,
    ///   absorbs stale intermediate echoes without issuing competing `configure-view` calls.
    /// - If `(width, height)` changed outside an active animation, returns `Some(target_rect)`
    ///   to keep the window symmetrically pivoted around `pivot_center`.
    pub fn on_geometry_changed(
        &mut self,
        geom: WindowRect,
        new_output_id: Option<u64>,
        new_output: Option<OutputMetrics>,
    ) -> Option<WindowRect> {
        self.on_geometry_changed_at(geom, new_output_id, new_output, Instant::now())
    }

    /// Deterministic version of `on_geometry_changed` for unit tests.
    pub fn on_geometry_changed_at(
        &mut self,
        geom: WindowRect,
        new_output_id: Option<u64>,
        new_output: Option<OutputMetrics>,
        now: Instant,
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
                self.animating_until = None;
                self.pivot_center = Some(geom.center());
            }
            self.last_geom = Some(geom);
            return None;
        }

        // Absorb stale intermediate size echoes while our 60 FPS animation loop is driving
        // configure-view frames so the background watch thread never fights the animator.
        if self.animating_until.is_some_and(|until| now < until) {
            return None;
        }

        // Size changed (window morphed content outside active animation): pivot around `pivot_center`!
        self.last_geom = Some(geom);
        let (cx, cy) = self.pivot_center.unwrap_or_else(|| prev.center());
        let clamp = self.active_clamp_workarea(cx, cy);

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
        self.animating_until = None;
    }
}

/// Active handle managing Wayfire IPC true-center + 60 FPS center-pivot morphing for this process.
pub struct WayfireCenterPivot {
    sock_path: PathBuf,
    tracker: Arc<Mutex<CenterPivotTracker>>,
    cmd_stream: Mutex<Option<UnixStream>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl WayfireCenterPivot {
    /// Starts the Wayfire IPC center-pivot watcher for the current PID.
    /// Waits briefly (up to 80ms) for `window-rules/events/watch` subscription so `view-mapped`
    /// is never missed. Returns `None` cleanly if Wayfire IPC is unavailable.
    pub fn start_for_current_process(app_id_hint: &str) -> Option<Arc<Self>> {
        let sock_path = resolve_wayfire_socket()?;
        let tracker = Arc::new(Mutex::new(CenterPivotTracker::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let tracker_bg = Arc::clone(&tracker);
        let sock_bg = sock_path.clone();
        let pid = std::process::id() as i64;
        let app_id = app_id_hint.to_string();
        let (ready_tx, ready_rx) = mpsc::channel::<bool>();

        let join = thread::spawn(move || {
            run_pivot_loop(&sock_bg, pid, &app_id, &tracker_bg, &stop_bg, ready_tx);
        });

        let _ = ready_rx.recv_timeout(Duration::from_millis(80));

        Some(Arc::new(Self {
            sock_path,
            tracker,
            cmd_stream: Mutex::new(None),
            stop,
            join: Some(join),
        }))
    }

    /// Synchronously updates Wayfire's view position & size to pivot `(width, height)` smoothly
    /// around the current center (using a persistent Unix socket for sub-millisecond 60 FPS frames).
    pub fn pivot_to_size(&self, width: i32, height: i32) {
        let step = {
            let Ok(mut guard) = self.tracker.lock() else {
                return;
            };
            guard.compute_animated_step(width, height)
        };
        let Some((view_id, output_id, target)) = step else {
            return;
        };
        self.send_configure_fast(view_id, output_id, target);
    }

    fn send_configure_fast(&self, view_id: u64, output_id: u64, target: WindowRect) {
        let req = json!({
            "method": "window-rules/configure-view",
            "data": {
                "id": view_id,
                "output_id": output_id,
                "geometry": {
                    "x": target.x,
                    "y": target.y,
                    "width": target.width,
                    "height": target.height,
                }
            }
        });

        let Ok(mut stream_guard) = self.cmd_stream.lock() else {
            return;
        };

        for _ in 0..2 {
            if stream_guard.is_none() {
                if let Ok(s) = UnixStream::connect(&self.sock_path) {
                    let _ = s.set_write_timeout(Some(Duration::from_millis(200)));
                    let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
                    *stream_guard = Some(s);
                } else {
                    return;
                }
            }
            if let Some(stream) = stream_guard.as_mut() {
                if write_ipc_frame(stream, &req).is_ok() && read_ipc_frame(stream).is_ok() {
                    return;
                }
                // Reconnect once on broken pipe / stale stream
                *stream_guard = None;
            }
        }
    }
}

impl Drop for WayfireCenterPivot {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.join.take();
    }
}

fn run_pivot_loop(
    sock_path: &Path,
    my_pid: i64,
    app_id_hint: &str,
    tracker: &Mutex<CenterPivotTracker>,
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
    let _ = watch_stream.set_read_timeout(Some(Duration::from_millis(120)));
    let _ = ready_tx.send(true);

    // Check once if our view already mapped before subscription finished.
    if let Some((view_id, output_id, geom)) = find_my_view(sock_path, my_pid, app_id_hint) {
        let output = query_output_metrics(sock_path, output_id);
        let target = tracker
            .lock()
            .ok()
            .and_then(|mut g| g.on_mapped(view_id, output_id, geom, output));
        if let Some(rect) = target {
            let _ = configure_view_geometry(sock_path, view_id, output_id, rect);
        }
    }

    while !stop.load(Ordering::SeqCst) {
        match read_ipc_frame(&mut watch_stream) {
            Ok(event) => {
                handle_ipc_event(sock_path, my_pid, app_id_hint, tracker, &event);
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
    tracker: &Mutex<CenterPivotTracker>,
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

    let tracked_id = tracker.lock().ok().and_then(|g| g.view_id);
    let matches_me = tracked_id == Some(view_id) || view_matches_process(view, my_pid, app_id_hint);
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
            let target = tracker
                .lock()
                .ok()
                .and_then(|mut g| g.on_mapped(view_id, output_id, geom, output));
            if let Some(rect) = target {
                let _ = configure_view_geometry(sock_path, view_id, output_id, rect);
            }
        }
        "view-geometry-changed" => {
            // Never configure a minimized window (avoids interfering with Minimize button)
            if view.get("minimized").and_then(Value::as_bool) == Some(true) {
                return;
            }
            let Some(geom) = parse_rect(view.get("geometry")) else {
                return;
            };
            let output_id = view.get("output-id").and_then(Value::as_u64);
            let (is_untracked, prev_output_id) = tracker
                .lock()
                .ok()
                .map(|g| (g.view_id.is_none(), g.output_id))
                .unwrap_or((true, None));

            if is_untracked {
                let oid = output_id.unwrap_or(1);
                let output = query_output_metrics(sock_path, oid);
                let target = tracker
                    .lock()
                    .ok()
                    .and_then(|mut g| g.on_mapped(view_id, oid, geom, output));
                if let Some(rect) = target {
                    let _ = configure_view_geometry(sock_path, view_id, oid, rect);
                }
                return;
            }

            let new_output = if output_id.is_some() && output_id != prev_output_id {
                output_id.and_then(|oid| query_output_metrics(sock_path, oid))
            } else {
                None
            };

            let target = tracker.lock().ok().and_then(|mut g| {
                let rect = g.on_geometry_changed(geom, output_id, new_output)?;
                let oid = g.output_id.unwrap_or(1);
                Some((oid, rect))
            });
            if let Some((oid, rect)) = target {
                let _ = configure_view_geometry(sock_path, view_id, oid, rect);
            }
        }
        "view-unmapped" => {
            if let Ok(mut g) = tracker.lock() {
                if g.view_id == Some(view_id) {
                    g.on_unmapped();
                }
            }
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
    fn parses_pixdecor_chrome_metrics_from_wayfire_ini() {
        let ini = r#"
[pixdecor]
rounded_corner_radius = 20
shadow_radius = 12
outline_width = 1.0
title_height = 38
button_width = 46
top_bevel_width = 2.0
top_bevel_color = 1.000 1.000 1.000 0.360
inactive_top_bevel_color = 1.000 1.000 1.000 0.160
"#;
        let m = PixdecorChromeMetrics::parse_wayfire_ini(ini);
        assert_eq!(m.title_height, 38);
        assert_eq!(m.effective_button_width(), 46);
        assert_eq!(m.corner_extra(), 6);
        assert_eq!(m.button_top_inset(), 3);
        assert_eq!(m.side_inset(), 1);
        assert_eq!(m.csd_shadow_pad(), 24);
        assert!((m.inner_corner_radius() - 19.5).abs() < 1e-6);
    }

    #[test]
    fn centers_on_true_screen_center_not_workarea_center() {
        let out = sample_output_with_right_taskbar();
        let mut tracker = CenterPivotTracker::new();
        let initial = WindowRect {
            x: 683,
            y: 440,
            width: 500,
            height: 200,
        };
        let moved = tracker
            .on_mapped(42, 1, initial, Some(out))
            .expect("should nudge to true screen center");
        assert_eq!(
            moved,
            WindowRect {
                x: 710,
                y: 440,
                width: 500,
                height: 200,
            }
        );
        assert_eq!(tracker.pivot_center, Some((960.0, 540.0)));
    }

    #[test]
    fn animated_steps_pivot_smoothly_around_current_center_and_respect_user_drag() {
        let out = sample_output_with_right_taskbar();
        let mut tracker = CenterPivotTracker::new();
        let initial = WindowRect {
            x: 710,
            y: 440,
            width: 500,
            height: 200,
        };
        assert_eq!(tracker.on_mapped(42, 1, initial, Some(out)), None);

        // Animated midpoint (530x280) pivots cleanly around (960, 540)
        let (_, _, mid) = tracker.compute_animated_step(530, 280).expect("step");
        assert_eq!(
            mid,
            WindowRect {
                x: 695,
                y: 400,
                width: 530,
                height: 280,
            }
        );
        // Echo from Wayfire should be absorbed without shifting pivot
        assert_eq!(tracker.on_geometry_changed(mid, None, None), None);
        assert_eq!(tracker.pivot_center, Some((960.0, 540.0)));

        // Now user drags window to (200, 150) -> new pivot (465, 290)
        let dragged = WindowRect {
            x: 200,
            y: 150,
            width: 530,
            height: 280,
        };
        assert_eq!(tracker.on_geometry_changed(dragged, None, None), None);
        assert_eq!(tracker.pivot_center, Some((465.0, 290.0)));

        // Subsequent animated step (560x360) pivots around (465, 290), NOT screen center!
        let (_, _, pivoted) = tracker.compute_animated_step(560, 360).expect("step 2");
        assert_eq!(
            pivoted,
            WindowRect {
                x: 185,
                y: 110,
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
        let near_edge = WindowRect {
            x: 1360,
            y: 20,
            width: 500,
            height: 200,
        };
        assert_eq!(tracker.on_geometry_changed(near_edge, None, None), None);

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

    #[test]
    fn ignores_stale_size_echoes_during_active_animation_without_fighting_pivot() {
        let out = sample_output_with_right_taskbar();
        let mut tracker = CenterPivotTracker::new();
        let initial = WindowRect {
            x: 710,
            y: 440,
            width: 500,
            height: 200,
        };
        assert_eq!(tracker.on_mapped(42, 1, initial, Some(out)), None);

        let t0 = Instant::now();
        // Frame 1 then Frame 2 emitted 16ms later before Frame 1's echo returns
        let (_, _, f1) = tracker
            .compute_animated_step_at(510, 240, t0)
            .expect("frame 1");
        let (_, _, f2) = tracker
            .compute_animated_step_at(520, 280, t0 + Duration::from_millis(16))
            .expect("frame 2");

        // Delayed echo of Frame 1 arrives at t0 + 20ms: must be absorbed (no competing configure!)
        assert_eq!(
            tracker.on_geometry_changed_at(f1, None, None, t0 + Duration::from_millis(20)),
            None
        );
        // Pivot and latest frame size must stay intact!
        assert_eq!(tracker.pivot_center, Some((960.0, 540.0)));
        assert_eq!(tracker.last_geom, Some(f2));

        // After animation grace expires, an external resize still pivots around (960, 540)
        let after_grace = t0 + Duration::from_millis(400);
        let uncentered_resize = WindowRect {
            x: f2.x,
            y: f2.y,
            width: 520,
            height: 340,
        };
        let recentered = tracker
            .on_geometry_changed_at(uncentered_resize, None, None, after_grace)
            .expect("should pivot after grace window");
        assert_eq!(recentered.center(), (960.0, 540.0));
    }
}
