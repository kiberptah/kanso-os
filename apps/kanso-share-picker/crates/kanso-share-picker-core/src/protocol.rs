use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Category of shareable source presented in the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceTab {
    Screens,
    Windows,
}

/// Direction for 2D keyboard navigation inside the preview card grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridNav {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

/// Live Wayland output telemetry collected from `wl_output` v4 + `zxdg_output_v1`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaylandOutputInfo {
    pub name: String,
    pub description: String,
    pub logical_x: i32,
    pub logical_y: i32,
    pub logical_width: i32,
    pub logical_height: i32,
    pub physical_width: i32,
    pub physical_height: i32,
    pub refresh_mhz: i32,
    pub scale: i32,
}

/// Live Wayland toplevel telemetry collected from `ext_foreign_toplevel_list_v1`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaylandToplevelInfo {
    pub identifier: String,
    pub app_id: String,
    pub title: String,
}

/// A parsed monitor source line from `xdg-desktop-portal-wlr` (`dmenu` mode).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorSource {
    /// Stable unique ID inside this picker invocation.
    pub id: usize,
    /// Exact verbatim stdin line — echoed back to stdout on confirm for exact `xdpw` `strcmp`.
    pub raw_line: String,
    /// Wayland connector name (e.g., `HDMI-A-2`, `DP-1`, `eDP-1`).
    pub connector: String,
    /// Cleaned human-readable description (without redundant trailing `(connector)`).
    pub description: String,
    /// 1-based display number assigned after spatial `(x, y)` sorting.
    pub display_number: usize,
    /// Enriched live Wayland geometry/mode telemetry when available.
    pub wayland: Option<WaylandOutputInfo>,
}

impl MonitorSource {
    /// Clean display heading (e.g. `"Display 1"` or `"Display 1 · DELL U2723QE"`).
    pub fn primary_label(&self) -> String {
        let model = self.short_model_name();
        if model.is_empty() || model.eq_ignore_ascii_case(&self.connector) {
            format!("Display {} · {}", self.display_number, self.connector)
        } else {
            format!("Display {} · {}", self.display_number, model)
        }
    }

    /// Compact monitor model name stripped of redundant connector suffixes.
    pub fn short_model_name(&self) -> String {
        let desc = if !self.description.trim().is_empty() {
            self.description.trim()
        } else if let Some(ref wl) = self.wayland {
            wl.description.trim()
        } else {
            ""
        };
        clean_monitor_description(desc, &self.connector)
    }

    /// Crisp secondary metadata line (e.g. `"HDMI-A-2 · 2560 × 1440 · 144 Hz"`).
    pub fn subtitle(&self) -> String {
        let mut parts = vec![self.connector.clone()];
        if let Some(ref wl) = self.wayland {
            let (w, h) = if wl.physical_width > 0 && wl.physical_height > 0 {
                (wl.physical_width, wl.physical_height)
            } else {
                (wl.logical_width, wl.logical_height)
            };
            if w > 0 && h > 0 {
                parts.push(format!("{w} × {h}"));
            }
            if wl.refresh_mhz >= 1000 {
                let hz = (wl.refresh_mhz + 500) / 1000;
                parts.push(format!("{hz} Hz"));
            }
        }
        parts.join("  ·  ")
    }

    /// Compact resolution + refresh badge shown on the preview overlay.
    pub fn mode_badge(&self) -> Option<String> {
        let wl = self.wayland.as_ref()?;
        let (w, h) = if wl.physical_width > 0 && wl.physical_height > 0 {
            (wl.physical_width, wl.physical_height)
        } else {
            (wl.logical_width, wl.logical_height)
        };
        if w <= 0 || h <= 0 {
            return None;
        }
        if wl.refresh_mhz >= 1000 {
            let hz = (wl.refresh_mhz + 500) / 1000;
            Some(format!("{w}×{h} · {hz}Hz"))
        } else {
            Some(format!("{w}×{h}"))
        }
    }

    pub fn matches_query(&self, query_lower: &str) -> bool {
        if query_lower.is_empty() {
            return true;
        }
        let disp_num = format!("display {}", self.display_number);
        self.connector.to_ascii_lowercase().contains(query_lower)
            || self.description.to_ascii_lowercase().contains(query_lower)
            || self.subtitle().to_ascii_lowercase().contains(query_lower)
            || disp_num.contains(query_lower)
    }
}

