use crate::config::WorkspaceFilter;
use crate::model::{WindowEntry, WindowGeometry};
use crate::paths::KansoSwitcherPaths;
use kanso_wayfire_ipc as wayfire;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverviewPlugin {
    Scale,
    Expo,
}

impl OverviewPlugin {
    pub fn from_plugin_name(name: &str) -> Option<Self> {
        match name {
            "scale" => Some(Self::Scale),
            "expo" => Some(Self::Expo),
            _ => None,
        }
    }

    pub fn cancel_method(self) -> &'static str {
        match self {
            Self::Scale => "scale/cancel",
            Self::Expo => "expo/cancel",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverviewPluginEvent {
    pub plugin: OverviewPlugin,
    pub output_id: Option<i64>,
    pub activated: bool,
}

pub fn parse_overview_plugin_event(val: &Value) -> Option<OverviewPluginEvent> {
    if val.get("event").and_then(Value::as_str)? != "plugin-activation-state-changed" {
        return None;
    }
    let plugin = OverviewPlugin::from_plugin_name(val.get("plugin").and_then(Value::as_str)?)?;
    let activated = val.get("state").and_then(Value::as_bool)?;
    let output_id = val
        .get("output")
        .and_then(Value::as_i64)
        .filter(|&id| id >= 0);
    Some(OverviewPluginEvent {
        plugin,
        output_id,
        activated,
    })
}

/// Parse a zero-fork `[command]` IPC event (`{"event": "command-binding", "binding-id": N}`).
pub fn parse_command_binding_event(val: &Value) -> Option<u64> {
    if val.get("event").and_then(Value::as_str)? != "command-binding" {
        return None;
    }
    val.get("binding-id").and_then(Value::as_u64)
}

/// Returns `true` when Wayfire's configured `switcher_next`/`switcher_prev` bindings
/// trigger on `KEY_TAB` (or are absent/default), so `shortcuts-inhibit` can safely
/// deliver repeated Alt+Tab taps directly to the switcher via `wl_keyboard`.
pub fn switcher_bindings_use_tab(option_reply: &Value) -> bool {
    let Some(entries) = option_reply.get("value").and_then(Value::as_array) else {
        return true;
    };
    let mut saw_switcher = false;
    for entry in entries {
        let Some(tuple) = entry.as_array() else {
            continue;
        };
        let name = tuple.first().and_then(Value::as_str).unwrap_or("");
        let cmd = tuple.get(1).and_then(Value::as_str).unwrap_or("");
        let activator = tuple.get(2).and_then(Value::as_str).unwrap_or("");
        if matches!(name, "switcher_next" | "switcher_prev") || cmd.contains("kanso-switcher") {
            saw_switcher = true;
            if !activator.to_ascii_uppercase().contains("KEY_TAB") {
                return false;
            }
        }
    }
    saw_switcher || true
}

pub struct WayfireIpc {
    stream: UnixStream,
}

impl WayfireIpc {
    pub fn connect(socket_path: &Path) -> Result<Self, String> {
        let stream = wayfire::connect(socket_path, Duration::from_millis(200)).map_err(|e| {
            format!(
                "failed to connect to Wayfire IPC {}: {e}",
                socket_path.display()
            )
        })?;
        Ok(Self { stream })
    }

    pub fn call(&mut self, method: &str, data: Value) -> io::Result<Value> {
        wayfire::request(&mut self.stream, method, data)
    }

    pub fn query_windows(
        &mut self,
        filter: WorkspaceFilter,
        include_minimized: bool,
    ) -> io::Result<(Option<OutputInfo>, Vec<WindowEntry>)> {
        // These independent lookups share a command-only connection. Send all
        // three before waiting so a busy compositor can answer in one pass.
        let current = filter == WorkspaceFilter::Current;
        let mut send = |method: &str| {
            wayfire::write_frame(&mut self.stream, &json!({"method":method, "data":{}}))
        };
        send("window-rules/get-focused-output")?;
        if current {
            send("window-rules/list-outputs")?;
        }
        send("window-rules/list-views")?;

        let focused = parse_focused_output(&wayfire::read_frame(&mut self.stream)?);
        let outputs = if current {
            parse_outputs(&wayfire::read_frame(&mut self.stream)?)
        } else {
            Vec::new()
        };
        let views_val = wayfire::read_frame(&mut self.stream)?;
        let windows = filter_and_sort_views(
            &views_val,
            focused.as_ref(),
            &outputs,
            filter,
            include_minimized,
        );
        Ok((focused, windows))
    }

    fn request_focus(&mut self, view_id: i64, was_minimized: bool) -> io::Result<Value> {
        if was_minimized {
            self.call(
                "wm-actions/set-minimized",
                json!({ "id": view_id, "state": false }),
            )?;
        }
        self.call("window-rules/focus-view", json!({ "id": view_id }))
    }

    pub fn close_window(&mut self, view_id: i64) -> Result<CloseWindowOutcome, String> {
        let resp = self
            .call("window-rules/close-view", json!({ "id": view_id }))
            .map_err(|e| format!("window-rules/close-view({view_id}) unconfirmed: {e}"))?;
        parse_close_view_response(view_id, &resp)
    }

    pub fn cancel_overview(
        &mut self,
        plugin: OverviewPlugin,
        output_id: Option<i64>,
    ) -> io::Result<Value> {
        let data = match output_id {
            Some(id) => json!({ "output_id": id }),
            None => json!({}),
        };
        self.call(plugin.cancel_method(), data)
    }

    pub fn activate_scale(&mut self, all_workspaces: bool) -> io::Result<Value> {
        let method = if all_workspaces {
            "scale/toggle_all"
        } else {
            "scale/toggle"
        };
        self.call(method, json!({}))
    }

    pub fn activate_expo(&mut self) -> io::Result<Value> {
        self.call("expo/toggle", json!({}))
    }
}

/// Keep a warm stream for fast switching. Resolve the current display's
/// socket again each time a fresh connection is needed.
#[derive(Default)]
pub struct WayfireIpcClient {
    conn: Option<WayfireIpc>,
}

impl WayfireIpcClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn warm_connect(&mut self, paths: &KansoSwitcherPaths) {
        let _ = self.ensure_connected(paths);
    }

    fn ensure_connected(&mut self, paths: &KansoSwitcherPaths) -> Result<&mut WayfireIpc, String> {
        if self.conn.is_none() {
            let path = paths
                .wayfire_socket()
                .ok_or_else(|| "Wayfire IPC socket not found".to_string())?;
            self.conn = Some(WayfireIpc::connect(&path)?);
        }
        Ok(self.conn.as_mut().expect("connection established"))
    }

    // Only repeat lookups and explicit focus targets on a broken cached
    // connection. A compositor rejection is a valid response, never a retry.
    fn idempotent<T>(
        &mut self,
        paths: &KansoSwitcherPaths,
        request: impl Fn(&mut WayfireIpc) -> io::Result<T>,
    ) -> Result<T, String> {
        if let Some(conn) = &mut self.conn {
            if let Ok(value) = request(conn) {
                return Ok(value);
            }
            self.conn = None;
        }
        request(self.ensure_connected(paths)?).map_err(|err| {
            self.conn = None;
            format!("Wayfire IPC request failed: {err}")
        })
    }

    pub fn query_windows(
        &mut self,
        paths: &KansoSwitcherPaths,
        filter: WorkspaceFilter,
        include_minimized: bool,
    ) -> Result<(Option<OutputInfo>, Vec<WindowEntry>), String> {
        self.idempotent(paths, |ipc| ipc.query_windows(filter, include_minimized))
    }

    pub fn activate_window(
        &mut self,
        paths: &KansoSwitcherPaths,
        view_id: i64,
        was_minimized: bool,
    ) -> Result<(), String> {
        let resp = self.idempotent(paths, |ipc| ipc.request_focus(view_id, was_minimized))?;
        if let Some(err) = resp.get("error").and_then(Value::as_str) {
            return Err(format!("window-rules/focus-view({view_id}) failed: {err}"));
        }
        Ok(())
    }

    pub fn close_window(
        &mut self,
        paths: &KansoSwitcherPaths,
        view_id: i64,
    ) -> Result<CloseWindowOutcome, String> {
        // Even if its reply was lost, a close may already have reached the app.
        let outcome = self.ensure_connected(paths)?.close_window(view_id);
        if outcome.is_err() {
            self.conn = None;
        }
        outcome
    }

    /// Best-effort idempotent cancellation of an active Wayfire overview plugin.
    pub fn cancel_overview(
        &mut self,
        paths: &KansoSwitcherPaths,
        plugin: OverviewPlugin,
        output_id: Option<i64>,
    ) -> Result<(), String> {
        let _ = self.idempotent(paths, |ipc| ipc.cancel_overview(plugin, output_id))?;
        Ok(())
    }

    /// Trigger Wayfire `scale` overview once without replaying on an unconfirmed reply.
    pub fn activate_scale(
        &mut self,
        paths: &KansoSwitcherPaths,
        all_workspaces: bool,
    ) -> Result<(), String> {
        let resp = self
            .ensure_connected(paths)?
            .activate_scale(all_workspaces)
            .map_err(|err| {
                self.conn = None;
                format!("scale toggle failed: {err}")
            })?;
        if let Some(err) = resp.get("error").and_then(Value::as_str) {
            return Err(format!("scale toggle failed: {err}"));
        }
        Ok(())
    }

    /// Trigger Wayfire `expo` overview once without replaying on an unconfirmed reply.
    pub fn activate_expo(&mut self, paths: &KansoSwitcherPaths) -> Result<(), String> {
        let resp = self
            .ensure_connected(paths)?
            .activate_expo()
            .map_err(|err| {
                self.conn = None;
                format!("expo toggle failed: {err}")
            })?;
        if let Some(err) = resp.get("error").and_then(Value::as_str) {
            return Err(format!("expo toggle failed: {err}"));
        }
        Ok(())
    }
}

pub fn parse_close_view_response(view_id: i64, resp: &Value) -> Result<CloseWindowOutcome, String> {
    if let Some(err) = resp.get("error").and_then(Value::as_str) {
        if err.contains("No view with id") {
            return Ok(CloseWindowOutcome::AlreadyGone);
        }
        return Err(format!("window-rules/close-view({view_id}) failed: {err}"));
    }
    if resp["result"] != "ok" {
        return Err(format!("window-rules/close-view({view_id}) unconfirmed"));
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

/// Live event-synchronized mirror of Wayfire outputs and switchable toplevel views.
///
/// Populated from an atomic snapshot after `window-rules/events/watch` is acknowledged
/// and updated incrementally on Wayfire lifecycle events, giving `Alt+Tab` sub-millisecond
/// (`~10 us`) MRU lookup with zero blocking IPC roundtrip.
#[derive(Debug, Clone, Default)]
pub struct WayfireWindowCache {
    focused_output_id: Option<i64>,
    outputs: HashMap<i64, OutputInfo>,
    views: HashMap<i64, CachedView>,
    dirty: bool,
}

#[derive(Debug, Clone)]
struct CachedView {
    entry: WindowEntry,
    parent: Option<i64>,
}

pub const WATCHED_WINDOW_EVENTS: &[&str] = &[
    "plugin-activation-state-changed",
    "view-mapped",
    "view-unmapped",
    "view-focused",
    "view-minimized",
    "view-title-changed",
    "view-app-id-changed",
    "view-geometry-changed",
    "view-tiled",
    "view-set-output",
    "view-wset-changed",
    "view-workspace-changed",
    "view-fullscreen",
    "view-sticky",
    "output-gain-focus",
    "output-wset-changed",
    "wset-workspace-changed",
    "output-added",
    "output-removed",
    "output-layout-changed",
];

fn parse_cached_view(v: &Value) -> Option<CachedView> {
    let view_type = v.get("type").and_then(Value::as_str).unwrap_or("");
    let role = v.get("role").and_then(Value::as_str).unwrap_or("");
    let mapped = v.get("mapped").and_then(Value::as_bool).unwrap_or(false);
    let focusable = v.get("focusable").and_then(Value::as_bool).unwrap_or(true);
    if view_type != "toplevel" || role != "toplevel" || !mapped || !focusable {
        return None;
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

    if app_id == "kanso-switcher" || app_id == "kanso-switcher-backdrop" {
        return None;
    }
    let has_identity =
        (!app_id.is_empty() && app_id != "nil") || (!title.is_empty() && title != "nil");
    if !has_identity {
        return None;
    }

    let id = v.get("id").and_then(Value::as_i64)?;
    let output_id = v.get("output-id").and_then(Value::as_i64).unwrap_or(-1);
    let output_name = v
        .get("output-name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let minimized = v.get("minimized").and_then(Value::as_bool).unwrap_or(false);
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
    let parent = v.get("parent").and_then(Value::as_i64).filter(|p| *p >= 0);

    Some(CachedView {
        entry: WindowEntry {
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
        },
        parent,
    })
}

impl WayfireWindowCache {
    pub fn from_snapshot(focused_val: &Value, outputs_val: &Value, views_val: &Value) -> Self {
        let mut outputs = HashMap::new();
        for out in parse_outputs(outputs_val) {
            outputs.insert(out.id, out);
        }
        let focused_output_id = parse_focused_output(focused_val).map(|f| {
            let id = f.id;
            outputs.entry(id).or_insert(f);
            id
        });
        let mut views = HashMap::new();
        if let Some(arr) = views_val.as_array() {
            for v in arr {
                if let Some(cv) = parse_cached_view(v) {
                    views.insert(cv.entry.id, cv);
                }
            }
        }
        Self {
            focused_output_id,
            outputs,
            views,
            dirty: false,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Optimistically promote a view to the head of the MRU cache when the
    /// switcher activates it so an immediate reopen reflects the new focus
    /// order even before Wayfire's `view-focused` event arrives.
    pub fn promote_view(&mut self, view_id: i64) {
        if !self.views.contains_key(&view_id) {
            return;
        }
        let max_ts = self
            .views
            .values()
            .map(|v| v.entry.last_focus_timestamp)
            .max()
            .unwrap_or(0);
        for existing in self.views.values_mut() {
            existing.entry.activated = false;
        }
        if let Some(cv) = self.views.get_mut(&view_id) {
            cv.entry.activated = true;
            cv.entry.minimized = false;
            if cv.entry.last_focus_timestamp <= max_ts {
                cv.entry.last_focus_timestamp = max_ts.saturating_add(1);
            }
            if cv.entry.output_id >= 0 && self.outputs.contains_key(&cv.entry.output_id) {
                self.focused_output_id = Some(cv.entry.output_id);
            }
        }
    }

    /// Optimistically remove a view closed via the switcher.
    pub fn remove_view(&mut self, view_id: i64) {
        self.views.remove(&view_id);
    }

    /// Distinct non-empty `app_id`s currently present in the cache (for icon warming).
    pub fn app_ids(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for cv in self.views.values() {
            if !cv.entry.app_id.is_empty() && seen.insert(cv.entry.app_id.to_ascii_lowercase()) {
                out.push(cv.entry.app_id.clone());
            }
        }
        out
    }

    /// Apply a single Wayfire IPC event. Returns `true` if the event pertained to
    /// window/output/workspace state (whether or not it changed the cached set).
    pub fn apply_event(&mut self, ev: &Value) -> bool {
        let Some(kind) = ev.get("event").and_then(Value::as_str) else {
            return false;
        };
        match kind {
            "view-unmapped" => {
                if let Some(id) = ev
                    .get("view")
                    .and_then(|v| v.get("id"))
                    .and_then(Value::as_i64)
                {
                    self.views.remove(&id);
                }
                true
            }
            "view-focused" => {
                let Some(view_val) = ev.get("view") else {
                    return true;
                };
                if let Some(mut cv) = parse_cached_view(view_val) {
                    let max_ts = self
                        .views
                        .values()
                        .map(|v| v.entry.last_focus_timestamp)
                        .max()
                        .unwrap_or(0);
                    for existing in self.views.values_mut() {
                        existing.entry.activated = false;
                    }
                    cv.entry.activated = true;
                    if cv.entry.last_focus_timestamp <= max_ts {
                        cv.entry.last_focus_timestamp = max_ts.saturating_add(1);
                    }
                    if cv.entry.output_id >= 0 && self.outputs.contains_key(&cv.entry.output_id) {
                        self.focused_output_id = Some(cv.entry.output_id);
                    }
                    self.views.insert(cv.entry.id, cv);
                }
                true
            }
            "view-mapped"
            | "view-minimized"
            | "view-title-changed"
            | "view-app-id-changed"
            | "view-geometry-changed"
            | "view-tiled"
            | "view-set-output"
            | "view-wset-changed"
            | "view-workspace-changed"
            | "view-fullscreen"
            | "view-sticky" => {
                if let Some(view_val) = ev.get("view") {
                    if let Some(mut cv) = parse_cached_view(view_val) {
                        if let Some(prev) = self.views.get(&cv.entry.id) {
                            cv.entry.last_focus_timestamp = cv
                                .entry
                                .last_focus_timestamp
                                .max(prev.entry.last_focus_timestamp);
                        }
                        self.views.insert(cv.entry.id, cv);
                    } else if let Some(id) = view_val.get("id").and_then(Value::as_i64) {
                        self.views.remove(&id);
                    }
                }
                if kind == "view-set-output" {
                    if let Some(out) = ev.get("output").and_then(parse_single_output) {
                        self.outputs.insert(out.id, out);
                    }
                }
                true
            }
            "output-added" => {
                if let Some(out) = ev.get("output").and_then(parse_single_output) {
                    self.outputs.insert(out.id, out);
                }
                true
            }
            "output-removed" => {
                if let Some(id) = ev
                    .get("output")
                    .and_then(|o| o.get("id"))
                    .and_then(Value::as_i64)
                {
                    self.outputs.remove(&id);
                    if self.focused_output_id == Some(id) {
                        self.focused_output_id = self.outputs.keys().copied().next();
                    }
                }
                true
            }
            "output-gain-focus" => {
                if let Some(out) = ev.get("output").and_then(parse_single_output) {
                    self.focused_output_id = Some(out.id);
                    self.outputs.insert(out.id, out);
                }
                true
            }
            "output-wset-changed" => {
                if let Some(out) = ev.get("output-data").and_then(parse_single_output) {
                    self.outputs.insert(out.id, out);
                } else {
                    self.dirty = true;
                }
                true
            }
            "wset-workspace-changed" => {
                let prev_x = ev
                    .get("previous-workspace")
                    .and_then(|w| w.get("x"))
                    .and_then(Value::as_i64);
                let prev_y = ev
                    .get("previous-workspace")
                    .and_then(|w| w.get("y"))
                    .and_then(Value::as_i64);
                let new_x = ev
                    .get("new-workspace")
                    .and_then(|w| w.get("x"))
                    .and_then(Value::as_i64);
                let new_y = ev
                    .get("new-workspace")
                    .and_then(|w| w.get("y"))
                    .and_then(Value::as_i64);
                let out_info = ev
                    .get("output-data")
                    .and_then(parse_single_output)
                    .or_else(|| {
                        ev.get("output")
                            .and_then(Value::as_i64)
                            .and_then(|id| self.outputs.get(&id).cloned())
                    });
                if let (Some(px), Some(py), Some(nx), Some(ny), Some(out)) =
                    (prev_x, prev_y, new_x, new_y, out_info)
                {
                    let dx = (px - nx) as f64 * out.width;
                    let dy = (py - ny) as f64 * out.height;
                    let wset = ev
                        .get("wset")
                        .and_then(Value::as_i64)
                        .filter(|&w| w >= 0)
                        .unwrap_or(out.wset_index);
                    self.outputs.insert(out.id, out.clone());
                    for cv in self.views.values_mut() {
                        if cv.entry.sticky {
                            continue;
                        }
                        let same_wset = (wset >= 0 && cv.entry.wset_index == wset)
                            || (cv.entry.output_id == out.id);
                        if same_wset {
                            cv.entry.geometry.x += dx;
                            cv.entry.geometry.y += dy;
                        }
                    }
                } else {
                    self.dirty = true;
                }
                true
            }
            "output-layout-changed" => {
                self.dirty = true;
                true
            }
            _ => false,
        }
    }

    pub fn query(
        &self,
        filter: WorkspaceFilter,
        include_minimized: bool,
    ) -> Option<(Option<OutputInfo>, Vec<WindowEntry>)> {
        if self.dirty {
            return None;
        }
        let focused = self
            .focused_output_id
            .and_then(|id| self.outputs.get(&id).cloned())
            .or_else(|| self.outputs.values().next().cloned());

        let mut parents = HashMap::new();
        let mut entries = Vec::with_capacity(self.views.len());
        for cv in self.views.values() {
            if cv.entry.minimized && !include_minimized {
                continue;
            }
            if filter == WorkspaceFilter::Current && !cv.entry.sticky {
                if let Some(out) = self.outputs.get(&cv.entry.output_id) {
                    if out.wset_index >= 0
                        && cv.entry.wset_index >= 0
                        && out.wset_index != cv.entry.wset_index
                    {
                        continue;
                    }
                    if out.width > 1.0
                        && out.height > 1.0
                        && cv.entry.geometry.width > 0.0
                        && cv.entry.geometry.height > 0.0
                    {
                        let (cx, cy) = cv.entry.geometry.center();
                        let ws_dx = (cx / out.width).floor() as i64;
                        let ws_dy = (cy / out.height).floor() as i64;
                        if ws_dx != 0 || ws_dy != 0 {
                            continue;
                        }
                    }
                }
            }
            if let Some(p) = cv.parent {
                parents.insert(cv.entry.id, p);
            }
            entries.push(cv.entry.clone());
        }

        let windows = group_and_sort_entries(entries, &parents);
        Some((focused, windows))
    }
}

fn group_and_sort_entries(
    mut entries: Vec<WindowEntry>,
    parents: &HashMap<i64, i64>,
) -> Vec<WindowEntry> {
    let indices: HashMap<_, _> = entries.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
    let mut children = std::collections::HashSet::new();
    for (id, &index) in &indices {
        let mut root = index;
        for _ in 0..=parents.len() {
            match parents.get(&entries[root].id).and_then(|p| indices.get(p)) {
                Some(&next) => root = next,
                None => {
                    if root != index {
                        entries[root].activated |= entries[index].activated;
                        entries[root].last_focus_timestamp = entries[root]
                            .last_focus_timestamp
                            .max(entries[index].last_focus_timestamp);
                        children.insert(*id);
                    }
                    break;
                }
            }
        }
    }
    entries.retain(|entry| !children.contains(&entry.id));

    entries.sort_by(|a, b| {
        b.activated
            .cmp(&a.activated)
            .then_with(|| b.last_focus_timestamp.cmp(&a.last_focus_timestamp))
            .then_with(|| b.id.cmp(&a.id))
    });

    entries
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

    let mut parents = HashMap::new();
    let mut entries = Vec::new();
    for v in arr {
        let Some(cv) = parse_cached_view(v) else {
            continue;
        };
        if cv.entry.minimized && !include_minimized {
            continue;
        }
        if filter == WorkspaceFilter::Current && !cv.entry.sticky {
            if let Some(out) = output_by_id.get(&cv.entry.output_id) {
                if out.wset_index >= 0
                    && cv.entry.wset_index >= 0
                    && out.wset_index != cv.entry.wset_index
                {
                    continue;
                }
                if out.width > 1.0
                    && out.height > 1.0
                    && cv.entry.geometry.width > 0.0
                    && cv.entry.geometry.height > 0.0
                {
                    let (cx, cy) = cv.entry.geometry.center();
                    let ws_dx = (cx / out.width).floor() as i64;
                    let ws_dy = (cy / out.height).floor() as i64;
                    if ws_dx != 0 || ws_dy != 0 {
                        continue;
                    }
                }
            }
        }
        if let Some(p) = cv.parent {
            parents.insert(cv.entry.id, p);
        }
        entries.push(cv.entry);
    }

    group_and_sort_entries(entries, &parents)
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
    use std::io::{Read, Write};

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
    fn groups_nested_dialogs_without_merging_independent_windows() {
        let mut views = json!([
            {"id": 3, "parent": 2, "activated": true, "last-focus-timestamp": 42},
            {"id": 2, "parent": 1}, {"id": 1, "parent": -1},
            {"id": 4, "parent": 99}, {"id": 5, "parent": 6}, {"id": 6, "parent": 5}
        ]);
        for view in views.as_array_mut().unwrap() {
            view["app-id"] = json!("same");
            view["type"] = json!("toplevel");
            view["role"] = json!("toplevel");
            view["mapped"] = json!(true);
        }
        let entries = filter_and_sort_views(&views, None, &[], WorkspaceFilter::All, true);
        assert_eq!(
            entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            [1, 6, 5, 4]
        );
        assert!(entries[0].activated);
        assert_eq!(entries[0].last_focus_timestamp, 42);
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
    fn parses_command_binding_event_and_tab_binding_check() {
        assert_eq!(
            parse_command_binding_event(&json!({"event": "command-binding", "binding-id": 42})),
            Some(42)
        );
        assert_eq!(
            parse_command_binding_event(&json!({"event": "other", "binding-id": 42})),
            None
        );
        assert!(switcher_bindings_use_tab(&json!({
            "result": "ok",
            "value": [
                ["switcher_next", "kanso-switcher next", "<alt> KEY_TAB"],
                ["switcher_prev", "kanso-switcher prev", "<alt> <shift> KEY_TAB"]
            ]
        })));
        assert!(!switcher_bindings_use_tab(&json!({
            "result": "ok",
            "value": [
                ["switcher_next", "kanso-switcher next", "<alt> KEY_GRAVE"],
                ["switcher_prev", "kanso-switcher prev", "<alt> <shift> KEY_TAB"]
            ]
        })));
        assert!(switcher_bindings_use_tab(
            &json!({"result": "ok", "value": []})
        ));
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
        assert!(parse_close_view_response(42, &json!({})).is_err());
    }

    #[test]
    fn opening_pipelines_queries_and_consumes_exactly_their_replies() {
        let (stream, mut server) = UnixStream::pair().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let worker = std::thread::spawn(move || {
            for current in [true, false] {
                // Withhold every reply until the complete batch has arrived.
                let mut expect = |method: &str| {
                    let request = wayfire::read_frame(&mut server).unwrap();
                    assert_eq!(request, json!({"method": method, "data": {}}));
                };
                expect("window-rules/get-focused-output");
                if current {
                    expect("window-rules/list-outputs");
                }
                expect("window-rules/list-views");
                let output = json!({"id": 7, "geometry": {"width": 1920, "height": 1080}});
                wayfire::write_frame(&mut server, &json!({"info": output})).unwrap();
                if current {
                    wayfire::write_frame(&mut server, &json!([output])).unwrap();
                }
                wayfire::write_frame(&mut server, &json!([])).unwrap();
            }
        });
        let mut client = WayfireIpc { stream };
        for filter in [WorkspaceFilter::Current, WorkspaceFilter::All] {
            let (output, windows) = client.query_windows(filter, true).unwrap();
            assert_eq!(output.unwrap().id, 7);
            assert!(windows.is_empty());
        }
        worker.join().unwrap();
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

    #[test]
    fn persistent_client_reuses_connection_and_reconnects_after_drop() {
        use std::os::unix::net::UnixListener;
        use std::thread;
        use std::time::{SystemTime, UNIX_EPOCH};

        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("ks-wf-{:x}", uniq & 0xffff_ffff));
        let paths = KansoSwitcherPaths::new(Some(home.clone()));
        let rt_dir = paths.socket_path().parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&rt_dir).unwrap();
        assert!(paths.wayfire_socket().is_none());
        let sock_path = rt_dir.join("wayfire-t-1.socket");
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();

        let server = thread::spawn(move || {
            // Connection 1 handles two back-to-back calls, then drops.
            {
                let (mut stream, _) = listener.accept().unwrap();
                for expected_id in [10, 11] {
                    let mut hdr = [0u8; 4];
                    stream.read_exact(&mut hdr).unwrap();
                    let len = u32::from_le_bytes(hdr) as usize;
                    let mut body = vec![0u8; len];
                    stream.read_exact(&mut body).unwrap();
                    let req: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(req["data"]["id"], expected_id);

                    let resp = serde_json::to_vec(&json!({ "result": "ok" })).unwrap();
                    stream
                        .write_all(&(resp.len() as u32).to_le_bytes())
                        .unwrap();
                    stream.write_all(&resp).unwrap();
                }
            }
            // Connection 2 after server closed connection 1.
            {
                let (mut stream, _) = listener.accept().unwrap();
                let mut hdr = [0u8; 4];
                stream.read_exact(&mut hdr).unwrap();
                let len = u32::from_le_bytes(hdr) as usize;
                let mut body = vec![0u8; len];
                stream.read_exact(&mut body).unwrap();
                let req: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(req["data"]["id"], 12);

                let resp = serde_json::to_vec(&json!({ "result": "ok" })).unwrap();
                stream
                    .write_all(&(resp.len() as u32).to_le_bytes())
                    .unwrap();
                stream.write_all(&resp).unwrap();

                // Drop the reply after accepting a close. Retrying it can
                // dismiss a save prompt that the first request opened.
                let close = wayfire::read_frame(&mut stream).unwrap();
                assert_eq!(close["method"], "window-rules/close-view");
                assert_eq!(close["data"]["id"], 13);
            }
            let (mut stream, _) = listener.accept().unwrap();
            let next = wayfire::read_frame(&mut stream).unwrap();
            assert_eq!(next["method"], "window-rules/close-view");
            assert_eq!(next["data"]["id"], 14);
            wayfire::write_frame(&mut stream, &json!({"result":"ok"})).unwrap();
        });

        let mut client = WayfireIpcClient::new();
        client.warm_connect(&paths);
        assert!(client.conn.is_some());
        client.activate_window(&paths, 10, false).unwrap();
        client.activate_window(&paths, 11, false).unwrap();
        // Server closed conn 1; client should seamlessly reconnect and succeed.
        client.activate_window(&paths, 12, false).unwrap();
        assert!(client.close_window(&paths, 13).is_err());
        assert_eq!(
            client.close_window(&paths, 14),
            Ok(CloseWindowOutcome::Closed)
        );

        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn parses_overview_plugin_activation_events() {
        assert_eq!(
            parse_overview_plugin_event(&json!({
                "event": "plugin-activation-state-changed",
                "plugin": "scale",
                "state": true,
                "output": 3
            })),
            Some(OverviewPluginEvent {
                plugin: OverviewPlugin::Scale,
                output_id: Some(3),
                activated: true,
            })
        );
        assert_eq!(
            parse_overview_plugin_event(&json!({
                "event": "plugin-activation-state-changed",
                "plugin": "expo",
                "state": false,
                "output": -1
            })),
            Some(OverviewPluginEvent {
                plugin: OverviewPlugin::Expo,
                output_id: None,
                activated: false,
            })
        );
        assert_eq!(
            parse_overview_plugin_event(&json!({
                "event": "plugin-activation-state-changed",
                "plugin": "move",
                "state": true,
                "output": 1
            })),
            None
        );
        assert_eq!(
            parse_overview_plugin_event(&json!({
                "event": "view-focused",
                "plugin": "scale",
                "state": true
            })),
            None
        );
    }

    #[test]
    fn overview_cancel_and_activate_ipc_requests_do_not_replay_toggles() {
        use std::os::unix::net::UnixListener;
        use std::thread;
        use std::time::{SystemTime, UNIX_EPOCH};

        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("ks-ov-{:x}", uniq & 0xffff_ffff));
        let paths = KansoSwitcherPaths::new(Some(home.clone()));
        let rt_dir = paths.socket_path().parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&rt_dir).unwrap();
        let sock_path = rt_dir.join("wayfire-ov-1.socket");
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();

        let server = thread::spawn(move || {
            {
                let (mut stream, _) = listener.accept().unwrap();
                let c1 = wayfire::read_frame(&mut stream).unwrap();
                assert_eq!(c1["method"], "scale/cancel");
                assert_eq!(c1["data"]["output_id"], 2);
                wayfire::write_frame(&mut stream, &json!({"result": "ok"})).unwrap();

                let c2 = wayfire::read_frame(&mut stream).unwrap();
                assert_eq!(c2["method"], "expo/cancel");
                wayfire::write_frame(&mut stream, &json!({"result": "ok"})).unwrap();

                let t1 = wayfire::read_frame(&mut stream).unwrap();
                assert_eq!(t1["method"], "scale/toggle");
                wayfire::write_frame(&mut stream, &json!({"result": "ok"})).unwrap();

                let t2 = wayfire::read_frame(&mut stream).unwrap();
                assert_eq!(t2["method"], "scale/toggle_all");
                wayfire::write_frame(&mut stream, &json!({"result": "ok"})).unwrap();

                // Drop after reading expo/toggle: client must not replay a toggle.
                let t3 = wayfire::read_frame(&mut stream).unwrap();
                assert_eq!(t3["method"], "expo/toggle");
            }
            {
                let (mut stream, _) = listener.accept().unwrap();
                let t4 = wayfire::read_frame(&mut stream).unwrap();
                assert_eq!(t4["method"], "expo/toggle");
                wayfire::write_frame(&mut stream, &json!({"result": "ok"})).unwrap();
            }
        });

        let mut client = WayfireIpcClient::new();
        client
            .cancel_overview(&paths, OverviewPlugin::Scale, Some(2))
            .unwrap();
        client
            .cancel_overview(&paths, OverviewPlugin::Expo, None)
            .unwrap();
        client.activate_scale(&paths, false).unwrap();
        client.activate_scale(&paths, true).unwrap();
        assert!(client.activate_expo(&paths).is_err());
        client.activate_expo(&paths).unwrap();

        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn window_cache_tracks_focus_map_unmap_workspace_shift_and_ignores_overlay_focus() {
        let output = json!({
            "id": 1, "name": "HDMI-A-2", "wset-index": 1,
            "geometry": {"x": 0.0, "y": 0.0, "width": 1920.0, "height": 1080.0}
        });
        let mk_view = |id: i64, app: &str, title: &str, x: f64, ts: u64, active: bool| {
            json!({
                "id": id, "type": "toplevel", "role": "toplevel", "mapped": true,
                "focusable": true, "app-id": app, "title": title,
                "output-id": 1, "output-name": "HDMI-A-2", "wset-index": 1,
                "activated": active, "last-focus-timestamp": ts,
                "minimized": false, "sticky": false, "fullscreen": false, "parent": -1,
                "geometry": {"x": x, "y": 100.0, "width": 800.0, "height": 600.0}
            })
        };
        let mut cache = WayfireWindowCache::from_snapshot(
            &json!({"info": output}),
            &json!([output]),
            &json!([
                mk_view(10, "foot", "Term", 100.0, 200, true),
                mk_view(20, "firefox", "Web", 100.0, 100, false),
                mk_view(30, "thunar", "OtherWS", 2020.0, 50, false),
            ]),
        );

        let (_, cur) = cache.query(WorkspaceFilter::Current, true).unwrap();
        assert_eq!(cur.iter().map(|w| w.id).collect::<Vec<_>>(), [10, 20]);

        // Overlay surface taking focus must not alter toplevel MRU.
        assert!(cache.apply_event(&json!({
            "event": "view-focused",
            "view": {"id": 99, "type": "overlay", "role": "desktop-environment",
                     "mapped": true, "app-id": "kanso-switcher", "title": "Kanso Switcher"}
        })));
        let (_, cur) = cache.query(WorkspaceFilter::Current, true).unwrap();
        assert_eq!(cur.iter().map(|w| w.id).collect::<Vec<_>>(), [10, 20]);

        // Focusing view 20 promotes it to MRU head.
        assert!(cache.apply_event(&json!({
            "event": "view-focused",
            "view": mk_view(20, "firefox", "Web", 100.0, 300, true)
        })));
        let (_, cur) = cache.query(WorkspaceFilter::Current, true).unwrap();
        assert_eq!(cur.iter().map(|w| w.id).collect::<Vec<_>>(), [20, 10]);

        // Workspace switch from (0,0) -> (1,0) shifts views by -1920px so view 30 enters current ws.
        assert!(cache.apply_event(&json!({
            "event": "wset-workspace-changed",
            "output": 1, "wset": 1, "output-data": output,
            "previous-workspace": {"x": 0, "y": 0},
            "new-workspace": {"x": 1, "y": 0}
        })));
        let (_, cur) = cache.query(WorkspaceFilter::Current, true).unwrap();
        assert_eq!(cur.iter().map(|w| w.id).collect::<Vec<_>>(), [30]);
        let (_, all) = cache.query(WorkspaceFilter::All, true).unwrap();
        assert_eq!(all.iter().map(|w| w.id).collect::<Vec<_>>(), [20, 10, 30]);

        // Optimistic promote_view and remove_view keep immediate reopens exact.
        cache.promote_view(10);
        let (_, all) = cache.query(WorkspaceFilter::All, true).unwrap();
        assert_eq!(all.iter().map(|w| w.id).collect::<Vec<_>>(), [10, 20, 30]);
        cache.remove_view(20);
        let (_, all) = cache.query(WorkspaceFilter::All, true).unwrap();
        assert_eq!(all.iter().map(|w| w.id).collect::<Vec<_>>(), [10, 30]);

        // Unmapping view 30 removes it cleanly.
        assert!(cache.apply_event(&json!({
            "event": "view-unmapped",
            "view": {"id": 30}
        })));
        assert!(cache
            .query(WorkspaceFilter::Current, true)
            .unwrap()
            .1
            .is_empty());

        // Output layout change invalidates cache so caller falls back cleanly.
        assert!(cache.apply_event(&json!({"event": "output-layout-changed"})));
        assert!(cache.query(WorkspaceFilter::Current, true).is_none());
    }
}
