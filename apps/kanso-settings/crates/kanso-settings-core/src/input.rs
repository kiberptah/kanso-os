use crate::fs_util::write_or_plan;
use crate::ini::{get_key, update_sections};
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

pub const DEFAULT_MOUSE_DPI: f64 = 1000.0;
pub const MIN_MOUSE_DPI: f64 = 50.0;
pub const MAX_MOUSE_DPI: f64 = 100_000.0;

pub const WIN_EPP_REF_RATE_HZ: f64 = 150.0;
pub const WIN_EPP_REF_SCREEN_DPI: f64 = 96.0;
pub const WIN_EPP_INPUT_DIVISOR: f64 = 3.5;
pub const WIN_EPP_X_TO_1000DPI_UMS: f64 = (WIN_EPP_INPUT_DIVISOR * WIN_EPP_REF_RATE_HZ) / 1000.0;
pub const WIN_EPP_Y_TO_PX_MS: f64 = WIN_EPP_REF_SCREEN_DPI / 1000.0;

pub const CUSTOM_ACCEL_NPOINTS: usize = 64;
pub const LINEAR_RAMP_STEP_1000DPI: f64 = 0.04;
pub const PROGRESSIVE_STEP_1000DPI: f64 = 0.065;

/// Mouse pointer acceleration curves backed by libinput (v1.23+):
/// built-in `FLAT` / `ADAPTIVE` profiles and resampled `CUSTOM` curves for `LinearRamp` and `Progressive`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MouseAccelCurve {
    Flat,
    Adaptive,
    LinearRamp,
    Progressive,
}

impl MouseAccelCurve {
    pub const ALL: [Self; 4] = [
        Self::Flat,
        Self::Adaptive,
        Self::LinearRamp,
        Self::Progressive,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::Adaptive => "adaptive",
            Self::LinearRamp => "linear-ramp",
            Self::Progressive => "progressive",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::Adaptive => "Adaptive",
            Self::LinearRamp => "Linear Ramp",
            Self::Progressive => "Progressive",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Flat => "No acceleration (1:1)",
            Self::Adaptive => "Balanced default",
            Self::LinearRamp => "Gradual, predictable increase (Windows-style)",
            Self::Progressive => "Slow precision, fast flicks (macOS-style)",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "flat" | "none" => Some(Self::Flat),
            "adaptive" | "default" => Some(Self::Adaptive),
            "linear-ramp" | "linear_ramp" | "linear" => Some(Self::LinearRamp),
            "progressive" => Some(Self::Progressive),
            _ => None,
        }
    }
}

/// Touchpad pointer acceleration profiles supported by libinput.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccelProfile {
    Default,
    Adaptive,
    Flat,
    None,
}

