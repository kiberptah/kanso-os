//! Headless Wayland display management (`wlr-output-management-unstable-v1`),
//! EDID-aware HiDPI recommended scaling, multi-monitor magnetic snapping,
//! persistent `kanshi` profile synchronization, and optional backlight control.

use crate::fs_util::write_atomic;
use crate::ini::{get_key, update_sections};
use crate::paths::KansoPaths;
use crate::wayfire_ipc_call;
use kanso_wayfire_ipc::discover_socket as discover_wayfire_socket;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::fs;
use std::io;
use std::os::raw::{c_char, c_int};
use std::process::{Command, Stdio};

pub const DISPLAY_SCALE_MIN: f64 = 0.50;
pub const DISPLAY_SCALE_MAX: f64 = 3.00;
pub const DISPLAY_SCALE_PRESETS: &[f64] = &[1.00, 1.25, 1.50, 1.75, 2.00, 2.25, 2.50, 3.00];
pub const APP_SCALE_MIN: f64 = 0.50;
pub const APP_SCALE_MAX: f64 = 3.00;
pub const CONFIRM_REVERT_SECONDS: u32 = 15;

// ── FFI to src/wlr_output_bridge.c ──────────────────────────────────────────

#[repr(C)]
struct KsWlrMode {
    width: i32,
    height: i32,
    refresh_mhz: i32,
    preferred: i32,
}

#[repr(C)]
struct KsWlrHead {
    name: *mut c_char,
    description: *mut c_char,
    make: *mut c_char,
    model: *mut c_char,
    serial_number: *mut c_char,
    physical_width_mm: i32,
    physical_height_mm: i32,
    enabled: i32,
    x: i32,
    y: i32,
    transform: i32,
    scale: f64,
    adaptive_sync: i32,
    adaptive_sync_supported: i32,
    current_mode_index: i32,
    modes: *mut KsWlrMode,
    mode_count: usize,
}

#[repr(C)]
struct KsWlrSnapshot {
    serial: u32,
    manager_version: u32,
    heads: *mut KsWlrHead,
    head_count: usize,
}

#[repr(C)]
struct KsWlrApplyHead {
    name: *const c_char,
    enabled: i32,
    width: i32,
    height: i32,
    refresh_mhz: i32,
    x: i32,
    y: i32,
    transform: i32,
    scale: f64,
    adaptive_sync: i32,
}

extern "C" {
    fn ks_wlr_query_outputs(out: *mut KsWlrSnapshot, err_buf: *mut c_char, err_len: usize)
        -> c_int;
    fn ks_wlr_free_snapshot(snap: *mut KsWlrSnapshot);
    fn ks_wlr_apply_outputs(
        heads: *const KsWlrApplyHead,
        head_count: usize,
        test_only: i32,
        err_buf: *mut c_char,
        err_len: usize,
    ) -> c_int;
}

unsafe fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

// ── Domain Model ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayMode {
    pub width: i32,
    pub height: i32,
    pub refresh_mhz: i32,
    pub preferred: bool,
}

impl DisplayMode {
    pub fn refresh_hz(self) -> f64 {
        self.refresh_mhz as f64 / 1000.0
    }

    pub fn format_refresh_label(self) -> String {
        if self.refresh_mhz <= 0 {
            return "Auto".to_string();
        }
        let hz = self.refresh_hz();
        if (hz - hz.round()).abs() < 0.05 {
            format!("{} Hz", hz.round() as i32)
        } else {
            format!("{hz:.2} Hz")
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DisplayTransform {
    #[default]
    Normal = 0,
    Rotate90 = 1,
    Rotate180 = 2,
    Rotate270 = 3,
    Flipped = 4,
    Flipped90 = 5,
    Flipped180 = 6,
    Flipped270 = 7,
}

impl DisplayTransform {
    pub const STANDARD_ORIENTATIONS: &'static [Self] = &[
        Self::Normal,
        Self::Rotate90,
        Self::Rotate180,
        Self::Rotate270,
    ];

    pub const ALL: &'static [Self] = &[
        Self::Normal,
        Self::Rotate90,
        Self::Rotate180,
        Self::Rotate270,
        Self::Flipped,
        Self::Flipped90,
        Self::Flipped180,
        Self::Flipped270,
    ];

    pub fn from_wl(raw: i32) -> Self {
        match raw {
            1 => Self::Rotate90,
            2 => Self::Rotate180,
            3 => Self::Rotate270,
            4 => Self::Flipped,
            5 => Self::Flipped90,
            6 => Self::Flipped180,
            7 => Self::Flipped270,
            _ => Self::Normal,
        }
    }

    pub fn to_wl(self) -> i32 {
        self as i32
    }

    pub fn swaps_axes(self) -> bool {
        matches!(
            self,
            Self::Rotate90 | Self::Rotate270 | Self::Flipped90 | Self::Flipped270
        )
    }

    pub fn is_flipped(self) -> bool {
        matches!(
            self,
            Self::Flipped | Self::Flipped90 | Self::Flipped180 | Self::Flipped270
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Landscape",
            Self::Rotate90 => "Portrait (90°)",
            Self::Rotate180 => "Landscape (Flipped 180°)",
            Self::Rotate270 => "Portrait (270°)",
            Self::Flipped => "Landscape (Mirrored)",
            Self::Flipped90 => "Portrait 90° (Mirrored)",
            Self::Flipped180 => "Landscape 180° (Mirrored)",
            Self::Flipped270 => "Portrait 270° (Mirrored)",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|t| t.label().eq_ignore_ascii_case(label.trim()))
    }

    pub fn kanshi_token(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Rotate90 => "90",
            Self::Rotate180 => "180",
            Self::Rotate270 => "270",
            Self::Flipped => "flipped",
            Self::Flipped90 => "flipped-90",
            Self::Flipped180 => "flipped-180",
            Self::Flipped270 => "flipped-270",
        }
    }