/// A parsed window source line from `xdg-desktop-portal-wlr` (`dmenu` mode).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSource {
    /// Stable unique ID inside this picker invocation.
    pub id: usize,
    /// Exact verbatim stdin line — echoed back to stdout on confirm for exact `xdpw` `strcmp`.
    pub raw_line: String,
    /// Window title extracted from `Window: <title> (<identifier>)`.
    pub title: String,
    /// Unique `ext_foreign_toplevel_list_v1` identifier extracted from the trailing `(...)`.
    pub identifier: String,
    /// Enriched Wayland `app_id` (populated from `ext_foreign_toplevel_list_v1`).
    pub app_id: String,
    /// Resolved friendly app display name (populated from `.desktop` index / humanized `app_id`).
    pub app_name: String,
}

impl WindowSource {
    pub fn display_title(&self) -> &str {
        let t = self.title.trim();
        if !t.is_empty() {
            t
        } else if !self.app_name.trim().is_empty() {
            self.app_name.trim()
        } else if !self.app_id.trim().is_empty() {
            self.app_id.trim()
        } else {
            "Untitled Window"
        }
    }

    pub fn subtitle(&self) -> String {
        if !self.app_name.trim().is_empty() {
            self.app_name.trim().to_string()
        } else if !self.app_id.trim().is_empty() {
            self.app_id.trim().to_string()
        } else {
            "Application Window".to_string()
        }
    }

    pub fn matches_query(&self, query_lower: &str) -> bool {
        if query_lower.is_empty() {
            return true;
        }
        self.title.to_ascii_lowercase().contains(query_lower)
            || self.app_id.to_ascii_lowercase().contains(query_lower)
            || self.app_name.to_ascii_lowercase().contains(query_lower)
            || self.identifier.to_ascii_lowercase().contains(query_lower)
    }
}

/// Complete parsed input set received from `xdg-desktop-portal-wlr`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedSources {
    pub monitors: Vec<MonitorSource>,
    pub windows: Vec<WindowSource>,
}

impl ParsedSources {
    /// Parse newline-separated `xdg-desktop-portal-wlr` (`chooser_type=dmenu`) stdin lines.
    pub fn parse_xdpw_stdin(input: &str) -> Self {
        let mut monitors = Vec::new();
        let mut windows = Vec::new();
        let mut next_id = 1usize;

        for line in input.lines() {
            let trimmed_end = line.trim_end_matches('\r');
            if trimmed_end.trim().is_empty() {
                continue;
            }
            if let Some(rest) = trimmed_end.strip_prefix("Monitor: ") {
                let (connector, raw_desc) = split_monitor_payload(rest);
                let description = clean_monitor_description(raw_desc, connector);
                monitors.push(MonitorSource {
                    id: next_id,
                    raw_line: trimmed_end.to_string(),
                    connector: connector.to_string(),
                    description,
                    display_number: monitors.len() + 1,
                    wayland: None,
                });
                next_id += 1;
            } else if let Some(rest) = trimmed_end.strip_prefix("Window: ") {
                let (title, identifier) = split_window_payload(rest);
                windows.push(WindowSource {
                    id: next_id,
                    raw_line: trimmed_end.to_string(),
                    title: title.to_string(),
                    identifier: identifier.to_string(),
                    app_id: String::new(),
                    app_name: String::new(),
                });
                next_id += 1;
            } else {
                // Graceful fallback for non-xdpw dmenu lines: treat as window-like generic item.
                windows.push(WindowSource {
                    id: next_id,
                    raw_line: trimmed_end.to_string(),
                    title: trimmed_end.trim().to_string(),
                    identifier: String::new(),
                    app_id: String::new(),
                    app_name: String::new(),
                });
                next_id += 1;
            }
        }

        Self { monitors, windows }
    }

    /// Build a live `ParsedSources` directly from active Wayland monitors and windows (used by `--demo`).
    pub fn from_live_wayland(
        outputs: &[WaylandOutputInfo],
        toplevels: &[WaylandToplevelInfo],
    ) -> Self {
        let mut lines = Vec::new();
        for o in outputs {
            if o.description.trim().is_empty() {
                lines.push(format!("Monitor: {}", o.name));
            } else {
                lines.push(format!("Monitor: {} {}", o.name, o.description));
            }
        }
        for t in toplevels {
            if t.app_id.eq_ignore_ascii_case("kanso-share-picker") {
                continue;
            }
            lines.push(format!("Window: {} ({})", t.title, t.identifier));
        }
        let mut parsed = Self::parse_xdpw_stdin(&lines.join("\n"));
        parsed.enrich_monitors(outputs);
        parsed.enrich_windows(toplevels);
        parsed
    }

