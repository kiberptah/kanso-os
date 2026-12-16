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
use kanso_wayfire_ipc::{self as ipc, Update};
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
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

type ViewSnapshot = (PathBuf, Option<(u64, u64, WindowRect)>);

enum PivotInput {
    Wayfire(Update<ViewSnapshot>),
    Resize,
}

/// The IPC reader and the command worker live only as long as the dialog.
/// GTK publishes the latest size without waiting for either socket.
pub struct WayfireCenterPivot {
    _watch: ipc::Subscription,
    commands: mpsc::SyncSender<PivotInput>,
    size: Arc<Mutex<Option<(i32, i32)>>>,
}

impl WayfireCenterPivot {
    pub fn start_for_current_process(app_id_hint: &str) -> Option<Arc<Self>> {
        let pid = std::process::id() as i64;
        let app_id = app_id_hint.to_owned();
        let snapshot_id = app_id.clone();
        let (commands, rx) = mpsc::sync_channel(32);
        let updates = commands.clone();
        let watch = ipc::subscribe(
            &["view-mapped", "view-geometry-changed", "view-unmapped"],
            move |snapshot| {
                let value = snapshot.query("window-rules/list-views", json!({}))?;
                let views = value.as_array().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "expected Wayfire view list")
                })?;
                Ok((
                    snapshot.path().to_owned(),
                    find_my_view(views, pid, &snapshot_id),
                ))
            },
            move |update| {
                updates
                    .send(PivotInput::Wayfire(update))
                    .map_err(|_| io::ErrorKind::BrokenPipe.into())
            },
        );
        let size = Arc::new(Mutex::new(None));
        let next_size = Arc::downgrade(&size);
        thread::spawn(move || {
            let mut tracker = CenterPivotTracker::new();
            let mut path = None;
            let mut connection = None;
            let mut previous_view = None;
            while let Ok(input) = rx.recv() {
                let Some(size) = next_size.upgrade() else {
                    break;
                };
                match input {
                    PivotInput::Wayfire(Update::State(_)) => {
                        if let Some(id) = tracker.view_id {
                            previous_view = Some(id);
                        }
                        tracker.on_unmapped();
                        connection = None;
                        path = None;
                    }
                    PivotInput::Wayfire(Update::Ready((sock, view))) => {
                        if let Some((id, output_id, geom)) = view {
                            let output = query_output_metrics(&sock, output_id);
                            if let Some(rect) =
                                tracker.restore_view(previous_view, id, output_id, geom, output)
                            {
                                let _ = configure_view_geometry(&sock, id, output_id, rect);
                            }
                        }
                        previous_view = None;
                        path = Some(sock);
                    }
                    PivotInput::Wayfire(Update::Event(event)) => {
                        if let Some(sock) = path.as_deref() {
                            handle_ipc_event(sock, pid, &app_id, &mut tracker, &event);
                        }
                    }
                    PivotInput::Resize => {}
                }

                // Consume the latest frame even if the bounded queue was full.
                let pending = size.lock().unwrap().take();
                if let (Some((width, height)), Some(sock)) = (pending, path.as_deref()) {
                    if let Some((id, output_id, target)) =
                        tracker.compute_animated_step(width, height)
                    {
                        let _ = send_frame(&mut connection, sock, id, output_id, target);
                    }
                }
            }
        });
        Some(Arc::new(Self {
            _watch: watch,
            commands,
            size,
        }))
    }

    pub fn pivot_to_size(&self, width: i32, height: i32) {
        let mut size = self.size.lock().unwrap();
        if size.replace((width, height)).is_none() {
            let _ = self.commands.try_send(PivotInput::Resize);
        }
    }
}

impl CenterPivotTracker {
    fn restore_view(
        &mut self,
        previous: Option<u64>,
        id: u64,
        output_id: u64,
        geom: WindowRect,
        output: Option<OutputMetrics>,
    ) -> Option<WindowRect> {
        if previous != Some(id) {
            return self.on_mapped(id, output_id, geom, output);
        }
        // The user may have moved the dialog while disconnected.
        self.view_id = Some(id);
        self.output_id = Some(output_id);
        self.output = output;
        self.last_geom = Some(geom);
        self.pivot_center = Some(geom.center());
        None
    }
}

fn send_frame(
    connection: &mut Option<UnixStream>,
    sock: &Path,
    id: u64,
    output_id: u64,
    target: WindowRect,
) -> io::Result<()> {
    let stream = match connection {
        Some(stream) => stream,
        None => connection.insert(ipc::connect(sock, Duration::from_millis(200))?),
    };
    if let Err(e) = ipc::request(
        stream,
        "window-rules/configure-view",
        geometry_data(id, output_id, target),
    ) {
        *connection = None;
        return Err(e);
    }
    Ok(())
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

    let tracked_id = tracker.view_id;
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
            let target = tracker.on_mapped(view_id, output_id, geom, output);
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
            let (is_untracked, prev_output_id) = (tracker.view_id.is_none(), tracker.output_id);

            if is_untracked {
                let oid = output_id.unwrap_or(1);
                let output = query_output_metrics(sock_path, oid);
                let target = tracker.on_mapped(view_id, oid, geom, output);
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

            if let Some(rect) = tracker.on_geometry_changed(geom, output_id, new_output) {
                let oid = tracker.output_id.unwrap_or(1);
                let _ = configure_view_geometry(sock_path, view_id, oid, rect);
            }
        }
        "view-unmapped" if tracker.view_id == Some(view_id) => tracker.on_unmapped(),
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

fn find_my_view(views: &[Value], my_pid: i64, app_id_hint: &str) -> Option<(u64, u64, WindowRect)> {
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
    ipc_call(
        sock_path,
        "window-rules/configure-view",
        geometry_data(view_id, output_id, target),
    )?;
    Ok(())
}

fn geometry_data(view_id: u64, output_id: u64, target: WindowRect) -> Value {
    json!({
        "id": view_id, "output_id": output_id,
        "geometry": {"x": target.x, "y": target.y, "width": target.width, "height": target.height}
    })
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

fn ipc_call(sock_path: &Path, method: &str, data: Value) -> io::Result<Value> {
    ipc::call(sock_path, method, data, Duration::from_secs(1))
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
    fn reconnect_respects_a_dialog_moved_while_offline() {
        let mut tracker = CenterPivotTracker::new();
        let geom = WindowRect {
            x: 70,
            y: 120,
            width: 400,
            height: 300,
        };
        let output = Some(sample_output_with_right_taskbar());
        assert_eq!(tracker.restore_view(Some(1), 1, 5, geom, output), None);
        let (_, _, step) = tracker.compute_animated_step(440, 310).unwrap();
        assert_eq!(step.center(), geom.center());
        tracker.on_unmapped();
        assert!(tracker.compute_animated_step(400, 300).is_none());
        assert!(tracker.restore_view(Some(1), 2, 5, geom, output).is_some());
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