    pub fn parse_kanshi(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "normal" | "0" => Some(Self::Normal),
            "90" => Some(Self::Rotate90),
            "180" => Some(Self::Rotate180),
            "270" => Some(Self::Rotate270),
            "flipped" => Some(Self::Flipped),
            "flipped-90" => Some(Self::Flipped90),
            "flipped-180" => Some(Self::Flipped180),
            "flipped-270" => Some(Self::Flipped270),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayHead {
    pub name: String,
    pub description: String,
    pub make: String,
    pub model: String,
    pub serial_number: String,
    pub physical_width_mm: i32,
    pub physical_height_mm: i32,
    pub enabled: bool,
    pub x: i32,
    pub y: i32,
    pub mode_width: i32,
    pub mode_height: i32,
    pub mode_refresh_mhz: i32,
    pub transform: DisplayTransform,
    pub scale: f64,
    pub adaptive_sync: bool,
    #[serde(default)]
    pub adaptive_sync_supported: bool,
    pub modes: Vec<DisplayMode>,
}

impl DisplayHead {
    pub fn is_internal(&self) -> bool {
        let lower = self.name.to_ascii_lowercase();
        lower.starts_with("edp") || lower.starts_with("lvds") || lower.starts_with("dsi")
    }

    pub fn short_label(&self) -> String {
        if self.is_internal() {
            if !self.model.trim().is_empty() && !self.model.eq_ignore_ascii_case("unknown") {
                return format!("Built-in Display ({})", self.name);
            }
            return "Built-in Display".to_string();
        }
        let make = self.make.trim();
        let model = self.model.trim();
        let clean_make = if make.is_empty() || make.eq_ignore_ascii_case("unknown") {
            ""
        } else {
            make
        };
        let clean_model = if model.is_empty() || model.eq_ignore_ascii_case("unknown") {
            ""
        } else {
            model
        };
        match (clean_make.is_empty(), clean_model.is_empty()) {
            (false, false) => {
                if clean_model
                    .to_ascii_lowercase()
                    .starts_with(&clean_make.to_ascii_lowercase())
                {
                    clean_model.to_string()
                } else {
                    format!("{clean_make} {clean_model}")
                }
            }
            (true, false) => clean_model.to_string(),
            (false, true) => format!("{clean_make} ({})", self.name),
            (true, true) => self.name.clone(),
        }
    }

    pub fn friendly_name(&self) -> String {
        let short = self.short_label();
        if short == self.name || short.contains(&self.name) {
            short
        } else {
            format!("{short} ({})", self.name)
        }
    }

    /// Preferred hardware mode (or highest pixel-area mode if none is marked preferred).
    pub fn preferred_mode(&self) -> Option<DisplayMode> {
        if let Some(m) = self.modes.iter().find(|m| m.preferred) {
            return Some(*m);
        }
        self.modes
            .iter()
            .copied()
            .max_by_key(|m| (i64::from(m.width) * i64::from(m.height), m.refresh_mhz))
    }

    /// Active (or fallback preferred) physical pixel dimensions.
    pub fn active_pixel_size(&self) -> (i32, i32) {
        if self.mode_width > 0 && self.mode_height > 0 {
            return (self.mode_width, self.mode_height);
        }
        if let Some(m) = self.preferred_mode() {
            return (m.width, m.height);
        }
        (1920, 1080)
    }

    /// Logical (compositor-space) dimensions taking rotation and scale into account.
    pub fn logical_size(&self) -> (i32, i32) {
        let (pw, ph) = self.active_pixel_size();
        let (rw, rh) = if self.transform.swaps_axes() {
            (ph, pw)
        } else {
            (pw, ph)
        };
        let s = self.scale.clamp(DISPLAY_SCALE_MIN, DISPLAY_SCALE_MAX);
        let lw = ((rw as f64) / s).round().max(1.0) as i32;
        let lh = ((rh as f64) / s).round().max(1.0) as i32;
        (lw, lh)
    }

    /// Diagonal screen size in inches when valid EDID physical dimensions are reported.
    pub fn diagonal_inches(&self) -> Option<f64> {
        if self.physical_width_mm < 100
            || self.physical_height_mm < 60
            || self.physical_width_mm > 3000
            || self.physical_height_mm > 2000
        {
            return None;
        }
        let diag_mm = ((self.physical_width_mm as f64).powi(2)
            + (self.physical_height_mm as f64).powi(2))
        .sqrt();
        Some(diag_mm / 25.4)
    }

    /// Native physical pixels-per-inch computed from preferred/current resolution and EDID mm.
    pub fn native_ppi(&self) -> Option<f64> {
        let diag_in = self.diagonal_inches()?;
        let (w, h) = self
            .preferred_mode()
            .map(|m| (m.width, m.height))
            .unwrap_or_else(|| self.active_pixel_size());
        if w <= 0 || h <= 0 {
            return None;
        }
        let diag_px = ((w as f64).powi(2) + (h as f64).powi(2)).sqrt();
        Some(diag_px / diag_in)
    }

    /// Computes a modern OS-style EDID-based recommended scale (`1.00`, `1.25`, `1.50`, ...).
    ///
    /// Uses viewing-distance-adjusted reference density (`~115 PPI` on internal laptop panels
    /// such as `eDP`/`LVDS`/`DSI`, `~105 PPI` on external desktop displays) and falls back safely
    /// to `1.00` when EDID physical dimensions are absent or virtual (e.g. VMs).
    pub fn recommended_scale(&self) -> f64 {
        let Some(ppi) = self.native_ppi() else {
            return 1.00;
        };
        if !ppi.is_finite() || ppi <= 0.0 {
            return 1.00;
        }
        let target_ppi = if self.is_internal() { 115.0 } else { 105.0 };
        let raw = ppi / target_ppi;
        if raw < 1.16 {
            return 1.00;
        }
        // Snap to nearest standard 25% preset step (1.25 .. 3.00).
        let mut best = 1.00;
        let mut best_dist = f64::INFINITY;
        for &preset in DISPLAY_SCALE_PRESETS {
            let d = (raw - preset).abs();
            if d < best_dist {
                best_dist = d;
                best = preset;
            }
        }
        best
    }

    /// Deduplicated `(width, height)` resolutions sorted by pixel area descending.
    pub fn unique_resolutions(&self) -> Vec<(i32, i32)> {
        let mut set: HashSet<(i32, i32)> = HashSet::new();
        for m in &self.modes {
            if m.width > 0 && m.height > 0 {
                set.insert((m.width, m.height));
            }
        }
        if self.mode_width > 0 && self.mode_height > 0 {
            set.insert((self.mode_width, self.mode_height));
        }
        let mut list: Vec<(i32, i32)> = set.into_iter().collect();
        list.sort_by(|a, b| {
            let area_a = i64::from(a.0) * i64::from(a.1);
            let area_b = i64::from(b.0) * i64::from(b.1);
            area_b.cmp(&area_a).then_with(|| b.0.cmp(&a.0))
        });
        list
    }

    /// Available refresh rates (in mHz) for a given `(width, height)`, sorted descending.
    pub fn refresh_rates_for(&self, width: i32, height: i32) -> Vec<i32> {
        let mut rates: Vec<i32> = self
            .modes
            .iter()
            .filter(|m| m.width == width && m.height == height && m.refresh_mhz > 0)
            .map(|m| m.refresh_mhz)
            .collect();
        if self.mode_width == width
            && self.mode_height == height
            && self.mode_refresh_mhz > 0
            && !rates.contains(&self.mode_refresh_mhz)
        {
            rates.push(self.mode_refresh_mhz);
        }
        rates.sort_by(|a, b| b.cmp(a));
        rates.dedup();
        rates
    }

    /// Selects a new resolution and automatically chooses the preferred or highest refresh rate
    /// available at that resolution.
    pub fn set_resolution(&mut self, width: i32, height: i32) {
        let next_refresh = self
            .modes
            .iter()
            .find(|m| m.width == width && m.height == height && m.preferred && m.refresh_mhz > 0)
            .map(|m| m.refresh_mhz)
            .or_else(|| {
                self.modes
                    .iter()
                    .filter(|m| m.width == width && m.height == height && m.refresh_mhz > 0)
                    .map(|m| m.refresh_mhz)
                    .max()
            })
            .unwrap_or(self.mode_refresh_mhz);
        self.mode_width = width;
        self.mode_height = height;
        self.mode_refresh_mhz = next_refresh;
    }

    /// Returns whether two display states have identical compositor-applied settings.
    pub fn applied_state_eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.enabled == other.enabled
            && (!self.enabled
                || (self.x == other.x
                    && self.y == other.y
                    && self.mode_width == other.mode_width
                    && self.mode_height == other.mode_height
                    && (self.mode_refresh_mhz - other.mode_refresh_mhz).abs() <= 20
                    && self.transform == other.transform
                    && (self.scale - other.scale).abs() < 0.005
                    && self.adaptive_sync == other.adaptive_sync))
    }
}

pub fn format_aspect_ratio(width: i32, height: i32) -> String {
    if width <= 0 || height <= 0 {
        return String::new();
    }
    let ratio = width as f64 / height as f64;
    let known: &[(f64, &str)] = &[
        (16.0 / 9.0, "16:9"),
        (16.0 / 10.0, "16:10"),
        (3.0 / 2.0, "3:2"),
        (4.0 / 3.0, "4:3"),
        (5.0 / 4.0, "5:4"),
        (21.0 / 9.0, "21:9"),
        (64.0 / 27.0, "21:9"),
        (43.0 / 18.0, "21:9"),
        (32.0 / 9.0, "32:9"),
    ];
    for &(target, label) in known {
        if (ratio - target).abs() < 0.035 {
            return label.to_string();
        }
    }
    fn gcd(mut a: i32, mut b: i32) -> i32 {
        while b != 0 {
            let t = b;
            b = a % b;
            a = t;
        }
        a.max(1)
    }
    let g = gcd(width, height);
    let rw = width / g;
    let rh = height / g;
    if rw <= 64 && rh <= 64 {
        format!("{rw}:{rh}")
    } else {
        format!("{ratio:.2}:1")
    }
}

pub fn format_resolution_label(width: i32, height: i32, preferred: bool) -> String {
    let aspect = format_aspect_ratio(width, height);
    let base = if aspect.is_empty() {
        format!("{width} × {height}")
    } else {
        format!("{width} × {height} ({aspect})")
    };
    if preferred {
        format!("{base} — Recommended")
    } else {
        base
    }
}

pub fn format_refresh_mhz(refresh_mhz: i32) -> String {
    DisplayMode {
        width: 0,
        height: 0,
        refresh_mhz,
        preferred: false,
    }
    .format_refresh_label()
}

pub fn format_scale_percent(scale: f64) -> String {
    format!("{}%", (scale * 100.0).round() as i32)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayPreferences {
    pub auto_scale_new_displays: bool,
    pub primary_output: Option<String>,
}

impl Default for DisplayPreferences {
    fn default() -> Self {
        Self {
            auto_scale_new_displays: true,
            primary_output: None,
        }
    }
}

pub fn load_display_preferences(paths: &KansoPaths) -> DisplayPreferences {
    let mut prefs = DisplayPreferences::default();
    let Ok(text) = fs::read_to_string(paths.displays_ini()) else {
        return prefs;
    };
    if let Some(v) = get_key(&text, "displays", "auto_scale_new_displays") {
        let lower = v.trim().to_ascii_lowercase();
        prefs.auto_scale_new_displays = matches!(lower.as_str(), "true" | "1" | "yes" | "on");
    }
    if let Some(v) = get_key(&text, "displays", "primary_output") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            prefs.primary_output = Some(trimmed.to_string());
        }
    }
    prefs
}