    /// Built-in multi-monitor + multi-window sample for `--dry-run --sample`.
    pub fn sample() -> Self {
        let sample_stdin = [
            "Monitor: DP-1 LG Electronics LG ULTRAGEAR (DP-1)",
            "Monitor: HDMI-A-2 Dell Inc. DELL U2723QE (HDMI-A-2)",
            "Window: Yogurt The Server - Discord (wf-toplevel-101)",
            "Window: Kanso OS Architecture (v1) - Firefox (wf-toplevel-102)",
            "Window: foot (wf-toplevel-103)",
            "Window: Thunar File Manager (wf-toplevel-104)",
        ]
        .join("\n");
        let mut parsed = Self::parse_xdpw_stdin(&sample_stdin);
        parsed.enrich_monitors(&[
            WaylandOutputInfo {
                name: "HDMI-A-2".into(),
                description: "Dell Inc. DELL U2723QE (HDMI-A-2)".into(),
                logical_x: 0,
                logical_y: 0,
                logical_width: 2560,
                logical_height: 1440,
                physical_width: 3840,
                physical_height: 2160,
                refresh_mhz: 60_000,
                scale: 2,
            },
            WaylandOutputInfo {
                name: "DP-1".into(),
                description: "LG Electronics LG ULTRAGEAR (DP-1)".into(),
                logical_x: 2560,
                logical_y: 0,
                logical_width: 2560,
                logical_height: 1440,
                physical_width: 2560,
                physical_height: 1440,
                refresh_mhz: 144_000,
                scale: 1,
            },
        ]);
        parsed.enrich_windows(&[
            WaylandToplevelInfo {
                identifier: "wf-toplevel-101".into(),
                app_id: "com.discordapp.Discord".into(),
                title: "Yogurt The Server - Discord".into(),
            },
            WaylandToplevelInfo {
                identifier: "wf-toplevel-102".into(),
                app_id: "firefox".into(),
                title: "Kanso OS Architecture (v1) - Firefox".into(),
            },
            WaylandToplevelInfo {
                identifier: "wf-toplevel-103".into(),
                app_id: "foot".into(),
                title: "foot".into(),
            },
            WaylandToplevelInfo {
                identifier: "wf-toplevel-104".into(),
                app_id: "thunar".into(),
                title: "Thunar File Manager".into(),
            },
        ]);
        parsed
    }

    /// Attach live `wl_output` / `xdg_output` telemetry and sort monitors spatially
    /// left-to-right, top-to-bottom (`Display 1`, `Display 2`, ...).
    pub fn enrich_monitors(&mut self, outputs: &[WaylandOutputInfo]) {
        let by_name: HashMap<&str, &WaylandOutputInfo> =
            outputs.iter().map(|o| (o.name.as_str(), o)).collect();

        for mon in &mut self.monitors {
            if let Some(info) = by_name.get(mon.connector.as_str()) {
                if mon.description.is_empty() && !info.description.is_empty() {
                    mon.description = clean_monitor_description(&info.description, &mon.connector);
                }
                mon.wayland = Some((*info).clone());
            }
        }

        // Spatial ordering for multi-monitor ergonomics: left-to-right, then top-to-bottom.
        if self.monitors.len() > 1 && self.monitors.iter().any(|m| m.wayland.is_some()) {
            self.monitors.sort_by(|a, b| {
                let ka = a
                    .wayland
                    .as_ref()
                    .map(|w| (0u8, w.logical_x, w.logical_y))
                    .unwrap_or((1u8, i32::MAX, i32::MAX));
                let kb = b
                    .wayland
                    .as_ref()
                    .map(|w| (0u8, w.logical_x, w.logical_y))
                    .unwrap_or((1u8, i32::MAX, i32::MAX));
                ka.cmp(&kb).then_with(|| a.connector.cmp(&b.connector))
            });
        }

        for (idx, mon) in self.monitors.iter_mut().enumerate() {
            mon.display_number = idx + 1;
        }
    }