impl AccelProfile {
    pub const ALL: [Self; 4] = [Self::Default, Self::Adaptive, Self::Flat, Self::None];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Adaptive => "adaptive",
            Self::Flat => "flat",
            Self::None => "none",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default (Device)",
            Self::Adaptive => "Adaptive (Accelerated)",
            Self::Flat => "Flat (Raw / No Accel)",
            Self::None => "None",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "default" => Some(Self::Default),
            "adaptive" => Some(Self::Adaptive),
            "flat" => Some(Self::Flat),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    pub fn index(self) -> u32 {
        match self {
            Self::Default => 0,
            Self::Adaptive => 1,
            Self::Flat => 2,
            Self::None => 3,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => Self::Adaptive,
            2 => Self::Flat,
            3 => Self::None,
            _ => Self::Default,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProgressiveParams {
    pub a: f64,
    pub b: f64,
    pub p: f64,
    pub c_max: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CustomAccelCurveData {
    pub step: f64,
    pub points: [f64; CUSTOM_ACCEL_NPOINTS],
}

/// Parses a udev `MOUSE_DPI` property string (see systemd `70-mouse.hwdb`) into a DPI value.
/// Prefers the `*`-marked default resolution when present, falling back to the first valid
/// resolution or `DEFAULT_MOUSE_DPI` (`1000.0`).
pub fn parse_mouse_dpi_property(prop: Option<&str>) -> f64 {
    let Some(raw) = prop else {
        return DEFAULT_MOUSE_DPI;
    };

    let parse_token = |token: &str| -> Option<(bool, f64)> {
        if token.is_empty() {
            return None;
        }
        let (is_default, rest) = match token.strip_prefix('*') {
            Some(stripped) => (true, stripped),
            None => (false, token),
        };
        if rest.is_empty() {
            return None;
        }
        let (dpi_part, freq_opt) = match rest.split_once('@') {
            Some((d, f)) => (d, Some(f)),
            None => (rest, None),
        };
        if dpi_part.is_empty() || !dpi_part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if let Some(freq_part) = freq_opt {
            if freq_part.is_empty() || !freq_part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
        }
        let dpi: f64 = dpi_part.parse().ok()?;
        if !dpi.is_finite() || !(MIN_MOUSE_DPI..=MAX_MOUSE_DPI).contains(&dpi) {
            return None;
        }
        Some((is_default, dpi))
    };

    let mut first_valid: Option<f64> = None;
    for token in raw.split_whitespace() {
        if let Some((is_default, dpi)) = parse_token(token) {
            if is_default {
                return dpi;
            }
            if first_valid.is_none() {
                first_valid = Some(dpi);
            }
        }
    }

    first_valid.unwrap_or(DEFAULT_MOUSE_DPI)
}

/// Maps the `[-1.0, 1.0]` pointer speed slider to the Linear Ramp flat multiplier `s ∈ [0.1, 2.0]`.
pub fn linear_ramp_speed_multiplier(speed: f64) -> f64 {
    let clamped = speed.clamp(-1.0, 1.0);
    let s = if clamped >= 0.0 {
        1.0 + clamped
    } else {
        1.0 + 0.9 * clamped
    };
    s.clamp(0.1, 2.0)
}

/// Piecewise linear interpolation through `(0, 0), (0.43, 1.07), (1.25, 4.14), (3.86, 18.98), (40.0, 443.75)`.
pub fn eval_linear_ramp_win_curve(x_win: f64) -> f64 {
    if x_win <= 0.0 {
        return 0.0;
    }

    const KNOTS: [(f64, f64); 5] = [
        (0.0, 0.0),
        (0.43, 1.07),
        (1.25, 4.14),
        (3.86, 18.98),
        (40.0, 443.75),
    ];

    for i in 1..KNOTS.len() {
        let (x0, y0) = KNOTS[i - 1];
        let (x1, y1) = KNOTS[i];
        if x_win <= x1 || i + 1 == KNOTS.len() {
            let t = (x_win - x0) / (x1 - x0);
            return y0 + t * (y1 - y0);
        }
    }

    0.0
}

/// Evaluates Linear Ramp output velocity (px/ms) for a 1000-DPI normalized input speed (u/ms),
/// normalized against the 150 Hz / 96 DPI reference and scaled by `s ∈ [0.1, 2.0]`.
pub fn eval_linear_ramp_normalized(v_norm_1000dpi: f64, speed: f64) -> f64 {
    if v_norm_1000dpi <= 0.0 {
        return 0.0;
    }
    let x_win = v_norm_1000dpi / WIN_EPP_X_TO_1000DPI_UMS;
    let y_win = eval_linear_ramp_win_curve(x_win);
    y_win * WIN_EPP_Y_TO_PX_MS * linear_ramp_speed_multiplier(speed)
}

/// Interpolates Progressive (macOS-style) S-curve parameter sets across low (`-1.0`),
/// mid (`0.0`), and high (`+1.0`) speed slider positions rather than linear scaling.
pub fn progressive_params_for_speed(speed: f64) -> ProgressiveParams {
    const LOW: ProgressiveParams = ProgressiveParams {
        a: 0.25,
        b: 0.14,
        p: 1.75,
        c_max: 1.60,
    };
    const MID: ProgressiveParams = ProgressiveParams {
        a: 0.50,
        b: 0.35,
        p: 1.80,
        c_max: 3.20,
    };
    const HIGH: ProgressiveParams = ProgressiveParams {
        a: 0.85,
        b: 0.70,
        p: 1.85,
        c_max: 5.20,
    };

    let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
    let s = speed.clamp(-1.0, 1.0);
    if s < 0.0 {
        let t = s + 1.0;
        ProgressiveParams {
            a: lerp(LOW.a, MID.a, t),
            b: lerp(LOW.b, MID.b, t),
            p: lerp(LOW.p, MID.p, t),
            c_max: lerp(LOW.c_max, MID.c_max, t),
        }
    } else {
        ProgressiveParams {
            a: lerp(MID.a, HIGH.a, s),
            b: lerp(MID.b, HIGH.b, s),
            p: lerp(MID.p, HIGH.p, s),
            c_max: lerp(MID.c_max, HIGH.c_max, s),
        }
    }
}

/// Evaluates Progressive (macOS-style) output velocity (px/ms) for a 1000-DPI normalized
/// input speed (u/ms): `v_out = v_in * min(c_max, a + b * v_in^p)`.
pub fn eval_progressive_normalized(v_norm_1000dpi: f64, speed: f64) -> f64 {
    if v_norm_1000dpi <= 0.0 {
        return 0.0;
    }
    let params = progressive_params_for_speed(speed);
    let gain = params
        .c_max
        .min(params.a + params.b * v_norm_1000dpi.powf(params.p));
    v_norm_1000dpi * gain
}

/// Evaluates libinput's Flat profile (`v_out = v_in * max(0.005, 1 + speed)`).
pub fn eval_flat_normalized(v_norm_1000dpi: f64, speed: f64) -> f64 {
    if v_norm_1000dpi <= 0.0 {
        return 0.0;
    }
    let factor = (1.0 + speed.clamp(-1.0, 1.0)).max(0.005);
    v_norm_1000dpi * factor
}

/// Evaluates libinput's native Adaptive two-slope threshold curve (`filter-mouse.c`)
/// in 1000-DPI normalized units/ms.
pub fn eval_adaptive_normalized(v_norm_1000dpi: f64, speed: f64) -> f64 {
    if v_norm_1000dpi <= 0.0 {
        return 0.0;
    }
    let s = speed.clamp(-1.0, 1.0);
    let threshold = (0.4 - 0.25 * s).max(0.2);
    let max_accel = 2.0 + 1.5 * s;
    let incline = 1.1 + 0.75 * s;

    let raw_factor = if v_norm_1000dpi < 0.07 {
        10.0 * v_norm_1000dpi + 0.3
    } else if v_norm_1000dpi < threshold {
        1.0
    } else {
        incline * (v_norm_1000dpi - threshold) + 1.0
    };
    let factor = raw_factor.min(max_accel);
    v_norm_1000dpi * factor
}

/// Evaluates any `MouseAccelCurve` at 1000-DPI normalized input velocity (u/ms).
pub fn eval_mouse_curve(curve: MouseAccelCurve, v_norm_1000dpi: f64, speed: f64) -> f64 {
    match curve {
        MouseAccelCurve::Flat => eval_flat_normalized(v_norm_1000dpi, speed),
        MouseAccelCurve::Adaptive => eval_adaptive_normalized(v_norm_1000dpi, speed),
        MouseAccelCurve::LinearRamp => eval_linear_ramp_normalized(v_norm_1000dpi, speed),
        MouseAccelCurve::Progressive => eval_progressive_normalized(v_norm_1000dpi, speed),
    }
}

/// Evaluates the active pointer acceleration modifier (effective gain `v_out / v_in`)
/// for a 1000-DPI normalized input speed (u/ms).
pub fn eval_mouse_curve_gain(curve: MouseAccelCurve, v_norm_1000dpi: f64, speed: f64) -> f64 {
    let v = v_norm_1000dpi.max(0.0);
    match curve {
        MouseAccelCurve::Flat => (1.0 + speed.clamp(-1.0, 1.0)).max(0.005),
        MouseAccelCurve::Adaptive => {
            let s = speed.clamp(-1.0, 1.0);
            let threshold = (0.4 - 0.25 * s).max(0.2);
            let max_accel = 2.0 + 1.5 * s;
            let incline = 1.1 + 0.75 * s;
            let raw_factor = if v < 0.07 {
                10.0 * v + 0.3
            } else if v < threshold {
                1.0
            } else {
                incline * (v - threshold) + 1.0
            };
            raw_factor.min(max_accel)
        }
        MouseAccelCurve::LinearRamp => {
            if v > 1e-9 {
                eval_linear_ramp_normalized(v, speed) / v
            } else {
                // Exact initial segment slope from (0, 0) to (0.43, 1.07)
                (1.07 / 0.43)
                    * (WIN_EPP_Y_TO_PX_MS / WIN_EPP_X_TO_1000DPI_UMS)
                    * linear_ramp_speed_multiplier(speed)
            }
        }
        MouseAccelCurve::Progressive => {
            let params = progressive_params_for_speed(speed);
            params.c_max.min(params.a + params.b * v.powf(params.p))
        }
    }
}

/// Inverts `eval_mouse_curve(curve, v_in, speed) = v_out_px_ms` to recover the normalized
/// 1000-DPI input speed (`v_in`, u/ms) corresponding to an observed cursor velocity (`v_out`, px/ms).
pub fn invert_mouse_curve(curve: MouseAccelCurve, v_out_px_ms: f64, speed: f64) -> f64 {
    if !v_out_px_ms.is_finite() || v_out_px_ms <= 0.0 {
        return 0.0;
    }

    if curve == MouseAccelCurve::Flat {
        let factor = (1.0 + speed.clamp(-1.0, 1.0)).max(0.005);
        return v_out_px_ms / factor;
    }

    let mut lo = 0.0_f64;
    let mut hi = v_out_px_ms.max(1.0);
    while eval_mouse_curve(curve, hi, speed) < v_out_px_ms && hi < 1e6 {
        hi *= 2.0;
    }

    for _ in 0..42 {
        let mid = 0.5 * (lo + hi);
        if eval_mouse_curve(curve, mid, speed) < v_out_px_ms {
            lo = mid;
        } else {
            hi = mid;
        }
    }

    0.5 * (lo + hi)
}

/// Live mouse velocity & acceleration modifier snapshot rendered as the dynamic vertical
/// indicator on the 2D curve preview plot.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LivePointerReadout {
    /// Smoothed normalized 1000-DPI input speed (u/ms).
    pub v_in: f64,
    /// Corresponding output speed on the active curve (px/ms).
    pub v_out: f64,
    /// Active acceleration modifier (`v_out / v_in`, e.g. `1.10`, `1.85`, `3.20`).
    pub modifier: f64,
    /// Smooth visual opacity in `0.0..=1.0` (`0.0` when idle, `1.0` while moving).
    pub visibility: f64,
}

/// Frame-rate-independent asymmetric velocity tracker (fast attack, smooth release)
/// converting live cursor motion samples into `LivePointerReadout`.
#[derive(Debug, Clone)]
pub struct PointerVelocityTracker {
    last_pos: Option<(f64, f64)>,
    last_sample_ms: Option<f64>,
    smoothed_v_in: f64,
}

impl Default for PointerVelocityTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl PointerVelocityTracker {
    pub fn new() -> Self {
        Self {
            last_pos: None,
            last_sample_ms: None,
            smoothed_v_in: 0.0,
        }
    }

    /// Resets historical position & velocity state (e.g. when the Input page is unmapped).
    pub fn reset(&mut self) {
        self.last_pos = None;
        self.last_sample_ms = None;
        self.smoothed_v_in = 0.0;
    }

    pub fn is_idle(&self) -> bool {
        self.smoothed_v_in <= 0.0
    }

    /// Feeds a new cursor position sample `(x, y)` in logical pixels at monotonic timestamp `now_ms`.
    pub fn update_sample(
        &mut self,
        pos: Option<(f64, f64)>,
        now_ms: f64,
        curve: MouseAccelCurve,
        speed: f64,
    ) -> LivePointerReadout {
        let dt_ms = match self.last_sample_ms {
            Some(prev) if now_ms > prev => now_ms - prev,
            _ => 16.0,
        };

        let raw_v_in = match (self.last_pos, pos) {
            (Some((lx, ly)), Some((x, y))) if (0.5..=150.0).contains(&dt_ms) => {
                let dist = (x - lx).hypot(y - ly);
                if dist > 1e-4 {
                    let raw_v_out = (dist / dt_ms).min(60.0);
                    invert_mouse_curve(curve, raw_v_out, speed)
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };

        if let Some(p) = pos {
            self.last_pos = Some(p);
        }
        self.last_sample_ms = Some(now_ms);

        // Fast attack (~24ms) so flicks respond immediately; gentle release (~120ms) so the
        // user can read the applied modifier as the indicator glides back to rest.
        let tau_ms = if raw_v_in > self.smoothed_v_in {
            24.0
        } else {
            120.0
        };
        let alpha = 1.0 - (-dt_ms.clamp(1.0, 100.0) / tau_ms).exp();
        self.smoothed_v_in += alpha * (raw_v_in - self.smoothed_v_in);

        if raw_v_in <= 0.0 && self.smoothed_v_in < 0.012 {
            self.smoothed_v_in = 0.0;
        }

        let v_in = self.smoothed_v_in;
        let v_out = eval_mouse_curve(curve, v_in, speed);
        let modifier = eval_mouse_curve_gain(curve, v_in, speed);
        let visibility = (v_in / 0.06).clamp(0.0, 1.0);

        LivePointerReadout {
            v_in,
            v_out,
            modifier,
            visibility,
        }
    }
}

/// Lightweight persistent Wayfire IPC client polling global logical cursor coordinates
/// via `window-rules/get_cursor_position` (~16 us/call) so the acceleration curve graph
/// reacts smoothly even when moving the mouse outside the Settings window.
pub struct WayfireCursorProbe {
    stream: Option<UnixStream>,
    last_connect_attempt: Option<Instant>,
}

impl Default for WayfireCursorProbe {
    fn default() -> Self {
        Self::new()
    }
}

impl WayfireCursorProbe {
    const CURSOR_REQ_JSON: &'static [u8] = br#"{"method":"window-rules/get_cursor_position"}"#;

    pub fn new() -> Self {
        Self {
            stream: None,
            last_connect_attempt: None,
        }
    }

    pub fn disconnect(&mut self) {
        self.stream = None;
    }

    fn discover_socket() -> Option<PathBuf> {
        if let Some(sock) = env::var_os("WAYFIRE_SOCKET") {
            let p = PathBuf::from(sock);
            if p.exists() {
                return Some(p);
            }
        }
        let runtime_dir = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
        let wl_display = env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-1".to_string());
        let candidate = runtime_dir.join(format!("wayfire-{wl_display}-.socket"));
        if candidate.exists() {
            return Some(candidate);
        }
        if let Ok(entries) = fs::read_dir(&runtime_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let s = name.to_string_lossy();
                if s.starts_with("wayfire-") && s.ends_with(".socket") {
                    return Some(entry.path());
                }
            }
        }
        None
    }

    fn ensure_connected(&mut self) -> Option<&mut UnixStream> {
        if self.stream.is_none() {
            let now = Instant::now();
            if let Some(last) = self.last_connect_attempt {
                if now.duration_since(last) < Duration::from_secs(1) {
                    return None;
                }
            }
            self.last_connect_attempt = Some(now);
            let sock = Self::discover_socket()?;
            let stream = UnixStream::connect(&sock).ok()?;
            let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(50)));
            self.stream = Some(stream);
        }
        self.stream.as_mut()
    }

    pub fn poll_position(&mut self) -> Option<(f64, f64)> {
        let stream = self.ensure_connected()?;
        let len_bytes = (Self::CURSOR_REQ_JSON.len() as u32).to_le_bytes();
        if stream.write_all(&len_bytes).is_err() || stream.write_all(Self::CURSOR_REQ_JSON).is_err()
        {
            self.stream = None;
            return None;
        }

        let mut hdr = [0u8; 4];
        if stream.read_exact(&mut hdr).is_err() {
            self.stream = None;
            return None;
        }
        let resp_len = u32::from_le_bytes(hdr) as usize;
        if resp_len == 0 || resp_len > 64 * 1024 {
            self.stream = None;
            return None;
        }
        let mut buf = vec![0u8; resp_len];
        if stream.read_exact(&mut buf).is_err() {
            self.stream = None;
            return None;
        }

        let val: Value = serde_json::from_slice(&buf).ok()?;
        let pos = val.get("pos")?;
        let x = pos.get("x")?.as_f64()?;
        let y = pos.get("y")?.as_f64()?;
        if x.is_finite() && y.is_finite() {
            Some((x, y))
        } else {
            None
        }
    }
}

/// Uniformly resamples a custom curve (`LinearRamp` or `Progressive`) into libinput's
/// `(step, points[64])` format scaled to `device_dpi`. Returns `None` for built-in profiles.
pub fn build_custom_accel_curve(
    curve: MouseAccelCurve,
    speed: f64,
    device_dpi: f64,
) -> Option<CustomAccelCurveData> {
    let step_1000 = match curve {
        MouseAccelCurve::LinearRamp => LINEAR_RAMP_STEP_1000DPI,
        MouseAccelCurve::Progressive => PROGRESSIVE_STEP_1000DPI,
        MouseAccelCurve::Flat | MouseAccelCurve::Adaptive => return None,
    };

    let dpi = if device_dpi.is_finite() && (MIN_MOUSE_DPI..=MAX_MOUSE_DPI).contains(&device_dpi) {
        device_dpi
    } else {
        DEFAULT_MOUSE_DPI
    };

    let step = step_1000 * (dpi / DEFAULT_MOUSE_DPI);
    let mut points = [0.0f64; CUSTOM_ACCEL_NPOINTS];
    for (i, slot) in points.iter_mut().enumerate() {
        let v_norm = (i as f64) * step_1000;
        *slot = eval_mouse_curve(curve, v_norm, speed).clamp(0.0, 10_000.0);
    }

    Some(CustomAccelCurveData { step, points })
}

/// Samples `(input_speed, output_speed)` pairs uniformly across `[0, v_in_max]` for UI preview plots.
pub fn sample_mouse_curve_for_plot(
    curve: MouseAccelCurve,
    speed: f64,
    v_in_max: f64,
    samples: usize,
) -> Vec<(f64, f64)> {
    let count = samples.max(2);
    let max_x = v_in_max.max(0.1);
    (0..count)
        .map(|i| {
            let v_in = max_x * (i as f64) / ((count - 1) as f64);
            let v_out = eval_mouse_curve(curve, v_in, speed);
            (v_in, v_out)
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputConfig {
    // Mouse (Wayfire [input] libinput options)
    pub mouse_cursor_speed: f64,
    pub mouse_accel_profile: MouseAccelCurve,
    pub mouse_scroll_speed: f64,
    pub mouse_natural_scroll: bool,
    pub left_handed_mode: bool,
    pub middle_emulation: bool,
    pub primary_selection: bool,
    pub middle_click_autoscroll: bool,
    pub cursor_size: i32,

    // Touchpad
    pub touchpad_cursor_speed: f64,
    pub touchpad_accel_profile: AccelProfile,
    pub touchpad_scroll_speed: f64,
    pub tap_to_click: bool,
    pub natural_scroll: bool,
    pub tap_and_drag: bool,
    pub disable_touchpad_while_typing: bool,

    // Keyboard
    pub xkb_layout: String,
    pub xkb_variant: String,
    pub kb_repeat_delay: i32,
    pub kb_repeat_rate: i32,
    pub kb_numlock_default_state: bool,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            mouse_cursor_speed: 0.10,
            mouse_accel_profile: MouseAccelCurve::Flat,
            mouse_scroll_speed: 1.0,
            mouse_natural_scroll: false,
            left_handed_mode: false,
            middle_emulation: false,
            primary_selection: false,
            middle_click_autoscroll: true,
            cursor_size: 20,

            touchpad_cursor_speed: 0.0,
            touchpad_accel_profile: AccelProfile::Default,
            touchpad_scroll_speed: 1.0,
            tap_to_click: true,
            natural_scroll: false,
            tap_and_drag: true,
            disable_touchpad_while_typing: false,

            xkb_layout: "us".to_string(),
            xkb_variant: String::new(),
            kb_repeat_delay: 300,
            kb_repeat_rate: 35,
            kb_numlock_default_state: false,
        }
    }
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

/// Loads `[input]` mouse, touchpad, and keyboard settings from `~/.config/wayfire.ini`.
pub fn load_input_config(paths: &KansoPaths) -> InputConfig {
    let mut cfg = InputConfig::default();

    if let Ok(wf_text) = fs::read_to_string(paths.wayfire_ini()) {
        if let Some(v) =
            get_key(&wf_text, "input", "mouse_cursor_speed").and_then(|s| s.parse().ok())
        {
            cfg.mouse_cursor_speed = v;
        }
        if let Some(p) = get_key(&wf_text, "input", "mouse_accel_profile")
            .and_then(|s| MouseAccelCurve::parse(&s))
        {
            cfg.mouse_accel_profile = p;
        }
        if let Some(v) =
            get_key(&wf_text, "input", "mouse_scroll_speed").and_then(|s| s.parse().ok())
        {
            cfg.mouse_scroll_speed = v;
        }
        if let Some(b) =
            get_key(&wf_text, "input", "mouse_natural_scroll").and_then(|s| parse_bool(&s))
        {
            cfg.mouse_natural_scroll = b;
        }
        if let Some(b) = get_key(&wf_text, "input", "left_handed_mode").and_then(|s| parse_bool(&s))
        {
            cfg.left_handed_mode = b;
        }
        if let Some(b) = get_key(&wf_text, "input", "middle_emulation").and_then(|s| parse_bool(&s))
        {
            cfg.middle_emulation = b;
        }
        if let Some(b) =
            get_key(&wf_text, "input", "primary_selection").and_then(|s| parse_bool(&s))
        {
            cfg.primary_selection = b;
        }
        if let Some(v) = get_key(&wf_text, "input", "cursor_size").and_then(|s| s.parse().ok()) {
            cfg.cursor_size = v;
        }

        if let Some(v) =
            get_key(&wf_text, "input", "touchpad_cursor_speed").and_then(|s| s.parse().ok())
        {
            cfg.touchpad_cursor_speed = v;
        }
        if let Some(p) = get_key(&wf_text, "input", "touchpad_accel_profile")
            .and_then(|s| AccelProfile::parse(&s))
        {
            cfg.touchpad_accel_profile = p;
        }
        if let Some(v) =
            get_key(&wf_text, "input", "touchpad_scroll_speed").and_then(|s| s.parse().ok())
        {
            cfg.touchpad_scroll_speed = v;
        }
        if let Some(b) = get_key(&wf_text, "input", "tap_to_click").and_then(|s| parse_bool(&s)) {
            cfg.tap_to_click = b;
        }
        if let Some(b) = get_key(&wf_text, "input", "natural_scroll").and_then(|s| parse_bool(&s)) {
            cfg.natural_scroll = b;
        }
        if let Some(b) = get_key(&wf_text, "input", "tap_and_drag").and_then(|s| parse_bool(&s)) {
            cfg.tap_and_drag = b;
        }
        if let Some(b) =
            get_key(&wf_text, "input", "disable_touchpad_while_typing").and_then(|s| parse_bool(&s))
        {
            cfg.disable_touchpad_while_typing = b;
        }

        if let Some(s) = get_key(&wf_text, "input", "xkb_layout") {
            if !s.is_empty() {
                cfg.xkb_layout = s;
            }
        }
        if let Some(s) = get_key(&wf_text, "input", "xkb_variant") {
            cfg.xkb_variant = s;
        }
        if let Some(v) = get_key(&wf_text, "input", "kb_repeat_delay").and_then(|s| s.parse().ok())
        {
            cfg.kb_repeat_delay = v;
        }
        if let Some(v) = get_key(&wf_text, "input", "kb_repeat_rate").and_then(|s| s.parse().ok()) {
            cfg.kb_repeat_rate = v;
        }
        if let Some(b) =
            get_key(&wf_text, "input", "kb_numlock_default_state").and_then(|s| parse_bool(&s))
        {
            cfg.kb_numlock_default_state = b;
        }
    }

    if let Ok(input_text) = fs::read_to_string(paths.input_ini()) {
        if let Some(b) =
            get_key(&input_text, "mouse", "middle_click_autoscroll").and_then(|s| parse_bool(&s))
        {
            cfg.middle_click_autoscroll = b;
        }
    }

    cfg
}

const AUTOSCROLL_BLINK_FEATURE: &str = "MiddleClickAutoscroll";
const AUTOSCROLL_FLAG_PREFIX: &str = "--enable-blink-features=";
const AUTOSCROLL_COMMENT: &str = "# Kanso OS — Enable Windows-style middle-click autoscroll";

const FIREFOX_BLOCK_START: &str = "// >>> kanso-settings:input >>>";
const FIREFOX_BLOCK_END: &str = "// <<< kanso-settings:input <<<";

/// Known Flatpak Chromium / Electron apps and their relative flags file paths under `~/.var/app/<app-id>/`.
const FLATPAK_CHROMIUM_FLAG_TARGETS: &[(&str, &str)] = &[
    ("com.google.Chrome", "config/chrome-flags.conf"),
    ("org.chromium.Chromium", "config/chromium-flags.conf"),
    ("com.brave.Browser", "config/brave-flags.conf"),
    ("com.microsoft.Edge", "config/edge-flags.conf"),
    ("com.discordapp.Discord", "config/discord-flags.conf"),
    ("md.obsidian.Obsidian", "config/obsidian/user-flags.conf"),
    ("com.visualstudio.code", "config/code-flags.conf"),
];

/// Merges or removes `MiddleClickAutoscroll` in a Chromium/Electron `*-flags.conf` file while
/// preserving all other user flags, comments, and unrelated `--enable-blink-features=` entries.
pub fn sync_chromium_autoscroll_flag(existing: &str, enabled: bool) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut handled_blink_line = false;

    for raw_line in existing.lines() {
        let trimmed = raw_line.trim();
        if let Some(rest) = trimmed.strip_prefix(AUTOSCROLL_FLAG_PREFIX) {
            let mut features: Vec<String> = Vec::new();
            for feat in rest.split(',').map(str::trim).filter(|f| !f.is_empty()) {
                if feat == AUTOSCROLL_BLINK_FEATURE {
                    continue;
                }
                if !features.iter().any(|existing_f| existing_f == feat) {
                    features.push(feat.to_string());
                }
            }

            if enabled && !handled_blink_line {
                features.push(AUTOSCROLL_BLINK_FEATURE.to_string());
                handled_blink_line = true;
            }

            if features.is_empty() {
                if out
                    .last()
                    .is_some_and(|prev| prev.trim() == AUTOSCROLL_COMMENT)
                {
                    out.pop();
                }
            } else {
                out.push(format!("{AUTOSCROLL_FLAG_PREFIX}{}", features.join(",")));
            }
        } else {
            out.push(raw_line.to_string());
        }
    }

    if enabled && !handled_blink_line {
        let has_comment = out
            .last()
            .is_some_and(|prev| prev.trim() == AUTOSCROLL_COMMENT);
        if !has_comment {
            out.push(AUTOSCROLL_COMMENT.to_string());
        }
        out.push(format!(
            "{AUTOSCROLL_FLAG_PREFIX}{AUTOSCROLL_BLINK_FEATURE}"
        ));
    }

    while out.last().is_some_and(|line| line.trim().is_empty()) {
        out.pop();
    }

    if out.is_empty() {
        String::new()
    } else {
        format!("{}\n", out.join("\n"))
    }
}

/// Updates the delimited Kanso input preferences block in a Firefox profile `user.js` file
/// without clobbering any other user preferences.
pub fn sync_firefox_user_js(
    existing: &str,
    middle_click_autoscroll: bool,
    primary_selection: bool,
) -> String {
    let mut preserved: Vec<&str> = Vec::new();
    let mut in_block = false;

    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed == FIREFOX_BLOCK_START {
            in_block = true;
            continue;
        }
        if in_block {
            if trimmed == FIREFOX_BLOCK_END {
                in_block = false;
            }
            continue;
        }
        preserved.push(line);
    }

    while preserved.last().is_some_and(|line| line.trim().is_empty()) {
        preserved.pop();
    }

    let managed = format!(
        "{FIREFOX_BLOCK_START}\nuser_pref(\"general.autoScroll\", {middle_click_autoscroll});\nuser_pref(\"middlemouse.paste\", {primary_selection});\n{FIREFOX_BLOCK_END}\n"
    );

    if preserved.is_empty() {
        managed
    } else {
        format!("{}\n\n{managed}", preserved.join("\n"))
    }
}

/// Updates `foot.ini` `[main] selection-target` and `[mouse-bindings] primary-paste`
/// to match the Kanso primary-selection toggle while preserving all other terminal settings.
pub fn sync_foot_primary_selection(existing: &str, primary_selection: bool) -> String {
    let (selection_target, primary_paste) = if primary_selection {
        ("primary", "BTN_MIDDLE")
    } else {
        ("none", "none")
    };
    let updates = BTreeMap::from([
        (
            "main".to_string(),
            BTreeMap::from([("selection-target".to_string(), selection_target.to_string())]),
        ),
        (
            "mouse-bindings".to_string(),
            BTreeMap::from([("primary-paste".to_string(), primary_paste.to_string())]),
        ),
    ]);
    update_sections(existing, &updates, false)
}

/// Applies `InputConfig` atomically to `~/.config/wayfire.ini` `[input]` (live-reloaded by Wayfire),
/// `~/.config/kanso/input.ini`, GTK3/GTK4 + GSettings (`cursor-size` and `gtk-enable-primary-paste`),
/// `foot.ini`, Chromium/Electron `*-flags.conf` (native & installed Flatpaks), and Firefox `user.js`.
pub fn apply_input_config(
    paths: &KansoPaths,
    cfg: &InputConfig,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    let mut actions = Vec::new();
    let cursor_sz = cfg.cursor_size.clamp(16, 64);

    let wf_path = paths.wayfire_ini();
    let existing_wf = fs::read_to_string(&wf_path).unwrap_or_default();

    let input_map = BTreeMap::from([
        (
            "mouse_cursor_speed".to_string(),
            format!("{:.2}", cfg.mouse_cursor_speed.clamp(-1.0, 1.0)),
        ),
        (
            "mouse_accel_profile".to_string(),
            cfg.mouse_accel_profile.as_str().to_string(),
        ),
        (
            "mouse_scroll_speed".to_string(),
            format!("{:.2}", cfg.mouse_scroll_speed.clamp(0.1, 5.0)),
        ),
        (
            "mouse_natural_scroll".to_string(),
            cfg.mouse_natural_scroll.to_string(),
        ),
        (
            "left_handed_mode".to_string(),
            cfg.left_handed_mode.to_string(),
        ),
        (
            "middle_emulation".to_string(),
            cfg.middle_emulation.to_string(),
        ),
        (
            "primary_selection".to_string(),
            cfg.primary_selection.to_string(),
        ),
        ("cursor_size".to_string(), cursor_sz.to_string()),
        (
            "touchpad_cursor_speed".to_string(),
            format!("{:.2}", cfg.touchpad_cursor_speed.clamp(-1.0, 1.0)),
        ),
        (
            "touchpad_accel_profile".to_string(),
            cfg.touchpad_accel_profile.as_str().to_string(),
        ),
        (
            "touchpad_scroll_speed".to_string(),
            format!("{:.2}", cfg.touchpad_scroll_speed.clamp(0.1, 5.0)),
        ),
        ("tap_to_click".to_string(), cfg.tap_to_click.to_string()),
        ("natural_scroll".to_string(), cfg.natural_scroll.to_string()),
        ("tap_and_drag".to_string(), cfg.tap_and_drag.to_string()),
        (
            "disable_touchpad_while_typing".to_string(),
            cfg.disable_touchpad_while_typing.to_string(),
        ),
        (
            "kb_repeat_delay".to_string(),
            cfg.kb_repeat_delay.clamp(100, 1000).to_string(),
        ),
        (
            "kb_repeat_rate".to_string(),
            cfg.kb_repeat_rate.clamp(5, 120).to_string(),
        ),
        (
            "kb_numlock_default_state".to_string(),
            cfg.kb_numlock_default_state.to_string(),
        ),
    ]);

    let updates = BTreeMap::from([("input".to_string(), input_map)]);
    let updated_wf = update_sections(&existing_wf, &updates, true);
    actions.push(write_or_plan(&wf_path, &updated_wf, dry_run)?);

    // Persist Kanso-specific mouse preferences (middle-click autoscroll)
    let input_ini_path = paths.input_ini();
    let existing_input_ini = fs::read_to_string(&input_ini_path).unwrap_or_default();
    let input_ini_updates = BTreeMap::from([(
        "mouse".to_string(),
        BTreeMap::from([(
            "middle_click_autoscroll".to_string(),
            cfg.middle_click_autoscroll.to_string(),
        )]),
    )]);
    let updated_input_ini = update_sections(&existing_input_ini, &input_ini_updates, true);
    actions.push(write_or_plan(&input_ini_path, &updated_input_ini, dry_run)?);

    // Sync cursor size and primary-paste toggle in GTK3/GTK4 settings.ini
    let primary_paste_ini = if cfg.primary_selection { "1" } else { "0" };
    let gtk_updates = BTreeMap::from([(
        "Settings".to_string(),
        BTreeMap::from([
            ("gtk-cursor-theme-size".to_string(), cursor_sz.to_string()),
            (
                "gtk-enable-primary-paste".to_string(),
                primary_paste_ini.to_string(),
            ),
        ]),
    )]);
    for gtk_ini in [paths.gtk3_settings_ini(), paths.gtk4_settings_ini()] {
        if gtk_ini.is_file() {
            let text = fs::read_to_string(&gtk_ini)?;
            let updated = update_sections(&text, &gtk_updates, false);
            actions.push(write_or_plan(&gtk_ini, &updated, dry_run)?);
        }
    }

    let primary_paste_gsettings = if cfg.primary_selection {
        "true"
    } else {
        "false"
    };
    if dry_run {
        actions.push(format!(
            "[DRY-RUN] exec gsettings set org.gnome.desktop.interface cursor-size {cursor_sz}"
        ));
        actions.push(format!(
            "[DRY-RUN] exec gsettings set org.gnome.desktop.interface gtk-enable-primary-paste {primary_paste_gsettings}"
        ));
    } else if paths.is_live_home() {
        let sz_str = cursor_sz.to_string();
        let _ = Command::new("gsettings")
            .args(["set", "org.gnome.desktop.interface", "cursor-size", &sz_str])
            .status();
        let _ = Command::new("gsettings")
            .args([
                "set",
                "org.gnome.desktop.interface",
                "gtk-enable-primary-paste",
                primary_paste_gsettings,
            ])
            .status();
    }

    // Sync foot terminal primary selection and middle-click paste
    let foot_ini = paths.foot_ini();
    if foot_ini.is_file() {
        let text = fs::read_to_string(&foot_ini)?;
        let updated = sync_foot_primary_selection(&text, cfg.primary_selection);
        actions.push(write_or_plan(&foot_ini, &updated, dry_run)?);
    }

    // Sync Chromium / Chrome / Brave / Electron autoscroll flags (native + installed Flatpaks)
    let mut flag_targets = paths.chromium_native_flags_files();
    for &(app_id, rel_path) in FLATPAK_CHROMIUM_FLAG_TARGETS {
        if paths.is_flatpak_app_present(app_id) {
            flag_targets.push(paths.flatpak_app_root(app_id).join(rel_path));
        }
    }
    for flag_path in flag_targets {
        let exists = flag_path.is_file();
        if !exists && !cfg.middle_click_autoscroll {
            continue;
        }
        let existing = if exists {
            fs::read_to_string(&flag_path)?
        } else {
            String::new()
        };
        let updated = sync_chromium_autoscroll_flag(&existing, cfg.middle_click_autoscroll);
        if !exists || updated != existing {
            actions.push(write_or_plan(&flag_path, &updated, dry_run)?);
        }
    }

    // Sync existing Firefox profiles (native + Flatpak) via delimited managed block in user.js
    for profile_dir in paths.firefox_profile_dirs() {
        let user_js = profile_dir.join("user.js");
        let existing = fs::read_to_string(&user_js).unwrap_or_default();
        let updated = sync_firefox_user_js(
            &existing,
            cfg.middle_click_autoscroll,
            cfg.primary_selection,
        );
        if !user_js.is_file() || updated != existing {
            actions.push(write_or_plan(&user_js, &updated, dry_run)?);
        }
    }

    Ok(actions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn eval_resampled(curve: &CustomAccelCurveData, speed_in: f64) -> f64 {
        let idx = (speed_in / curve.step).min((curve.points.len() - 2) as f64);
        let i = idx.max(0.0) as usize;
        let x0 = curve.step * (i as f64);
        let x1 = curve.step * ((i + 1) as f64);
        let y0 = curve.points[i];
        let y1 = curve.points[i + 1];
        (y0 * (x1 - speed_in) + y1 * (speed_in - x0)) / curve.step
    }

    #[test]
    fn defaults_preserve_flat_curve_and_current_speed() {
        let cfg = InputConfig::default();
        assert_eq!(cfg.mouse_accel_profile, MouseAccelCurve::Flat);
        assert!((cfg.mouse_cursor_speed - 0.10).abs() < 1e-9);
    }

    #[test]
    fn mouse_accel_curve_names_subtitles_and_parsing() {
        assert_eq!(MouseAccelCurve::Flat.name(), "Flat");
        assert_eq!(MouseAccelCurve::Flat.subtitle(), "No acceleration (1:1)");
        assert_eq!(MouseAccelCurve::Adaptive.name(), "Adaptive");
        assert_eq!(MouseAccelCurve::Adaptive.subtitle(), "Balanced default");
        assert_eq!(MouseAccelCurve::LinearRamp.name(), "Linear Ramp");
        assert_eq!(
            MouseAccelCurve::LinearRamp.subtitle(),
            "Gradual, predictable increase (Windows-style)"
        );
        assert_eq!(MouseAccelCurve::Progressive.name(), "Progressive");
        assert_eq!(
            MouseAccelCurve::Progressive.subtitle(),
            "Slow precision, fast flicks (macOS-style)"
        );

        assert_eq!(MouseAccelCurve::parse("flat"), Some(MouseAccelCurve::Flat));
        assert_eq!(MouseAccelCurve::parse("none"), Some(MouseAccelCurve::Flat));
        assert_eq!(
            MouseAccelCurve::parse("adaptive"),
            Some(MouseAccelCurve::Adaptive)
        );
        assert_eq!(
            MouseAccelCurve::parse("default"),
            Some(MouseAccelCurve::Adaptive)
        );
        assert_eq!(
            MouseAccelCurve::parse("linear-ramp"),
            Some(MouseAccelCurve::LinearRamp)
        );
        assert_eq!(
            MouseAccelCurve::parse("linear_ramp"),
            Some(MouseAccelCurve::LinearRamp)
        );
        assert_eq!(
            MouseAccelCurve::parse("progressive"),
            Some(MouseAccelCurve::Progressive)
        );
        assert_eq!(MouseAccelCurve::parse("bogus"), None);
    }

    #[test]
    fn parses_udev_mouse_dpi_property_variants() {
        assert!((parse_mouse_dpi_property(None) - 1000.0).abs() < 1e-9);
        assert!((parse_mouse_dpi_property(Some("")) - 1000.0).abs() < 1e-9);
        assert!((parse_mouse_dpi_property(Some("800")) - 800.0).abs() < 1e-9);
        assert!((parse_mouse_dpi_property(Some("800@125")) - 800.0).abs() < 1e-9);
        assert!((parse_mouse_dpi_property(Some("400 *800 2000")) - 800.0).abs() < 1e-9);
        assert!(
            (parse_mouse_dpi_property(Some("800@500 *1350@500 1600@500")) - 1350.0).abs() < 1e-9
        );
        assert!((parse_mouse_dpi_property(Some("*500 1000")) - 500.0).abs() < 1e-9);
        assert!((parse_mouse_dpi_property(Some("invalid")) - 1000.0).abs() < 1e-9);
    }

    #[test]
    fn linear_ramp_knots_multiplier_dpi_invariance_and_extrapolation() {
        assert!((eval_linear_ramp_win_curve(0.0) - 0.0).abs() < 1e-9);
        assert!((eval_linear_ramp_win_curve(0.43) - 1.07).abs() < 1e-9);
        assert!((eval_linear_ramp_win_curve(1.25) - 4.14).abs() < 1e-9);
        assert!((eval_linear_ramp_win_curve(3.86) - 18.98).abs() < 1e-9);
        assert!((eval_linear_ramp_win_curve(40.0) - 443.75).abs() < 1e-9);

        assert!((linear_ramp_speed_multiplier(-1.0) - 0.1).abs() < 1e-9);
        assert!((linear_ramp_speed_multiplier(0.0) - 1.0).abs() < 1e-9);
        assert!((linear_ramp_speed_multiplier(0.10) - 1.10).abs() < 1e-9);
        assert!((linear_ramp_speed_multiplier(1.0) - 2.0).abs() < 1e-9);

        let c400 = build_custom_accel_curve(MouseAccelCurve::LinearRamp, 0.10, 400.0).unwrap();
        let c1000 = build_custom_accel_curve(MouseAccelCurve::LinearRamp, 0.10, 1000.0).unwrap();
        let c1600 = build_custom_accel_curve(MouseAccelCurve::LinearRamp, 0.10, 1600.0).unwrap();

        let out400 = eval_resampled(&c400, 1.5 * 0.4);
        let out1000 = eval_resampled(&c1000, 1.5 * 1.0);
        let out1600 = eval_resampled(&c1600, 1.5 * 1.6);
        assert!((out400 - out1000).abs() < 1e-6);
        assert!((out1600 - out1000).abs() < 1e-6);

        let unit = build_custom_accel_curve(MouseAccelCurve::LinearRamp, 0.0, 1000.0).unwrap();
        assert!((eval_resampled(&unit, 21.0) - 443.75 * 0.096).abs() < 1e-6);
    }

    #[test]
    fn progressive_interpolates_parameter_sets_and_caps_asymptotically() {
        let low = progressive_params_for_speed(-1.0);
        let mid = progressive_params_for_speed(0.0);
        let high = progressive_params_for_speed(1.0);
        assert!(low.a < mid.a && mid.a < high.a);
        assert!(low.b < mid.b && mid.b < high.b);
        assert!(low.c_max < mid.c_max && mid.c_max < high.c_max);
        assert!((1.5..=2.0).contains(&mid.p));

        // Non-linear parameter interpolation yields speed-dependent ratios
        let slow_ratio =
            eval_progressive_normalized(0.1, 1.0) / eval_progressive_normalized(0.1, 0.0);
        let mid_ratio =
            eval_progressive_normalized(2.0, 1.0) / eval_progressive_normalized(2.0, 0.0);
        assert!((slow_ratio - mid_ratio).abs() > 0.15);

        for speed in [-1.0, 0.0, 0.10, 1.0] {
            let params = progressive_params_for_speed(speed);
            let curve =
                build_custom_accel_curve(MouseAccelCurve::Progressive, speed, 1000.0).unwrap();
            assert!((curve.points[0] - 0.0).abs() < 1e-9);
            for w in curve.points.windows(2) {
                assert!(w[1] >= w[0]);
            }
            assert!((eval_resampled(&curve, 12.0) - 12.0 * params.c_max).abs() < 1e-6);
        }

        assert!(build_custom_accel_curve(MouseAccelCurve::Flat, 0.10, 1000.0).is_none());
        assert!(build_custom_accel_curve(MouseAccelCurve::Adaptive, 0.10, 1000.0).is_none());
    }

    #[test]
    fn input_dry_run_makes_zero_mutations_and_apply_persists() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.config_dir().join("gtk-3.0")).unwrap();
        fs::write(
            paths.wayfire_ini(),
            "[core]\nvwidth = 2\n\n[input]\nxkb_layout = us\nmouse_cursor_speed = 0.0\n",
        )
        .unwrap();
        fs::write(
            paths.gtk3_settings_ini(),
            "[Settings]\ngtk-cursor-theme-size=24\n",
        )
        .unwrap();

        let mut cfg = load_input_config(&paths);
        assert_eq!(cfg.mouse_accel_profile, MouseAccelCurve::Flat);
        cfg.mouse_cursor_speed = -0.35;
        cfg.mouse_accel_profile = MouseAccelCurve::LinearRamp;
        cfg.mouse_scroll_speed = 1.5;
        cfg.mouse_natural_scroll = true;
        cfg.left_handed_mode = true;
        cfg.middle_emulation = true;
        cfg.cursor_size = 32;
        cfg.kb_repeat_delay = 250;
        cfg.kb_repeat_rate = 45;

        let dry = apply_input_config(&paths, &cfg, true).unwrap();
        assert!(dry.iter().all(|a| a.starts_with("[DRY-RUN]")));
        assert!((load_input_config(&paths).mouse_cursor_speed - 0.0).abs() < 1e-6);

        let applied = apply_input_config(&paths, &cfg, false).unwrap();
        assert!(applied.iter().any(|a| a.starts_with("[UPDATED]")));

        let reloaded = load_input_config(&paths);
        assert!((reloaded.mouse_cursor_speed - (-0.35)).abs() < 1e-4);
        assert_eq!(reloaded.mouse_accel_profile, MouseAccelCurve::LinearRamp);
        assert!((reloaded.mouse_scroll_speed - 1.5).abs() < 1e-4);
        assert!(reloaded.mouse_natural_scroll);
        assert!(reloaded.left_handed_mode);
        assert!(reloaded.middle_emulation);
        assert_eq!(reloaded.cursor_size, 32);
        assert_eq!(reloaded.kb_repeat_delay, 250);
        assert_eq!(reloaded.kb_repeat_rate, 45);
        assert!(fs::read_to_string(paths.wayfire_ini())
            .unwrap()
            .contains("mouse_accel_profile = linear-ramp"));
        assert!(fs::read_to_string(paths.wayfire_ini())
            .unwrap()
            .contains("vwidth = 2"));
        assert!(fs::read_to_string(paths.gtk3_settings_ini())
            .unwrap()
            .contains("gtk-cursor-theme-size=32"));

        // Progressive round-trip
        cfg.mouse_accel_profile = MouseAccelCurve::Progressive;
        apply_input_config(&paths, &cfg, false).unwrap();
        assert_eq!(
            load_input_config(&paths).mouse_accel_profile,
            MouseAccelCurve::Progressive
        );
    }

    #[test]
    fn curve_gain_and_inversion_roundtrip_across_all_profiles() {
        for curve in MouseAccelCurve::ALL {
            for speed in [-0.8, 0.0, 0.10, 0.75] {
                for v_in in [0.05, 0.25, 0.75, 1.5, 3.0, 5.0] {
                    let v_out = eval_mouse_curve(curve, v_in, speed);
                    let gain = eval_mouse_curve_gain(curve, v_in, speed);
                    assert!(
                        (v_in * gain - v_out).abs() < 1e-6,
                        "gain mismatch for {curve:?} speed={speed} v_in={v_in}"
                    );
                    let inverted = invert_mouse_curve(curve, v_out, speed);
                    assert!(
                        (inverted - v_in).abs() < 1e-5,
                        "invert mismatch for {curve:?} speed={speed} v_in={v_in}: got {inverted}"
                    );
                }
            }
        }
        assert_eq!(invert_mouse_curve(MouseAccelCurve::Flat, 0.0, 0.10), 0.0);
        assert_eq!(
            invert_mouse_curve(MouseAccelCurve::Progressive, -3.0, 0.0),
            0.0
        );
    }

    #[test]
    fn pointer_velocity_tracker_attacks_fast_and_decays_to_idle() {
        let mut tracker = PointerVelocityTracker::new();
        assert!(tracker.is_idle());

        // Seed initial cursor position
        let r0 = tracker.update_sample(
            Some((500.0, 500.0)),
            0.0,
            MouseAccelCurve::Progressive,
            0.10,
        );
        assert_eq!(r0.v_in, 0.0);
        assert_eq!(r0.visibility, 0.0);

        // Move steadily at ~3.0 px/ms (48 px every 16 ms)
        let mut t = 0.0;
        let mut x = 500.0;
        let mut last = r0;
        for _ in 0..8 {
            t += 16.0;
            x += 48.0;
            last = tracker.update_sample(Some((x, 500.0)), t, MouseAccelCurve::Progressive, 0.10);
        }
        assert!(last.v_in > 1.2);
        assert!(last.modifier > 1.0);
        assert!((last.visibility - 1.0).abs() < 1e-6);
        assert!(!tracker.is_idle());

        // Stop moving and allow decay back to idle
        for _ in 0..60 {
            t += 16.0;
            last = tracker.update_sample(Some((x, 500.0)), t, MouseAccelCurve::Progressive, 0.10);
        }
        assert_eq!(last.v_in, 0.0);
        assert_eq!(last.visibility, 0.0);
        assert!(tracker.is_idle());
    }

    #[test]
    fn windows_mouse_defaults_are_primary_off_and_autoscroll_on() {
        let cfg = InputConfig::default();
        assert!(!cfg.primary_selection);
        assert!(cfg.middle_click_autoscroll);
    }

    #[test]
    fn chromium_autoscroll_flag_merges_and_unmerges_cleanly() {
        // Fresh file -> enable -> disable returns empty
        let enabled = sync_chromium_autoscroll_flag("", true);
        assert!(enabled.contains("--enable-blink-features=MiddleClickAutoscroll"));
        assert_eq!(sync_chromium_autoscroll_flag(&enabled, true), enabled);
        assert_eq!(sync_chromium_autoscroll_flag(&enabled, false), "");

        // Existing unrelated flags and blink features are preserved
        let existing = "--ozone-platform-hint=auto\n--enable-blink-features=CustomFeat\n";
        let merged = sync_chromium_autoscroll_flag(existing, true);
        assert_eq!(
            merged,
            "--ozone-platform-hint=auto\n--enable-blink-features=CustomFeat,MiddleClickAutoscroll\n"
        );
        let unmerged = sync_chromium_autoscroll_flag(&merged, false);
        assert_eq!(unmerged, existing);
    }

    #[test]
    fn firefox_user_js_preserves_custom_prefs_and_updates_managed_block() {
        let initial = "// My custom prefs\nuser_pref(\"toolkit.telemetry.enabled\", false);\n";
        let win = sync_firefox_user_js(initial, true, false);
        assert!(win.contains("user_pref(\"toolkit.telemetry.enabled\", false);"));
        assert!(win.contains("user_pref(\"general.autoScroll\", true);"));
        assert!(win.contains("user_pref(\"middlemouse.paste\", false);"));

        let linux = sync_firefox_user_js(&win, false, true);
        assert!(linux.contains("user_pref(\"toolkit.telemetry.enabled\", false);"));
        assert!(linux.contains("user_pref(\"general.autoScroll\", false);"));
        assert!(linux.contains("user_pref(\"middlemouse.paste\", true);"));
        assert_eq!(linux.matches(FIREFOX_BLOCK_START).count(), 1);
        assert_eq!(linux.matches(FIREFOX_BLOCK_END).count(), 1);
    }

    #[test]
    fn apply_input_config_syncs_primary_selection_and_autoscroll_across_targets() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let sys_root = tmp.path().join("sys");
        let paths = KansoPaths::new(&home, &sys_root);

        fs::create_dir_all(paths.gtk3_settings_ini().parent().unwrap()).unwrap();
        fs::create_dir_all(paths.gtk4_settings_ini().parent().unwrap()).unwrap();
        fs::create_dir_all(paths.foot_ini().parent().unwrap()).unwrap();
        fs::write(
            paths.gtk3_settings_ini(),
            "[Settings]\ngtk-cursor-theme-size=20\n",
        )
        .unwrap();
        fs::write(
            paths.gtk4_settings_ini(),
            "[Settings]\ngtk-cursor-theme-size=20\n",
        )
        .unwrap();
        fs::write(
            paths.foot_ini(),
            "[main]\nfont=JetBrainsMono Nerd Font:size=10.5\n",
        )
        .unwrap();

        // Simulate installed Flatpak Chrome + Obsidian + XDG & legacy Firefox profiles
        fs::create_dir_all(sys_root.join("var/lib/flatpak/app/com.google.Chrome")).unwrap();
        fs::create_dir_all(home.join(".var/app/md.obsidian.Obsidian/config/obsidian")).unwrap();
        let ff_xdg_profile = home.join(".config/mozilla/firefox/xdg123.default-release");
        fs::create_dir_all(&ff_xdg_profile).unwrap();
        fs::write(ff_xdg_profile.join("prefs.js"), "// firefox xdg prefs\n").unwrap();
        let ff_profile = home.join(".mozilla/firefox/abc123.default-release");
        fs::create_dir_all(&ff_profile).unwrap();
        fs::write(ff_profile.join("prefs.js"), "// firefox prefs\n").unwrap();

        // Apply Windows-like defaults (primary_selection=false, middle_click_autoscroll=true)
        let mut cfg = InputConfig::default();
        apply_input_config(&paths, &cfg, false).unwrap();

        assert!(fs::read_to_string(paths.wayfire_ini())
            .unwrap()
            .contains("primary_selection = false"));
        assert!(fs::read_to_string(paths.input_ini())
            .unwrap()
            .contains("middle_click_autoscroll = true"));
        assert!(fs::read_to_string(paths.gtk3_settings_ini())
            .unwrap()
            .contains("gtk-enable-primary-paste=0"));
        assert!(fs::read_to_string(paths.gtk4_settings_ini())
            .unwrap()
            .contains("gtk-enable-primary-paste=0"));
        let foot = fs::read_to_string(paths.foot_ini()).unwrap();
        assert!(foot.contains("selection-target=none"));
        assert!(foot.contains("primary-paste=none"));
        assert!(fs::read_to_string(home.join(".config/chrome-flags.conf"))
            .unwrap()
            .contains("--enable-blink-features=MiddleClickAutoscroll"));
        assert!(fs::read_to_string(
            home.join(".var/app/com.google.Chrome/config/chrome-flags.conf")
        )
        .unwrap()
        .contains("--enable-blink-features=MiddleClickAutoscroll"));
        assert!(fs::read_to_string(
            home.join(".var/app/md.obsidian.Obsidian/config/obsidian/user-flags.conf")
        )
        .unwrap()
        .contains("--enable-blink-features=MiddleClickAutoscroll"));
        // Uninstalled Flatpak (Discord) must not be created spuriously
        assert!(!home.join(".var/app/com.discordapp.Discord").exists());
        let ff_user_js = fs::read_to_string(ff_profile.join("user.js")).unwrap();
        assert!(ff_user_js.contains("user_pref(\"general.autoScroll\", true);"));
        assert!(ff_user_js.contains("user_pref(\"middlemouse.paste\", false);"));
        let ff_xdg_user_js = fs::read_to_string(ff_xdg_profile.join("user.js")).unwrap();
        assert!(ff_xdg_user_js.contains("user_pref(\"general.autoScroll\", true);"));
        assert!(ff_xdg_user_js.contains("user_pref(\"middlemouse.paste\", false);"));

        // Switch to classic Linux behavior (primary_selection=true, middle_click_autoscroll=false)
        cfg.primary_selection = true;
        cfg.middle_click_autoscroll = false;
        apply_input_config(&paths, &cfg, false).unwrap();

        let reloaded = load_input_config(&paths);
        assert!(reloaded.primary_selection);
        assert!(!reloaded.middle_click_autoscroll);
        assert!(fs::read_to_string(paths.gtk3_settings_ini())
            .unwrap()
            .contains("gtk-enable-primary-paste=1"));
        let foot_linux = fs::read_to_string(paths.foot_ini()).unwrap();
        assert!(foot_linux.contains("selection-target=primary"));
        assert!(foot_linux.contains("primary-paste=BTN_MIDDLE"));
        assert!(!fs::read_to_string(
            home.join(".var/app/com.google.Chrome/config/chrome-flags.conf")
        )
        .unwrap()
        .contains("MiddleClickAutoscroll"));
        let ff_linux = fs::read_to_string(ff_profile.join("user.js")).unwrap();
        assert!(ff_linux.contains("user_pref(\"general.autoScroll\", false);"));
        assert!(ff_linux.contains("user_pref(\"middlemouse.paste\", true);"));
    }
}