pub fn save_display_preferences(paths: &KansoPaths, prefs: &DisplayPreferences) -> io::Result<()> {
    let existing = fs::read_to_string(paths.displays_ini()).unwrap_or_default();
    let mut section = BTreeMap::new();
    section.insert(
        "auto_scale_new_displays".to_string(),
        if prefs.auto_scale_new_displays {
            "true"
        } else {
            "false"
        }
        .to_string(),
    );
    section.insert(
        "primary_output".to_string(),
        prefs.primary_output.clone().unwrap_or_default(),
    );
    let mut updates = BTreeMap::new();
    updates.insert("displays".to_string(), section);
    let updated = update_sections(&existing, &updates, true);
    write_atomic(&paths.displays_ini(), &updated)
}

// ── Per-Application UI Scaling ([core] app_scales in wayfire.ini) ───────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppScaleOverride {
    pub app_id: String,
    pub scale: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningAppCandidate {
    pub app_id: String,
    pub title: String,
}

pub fn normalize_app_scale(scale: f64) -> f64 {
    if !scale.is_finite() || scale <= 0.0 {
        return 1.0;
    }
    ((scale.clamp(APP_SCALE_MIN, APP_SCALE_MAX) * 100.0).round()) / 100.0
}

pub fn is_default_app_scale(scale: f64) -> bool {
    (normalize_app_scale(scale) - 1.0).abs() < 0.005
}

/// Parses a single scale token such as `1.25`, `125%`, `0.85`, `85%`, or `125`.
pub fn parse_app_scale_value(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("default") || trimmed.eq_ignore_ascii_case("reset") {
        return Some(1.0);
    }
    let (num_str, is_percent) = match trimmed.strip_suffix('%') {
        Some(rest) => (rest.trim(), true),
        None => (trimmed, false),
    };
    let parsed: f64 = num_str.parse().ok()?;
    if !parsed.is_finite() || parsed <= 0.0 {
        return None;
    }
    let raw_scale = if is_percent || parsed > 10.0 {
        parsed / 100.0
    } else {
        parsed
    };
    Some(normalize_app_scale(raw_scale))
}

/// Validates a per-app scale pattern (exact `app_id` or glob wildcard such as `Unity-*`).
pub fn validate_app_scale_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter an app ID or wildcard pattern (for example, Unity-*).".to_string());
    }
    if trimmed.contains(';')
        || trimmed.contains('=')
        || trimmed.contains('\n')
        || trimmed.contains('\r')
    {
        return Err("App ID cannot contain ';', '=', or line breaks.".to_string());
    }
    Ok(trimmed.to_string())
}

/// Parses Wayfire's `[core] app_scales` string (`app_id=1.25; other=0.85`).
pub fn parse_app_scales(raw: &str) -> Vec<AppScaleOverride> {
    let mut out: Vec<AppScaleOverride> = Vec::new();
    for item in raw.split(';') {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((id_part, scale_part)) = trimmed.rsplit_once('=') else {
            continue;
        };
        let Ok(app_id) = validate_app_scale_id(id_part) else {
            continue;
        };
        let Some(scale) = parse_app_scale_value(scale_part) else {
            continue;
        };
        if is_default_app_scale(scale) {
            remove_app_scale(&mut out, &app_id);
            continue;
        }
        let _ = upsert_app_scale(&mut out, &app_id, scale);
    }
    out
}