    /// Attach live `ext_foreign_toplevel_list_v1` `app_id` / `title` by exact `identifier` match.
    pub fn enrich_windows(&mut self, toplevels: &[WaylandToplevelInfo]) {
        let by_ident: HashMap<&str, &WaylandToplevelInfo> = toplevels
            .iter()
            .filter(|t| !t.identifier.is_empty())
            .map(|t| (t.identifier.as_str(), t))
            .collect();

        for win in &mut self.windows {
            if let Some(tl) = by_ident.get(win.identifier.as_str()) {
                win.app_id = tl.app_id.clone();
                if win.title.trim().is_empty() && !tl.title.trim().is_empty() {
                    win.title = tl.title.clone();
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.monitors.is_empty() && self.windows.is_empty()
    }

    pub fn total_count(&self) -> usize {
        self.monitors.len() + self.windows.len()
    }

    pub fn has_both_tabs(&self) -> bool {
        !self.monitors.is_empty() && !self.windows.is_empty()
    }

    pub fn default_tab(&self) -> SourceTab {
        if !self.windows.is_empty() && self.monitors.is_empty() {
            SourceTab::Windows
        } else if !self.monitors.is_empty() && self.windows.is_empty() {
            SourceTab::Screens
        } else {
            // When both screens and windows are requested (e.g. OBS/Firefox), start on Windows
            // if windows are available, or Screens if only monitors exist.
            SourceTab::Screens
        }
    }

    /// Human-friendly dialog window title matching what the requesting app asked for.
    pub fn dialog_title(&self) -> &'static str {
        match (!self.monitors.is_empty(), !self.windows.is_empty()) {
            (true, false) => "Share a Screen",
            (false, true) => "Share a Window",
            _ => "Choose What to Share",
        }
    }

    /// Human-friendly header subtitle describing the current mode.
    pub fn header_subtitle(&self, active_tab: SourceTab) -> &'static str {
        if self.has_both_tabs() {
            match active_tab {
                SourceTab::Screens => "Choose a display or switch to Windows to share a single app",
                SourceTab::Windows => {
                    "Choose a window or switch to Screens to share an entire display"
                }
            }
        } else if !self.monitors.is_empty() {
            if self.monitors.len() > 1 {
                "Select which display to share with the requesting app"
            } else {
                "Confirm sharing your display with the requesting app"
            }
        } else {
            "Select a window to share with the requesting app"
        }
    }
}

/// Interactive headless state machine for tab switching, search filtering, and 2D grid navigation.
#[derive(Debug, Clone)]
pub struct PickerState {
    pub sources: ParsedSources,
    pub active_tab: SourceTab,
    pub search_query: String,
    pub selected_monitor_id: Option<usize>,
    pub selected_window_id: Option<usize>,
}

impl PickerState {
    pub fn new(sources: ParsedSources) -> Self {
        let active_tab = sources.default_tab();
        let selected_monitor_id = sources.monitors.first().map(|m| m.id);
        let selected_window_id = sources.windows.first().map(|w| w.id);
        Self {
            sources,
            active_tab,
            search_query: String::new(),
            selected_monitor_id,
            selected_window_id,
        }
    }

    pub fn set_tab(&mut self, tab: SourceTab) {
        if tab == SourceTab::Screens && self.sources.monitors.is_empty() {
            return;
        }
        if tab == SourceTab::Windows && self.sources.windows.is_empty() {
            return;
        }
        self.active_tab = tab;
        self.ensure_valid_selection();
    }

    pub fn toggle_tab(&mut self) -> bool {
        if !self.sources.has_both_tabs() {
            return false;
        }
        let next = match self.active_tab {
            SourceTab::Screens => SourceTab::Windows,
            SourceTab::Windows => SourceTab::Screens,
        };
        self.set_tab(next);
        true
    }

    pub fn set_search_query(&mut self, query: String) {
        self.search_query = query;
        self.ensure_valid_selection();
    }

    pub fn visible_monitor_ids(&self) -> Vec<usize> {
        let q = self.search_query.trim().to_ascii_lowercase();
        self.sources
            .monitors
            .iter()
            .filter(|m| m.matches_query(&q))
            .map(|m| m.id)
            .collect()
    }

    pub fn visible_window_ids(&self) -> Vec<usize> {
        let q = self.search_query.trim().to_ascii_lowercase();
        self.sources
            .windows
            .iter()
            .filter(|w| w.matches_query(&q))
            .map(|w| w.id)
            .collect()
    }

    pub fn visible_ids_for_active_tab(&self) -> Vec<usize> {
        match self.active_tab {
            SourceTab::Screens => self.visible_monitor_ids(),
            SourceTab::Windows => self.visible_window_ids(),
        }
    }

    pub fn active_selected_id(&self) -> Option<usize> {
        match self.active_tab {
            SourceTab::Screens => self.selected_monitor_id,
            SourceTab::Windows => self.selected_window_id,
        }
    }