/// Formats per-app scale overrides for Wayfire's `[core] app_scales` key.
pub fn format_app_scales(entries: &[AppScaleOverride]) -> String {
    entries
        .iter()
        .filter_map(|entry| {
            let app_id = validate_app_scale_id(&entry.app_id).ok()?;
            let scale = normalize_app_scale(entry.scale);
            if is_default_app_scale(scale) {
                return None;
            }
            Some(format!("{app_id}={scale:.2}"))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Inserts, updates, or removes (when `scale == 1.0`) a per-app scale override.
/// Returns `Ok(true)` if the list changed.
pub fn upsert_app_scale(
    entries: &mut Vec<AppScaleOverride>,
    app_id: &str,
    scale: f64,
) -> Result<bool, String> {
    let clean_id = validate_app_scale_id(app_id)?;
    let normalized = normalize_app_scale(scale);
    if is_default_app_scale(normalized) {
        return Ok(remove_app_scale(entries, &clean_id));
    }
    if let Some(existing) = entries
        .iter_mut()
        .find(|e| e.app_id.eq_ignore_ascii_case(&clean_id))
    {
        let changed = existing.app_id != clean_id || (existing.scale - normalized).abs() >= 0.005;
        existing.app_id = clean_id;
        existing.scale = normalized;
        return Ok(changed);
    }
    entries.push(AppScaleOverride {
        app_id: clean_id,
        scale: normalized,
    });
    Ok(true)
}

/// Removes a per-app scale override (case-insensitive match).
pub fn remove_app_scale(entries: &mut Vec<AppScaleOverride>, app_id: &str) -> bool {
    let needle = app_id.trim();
    let before = entries.len();
    entries.retain(|e| !e.app_id.eq_ignore_ascii_case(needle));
    entries.len() != before
}

pub fn describe_app_scale(entry: &AppScaleOverride) -> String {
    let pct = (normalize_app_scale(entry.scale) * 100.0).round() as i32;
    let delta = pct - 100;
    let direction = if delta > 0 {
        format!("Larger (+{delta}%)")
    } else if delta < 0 {
        format!("Smaller ({delta}%)")
    } else {
        "Matches display scale".to_string()
    };
    if entry.app_id.contains('*') {
        format!("{direction} · Wildcard pattern")
    } else {
        direction
    }
}

pub fn load_app_scales(paths: &KansoPaths) -> Vec<AppScaleOverride> {
    let Ok(text) = fs::read_to_string(paths.wayfire_ini()) else {
        return Vec::new();
    };
    get_key(&text, "core", "app_scales")
        .map(|raw| parse_app_scales(&raw))
        .unwrap_or_default()
}

pub fn save_app_scales(paths: &KansoPaths, entries: &[AppScaleOverride]) -> io::Result<()> {
    let existing = fs::read_to_string(paths.wayfire_ini()).unwrap_or_default();
    let mut core_section = BTreeMap::new();
    core_section.insert("app_scales".to_string(), format_app_scales(entries));
    let mut updates = BTreeMap::new();
    updates.insert("core".to_string(), core_section);
    let updated = update_sections(&existing, &updates, true);
    write_atomic(&paths.wayfire_ini(), &updated)
}

/// Queries Wayfire IPC for currently mapped toplevel windows so users can pick a running
/// app's exact `app_id` without having to look it up manually.
pub fn discover_running_apps() -> Vec<RunningAppCandidate> {
    let Some(sock) = discover_wayfire_socket() else {
        return Vec::new();
    };
    let Ok(views_val) = wayfire_ipc_call(&sock, "window-rules/list-views", None) else {
        return Vec::new();
    };
    let Some(views) = views_val.as_array() else {
        return Vec::new();
    };

    let mut seen: BTreeMap<String, RunningAppCandidate> = BTreeMap::new();
    for view in views {
        let is_mapped = view
            .get("mapped")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let is_toplevel = view
            .get("type")
            .and_then(|v| v.as_str())
            .is_some_and(|t| t == "toplevel");
        if !is_mapped || !is_toplevel {
            continue;
        }
        let Some(app_id) = view.get("app-id").and_then(|v| v.as_str()) else {
            continue;
        };
        let app_id = app_id.trim();
        if app_id.is_empty()
            || app_id.eq_ignore_ascii_case("nil")
            || app_id.eq_ignore_ascii_case("kanso-settings")
        {
            continue;
        }
        let title = view
            .get("title")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("nil"))
            .unwrap_or(app_id)
            .to_string();
        let key = app_id.to_ascii_lowercase();
        seen.entry(key).or_insert_with(|| RunningAppCandidate {
            app_id: app_id.to_string(),
            title,
        });
    }

    seen.into_values().collect()
}

// ── Layout Geometry, Magnetic Snapping & Topology Presets ───────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayTopologyPreset {
    Extend,
    Only(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapGuideOrientation {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplaySnapGuide {
    pub orientation: SnapGuideOrientation,
    pub coord: i32,
    pub start: i32,
    pub end: i32,
}

pub fn layouts_differ(a: &[DisplayHead], b: &[DisplayHead]) -> bool {
    if a.len() != b.len() {
        return true;
    }
    a.iter().zip(b.iter()).any(|(x, y)| !x.applied_state_eq(y))
}

/// Returns true only if disabling `idx` leaves at least one other display enabled.
pub fn can_disable_display(heads: &[DisplayHead], idx: usize) -> bool {
    heads.iter().enumerate().any(|(i, h)| i != idx && h.enabled)
}

/// Shifts all enabled displays so that the bounding box top-left sits at `(0, 0)`.
pub fn normalize_layout_origin(heads: &mut [DisplayHead]) {
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    for h in heads.iter().filter(|h| h.enabled) {
        min_x = min_x.min(h.x);
        min_y = min_y.min(h.y);
    }
    if min_x == i32::MAX || min_y == i32::MAX {
        return;
    }
    if min_x != 0 || min_y != 0 {
        for h in heads.iter_mut().filter(|h| h.enabled) {
            h.x -= min_x;
            h.y -= min_y;
        }
    }
}

fn rects_overlap(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    a.0 < b.0 + b.2 && a.0 + a.2 > b.0 && a.1 < b.1 + b.3 && a.1 + a.3 > b.1
}

/// Computes a snapped, non-overlapping logical position for `heads[idx]` while dragging.
///
/// Snaps edges flush against neighboring enabled displays (left/right/top/bottom contact) and
/// aligns shared edges/centers within `snap_threshold`, then guarantees zero overlap.
pub fn snap_drag_position(
    heads: &[DisplayHead],
    idx: usize,
    raw_x: i32,
    raw_y: i32,
    snap_threshold: i32,
) -> (i32, i32, Vec<DisplaySnapGuide>) {
    let Some(target) = heads.get(idx) else {
        return (raw_x, raw_y, Vec::new());
    };
    let (w, h) = target.logical_size();
    let others: Vec<(i32, i32, i32, i32)> = heads
        .iter()
        .enumerate()
        .filter(|(i, o)| *i != idx && o.enabled)
        .map(|(_, o)| {
            let (ow, oh) = o.logical_size();
            (o.x, o.y, ow, oh)
        })
        .collect();

    if others.is_empty() {
        return (0, 0, Vec::new());
    }

    let mut best_x = raw_x;
    let mut best_dx = snap_threshold + 1;
    let mut best_x_guide: Option<DisplaySnapGuide> = None;

    let mut best_y = raw_y;
    let mut best_dy = snap_threshold + 1;
    let mut best_y_guide: Option<DisplaySnapGuide> = None;

    for &(ox, oy, ow, oh) in &others {
        let oright = ox + ow;
        let obottom = oy + oh;

        // Horizontal snap candidates: touch right, touch left, align left, align right, align center
        let x_candidates = [
            (oright, oright),
            (ox - w, ox),
            (ox, ox),
            (oright - w, oright),
            (ox + (ow - w) / 2, ox + ow / 2),
        ];
        for (cand_x, guide_x) in x_candidates {
            let d = (raw_x - cand_x).abs();
            if d < best_dx {
                best_dx = d;
                best_x = cand_x;
                let y0 = oy.min(raw_y);
                let y1 = obottom.max(raw_y + h);
                best_x_guide = Some(DisplaySnapGuide {
                    orientation: SnapGuideOrientation::Vertical,
                    coord: guide_x,
                    start: y0,
                    end: y1,
                });
            }
        }

        // Vertical snap candidates: touch bottom, touch top, align top, align bottom, align center
        let y_candidates = [
            (obottom, obottom),
            (oy - h, oy),
            (oy, oy),
            (obottom - h, obottom),
            (oy + (oh - h) / 2, oy + oh / 2),
        ];
        for (cand_y, guide_y) in y_candidates {
            let d = (raw_y - cand_y).abs();
            if d < best_dy {
                best_dy = d;
                best_y = cand_y;
                let x0 = ox.min(raw_x);
                let x1 = oright.max(raw_x + w);
                best_y_guide = Some(DisplaySnapGuide {
                    orientation: SnapGuideOrientation::Horizontal,
                    coord: guide_y,
                    start: x0,
                    end: x1,
                });
            }
        }
    }

    let mut x = best_x;
    let mut y = best_y;

    // Resolve any remaining overlap by pushing to the nearest non-overlapping touching edge.
    let overlaps_any = |cx: i32, cy: i32| {
        others
            .iter()
            .any(|&other| rects_overlap((cx, cy, w, h), other))
    };

    if overlaps_any(x, y) {
        let mut best_pos: Option<(i32, i32, i64)> = None;
        for &(ox, oy, ow, oh) in &others {
            let push_candidates = [
                (ox - w, y),
                (ox + ow, y),
                (x, oy - h),
                (x, oy + oh),
                (ox - w, oy),
                (ox + ow, oy),
                (ox, oy - h),
                (ox, oy + oh),
            ];
            for (cx, cy) in push_candidates {
                if !overlaps_any(cx, cy) {
                    let dist2 = i64::from(cx - raw_x).pow(2) + i64::from(cy - raw_y).pow(2);
                    if best_pos.is_none_or(|(_, _, b)| dist2 < b) {
                        best_pos = Some((cx, cy, dist2));
                    }
                }
            }
        }
        if let Some((cx, cy, _)) = best_pos {
            x = cx;
            y = cy;
        }
    }

    let mut guides = Vec::new();
    if let Some(g) = best_x_guide {
        if best_dx <= snap_threshold {
            guides.push(g);
        }
    }
    if let Some(g) = best_y_guide {
        if best_dy <= snap_threshold {
            guides.push(g);
        }
    }

    (x, y, guides)
}

/// Pulls any disconnected floating display smoothly into edge-contact with the nearest enabled
/// neighbor so pointer movement never hits dead space between monitors.
pub fn attach_and_normalize_after_drop(heads: &mut [DisplayHead], moved_idx: usize) {
    let enabled_count = heads.iter().filter(|h| h.enabled).count();
    if enabled_count <= 1 || moved_idx >= heads.len() || !heads[moved_idx].enabled {
        normalize_layout_origin(heads);
        return;
    }

    let (w, h) = heads[moved_idx].logical_size();
    let cur_x = heads[moved_idx].x;
    let cur_y = heads[moved_idx].y;

    let others: Vec<(i32, i32, i32, i32)> = heads
        .iter()
        .enumerate()
        .filter(|(i, o)| *i != moved_idx && o.enabled)
        .map(|(_, o)| {
            let (ow, oh) = o.logical_size();
            (o.x, o.y, ow, oh)
        })
        .collect();

    let touches_any = |cx: i32, cy: i32| {
        others.iter().any(|&(ox, oy, ow, oh)| {
            let horiz_touch = (cx + w == ox || cx == ox + ow) && cy < oy + oh && cy + h > oy;
            let vert_touch = (cy + h == oy || cy == oy + oh) && cx < ox + ow && cx + w > ox;
            horiz_touch || vert_touch
        })
    };
    let overlaps_any = |cx: i32, cy: i32| {
        others
            .iter()
            .any(|&other| rects_overlap((cx, cy, w, h), other))
    };

    if !touches_any(cur_x, cur_y) || overlaps_any(cur_x, cur_y) {
        let mut best: Option<(i32, i32, i64)> = None;
        for &(ox, oy, ow, oh) in &others {
            // Project clamped touching positions onto all 4 sides of each neighbor.
            let clamped_y = cur_y.clamp(oy - h + 1, oy + oh - 1);
            let clamped_x = cur_x.clamp(ox - w + 1, ox + ow - 1);
            let candidates = [
                (ox - w, clamped_y),
                (ox + ow, clamped_y),
                (clamped_x, oy - h),
                (clamped_x, oy + oh),
            ];
            for (cx, cy) in candidates {
                if !overlaps_any(cx, cy) {
                    let dist2 = i64::from(cx - cur_x).pow(2) + i64::from(cy - cur_y).pow(2);
                    if best.is_none_or(|(_, _, b)| dist2 < b) {
                        best = Some((cx, cy, dist2));
                    }
                }
            }
        }
        if let Some((nx, ny, _)) = best {
            heads[moved_idx].x = nx;
            heads[moved_idx].y = ny;
        }
    }

    normalize_layout_origin(heads);
}

/// Adjusts neighboring displays cleanly after `changed_idx` changes logical size (due to
/// resolution, scale, or rotation change) so adjacent displays stay flush with zero gap/overlap.
pub fn repack_after_logical_resize(
    old_heads: &[DisplayHead],
    new_heads: &mut [DisplayHead],
    changed_idx: usize,
) {
    if changed_idx >= old_heads.len()
        || changed_idx >= new_heads.len()
        || !new_heads[changed_idx].enabled
    {
        normalize_layout_origin(new_heads);
        return;
    }
    let old_h = &old_heads[changed_idx];
    let (old_w, old_hh) = old_h.logical_size();
    let (new_w, new_hh) = new_heads[changed_idx].logical_size();
    let dw = new_w - old_w;
    let dh = new_hh - old_hh;

    if dw != 0 || dh != 0 {
        let old_right = old_h.x + old_w;
        let old_bottom = old_h.y + old_hh;
        for (i, head) in new_heads.iter_mut().enumerate() {
            if i == changed_idx || !head.enabled {
                continue;
            }
            if dw != 0 && head.x >= old_right - 2 {
                head.x += dw;
            }
            if dh != 0 && head.y >= old_bottom - 2 {
                head.y += dh;
            }
        }
    }

    // Ensure no residual overlap across any enabled displays.
    let len = new_heads.len();
    for i in 0..len {
        if i != changed_idx && new_heads[i].enabled {
            attach_and_normalize_after_drop(new_heads, i);
        }
    }
    normalize_layout_origin(new_heads);
}

pub fn apply_topology_preset(heads: &mut [DisplayHead], preset: DisplayTopologyPreset) {
    match preset {
        DisplayTopologyPreset::Extend => {
            let mut cursor_x = 0;
            for h in heads.iter_mut() {
                h.enabled = true;
                if h.mode_width <= 0 || h.mode_height <= 0 {
                    if let Some(pref) = h.preferred_mode() {
                        h.mode_width = pref.width;
                        h.mode_height = pref.height;
                        h.mode_refresh_mhz = pref.refresh_mhz;
                    }
                }
                h.x = cursor_x;
                h.y = 0;
                cursor_x += h.logical_size().0;
            }
            normalize_layout_origin(heads);
        }
        DisplayTopologyPreset::Only(target_idx) => {
            if target_idx >= heads.len() {
                return;
            }
            for (i, h) in heads.iter_mut().enumerate() {
                h.enabled = i == target_idx;
                if h.enabled {
                    if h.mode_width <= 0 || h.mode_height <= 0 {
                        if let Some(pref) = h.preferred_mode() {
                            h.mode_width = pref.width;
                            h.mode_height = pref.height;
                            h.mode_refresh_mhz = pref.refresh_mhz;
                        }
                    }
                    h.x = 0;
                    h.y = 0;
                }
            }
        }
    }
}

pub fn detect_topology_preset(heads: &[DisplayHead]) -> Option<DisplayTopologyPreset> {
    let enabled: Vec<usize> = heads
        .iter()
        .enumerate()
        .filter(|(_, h)| h.enabled)
        .map(|(i, _)| i)
        .collect();
    if enabled.len() == 1 && heads.len() > 1 {
        Some(DisplayTopologyPreset::Only(enabled[0]))
    } else if enabled.len() == heads.len() {
        Some(DisplayTopologyPreset::Extend)
    } else {
        None
    }
}

// ── Kanshi Configuration Persistence ────────────────────────────────────────

fn clean_edid_field(s: &str) -> &str {
    let t = s.trim();
    if t.is_empty() {
        "Unknown"
    } else {
        t
    }
}

/// Computes stable `kanshi` output criteria for every head in a connected layout.
///
/// Uses `"Make Model Serial"` (filling missing fields with `"Unknown"`, matching `kanshi(5)`)
/// whenever hardware identity is present and unique within the current monitor set; falls back
/// to the connector name (`DP-1`, `HDMI-A-2`, etc.) for virtual/VM displays or duplicate models
/// lacking unique serial numbers.
pub fn resolve_kanshi_criteria(heads: &[DisplayHead]) -> Vec<String> {
    let raw_hw: Vec<Option<String>> = heads
        .iter()
        .map(|h| {
            let has_make = !h.make.trim().is_empty();
            let has_model = !h.model.trim().is_empty();
            if has_make || has_model {
                Some(format!(
                    "{} {} {}",
                    clean_edid_field(&h.make),
                    clean_edid_field(&h.model),
                    clean_edid_field(&h.serial_number)
                ))
            } else {
                None
            }
        })
        .collect();

    let mut freq: HashMap<&str, usize> = HashMap::new();
    for item in raw_hw.iter().flatten() {
        *freq.entry(item.as_str()).or_insert(0) += 1;
    }

    heads
        .iter()
        .enumerate()
        .map(|(i, h)| match &raw_hw[i] {
            Some(hw) if freq.get(hw.as_str()).copied().unwrap_or(0) == 1 => hw.clone(),
            _ => h.name.clone(),
        })
        .collect()
}

fn quote_kanshi_arg(arg: &str) -> String {
    if arg.is_empty()
        || arg
            .chars()
            .any(|c| c.is_whitespace() || c == '"' || c == '\\' || c == '{' || c == '}')
    {
        let escaped = arg.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        arg.to_string()
    }
}

fn profile_slug_for_heads(heads: &[DisplayHead]) -> String {
    let mut names: Vec<String> = heads
        .iter()
        .map(|h| {
            h.name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '-'
                    }
                })
                .collect::<String>()
        })
        .collect();
    names.sort();
    format!("kanso-{}", names.join("+"))
}

pub fn render_kanshi_profile(heads: &[DisplayHead]) -> String {
    let criteria = resolve_kanshi_criteria(heads);
    let slug = profile_slug_for_heads(heads);

    let mut out = String::new();
    out.push_str(&format!("profile {} {{\n", quote_kanshi_arg(&slug)));
    for (h, crit) in heads.iter().zip(criteria.iter()) {
        let crit_q = quote_kanshi_arg(crit);
        if !h.enabled {
            out.push_str(&format!("    output {crit_q} disable\n"));
            continue;
        }
        let (w, hh) = h.active_pixel_size();
        let mode_str = if h.mode_refresh_mhz > 0 {
            format!("{w}x{hh}@{:.3}Hz", h.mode_refresh_mhz as f64 / 1000.0)
        } else {
            format!("{w}x{hh}")
        };
        let scale = h.scale.clamp(DISPLAY_SCALE_MIN, DISPLAY_SCALE_MAX);
        let transform = h.transform.kanshi_token();
        let vrr = if h.adaptive_sync { "on" } else { "off" };
        out.push_str(&format!(
            "    output {crit_q} enable mode {mode_str} position {},{} scale {scale:.2} transform {transform} adaptive_sync {vrr}\n",
            h.x, h.y
        ));
    }
    out.push('}');
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedKanshiProfile {
    start_byte: usize,
    end_byte: usize,
    name: Option<String>,
    criteria: Vec<String>,
}

fn tokenize_kanshi_line(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    let mut has_token = false;

    for ch in line.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            has_token = true;
            continue;
        }
        if in_quotes {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_quotes = false;
            } else {
                cur.push(ch);
            }
            continue;
        }
        match ch {
            '#' => break,
            '"' => {
                in_quotes = true;
                has_token = true;
            }
            '{' | '}' => {
                if has_token {
                    tokens.push(std::mem::take(&mut cur));
                    has_token = false;
                }
                tokens.push(ch.to_string());
            }
            c if c.is_whitespace() => {
                if has_token {
                    tokens.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            c => {
                cur.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        tokens.push(cur);
    }
    tokens
}

fn parse_kanshi_profiles(text: &str) -> Vec<ParsedKanshiProfile> {
    let mut profiles = Vec::new();
    let mut offset = 0usize;
    let mut in_profile = false;
    let mut depth = 0i32;
    let mut prof_start = 0usize;
    let mut prof_name: Option<String> = None;
    let mut prof_criteria: Vec<String> = Vec::new();

    for raw_line in text.split_inclusive('\n') {
        let line_len = raw_line.len();
        let line = raw_line.trim_end_matches(['\r', '\n']);
        let tokens = tokenize_kanshi_line(line);

        if !in_profile {
            if tokens.first().map(String::as_str) == Some("profile")
                && tokens.iter().any(|t| t == "{")
            {
                in_profile = true;
                prof_start = offset;
                prof_name = tokens.get(1).filter(|t| t.as_str() != "{").cloned();
                prof_criteria.clear();
                depth = 0;
                for tok in &tokens {
                    if tok == "{" {
                        depth += 1;
                    } else if tok == "}" {
                        depth -= 1;
                    }
                }
                if depth <= 0 {
                    profiles.push(ParsedKanshiProfile {
                        start_byte: prof_start,
                        end_byte: offset + line_len,
                        name: prof_name.take(),
                        criteria: std::mem::take(&mut prof_criteria),
                    });
                    in_profile = false;
                }
            }
        } else {
            if depth == 1
                && matches!(
                    tokens.first().map(String::as_str),
                    Some("output") | Some("...output")
                )
            {
                if let Some(crit) = tokens.get(1) {
                    prof_criteria.push(crit.clone());
                }
            }
            for tok in &tokens {
                if tok == "{" {
                    depth += 1;
                } else if tok == "}" {
                    depth -= 1;
                }
            }
            if depth <= 0 {
                profiles.push(ParsedKanshiProfile {
                    start_byte: prof_start,
                    end_byte: offset + line_len,
                    name: prof_name.take(),
                    criteria: std::mem::take(&mut prof_criteria),
                });
                in_profile = false;
            }
        }

        offset += line_len;
    }

    profiles
}

fn profile_matches_heads(prof: &ParsedKanshiProfile, heads: &[DisplayHead]) -> bool {
    if prof.criteria.len() != heads.len() || heads.is_empty() {
        return false;
    }
    let resolved = resolve_kanshi_criteria(heads);
    let mut prof_sorted: Vec<&str> = prof.criteria.iter().map(String::as_str).collect();
    prof_sorted.sort_unstable();

    let mut crit_sorted: Vec<&str> = resolved.iter().map(String::as_str).collect();
    crit_sorted.sort_unstable();
    if prof_sorted == crit_sorted {
        return true;
    }

    let mut name_sorted: Vec<&str> = heads.iter().map(|h| h.name.as_str()).collect();
    name_sorted.sort_unstable();
    if prof_sorted == name_sorted {
        return true;
    }

    // Also match per-head criteria where each profile entry matches either that head's
    // hardware description or connector name (1-to-1 bijection).
    let mut used = vec![false; heads.len()];
    for crit in &prof.criteria {
        let mut matched = false;
        for (i, h) in heads.iter().enumerate() {
            if !used[i] && (*crit == resolved[i] || *crit == h.name || *crit == "*") {
                used[i] = true;
                matched = true;
                break;
            }
        }
        if !matched {
            return false;
        }
    }
    true
}

pub fn has_matching_kanshi_profile(config_text: &str, heads: &[DisplayHead]) -> bool {
    parse_kanshi_profiles(config_text)
        .iter()
        .any(|p| profile_matches_heads(p, heads))
}

pub fn count_kanshi_profiles(config_text: &str) -> usize {
    parse_kanshi_profiles(config_text).len()
}

/// Inserts or updates the `kanshi` profile matching `heads`, preserving all comments, `include`
/// directives, global `output` defaults, and profiles for other monitor combinations.
pub fn upsert_kanshi_profile(existing: &str, heads: &[DisplayHead]) -> String {
    let rendered = render_kanshi_profile(heads);
    let profiles = parse_kanshi_profiles(existing);
    let slug = profile_slug_for_heads(heads);

    let matched = profiles
        .iter()
        .find(|p| p.name.as_deref() == Some(slug.as_str()) || profile_matches_heads(p, heads));

    if let Some(p) = matched {
        let before = &existing[..p.start_byte];
        let after = &existing[p.end_byte..];
        let mut out = String::with_capacity(existing.len() + rendered.len());
        out.push_str(before);
        out.push_str(&rendered);
        out.push('\n');
        out.push_str(after);
        out
    } else if existing.trim().is_empty() {
        format!(
            "# Kanso OS — Persistent Display Profiles (managed by kanso-settings & kanshi)\n\n{rendered}\n"
        )
    } else {
        let trimmed = existing.trim_end_matches(['\r', '\n']);
        format!("{trimmed}\n\n{rendered}\n")
    }
}

pub fn persist_kanshi_profile(
    paths: &KansoPaths,
    heads: &[DisplayHead],
    dry_run: bool,
) -> io::Result<String> {
    let cfg_path = paths.kanshi_config();
    let existing = fs::read_to_string(&cfg_path).unwrap_or_default();
    let updated = upsert_kanshi_profile(&existing, heads);
    if dry_run {
        return Ok(format!("[DRY-RUN] Would update {}", cfg_path.display()));
    }
    write_atomic(&cfg_path, &updated)?;
    if paths.is_live_home() {
        reload_or_start_kanshi();
    }
    Ok(format!("[UPDATED] Saved profile to {}", cfg_path.display()))
}

pub fn reload_or_start_kanshi() {
    let reloaded = Command::new("kanshictl")
        .arg("reload")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !reloaded {
        let _ = Command::new("kanshi")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

// ── Live Wayland Operations ─────────────────────────────────────────────────

pub fn query_live_displays() -> Result<Vec<DisplayHead>, String> {
    let mut snap = KsWlrSnapshot {
        serial: 0,
        manager_version: 0,
        heads: std::ptr::null_mut(),
        head_count: 0,
    };
    let mut err_buf = [0 as c_char; 512];
    let rc = unsafe { ks_wlr_query_outputs(&mut snap, err_buf.as_mut_ptr(), err_buf.len()) };
    if rc != 0 {
        let msg = unsafe { cstr_to_string(err_buf.as_ptr()) };
        return Err(if msg.is_empty() {
            format!("Failed to query Wayland displays (code {rc})")
        } else {
            msg
        });
    }

    let mut heads = Vec::with_capacity(snap.head_count);
    unsafe {
        if !snap.heads.is_null() && snap.head_count > 0 {
            let slice = std::slice::from_raw_parts(snap.heads, snap.head_count);
            for raw in slice {
                let mut modes = Vec::with_capacity(raw.mode_count);
                if !raw.modes.is_null() && raw.mode_count > 0 {
                    let mslice = std::slice::from_raw_parts(raw.modes, raw.mode_count);
                    for m in mslice {
                        modes.push(DisplayMode {
                            width: m.width,
                            height: m.height,
                            refresh_mhz: m.refresh_mhz,
                            preferred: m.preferred != 0,
                        });
                    }
                }
                let (mode_width, mode_height, mode_refresh_mhz) = if raw.current_mode_index >= 0
                    && (raw.current_mode_index as usize) < modes.len()
                {
                    let m = modes[raw.current_mode_index as usize];
                    (m.width, m.height, m.refresh_mhz)
                } else if let Some(pref) = modes.iter().find(|m| m.preferred) {
                    (pref.width, pref.height, pref.refresh_mhz)
                } else if let Some(first) = modes.first() {
                    (first.width, first.height, first.refresh_mhz)
                } else {
                    (1920, 1080, 60_000)
                };

                heads.push(DisplayHead {
                    name: cstr_to_string(raw.name),
                    description: cstr_to_string(raw.description),
                    make: cstr_to_string(raw.make),
                    model: cstr_to_string(raw.model),
                    serial_number: cstr_to_string(raw.serial_number),
                    physical_width_mm: raw.physical_width_mm,
                    physical_height_mm: raw.physical_height_mm,
                    enabled: raw.enabled != 0,
                    x: raw.x,
                    y: raw.y,
                    mode_width,
                    mode_height,
                    mode_refresh_mhz,
                    transform: DisplayTransform::from_wl(raw.transform),
                    scale: if raw.scale > 0.0 {
                        raw.scale.clamp(DISPLAY_SCALE_MIN, DISPLAY_SCALE_MAX)
                    } else {
                        1.0
                    },
                    adaptive_sync: raw.adaptive_sync != 0,
                    adaptive_sync_supported: raw.adaptive_sync_supported != 0
                        || raw.adaptive_sync != 0,
                    modes,
                });
            }
        }
        ks_wlr_free_snapshot(&mut snap);
    }

    Ok(heads)
}

fn run_wlr_apply(heads: &[DisplayHead], test_only: bool) -> Result<(), String> {
    if heads.is_empty() {
        return Err("No connected displays to configure".to_string());
    }
    if !heads.iter().any(|h| h.enabled) {
        return Err("At least one display must remain enabled".to_string());
    }

    let c_names: Vec<CString> = heads
        .iter()
        .map(|h| {
            CString::new(h.name.as_str())
                .map_err(|_| format!("Display name '{}' contains NUL byte", h.name))
        })
        .collect::<Result<_, _>>()?;

    let raw_heads: Vec<KsWlrApplyHead> = heads
        .iter()
        .zip(c_names.iter())
        .map(|(h, cname)| KsWlrApplyHead {
            name: cname.as_ptr(),
            enabled: i32::from(h.enabled),
            width: h.mode_width,
            height: h.mode_height,
            refresh_mhz: h.mode_refresh_mhz,
            x: h.x,
            y: h.y,
            transform: h.transform.to_wl(),
            scale: h.scale.clamp(DISPLAY_SCALE_MIN, DISPLAY_SCALE_MAX),
            adaptive_sync: i32::from(h.adaptive_sync),
        })
        .collect();

    let mut err_buf = [0 as c_char; 512];
    let rc = unsafe {
        ks_wlr_apply_outputs(
            raw_heads.as_ptr(),
            raw_heads.len(),
            i32::from(test_only),
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };
    if rc != 0 {
        let msg = unsafe { cstr_to_string(err_buf.as_ptr()) };
        return Err(if msg.is_empty() {
            format!("Display configuration failed (code {rc})")
        } else {
            msg
        });
    }
    Ok(())
}

pub fn test_display_layout(heads: &[DisplayHead]) -> Result<(), String> {
    run_wlr_apply(heads, true)
}

pub fn apply_display_layout(heads: &[DisplayHead]) -> Result<(), String> {
    run_wlr_apply(heads, false)
}

/// Optional XWayland primary-output hint when `xrandr` is installed (ignored silently otherwise).
pub fn hint_xwayland_primary(output_name: &str) {
    let _ = Command::new("xrandr")
        .args(["--output", output_name, "--primary"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

// ── Automatic First-Boot / Unconfigured Monitor Scaling ─────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutoScaleOutcome {
    pub changed: bool,
    pub actions: Vec<String>,
}

/// Plans recommended EDID scales on a layout, repacking multi-monitor positions cleanly.
pub fn compute_auto_scaled_layout(heads: &[DisplayHead]) -> (Vec<DisplayHead>, bool) {
    let mut updated = heads.to_vec();
    let mut any_changed = false;
    for i in 0..updated.len() {
        if !updated[i].enabled {
            continue;
        }
        let rec = updated[i].recommended_scale();
        if (updated[i].scale - rec).abs() >= 0.01 {
            let prev = updated.clone();
            updated[i].scale = rec;
            repack_after_logical_resize(&prev, &mut updated, i);
            any_changed = true;
        }
    }
    (updated, any_changed)
}

/// Applies EDID-recommended display scaling if `auto_scale_new_displays` is enabled AND no
/// saved `kanshi` profile already exists for the currently connected monitor set.
pub fn run_auto_scale_if_needed(
    paths: &KansoPaths,
    dry_run: bool,
) -> Result<AutoScaleOutcome, String> {
    let prefs = load_display_preferences(paths);
    if !prefs.auto_scale_new_displays {
        return Ok(AutoScaleOutcome {
            changed: false,
            actions: vec!["Automatic display scaling is disabled in displays.ini.".to_string()],
        });
    }

    let live = query_live_displays()?;
    if live.is_empty() {
        return Ok(AutoScaleOutcome {
            changed: false,
            actions: vec!["No Wayland displays reported.".to_string()],
        });
    }

    let kanshi_text = fs::read_to_string(paths.kanshi_config()).unwrap_or_default();
    if has_matching_kanshi_profile(&kanshi_text, &live) {
        return Ok(AutoScaleOutcome {
            changed: false,
            actions: vec![
                "Saved kanshi profile already exists for the current displays; keeping user settings."
                    .to_string(),
            ],
        });
    }

    let (planned, any_changed) = compute_auto_scaled_layout(&live);
    if !any_changed {
        return Ok(AutoScaleOutcome {
            changed: false,
            actions: vec![
                "All connected displays are already at their recommended scale.".to_string(),
            ],
        });
    }

    let mut actions = Vec::new();
    for (before, after) in live.iter().zip(planned.iter()) {
        if (before.scale - after.scale).abs() >= 0.01 {
            actions.push(format!(
                "{} {}: {} -> {}",
                if dry_run { "[DRY-RUN]" } else { "[AUTO-SCALE]" },
                after.friendly_name(),
                format_scale_percent(before.scale),
                format_scale_percent(after.scale)
            ));
        }
    }

    if dry_run {
        if let Ok(msg) = persist_kanshi_profile(paths, &planned, true) {
            actions.push(msg);
        }
        return Ok(AutoScaleOutcome {
            changed: true,
            actions,
        });
    }

    test_display_layout(&planned)?;
    apply_display_layout(&planned)?;
    let save_msg = persist_kanshi_profile(paths, &planned, false)
        .map_err(|e| format!("Applied scale but failed to save kanshi profile: {e}"))?;
    actions.push(save_msg);

    Ok(AutoScaleOutcome {
        changed: true,
        actions,
    })
}

// ── Hardware Backlight & GPU Helpers ────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacklightInfo {
    pub device: String,
    pub percent: i32,
}

pub fn probe_backlight(paths: &KansoPaths) -> Option<BacklightInfo> {
    let dir = paths.sys_root.join("sys").join("class").join("backlight");
    let entries = fs::read_dir(&dir).ok()?;
    let mut best: Option<BacklightInfo> = None;
    for entry in entries.flatten() {
        let p = entry.path();
        let cur: f64 = fs::read_to_string(p.join("brightness"))
            .ok()
            .and_then(|s| s.trim().parse().ok())?;
        let max: f64 = fs::read_to_string(p.join("max_brightness"))
            .ok()
            .and_then(|s| s.trim().parse().ok())?;
        if max <= 0.0 {
            continue;
        }
        let pct = ((cur / max) * 100.0).round().clamp(1.0, 100.0) as i32;
        let name = entry.file_name().to_string_lossy().into_owned();
        best = Some(BacklightInfo {
            device: name,
            percent: pct,
        });
        break;
    }
    best
}

pub fn set_backlight_percent(device: &str, percent: i32) -> io::Result<()> {
    let clamped = percent.clamp(5, 100);
    let status = Command::new("brightnessctl")
        .args(["-d", device, "set", &format!("{clamped}%")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "brightnessctl exited with {status}"
        )))
    }
}

pub fn probe_gpu_summary() -> Vec<String> {
    let Ok(out) = Command::new("sh")
        .args(["-c", "lspci | grep -E 'VGA|3D|Display' | sed 's/^[^ ]* //'"])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

// ── Unit Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[allow(clippy::too_many_arguments)]
    fn make_head(
        name: &str,
        make: &str,
        model: &str,
        serial: &str,
        phys_w_mm: i32,
        phys_h_mm: i32,
        w: i32,
        h: i32,
        refresh_mhz: i32,
    ) -> DisplayHead {
        DisplayHead {
            name: name.to_string(),
            description: format!("{make} {model} ({name})"),
            make: make.to_string(),
            model: model.to_string(),
            serial_number: serial.to_string(),
            physical_width_mm: phys_w_mm,
            physical_height_mm: phys_h_mm,
            enabled: true,
            x: 0,
            y: 0,
            mode_width: w,
            mode_height: h,
            mode_refresh_mhz: refresh_mhz,
            transform: DisplayTransform::Normal,
            scale: 1.0,
            adaptive_sync: false,
            adaptive_sync_supported: false,
            modes: vec![
                DisplayMode {
                    width: w,
                    height: h,
                    refresh_mhz,
                    preferred: true,
                },
                DisplayMode {
                    width: w,
                    height: h,
                    refresh_mhz: 60_000,
                    preferred: false,
                },
                DisplayMode {
                    width: 1920,
                    height: 1080,
                    refresh_mhz: 60_000,
                    preferred: false,
                },
            ],
        }
    }

    #[test]
    fn edid_recommended_scale_matches_real_world_panels() {
        // 24" 1080p desktop (~92 PPI) -> 100%
        let mon_24_fhd = make_head(
            "HDMI-A-1", "Dell", "P2419H", "S1", 527, 296, 1920, 1080, 60_000,
        );
        assert!((mon_24_fhd.recommended_scale() - 1.00).abs() < 1e-6);

        // 27" 1440p desktop (~109 PPI) -> 100%
        let mon_27_qhd = make_head("DP-1", "LG", "27GL850", "S2", 597, 336, 2560, 1440, 144_000);
        assert!((mon_27_qhd.recommended_scale() - 1.00).abs() < 1e-6);

        // 27" 4K desktop (~163 PPI) -> 150%
        let mon_27_4k = make_head(
            "DP-2", "Dell", "U2723QE", "S3", 597, 336, 3840, 2160, 60_000,
        );
        assert!((mon_27_4k.recommended_scale() - 1.50).abs() < 1e-6);

        // 27" 5K desktop (~218 PPI) -> 200%
        let mon_27_5k = make_head(
            "DP-3",
            "Apple",
            "StudioDisplay",
            "S4",
            597,
            336,
            5120,
            2880,
            60_000,
        );
        assert!((mon_27_5k.recommended_scale() - 2.00).abs() < 1e-6);

        // 14" 2.8K laptop (~242 PPI) -> 200%
        let lap_14_2k8 = make_head(
            "eDP-1", "Lenovo", "Panel", "S5", 302, 189, 2880, 1800, 120_000,
        );
        assert!(lap_14_2k8.is_internal());
        assert!((lap_14_2k8.recommended_scale() - 2.00).abs() < 1e-6);

        // 15.6" 4K laptop (~282 PPI) -> 250%
        let lap_15_4k = make_head("eDP-1", "Dell", "XPS", "S6", 345, 194, 3840, 2160, 60_000);
        assert!((lap_15_4k.recommended_scale() - 2.50).abs() < 1e-6);

        // Missing/VM EDID (0x0 mm) -> safe 100% fallback
        let vm_mon = make_head("Virtual-1", "", "", "", 0, 0, 1920, 1080, 60_000);
        assert!((vm_mon.recommended_scale() - 1.00).abs() < 1e-6);
    }

    #[test]
    fn logical_size_accounts_for_scale_and_rotation() {
        let mut h = make_head(
            "DP-1", "Dell", "U2723QE", "S1", 597, 336, 3840, 2160, 60_000,
        );
        h.scale = 1.5;
        assert_eq!(h.logical_size(), (2560, 1440));
        h.transform = DisplayTransform::Rotate90;
        assert_eq!(h.logical_size(), (1440, 2560));
    }

    #[test]
    fn resolution_deduplication_and_refresh_rate_selection() {
        let mut h = make_head("DP-1", "LG", "27GL850", "S1", 597, 336, 2560, 1440, 144_000);
        h.modes.push(DisplayMode {
            width: 2560,
            height: 1440,
            refresh_mhz: 120_000,
            preferred: false,
        });
        assert_eq!(h.unique_resolutions(), vec![(2560, 1440), (1920, 1080)]);
        assert_eq!(
            h.refresh_rates_for(2560, 1440),
            vec![144_000, 120_000, 60_000]
        );

        h.set_resolution(1920, 1080);
        assert_eq!(
            (h.mode_width, h.mode_height, h.mode_refresh_mhz),
            (1920, 1080, 60_000)
        );
        assert_eq!(format_aspect_ratio(2560, 1440), "16:9");
        assert_eq!(format_aspect_ratio(2880, 1800), "16:10");
        assert_eq!(format_aspect_ratio(3440, 1440), "21:9");
    }

    #[test]
    fn magnetic_snap_prevents_overlap_and_aligns_edges() {
        let a = make_head("DP-1", "Dell", "A", "1", 597, 336, 1920, 1080, 60_000);
        let mut b = make_head("DP-2", "Dell", "B", "2", 597, 336, 1920, 1080, 60_000);
        b.x = 1920;

        let heads = vec![a, b];
        // Drag B near right edge of A with slight misalignment -> snaps flush to (1920, 0)
        let (sx, sy, guides) = snap_drag_position(&heads, 1, 1934, 18, 48);
        assert_eq!((sx, sy), (1920, 0));
        assert!(!guides.is_empty());

        // Drag B right on top of A -> pushed cleanly out of overlap
        let (ox, oy, _) = snap_drag_position(&heads, 1, 1500, 50, 48);
        assert!(!rects_overlap((ox, oy, 1920, 1080), (0, 0, 1920, 1080)));
    }

    #[test]
    fn repack_keeps_adjacent_monitors_touching_when_scale_changes() {
        let a = make_head("DP-1", "Dell", "4K", "1", 597, 336, 3840, 2160, 60_000);
        let mut b = make_head("DP-2", "Dell", "FHD", "2", 527, 296, 1920, 1080, 60_000);
        b.x = 3840;
        let orig = vec![a, b];

        let (scaled, changed) = compute_auto_scaled_layout(&orig);
        assert!(changed);
        assert!((scaled[0].scale - 1.5).abs() < 1e-6);
        assert!((scaled[1].scale - 1.0).abs() < 1e-6);
        assert_eq!(scaled[0].x, 0);
        // Logical width of DP-1 shrank from 3840 -> 2560, so DP-2 slides cleanly to 2560!
        assert_eq!(scaled[1].x, 2560);
    }

    #[test]
    fn cannot_disable_last_enabled_display() {
        let mut a = make_head("DP-1", "Dell", "A", "1", 597, 336, 1920, 1080, 60_000);
        let mut b = make_head("DP-2", "Dell", "B", "2", 597, 336, 1920, 1080, 60_000);
        b.x = 1920;
        let heads = vec![a.clone(), b.clone()];
        assert!(can_disable_display(&heads, 0));
        assert!(can_disable_display(&heads, 1));

        b.enabled = false;
        let one_active = vec![a.clone(), b];
        assert!(!can_disable_display(&one_active, 0));

        a.enabled = true;
        assert!(!can_disable_display(&[a], 0));
    }

    #[test]
    fn kanshi_profile_upsert_preserves_other_profiles_and_handles_duplicate_models() {
        let existing = r#"# User custom comment
include /etc/kanshi/config.d/*

profile "office-dock" {
    output "Lenovo Panel 111" enable mode 2880x1800@120.000Hz position 0,0 scale 2.00
    output "LG 27GL850 222" enable mode 2560x1440@144.000Hz position 1440,0 scale 1.00
}
"#;
        let mut home_mon = make_head(
            "DP-1",
            "Dell Inc.",
            "U2723QE",
            "ABC123",
            597,
            336,
            3840,
            2160,
            60_000,
        );
        home_mon.scale = 1.5;
        home_mon.adaptive_sync = true;

        let updated = upsert_kanshi_profile(existing, &[home_mon.clone()]);
        assert!(updated.contains("# User custom comment"));
        assert!(updated.contains("include /etc/kanshi/config.d/*"));
        assert!(updated.contains("profile \"office-dock\""));
        assert!(updated.contains("output \"Dell Inc. U2723QE ABC123\" enable mode 3840x2160@60.000Hz position 0,0 scale 1.50 transform normal adaptive_sync on"));
        assert_eq!(count_kanshi_profiles(&updated), 2);
        assert!(has_matching_kanshi_profile(&updated, &[home_mon.clone()]));

        // Re-upserting with updated scale replaces the matching profile in-place (still 2 profiles).
        home_mon.scale = 2.0;
        let updated2 = upsert_kanshi_profile(&updated, &[home_mon]);
        assert_eq!(count_kanshi_profiles(&updated2), 2);
        assert!(updated2.contains("scale 2.00"));
        assert!(!updated2.contains("scale 1.50"));

        // Duplicate identical monitors lacking serial numbers fall back to connector names.
        let m1 = make_head("DP-1", "Dell", "P2419H", "", 527, 296, 1920, 1080, 60_000);
        let m2 = make_head("DP-2", "Dell", "P2419H", "", 527, 296, 1920, 1080, 60_000);
        assert_eq!(resolve_kanshi_criteria(&[m1, m2]), vec!["DP-1", "DP-2"]);
    }

    #[test]
    fn display_preferences_roundtrip_and_backlight_probe() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        assert!(load_display_preferences(&paths).auto_scale_new_displays);

        let prefs = DisplayPreferences {
            auto_scale_new_displays: false,
            primary_output: Some("DP-1".to_string()),
        };
        save_display_preferences(&paths, &prefs).unwrap();
        assert_eq!(load_display_preferences(&paths), prefs);

        // Simulated sysfs backlight
        let bl_dir = tmp.path().join("sys/class/backlight/intel_backlight");
        fs::create_dir_all(&bl_dir).unwrap();
        fs::write(bl_dir.join("brightness"), "300\n").unwrap();
        fs::write(bl_dir.join("max_brightness"), "400\n").unwrap();
        let info = probe_backlight(&paths).unwrap();
        assert_eq!(info.device, "intel_backlight");
        assert_eq!(info.percent, 75);
    }

    #[test]
    fn app_scale_parse_format_and_wayfire_ini_roundtrip() {
        let parsed = parse_app_scales(
            "Unity-6000.7.0f1=1.25; LDtk Fork = 85%; Unity-*=150%; ignored=1.0; bad; zero=0",
        );
        assert_eq!(
            parsed,
            vec![
                AppScaleOverride {
                    app_id: "Unity-6000.7.0f1".to_string(),
                    scale: 1.25,
                },
                AppScaleOverride {
                    app_id: "LDtk Fork".to_string(),
                    scale: 0.85,
                },
                AppScaleOverride {
                    app_id: "Unity-*".to_string(),
                    scale: 1.50,
                },
            ]
        );
        assert_eq!(
            format_app_scales(&parsed),
            "Unity-6000.7.0f1=1.25; LDtk Fork=0.85; Unity-*=1.50"
        );
        assert_eq!(describe_app_scale(&parsed[0]), "Larger (+25%)");
        assert_eq!(describe_app_scale(&parsed[1]), "Smaller (-15%)");
        assert_eq!(
            describe_app_scale(&parsed[2]),
            "Larger (+50%) · Wildcard pattern"
        );

        let mut list = parsed.clone();
        assert!(upsert_app_scale(&mut list, "unity-6000.7.0f1", 1.35).unwrap());
        assert_eq!(list[0].scale, 1.35);
        // Setting to 100% removes the override cleanly.
        assert!(upsert_app_scale(&mut list, "LDtk Fork", 1.0).unwrap());
        assert_eq!(list.len(), 2);
        assert!(upsert_app_scale(&mut list, "bad;id", 1.25).is_err());

        // Round-trip through wayfire.ini preserving comments and unrelated keys.
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.wayfire_ini().parent().unwrap()).unwrap();
        fs::write(
            paths.wayfire_ini(),
            "# Keep this comment\n[core]\nvwidth = 2\n\n[blur]\nmethod = kawase\n",
        )
        .unwrap();

        save_app_scales(&paths, &list).unwrap();
        let ini_after = fs::read_to_string(paths.wayfire_ini()).unwrap();
        assert!(ini_after.contains("# Keep this comment"));
        assert!(ini_after.contains("vwidth = 2"));
        assert!(ini_after.contains("method = kawase"));
        assert_eq!(load_app_scales(&paths), list);

        // Removing all overrides clears app_scales cleanly.
        save_app_scales(&paths, &[]).unwrap();
        assert!(load_app_scales(&paths).is_empty());
    }
}