    pub fn select_id(&mut self, id: usize) {
        match self.active_tab {
            SourceTab::Screens => {
                if self.sources.monitors.iter().any(|m| m.id == id) {
                    self.selected_monitor_id = Some(id);
                }
            }
            SourceTab::Windows => {
                if self.sources.windows.iter().any(|w| w.id == id) {
                    self.selected_window_id = Some(id);
                }
            }
        }
    }

    pub fn ensure_valid_selection(&mut self) {
        let visible = self.visible_ids_for_active_tab();
        let current = self.active_selected_id();
        let next = match current {
            Some(id) if visible.contains(&id) => Some(id),
            _ => visible.first().copied(),
        };
        match self.active_tab {
            SourceTab::Screens => self.selected_monitor_id = next,
            SourceTab::Windows => self.selected_window_id = next,
        }
    }

    pub fn move_selection(&mut self, dir: GridNav, columns: usize) -> Option<usize> {
        let visible = self.visible_ids_for_active_tab();
        if visible.is_empty() {
            return None;
        }
        let cols = columns.max(1);
        let len = visible.len();
        let cur_idx = self
            .active_selected_id()
            .and_then(|id| visible.iter().position(|&v| v == id))
            .unwrap_or(0);

        let next_idx = match dir {
            GridNav::Left => {
                if cur_idx == 0 {
                    len - 1
                } else {
                    cur_idx - 1
                }
            }
            GridNav::Right => (cur_idx + 1) % len,
            GridNav::Up => cur_idx.saturating_sub(cols),
            GridNav::Down => (cur_idx + cols).min(len - 1),
            GridNav::Home => 0,
            GridNav::End => len - 1,
        };

        let next_id = visible[next_idx];
        self.select_id(next_id);
        Some(next_id)
    }

    /// Returns the exact verbatim `raw_line` for the currently selected visible source.
    pub fn confirm_raw_line(&self) -> Option<&str> {
        let visible = self.visible_ids_for_active_tab();
        let id = self.active_selected_id()?;
        if !visible.contains(&id) {
            return None;
        }
        match self.active_tab {
            SourceTab::Screens => self
                .sources
                .monitors
                .iter()
                .find(|m| m.id == id)
                .map(|m| m.raw_line.as_str()),
            SourceTab::Windows => self
                .sources
                .windows
                .iter()
                .find(|w| w.id == id)
                .map(|w| w.raw_line.as_str()),
        }
    }

    /// Human-readable label of the currently selected visible source (for the footer status).
    pub fn selected_summary(&self) -> Option<String> {
        let visible = self.visible_ids_for_active_tab();
        let id = self.active_selected_id()?;
        if !visible.contains(&id) {
            return None;
        }
        match self.active_tab {
            SourceTab::Screens => self
                .sources
                .monitors
                .iter()
                .find(|m| m.id == id)
                .map(MonitorSource::primary_label),
            SourceTab::Windows => self
                .sources
                .windows
                .iter()
                .find(|w| w.id == id)
                .map(|w| w.display_title().to_string()),
        }
    }
}

fn split_monitor_payload(rest: &str) -> (&str, &str) {
    let trimmed = rest.trim();
    match trimmed.find(char::is_whitespace) {
        Some(idx) => (&trimmed[..idx], trimmed[idx..].trim()),
        None => (trimmed, ""),
    }
}

fn split_window_payload(rest: &str) -> (&str, &str) {
    if let Some(without_close) = rest.strip_suffix(')') {
        if let Some(open_idx) = without_close.rfind(" (") {
            let ident = &without_close[open_idx + 2..];
            if !ident.is_empty() {
                return (&without_close[..open_idx], ident);
            }
        }
    }
    (rest.trim(), rest.trim())
}

pub fn clean_monitor_description(description: &str, connector: &str) -> String {
    let mut cleaned = description.trim().to_string();
    if !connector.is_empty() {
        let suffix = format!("({connector})");
        if let Some(stripped) = cleaned.strip_suffix(&suffix) {
            cleaned = stripped.trim().to_string();
        }
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_monitors_and_windows_preserving_exact_raw_lines() {
        let input = "\
Monitor: HDMI-A-2 Dell Inc. DELL U2723QE (HDMI-A-2)
Monitor: DP-1
Window: (3) Yogurt The Server (Voice) - Discord (0123abcd-4567)
Window:  (empty-title-id)
";
        let parsed = ParsedSources::parse_xdpw_stdin(input);
        assert_eq!(parsed.monitors.len(), 2);
        assert_eq!(parsed.windows.len(), 2);

        assert_eq!(parsed.monitors[0].connector, "HDMI-A-2");
        assert_eq!(parsed.monitors[0].description, "Dell Inc. DELL U2723QE");
        assert_eq!(
            parsed.monitors[0].raw_line,
            "Monitor: HDMI-A-2 Dell Inc. DELL U2723QE (HDMI-A-2)"
        );

        assert_eq!(parsed.monitors[1].connector, "DP-1");
        assert_eq!(parsed.monitors[1].description, "");
        assert_eq!(parsed.monitors[1].raw_line, "Monitor: DP-1");

        assert_eq!(
            parsed.windows[0].title,
            "(3) Yogurt The Server (Voice) - Discord"
        );
        assert_eq!(parsed.windows[0].identifier, "0123abcd-4567");
        assert_eq!(
            parsed.windows[0].raw_line,
            "Window: (3) Yogurt The Server (Voice) - Discord (0123abcd-4567)"
        );

        assert_eq!(parsed.windows[1].title, "");
        assert_eq!(parsed.windows[1].identifier, "empty-title-id");
        assert_eq!(parsed.windows[1].display_title(), "Untitled Window");
    }

    #[test]
    fn sorts_multi_monitor_spatially_left_to_right() {
        let input = "\
Monitor: DP-1 Right Monitor (DP-1)
Monitor: HDMI-A-2 Left Monitor (HDMI-A-2)
Monitor: DP-2 Middle Monitor (DP-2)
";
        let mut parsed = ParsedSources::parse_xdpw_stdin(input);
        parsed.enrich_monitors(&[
            WaylandOutputInfo {
                name: "DP-1".into(),
                logical_x: 3840,
                logical_y: 0,
                logical_width: 1920,
                logical_height: 1080,
                physical_width: 1920,
                physical_height: 1080,
                refresh_mhz: 143_998,
                scale: 1,
                ..Default::default()
            },
            WaylandOutputInfo {
                name: "HDMI-A-2".into(),
                logical_x: 0,
                logical_y: 0,
                logical_width: 1920,
                logical_height: 1080,
                physical_width: 1920,
                physical_height: 1080,
                refresh_mhz: 60_000,
                scale: 1,
                ..Default::default()
            },
            WaylandOutputInfo {
                name: "DP-2".into(),
                logical_x: 1920,
                logical_y: 0,
                logical_width: 1920,
                logical_height: 1080,
                physical_width: 1920,
                physical_height: 1080,
                refresh_mhz: 120_000,
                scale: 1,
                ..Default::default()
            },
        ]);

        assert_eq!(parsed.monitors[0].connector, "HDMI-A-2");
        assert_eq!(parsed.monitors[0].display_number, 1);
        assert_eq!(parsed.monitors[1].connector, "DP-2");
        assert_eq!(parsed.monitors[1].display_number, 2);
        assert_eq!(parsed.monitors[2].connector, "DP-1");
        assert_eq!(parsed.monitors[2].display_number, 3);
        assert_eq!(
            parsed.monitors[2].mode_badge().as_deref(),
            Some("1920×1080 · 144Hz")
        );
    }

    #[test]
    fn picker_state_handles_tabs_search_and_2d_navigation() {
        let sources = ParsedSources::sample();
        let mut state = PickerState::new(sources);
        assert!(state.sources.has_both_tabs());
        assert_eq!(state.active_tab, SourceTab::Screens);

        assert!(state.toggle_tab());
        assert_eq!(state.active_tab, SourceTab::Windows);
        assert_eq!(state.visible_window_ids().len(), 4);

        // Move right -> down in 2-col grid: 0 -> 1 -> 3
        let id0 = state.active_selected_id().unwrap();
        let id1 = state.move_selection(GridNav::Right, 2).unwrap();
        assert_ne!(id0, id1);
        let id3 = state.move_selection(GridNav::Down, 2).unwrap();
        assert_eq!(id3, state.visible_window_ids()[3]);

        // Search narrows list and updates selection to matching window
        state.set_search_query("firefox".into());
        assert_eq!(state.visible_window_ids().len(), 1);
        assert_eq!(
            state.confirm_raw_line(),
            Some("Window: Kanso OS Architecture (v1) - Firefox (wf-toplevel-102)")
        );

        // Non-matching search yields None on confirm
        state.set_search_query("nonexistent-app-xyz".into());
        assert!(state.visible_window_ids().is_empty());
        assert_eq!(state.confirm_raw_line(), None);
    }
}
